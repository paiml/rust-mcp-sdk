//! Which web pages may talk to this server.
//!
//! The HTTP and WebSocket servers ask the same rule about a page, so it lives
//! outside both.

use http::{header, HeaderMap, HeaderValue};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};

/// Allowed origins configuration for Host and Origin header validation.
///
/// Single source of truth for which hostnames and origins are permitted.
/// Constructed from the server's bind address (auto-detecting localhost aliases)
/// or from an explicit list of origins.
///
/// An `Origin` is allowed when its scheme, host and port all equal those of an
/// allowed origin; no port is the same as the default port of the scheme (80 for
/// `http`, 443 for `https`). [`AllowedOrigins::localhost()`] alone takes any
/// port. `Host` is checked by name, without the port, and only over HTTP.
///
/// The axum router has a default of its own when its configuration names no
/// origins, because it does not know the address it is served on: a page is let
/// in only when the host and port of its `Origin` are those of the request's
/// `Host`, and that host is `localhost`, `127.0.0.1` or `[::1]`. A `Host` without
/// a port has the default one of the page's scheme.
#[derive(Debug, Clone)]
pub struct AllowedOrigins {
    /// Full origin strings (e.g., `http://localhost:8080`).
    origins: Vec<String>,
    /// Extracted hostnames for Host header validation (e.g., `localhost`).
    hostnames: HashSet<String>,
    /// How the two lists are read.
    rule: Rule,
}

#[derive(Debug, Clone, Copy)]
enum Rule {
    /// Every page may connect.
    Any,
    /// The origins in the list.
    Listed,
    /// [`AllowedOrigins::localhost()`]: the hosts of the list on any port.
    AnyPort,
    /// Built from a bind address with port 0: no origins, or once a listener has
    /// its port, those of that port.
    OpenPort(IpAddr),
    /// The default of the axum router: the page of the host and port asked.
    #[cfg(feature = "streamable-http")]
    SameAsHost,
}

impl AllowedOrigins {
    /// Create allowed origins from a bind address.
    ///
    /// - A loopback address (`127.0.0.0/8` or `::1`) lets in pages from that
    ///   address, `localhost`, `127.0.0.1` and `[::1]`, over `http` or `https`, on
    ///   that port.
    /// - Any other single address lets in pages from that address and port.
    /// - An unspecified address (`0.0.0.0`, `[::]`) lets in no page: name the
    ///   pages with [`AllowedOrigins::explicit`]. `Host` may be `localhost`,
    ///   `127.0.0.1` or `[::1]`.
    ///
    /// Port 0 stands for a port not picked yet, and no page matches it. A server of
    /// this crate that has the list when it binds puts in the port it got; for a
    /// listener of your own, pass its `local_addr()`.
    pub fn from_bind_addr(addr: SocketAddr) -> Self {
        let mut allowed = Self::at(addr.ip(), addr.port());
        if addr.port() == 0 {
            allowed.origins.clear();
            allowed.rule = Rule::OpenPort(addr.ip());
        }
        allowed
    }

    /// The pages and the hosts of a server bound to `ip` and `port`.
    fn at(ip: IpAddr, port: u16) -> Self {
        let bound = host_of(ip);
        let mut hosts: Vec<String> = Vec::new();
        if ip.is_loopback() || ip.is_unspecified() {
            hosts.extend(["localhost", "127.0.0.1", "[::1]"].map(String::from));
        }
        if !ip.is_unspecified() && !hosts.contains(&bound) {
            hosts.push(bound);
        }
        let pages: &[String] = if ip.is_unspecified() { &[] } else { &hosts };
        let origins = pages
            .iter()
            .flat_map(|h| [format!("http://{h}:{port}"), format!("https://{h}:{port}")])
            .collect();
        Self {
            origins,
            hostnames: hosts.into_iter().collect(),
            rule: Rule::Listed,
        }
    }

    /// Put in the port a listener got, when the bind address left it open. The next
    /// listener may get another one.
    #[cfg(any(feature = "websocket", feature = "streamable-http"))]
    pub(crate) fn set_real_port(&mut self, local: std::io::Result<SocketAddr>) {
        if let (Rule::OpenPort(ip), Ok(local)) = (self.rule, local) {
            self.origins = Self::at(ip, local.port()).origins;
        }
    }

