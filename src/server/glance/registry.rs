//! Offering glances from a server: registration and the resource handler.

use super::contract::limits;
use super::descriptor::{GlanceDescriptor, GlanceSize};
use crate::server::cancellation::RequestHandlerExtra;
use crate::server::ResourceHandler;
use crate::types::caching::CacheScope;
use crate::types::{
    Content, ListResourcesResult, ReadResourceResult, ResourceCapabilities, ResourceInfo,
    ServerCapabilities,
};
use crate::{Error, ErrorCode, Result};
use async_trait::async_trait;
use serde_json::{json, Map};
use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The start of every glance URI. A glance named `queue` is `glance://queue`.
pub const GLANCE_URI_SCHEME: &str = "glance://";
/// The MIME type of a glance descriptor.
pub const GLANCE_MIME_TYPE: &str = "application/vnd.pmcp.glance+json";
/// The `_meta` key a glance's `resources/list` entry carries.
///
/// Provisional: it stays under `io.pmcp/` until the idea is proposed to the
/// MCP specification.
pub const GLANCE_META_KEY: &str = "io.pmcp/glance";
/// How long a shared cache may keep the list of glances, in milliseconds.
pub const GLANCE_LIST_TTL_MS: u64 = 300_000;
/// The lifetime of a glance whose descriptor does not set `ttlSeconds`.
pub const GLANCE_DEFAULT_TTL_SECONDS: u64 = 900;

type GlanceFuture = Pin<Box<dyn Future<Output = Result<GlanceDescriptor>> + Send>>;
type GlanceFn = Arc<dyn Fn(RequestHandlerExtra) -> GlanceFuture + Send + Sync>;

/// One glance a server offers.
///
/// The function is called on every `resources/read` of the glance and returns
/// what to show **for the caller**: read who that is from
/// `extra.auth_context()`. Everything else here goes into the
/// `resources/list` entry, which must be the same for every caller, because
/// pmcp.run reads the list with its own credentials and shares it.
///
/// ```
/// use pmcp::server::glance::{Glance, GlanceDescriptor, GlanceSize, Headline};
///
/// let queue = Glance::new("queue", "Listening queue", |extra| async move {
///     let user = extra.auth_context().map(|auth| auth.subject.clone());
///     let saved = if user.is_some() { "3" } else { "0" };
///     Ok(GlanceDescriptor::new("Listening queue")
///         .headline(Headline::new(saved).label("saved to listen to"))
///         .as_of_now())
/// })
/// .description("What is next in your queue")
/// .sizes([GlanceSize::Small, GlanceSize::Medium]);
///
/// assert_eq!(queue.uri(), "glance://queue");
/// ```
#[derive(Clone)]
pub struct Glance {
    name: String,
    title: String,
    description: Option<String>,
    sizes: Vec<GlanceSize>,
    read: GlanceFn,
}

impl fmt::Debug for Glance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Glance")
            .field("name", &self.name)
            .field("title", &self.title)
            .field("description", &self.description)
            .field("sizes", &self.sizes)
            .finish_non_exhaustive()
    }
}

impl Glance {
    /// A glance with its name, the title a phone lists it under, and the
    /// function that returns what to show.
    ///
    /// The name is 1 to 64 characters of `a-z`, `0-9` and `-`, starting with
    /// a letter or digit. A bad name is reported when the server is built.
    pub fn new<F, Fut>(name: impl Into<String>, title: impl Into<String>, read: F) -> Self
    where
        F: Fn(RequestHandlerExtra) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<GlanceDescriptor>> + Send + 'static,
    {
        Self {
            name: name.into(),
            title: title.into(),
            description: None,
            sizes: GlanceSize::ALL.to_vec(),
            read: Arc::new(move |extra| Box::pin(read(extra))),
        }
    }

    /// One line a phone shows when the user chooses a glance. Up to 120
    /// characters.
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// The widget sizes this glance suits. All six when not set.
    #[must_use]
    pub fn sizes(mut self, sizes: impl IntoIterator<Item = GlanceSize>) -> Self {
        let mut sizes: Vec<GlanceSize> = sizes.into_iter().collect();
        sizes.sort_unstable();
        sizes.dedup();
        self.sizes = sizes;
        self
    }

    /// The glance's URI, `glance://<name>`.
    pub fn uri(&self) -> String {
        format!("{GLANCE_URI_SCHEME}{}", self.name)
    }

    /// The glance's `resources/list` entry.
    pub fn entry(&self) -> ResourceInfo {
        let mut glance = Map::new();
        glance.insert("v".to_string(), json!(1));
        glance.insert("title".to_string(), json!(self.title));
        if let Some(description) = &self.description {
            glance.insert("description".to_string(), json!(description));
        }
        glance.insert("sizes".to_string(), json!(self.sizes));
        let mut meta = Map::new();
        meta.insert(GLANCE_META_KEY.to_string(), glance.into());
        let mut entry = ResourceInfo::new(self.uri(), &self.name)
            .with_title(&self.title)
            .with_mime_type(GLANCE_MIME_TYPE)
            .with_meta(meta);
        if let Some(description) = &self.description {
            entry = entry.with_description(description);
        }
        entry
    }

    /// The reason this registration breaks the contract, if it does.
    fn check(&self) -> Result<()> {
        let refuse = |reason: String| {
            Err(Error::validation(format!(
                "glance \"{}\": {reason}",
                self.name
            )))
        };
        if !is_glance_name(&self.name) {
            return refuse(format!(
                "the name must be 1 to {} characters of a-z, 0-9 and '-', starting with a letter or digit",
                limits::NAME
            ));
        }
        let title = self.title.chars().count();
        if self.title.trim().is_empty() || title > limits::TITLE {
            return refuse(format!(
                "the title must be 1 to {} characters, and has {title}",
                limits::TITLE
            ));
        }
        let description = self.description.as_ref().map_or(0, |d| d.chars().count());
        if description > limits::ENTRY_DESCRIPTION {
            return refuse(format!(
                "the description has {description} characters; the limit is {}",
                limits::ENTRY_DESCRIPTION
            ));
        }
        if self.sizes.is_empty() {
            return refuse("give at least one size".to_string());
        }
        Ok(())
    }

    /// Ask the glance's function what to show and turn the answer into a
    /// `resources/read` result. A descriptor the contract refuses never
    /// reaches the phone.
    async fn read(&self, uri: &str, extra: RequestHandlerExtra) -> Result<ReadResourceResult> {
        let descriptor = (self.read)(extra).await?;
        let (report, text) = descriptor.checked_text();
        if !report.is_ok() {
            tracing::error!(
                target: "pmcp.glance",
                glance = %self.name,
                reasons = %report.errors.join("; "),
                "the glance's function returned a descriptor that breaks the contract; nothing was sent"
            );
            return Err(Error::internal(format!(
                "glance \"{}\" is not available: the server produced an invalid glance",
                self.name
            )));
        }
        if !report.warnings.is_empty() {
            // A phone reads a glance about every fifteen minutes, and text
            // from a feed or a user is often long: at `warn` this would be a
            // line per read about something the author may not control.
            tracing::debug!(
                target: "pmcp.glance",
                glance = %self.name,
                warnings = %report.warnings.join("; "),
                "text in the glance is longer than its limit and will be cut on the phone"
            );
        }
        let ttl_seconds = descriptor.ttl_seconds.unwrap_or(GLANCE_DEFAULT_TTL_SECONDS);
        Ok(ReadResourceResult::new(vec![Content::resource_with_text(
            uri,
            text,
            GLANCE_MIME_TYPE,
        )])
        .with_cache_scope(CacheScope::Private)
        .with_ttl_ms(ttl_seconds.saturating_mul(1000)))
    }
}

/// Whether `name` can be a glance's name.
pub fn is_glance_name(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    name.len() <= limits::NAME
        && name.chars().next().is_some_and(allowed)
        && name.chars().all(|c| allowed(c) || c == '-')
}