    /// The default of the streamable HTTP server listening on `local`. Its
    /// `Host` check also takes the names of this machine, whatever the address.
    #[cfg(feature = "streamable-http")]
    pub(crate) fn of_http_listener(local: SocketAddr) -> Self {
        let mut allowed = Self::from_bind_addr(local);
        allowed.hostnames.extend(Self::localhost().hostnames);
        allowed
    }

    /// The default of the axum router, which does not know its bind address.
    #[cfg(feature = "streamable-http")]
    pub(crate) fn of_request_host() -> Self {
        Self {
            origins: Vec::new(),
            rule: Rule::SameAsHost,
            ..Self::localhost()
        }
    }

    /// Create allowed origins from an explicit list of origin URLs.
    ///
    /// Parses each origin to extract the hostname for Host header validation.
    /// Origins should include the scheme (e.g., `https://myapp.com`). A page
    /// matches on scheme, host and port: `https://myapp.com` lets in neither
    /// `http://myapp.com` nor `https://myapp.com:8443`.
    ///
    /// An empty list names no page: every `Origin` is refused. It names no host
    /// either, so `Host` is not checked. [`AllowedOrigins::any()`] allows all.
    pub fn explicit(origins: Vec<String>) -> Self {
        let mut hostnames = HashSet::new();
        for origin in &origins {
            if let Some(hostname) = extract_hostname(origin) {
                hostnames.insert(hostname);
            }
        }
        Self {
            origins,
            hostnames,
            rule: Rule::Listed,
        }
    }

    /// Convenience constructor for localhost development.
    ///
    /// Lets in pages from `localhost`, `127.0.0.1` and `[::1]` on any port, over
    /// `http` or `https`. For one port only, use
    /// [`AllowedOrigins::from_bind_addr`].
    pub fn localhost() -> Self {
        Self {
            rule: Rule::AnyPort,
            ..Self::at(IpAddr::from([127, 0, 0, 1]), 0)
        }
    }

    /// Allow all origins — disables Host and Origin validation.
    ///
    /// Use this for servers behind a reverse proxy that handles CORS at
    /// the edge (e.g., API Gateway + Lambda, `CloudFront`, nginx). In these
    /// deployments, DNS rebinding protection adds no security value because
    /// the MCP server is only reachable via loopback within the sandbox.
    ///
    /// `StreamableHttpServerConfig::stateless()` uses this by default.
    ///
    /// # Security Note
    ///
    /// Only use this when the server is behind a proxy that enforces its
    /// own origin policy. Do NOT use for servers directly exposed to the
    /// internet or accessible from a browser.
    pub fn any() -> Self {
        Self {
            origins: Vec::new(),
            hostnames: HashSet::new(),
            rule: Rule::Any,
        }
    }

    /// Returns `true` if this is an `any()` configuration (all origins allowed).
    pub fn is_any(&self) -> bool {
        matches!(self.rule, Rule::Any)
    }

    /// Check if the Host header values are in the allowed set.
    ///
    /// Strips the port from each Host value before checking; every one must be
    /// allowed. Returns `false` for missing or non-ASCII Host headers.
    /// Always returns `true` for [`AllowedOrigins::any()`] and for an empty
    /// explicit list.
    pub fn is_allowed_host(&self, headers: &HeaderMap) -> bool {
        // A list with no entry names no host to check against.
        if self.origins.is_empty() && self.hostnames.is_empty() {
            return true;
        }
        let mut hosts = headers.get_all(header::HOST).iter().peekable();
        hosts.peek().is_some() && hosts.all(|host| self.names_host(host))
    }

    fn names_host(&self, value: &HeaderValue) -> bool {
        value.to_str().is_ok_and(|text| {
            let name = strip_port(text);
            self.hostnames.contains(&lower_host(name))
        })
    }

    /// Check if an Origin header value is in the allowed set.
    ///
    /// Scheme, host and port must all equal those of an allowed origin; the
    /// default port of a scheme equals no port. Scheme and host are compared
    /// without case, and anything that is not `scheme://host[:port]` is refused
    /// unless it is listed exactly. [`AllowedOrigins::localhost()`] takes any
    /// port. Always returns `true` for [`AllowedOrigins::any()`].
    ///
    /// This answers for the page alone. The default of the axum router also asks
    /// that the page have the host and port of the request, which this method does
    /// not see.
    pub fn is_allowed_origin(&self, origin: &HeaderValue) -> bool {
        if self.is_any() {
            return true;
        }
        let Ok(text) = origin.to_str() else {
            return false;
        };
        // Check full origin match first (no allocation — compare &str directly).
        if self.origins.iter().any(|o| o.as_str() == text) {
            return true;
        }
        let Some(origin) = Origin::parse(text) else {
            return false;
        };
        let mut listed = self.origins.iter().filter_map(|o| Origin::listed(o));
        // `Any` has returned: what is neither of these two takes any port.
        let any_port = !matches!(self.rule, Rule::Listed | Rule::OpenPort(_));
        listed.any(|o| o == origin)
            || (any_port && is_web_scheme(&origin.scheme) && self.hostnames.contains(&origin.host))
    }