/// The glances a server offers, in the order they are listed.
///
/// Most servers register glances on the server builder with
/// `.glance(..)`. Use this type directly to build the resource handler
/// yourself:
///
/// ```
/// use pmcp::server::glance::{Glance, GlanceDescriptor, Glances, Headline};
///
/// # fn main() -> pmcp::Result<()> {
/// let handler = Glances::new()
///     .add(Glance::new("health", "Environment health", |_extra| async {
///         Ok(GlanceDescriptor::new("Environment health").headline(Headline::new("2")))
///     }))
///     .into_handler()?;
/// # let _ = handler;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default)]
pub struct Glances {
    glances: Vec<Glance>,
    shared_list: bool,
}

impl Glances {
    /// No glances yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a glance.
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, glance: Glance) -> Self {
        self.glances.push(glance);
        self
    }

    /// Add every glance of `other`, after this one's.
    #[must_use]
    pub fn merge(mut self, other: Self) -> Self {
        self.glances.extend(other.glances);
        self.shared_list |= other.shared_list;
        self
    }

    /// Say that the server's **whole** resource list is the same for every
    /// caller, so a shared cache such as pmcp.run's may keep it.
    ///
    /// A server with only glances needs no call: that list is always marked
    /// shared. A server that also has its own resource handler is left
    /// unmarked, because only its author knows whether that handler lists the
    /// same resources for everyone. When it does, call this; each page the
    /// handler leaves unmarked is then sent as `public` with the glance
    /// list's lifetime. A page the handler marked itself is not changed.
    ///
    /// ```
    /// use pmcp::server::glance::{Glance, GlanceDescriptor, Glances, Headline};
    ///
    /// let glances = Glances::new()
    ///     .add(Glance::new("health", "Environment health", |_extra| async {
    ///         Ok(GlanceDescriptor::new("Environment health").headline(Headline::new("2")))
    ///     }))
    ///     .shared_list();
    /// # let _ = glances;
    /// ```
    #[must_use]
    pub fn shared_list(mut self) -> Self {
        self.shared_list = true;
        self
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.glances.is_empty()
    }

    /// Turn the glances into a resource handler.
    ///
    /// Fails when a name, title, description or size list breaks the
    /// contract, or when two glances share a name.
    pub fn into_handler(self) -> Result<GlanceResources> {
        let mut names = HashSet::with_capacity(self.glances.len());
        for glance in &self.glances {
            glance.check()?;
            if !names.insert(glance.name.as_str()) {
                return Err(Error::validation(format!(
                    "glance \"{}\" is registered twice",
                    glance.name
                )));
            }
        }
        Ok(GlanceResources {
            glances: self.glances,
            other: None,
            shared_list: self.shared_list,
        })
    }
}

/// The [`ResourceHandler`] that serves a server's glances, beside the
/// server's other resources when it has any.
///
/// - `resources/list`: the glance entries come first and on the first page,
///   the same for every caller.
/// - `resources/read` of a `glance://` URI: the descriptor for the caller,
///   checked against the contract, marked private with the glance's lifetime.
/// - An unknown `glance://` URI: error `-32602` with the URI in `data.uri`.
pub struct GlanceResources {
    glances: Vec<Glance>,
    other: Option<Arc<dyn ResourceHandler>>,
    /// The author said the other handler's list is the same for every caller.
    shared_list: bool,
}

impl fmt::Debug for GlanceResources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlanceResources")
            .field("glances", &self.glances)
            .field("other", &self.other.is_some())
            .finish()
    }
}

impl GlanceResources {
    fn entries(&self) -> Vec<ResourceInfo> {
        self.glances.iter().map(Glance::entry).collect()
    }
}

fn unknown_glance(uri: &str) -> Error {
    Error::Protocol {
        code: ErrorCode::INVALID_PARAMS,
        message: format!("Resource not found: {uri}"),
        data: Some(json!({ "uri": uri })),
    }
}

#[async_trait]
impl ResourceHandler for GlanceResources {
    async fn list(
        &self,
        cursor: Option<String>,
        extra: RequestHandlerExtra,
    ) -> Result<ListResourcesResult> {
        let Some(other) = &self.other else {
            // Glances are one page. Any cursor is past the end.
            let entries = if cursor.is_none() {
                self.entries()
            } else {
                Vec::new()
            };
            return Ok(ListResourcesResult::new(entries)
                .with_cache_scope(CacheScope::Public)
                .with_ttl_ms(GLANCE_LIST_TTL_MS));
        };
        // The other handler's result is the base: only it can carry a cursor,
        // and only its author knows whether its list is the same for everyone,
        // so its cache hints are kept unless the author said so with
        // `Glances::shared_list` and the handler set none.
        let first_page = cursor.is_none();
        let mut combined = other.list(cursor, extra).await?;
        if self.shared_list && combined.cache_scope.is_none() && combined.ttl_ms.is_none() {
            combined.cache_scope = Some(CacheScope::Public);
            combined.ttl_ms = Some(GLANCE_LIST_TTL_MS);
        }
        if first_page {
            let mut resources = self.entries();
            resources.append(&mut combined.resources);
            combined.resources = resources;
        }
        Ok(combined)
    }

    async fn read(&self, uri: &str, extra: RequestHandlerExtra) -> Result<ReadResourceResult> {
        let Some(name) = uri.strip_prefix(GLANCE_URI_SCHEME) else {
            // Every other URI belongs to the server's own handler.
            return match &self.other {
                Some(other) => other.read(uri, extra).await,
                None => Err(unknown_glance(uri)),
            };
        };
        match self.glances.iter().find(|glance| glance.name == name) {
            Some(glance) => glance.read(uri, extra).await,
            None => Err(unknown_glance(uri)),
        }
    }
}