    /// Whether the page at `origin` may send the request these headers belong to.
    #[cfg(feature = "streamable-http")]
    pub(crate) fn lets_in_on(&self, origin: &HeaderValue, headers: &HeaderMap) -> bool {
        self.is_allowed_origin(origin)
            && (!matches!(self.rule, Rule::SameAsHost) || is_own_page(origin, headers))
    }

    /// After [`Self::is_allowed_host`] said no: the `Host` value it did not accept,
    /// if one is there.
    #[cfg(feature = "streamable-http")]
    pub(crate) fn refused_host<'a>(&self, headers: &'a HeaderMap) -> Option<&'a HeaderValue> {
        let mut hosts = headers.get_all(header::HOST).iter();
        hosts.find(|host| !self.names_host(host))
    }

    /// Get the list of origin URLs this was built with.
    ///
    /// It is not every page that is let in: [`AllowedOrigins::localhost()`] lists
    /// port 0 and takes any port, and [`AllowedOrigins::any()`] lists none.
    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    /// Access the set of allowed hostnames (for testing and diagnostics).
    #[cfg(all(test, feature = "streamable-http"))]
    pub(crate) fn hostnames(&self) -> &HashSet<String> {
        &self.hostnames
    }
}

/// Whether the request has one `Origin` and one `Host`, and they name the same
/// host and port. A port left out is the default of the page's scheme.
#[cfg(feature = "streamable-http")]
fn is_own_page(origin: &HeaderValue, headers: &HeaderMap) -> bool {
    let one = |name| {
        let mut values = headers.get_all(name).iter();
        values.next().filter(|_| values.next().is_none())
    };
    let Some(page) = origin.to_str().ok().and_then(Origin::parse) else {
        return false;
    };
    let asked = one(header::HOST)
        .and_then(|host| host.to_str().ok())
        .and_then(|host| Origin::parse(&format!("{}://{host}", page.scheme)));
    one(header::ORIGIN).is_some() && asked == Some(page)
}

/// The hostname a listed origin names.
///
/// Lenient, because the owner wrote it: a path after the host is ignored.
fn extract_hostname(origin: &str) -> Option<String> {
    let (scheme, rest) = origin.split_once("://")?;
    if !is_web_scheme(&scheme.to_ascii_lowercase()) {
        return None;
    }
    // Strip path if present.
    let without_path = rest.split('/').next().unwrap_or(rest);
    // Strip port.
    Some(lower_host(strip_port(without_path)))
}

/// An `Origin` value, written one way so that equal ones compare equal.
#[derive(PartialEq)]
struct Origin {
    scheme: String,
    host: String,
    /// The default of the scheme when none is written.
    port: Option<u16>,
}

impl Origin {
    /// `scheme://host[:digits]` and nothing else.
    fn parse(text: &str) -> Option<Self> {
        let (scheme, authority) = text.split_once("://")?;
        let host_end = if authority.starts_with('[') {
            authority.find(']')? + 1
        } else {
            authority.find(':').unwrap_or(authority.len())
        };
        let (host, rest) = authority.split_at(host_end);
        let written = match rest.strip_prefix(':') {
            Some(digits) if is_number(digits) => Some(digits.parse().ok()?),
            None if rest.is_empty() => None,
            _ => return None,
        };
        let scheme_char = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
        if scheme.is_empty() || !scheme.chars().all(scheme_char) {
            return None;
        }
        let scheme = scheme.to_ascii_lowercase();
        let port = written.or(match scheme.as_str() {
            "http" => Some(80),
            "https" => Some(443),
            _ => None,
        });
        Some(Self {
            scheme,
            host: canonical_host(host)?,
            port,
        })
    }

    /// An entry of the list. The owner wrote it, so a path after the host is
    /// ignored.
    fn listed(text: &str) -> Option<Self> {
        let start = text.find("://")? + 3;
        let end = text[start..].find('/').map_or(text.len(), |at| start + at);
        Self::parse(&text[..end])
    }
}