/// Put a builder's glances in front of its other resources, and advertise
/// the resources capability when the server did not already.
#[allow(clippy::redundant_pub_crate)]
pub(crate) fn finalize_glance_resources(
    glances: Glances,
    other: Option<Arc<dyn ResourceHandler>>,
    capabilities: &mut ServerCapabilities,
) -> Result<Option<Arc<dyn ResourceHandler>>> {
    if glances.is_empty() {
        return Ok(other);
    }
    let mut handler = glances.into_handler()?;
    capabilities.resources.get_or_insert(ResourceCapabilities {
        subscribe: Some(false),
        list_changed: Some(false),
    });
    handler.other = other;
    Ok(Some(Arc::new(handler)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::glance::Headline;

    fn glance(name: &str) -> Glance {
        let title = format!("Title of {name}");
        Glance::new(name, title.clone(), move |_extra| {
            let title = title.clone();
            async move { Ok(GlanceDescriptor::new(title).headline(Headline::new("1"))) }
        })
    }

    #[test]
    fn names() {
        for good in ["a", "queue", "env-health", "7days", &"a".repeat(64)] {
            assert!(is_glance_name(good), "{good}");
        }
        for bad in ["", "-a", "Queue", "a b", "a/b", "a_b", "é", &"a".repeat(65)] {
            assert!(!is_glance_name(bad), "{bad}");
        }
    }

    #[test]
    fn registration_faults_are_named() {
        let cases = [
            (glance("Bad Name"), "the name must be"),
            (
                Glance::new("a", "t".repeat(29), |_| async { unreachable!() }),
                "the title must be",
            ),
            (
                glance("a").description("d".repeat(121)),
                "the description has 121",
            ),
            (glance("a").sizes([]), "at least one size"),
        ];
        for (glance, reason) in cases {
            let error = Glances::new().add(glance).into_handler().unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
        let twice = Glances::new().add(glance("a")).add(glance("a"));
        let error = twice.into_handler().unwrap_err();
        assert!(error.to_string().contains("registered twice"), "{error}");
    }

    #[test]
    fn entry_carries_the_contract_fields() {
        let entry = glance("queue")
            .description("What is next")
            .sizes([GlanceSize::Medium, GlanceSize::Small, GlanceSize::Small])
            .entry();
        let entry = serde_json::to_value(entry).unwrap();
        assert_eq!(entry["uri"], "glance://queue");
        assert_eq!(entry["mimeType"], GLANCE_MIME_TYPE);
        assert_eq!(
            entry["_meta"][GLANCE_META_KEY],
            json!({"v": 1, "title": "Title of queue", "description": "What is next", "sizes": ["small", "medium"]})
        );
    }

    #[tokio::test]
    async fn an_invalid_descriptor_is_not_sent() {
        let broken = Glance::new("broken", "Broken", |_| async {
            Ok(GlanceDescriptor::new("Broken"))
        });
        let handler = Glances::new().add(broken).into_handler().unwrap();
        let error = handler
            .read("glance://broken", RequestHandlerExtra::default())
            .await
            .unwrap_err();
        let text = error.to_string();
        assert!(text.contains("invalid glance"), "{text}");
        assert!(
            !text.contains("nothing to show"),
            "reasons stay in the log: {text}"
        );
    }

    #[tokio::test]
    async fn an_unknown_glance_names_its_uri() {
        let handler = Glances::new().add(glance("a")).into_handler().unwrap();
        let error = handler
            .read("glance://gone", RequestHandlerExtra::default())
            .await
            .unwrap_err();
        match error {
            Error::Protocol { code, data, .. } => {
                assert_eq!(code, ErrorCode::INVALID_PARAMS);
                assert_eq!(data, Some(json!({"uri": "glance://gone"})));
            },
            other => panic!("{other}"),
        }
    }

    /// A server's own handler: one resource, with the cache hints it is given.
    struct Own(Option<CacheScope>);

    #[async_trait]
    impl ResourceHandler for Own {
        async fn list(
            &self,
            _cursor: Option<String>,
            _extra: RequestHandlerExtra,
        ) -> Result<ListResourcesResult> {
            let mut list = ListResourcesResult::new(vec![ResourceInfo::new("ui://w", "w")]);
            list.cache_scope = self.0;
            Ok(list)
        }

        async fn read(&self, uri: &str, _extra: RequestHandlerExtra) -> Result<ReadResourceResult> {
            Err(unknown_glance(uri))
        }
    }

    async fn combined_scope(glances: Glances, own: Own) -> Option<CacheScope> {
        let mut capabilities = ServerCapabilities::default();
        let handler = finalize_glance_resources(glances, Some(Arc::new(own)), &mut capabilities)
            .unwrap()
            .unwrap();
        let list = handler
            .list(None, RequestHandlerExtra::default())
            .await
            .unwrap();
        assert_eq!(list.resources[0].uri, "glance://a");
        assert_eq!(list.resources.len(), 2);
        list.cache_scope
    }

    #[tokio::test]
    async fn a_combined_list_is_shared_only_when_the_author_says_so() {
        let plain = Glances::new().add(glance("a"));
        assert_eq!(combined_scope(plain.clone(), Own(None)).await, None);
        let shared = plain.shared_list();
        assert_eq!(
            combined_scope(shared.clone(), Own(None)).await,
            Some(CacheScope::Public)
        );
        // What the server's own handler said is kept.
        assert_eq!(
            combined_scope(shared.clone(), Own(Some(CacheScope::Private))).await,
            Some(CacheScope::Private)
        );
        // The declaration survives a merge, as the builders merge.
        let merged = Glances::new().merge(shared);
        assert_eq!(
            combined_scope(merged, Own(None)).await,
            Some(CacheScope::Public)
        );
    }

    #[tokio::test]
    async fn no_glances_leaves_the_other_handler_alone() {
        let mut capabilities = ServerCapabilities::default();
        let none = finalize_glance_resources(Glances::new(), None, &mut capabilities);
        assert!(none.unwrap().is_none());
        assert!(capabilities.resources.is_none());
    }
}