fn is_web_scheme(scheme: &str) -> bool {
    matches!(scheme, "http" | "https")
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// A name in lower case, or a bracketed IPv6 address in canonical form; `None`
/// for text that is neither.
fn canonical_host(host: &str) -> Option<String> {
    if let Some(inner) = host.strip_prefix('[') {
        let address: Ipv6Addr = inner.strip_suffix(']')?.parse().ok()?;
        return Some(host_of(address.into()));
    }
    let named = |c: char| c.is_ascii_graphic() && !"@,/?#\\[]:".contains(c);
    (!host.is_empty() && host.chars().all(named)).then(|| host.to_ascii_lowercase())
}

/// [`canonical_host`], keeping text that is not a host as it is but in lower case.
fn lower_host(host: &str) -> String {
    canonical_host(host).unwrap_or_else(|| host.to_ascii_lowercase())
}

/// `ip` as it appears in a URL.
fn host_of(ip: IpAddr) -> String {
    match ip {
        IpAddr::V6(v6) => format!("[{v6}]"),
        IpAddr::V4(v4) => v4.to_string(),
    }
}

/// Strip the port suffix from a `host:port` string.
///
/// For IPv6 bracket notation (`[::1]:8080`), strips after the closing bracket.
fn strip_port(host: &str) -> &str {
    // IPv6 bracket notation: [::1]:8080
    if let Some(bracket_end) = host.rfind(']') {
        // Return everything up to and including the bracket.
        &host[..=bracket_end]
    } else {
        // IPv4 / hostname: split on last colon.
        host.rsplit_once(':').map_or(host, |(h, _)| h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lets_in(rule: &AllowedOrigins, origin: &str) -> bool {
        rule.is_allowed_origin(&HeaderValue::from_str(origin).unwrap())
    }

    fn serves(rule: &AllowedOrigins, host: &str) -> bool {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_str(host).unwrap());
        rule.is_allowed_host(&headers)
    }

    fn listed(origin: &str) -> AllowedOrigins {
        AllowedOrigins::explicit(vec![origin.to_string()])
    }

    fn bound(addr: &str) -> AllowedOrigins {
        AllowedOrigins::from_bind_addr(addr.parse().unwrap())
    }

    #[test]
    fn an_empty_list_names_no_page() {
        let rule = AllowedOrigins::explicit(Vec::new());
        assert!(!rule.is_any());
        for origin in ["https://app.example.com", "http://localhost", "null"] {
            assert!(!lets_in(&rule, origin), "{origin}");
        }
        // It names no host either, so none is checked.
        assert!(serves(&rule, "app.example.com"));
        assert!(AllowedOrigins::any().is_any());
        assert!(lets_in(&AllowedOrigins::any(), "null"));
    }

    #[test]
    fn only_a_scheme_a_host_and_a_port_make_an_origin() {
        let rule = bound("127.0.0.1:9001");
        for origin in [
            "http://localhost:80@app.example.com",
            "http://[::1].app.example.com",
            "http://[::1]9001",
            "http://localhost:3000, app.example.com",
            "http://localhost:3000,http://localhost",
            "http://localhost/",
            "http://localhost/path",
            "http://localhost?query",
            "http://localhost#part",
            "http://localhost:",
            "http://localhost:port",
            "http://localhost:1:2",
        ] {
            assert!(!lets_in(&rule, origin), "{origin}");
        }
        for origin in [
            "http://localhost:9001",
            "https://127.0.0.1:9001",
            "http://[::1]:9001",
        ] {
            assert!(lets_in(&rule, origin), "{origin}");
        }
    }

    #[test]
    fn scheme_and_host_are_read_without_case() {
        let app = listed("https://App.Example.com");
        assert!(lets_in(&app, "https://app.example.com"));
        assert!(lets_in(&app, "HTTPS://APP.EXAMPLE.COM"));
        assert!(serves(&app, "app.example.com"));
        assert!(serves(&app, "App.Example.com:443"));
        assert!(lets_in(&bound("127.0.0.1:9001"), "HTTP://LocalHost:9001"));
        assert!(serves(&bound("127.0.0.1:9001"), "LOCALHOST:9001"));
        let own = listed("tauri://LocalHost");
        assert!(lets_in(&own, "tauri://localhost"));
        assert!(!lets_in(&own, "other://localhost"));
    }

    #[test]
    fn an_ipv6_address_is_the_same_however_it_is_written() {
        let rule = bound("[2001:db8::1]:9001");
        for host in ["[2001:DB8::1]", "[2001:db8:0:0:0:0:0:1]"] {
            assert!(lets_in(&rule, &format!("http://{host}:9001")), "{host}");
            assert!(serves(&rule, &format!("{host}:9001")), "{host}");
        }
        let app = listed("http://[2001:DB8:0::1]:8080");
        assert!(lets_in(&app, "http://[2001:db8::1]:8080"));
        assert!(!lets_in(&app, "http://[2001:db8::2]:8080"));
    }

    #[test]
    fn a_loopback_server_lets_in_pages_from_its_own_address() {
        let rule = bound("127.0.0.2:9001");
        assert!(lets_in(&rule, "http://127.0.0.2:9001"));
        assert!(serves(&rule, "127.0.0.2:9001"));
        assert!(lets_in(&rule, "http://localhost:9001"));
        assert!(!lets_in(&rule, "http://127.0.0.3:9001"));
    }

    #[test]
    fn a_listed_value_keeps_working_as_written() {
        let slash = listed("https://app.example.com/");
        assert!(lets_in(&slash, "https://app.example.com"));
        assert!(serves(&slash, "app.example.com"));
        assert!(lets_in(&listed("null"), "null"));
    }

    #[test]
    fn every_host_value_has_to_be_allowed() {
        let rule = bound("127.0.0.1:9001");
        let mut headers = HeaderMap::new();
        headers.append(header::HOST, HeaderValue::from_static("localhost"));
        headers.append(header::HOST, HeaderValue::from_static("app.example.com"));
        assert!(!rule.is_allowed_host(&headers));
    }

    #[test]
    fn an_origin_needs_the_same_scheme_host_and_port() {
        let app = listed("https://app.example.com:8443");
        assert!(lets_in(&app, "https://app.example.com:8443"));
        for origin in [
            "http://app.example.com:8443",
            "https://app.example.com:9999",
            "https://app.example.com",
        ] {
            assert!(!lets_in(&app, origin), "{origin}");
        }
        // The default port of a scheme is the same as none.
        let https = listed("https://app.example.com");
        assert!(lets_in(&https, "https://app.example.com:443"));
        assert!(!lets_in(&https, "http://app.example.com"));
        assert!(!lets_in(&https, "https://app.example.com:80"));
        let http = listed("http://app.example.com:80");
        assert!(lets_in(&http, "http://app.example.com"));
        assert!(!lets_in(&http, "https://app.example.com"));
        let path = listed("https://app.example.com/path");
        assert!(lets_in(&path, "https://app.example.com"));
        assert!(!lets_in(&path, "https://app.example.com:8443"));
        let local = bound("127.0.0.1:9001");
        for origin in [
            "http://localhost",
            "http://localhost:3000",
            "https://[::1]:5173",
        ] {
            assert!(!lets_in(&local, origin), "{origin}");
        }
        assert!(lets_in(&bound("127.0.0.1:80"), "http://localhost"));
    }

    #[test]
    fn a_server_on_every_address_names_no_page() {
        for addr in ["0.0.0.0:9001", "[::]:9001"] {
            let rule = bound(addr);
            assert!(!rule.is_any());
            for origin in [
                "http://localhost:9001",
                "http://127.0.0.1:9001",
                "https://[::1]:9001",
                "http://0.0.0.0:9001",
            ] {
                assert!(!lets_in(&rule, origin), "{addr} {origin}");
            }
            assert!(serves(&rule, "localhost:9001"));
            assert!(!serves(&rule, "app.example.com"));
        }
    }

    #[test]
    fn a_port_not_yet_known_names_no_page() {
        for host in ["127.0.0.1", "127.0.0.2", "192.168.1.5", "[::1]", "0.0.0.0"] {
            let rule = bound(&format!("{host}:0"));
            assert!(rule.origins().is_empty(), "{host}");
            for page in ["localhost", "LocalHost", "127.0.0.1", host] {
                for port in ["", ":0", ":80", ":5173"] {
                    let origin = format!("http://{page}{port}");
                    assert!(!lets_in(&rule, &origin), "{host} {origin}");
                }
            }
        }
        assert!(serves(&bound("127.0.0.1:0"), "localhost:5173"));
    }

    #[test]
    fn the_localhost_constructor_takes_any_port() {
        let rule = AllowedOrigins::localhost();
        for origin in ["http://localhost", "https://127.0.0.1:5173"] {
            assert!(lets_in(&rule, origin), "{origin}");
        }
        assert!(!lets_in(&rule, "http://app.example.com"));
    }
}
