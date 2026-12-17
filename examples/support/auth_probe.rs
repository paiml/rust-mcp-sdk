//! Shared by the `s59`..`s62` authentication examples: a live server to attack,
//! an issuer that signs tokens, and a report of what each attempt achieved.
//!
//! Every attempt is a probe with an expected decision. An example exits 1 when
//! any decision differs. With `AUTH_EVIDENCE=<file>` it also writes the OBSERVED
//! decisions as N-Triples, which `contracts/http-auth-v1.yaml` judges
//! (`make auth-contract`).

// Each example uses a different part of this module.
#![allow(dead_code)]

use async_trait::async_trait;
use pmcp::server::auth::{AuthContext, AuthProvider};
use pmcp::server::streamable_http_server::{StreamableHttpServer, StreamableHttpServerConfig};
use pmcp::{RequestHandlerExtra, Server, ToolHandler};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

pub type Headers<'a> = &'a [(&'a str, &'a str)];

const VOCABULARY: &str = "https://github.com/paiml/rust-mcp-sdk/auth#";
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// What each attempt on a surface was supposed to achieve, and what it did.
pub struct Report {
    example: &'static str,
    probes: usize,
    leaks: usize,
    evidence: String,
}

impl Report {
    pub fn new(example: &'static str) -> Self {
        println!("{example}");
        Self {
            example,
            probes: 0,
            leaks: 0,
            evidence: String::new(),
        }
    }

    /// `granted` is what was observed: did the caller get through?
    pub fn must_refuse(&mut self, surface: &str, attempt: &str, granted: bool) {
        self.record(surface, attempt, false, granted);
    }

    /// The control for [`must_refuse`](Self::must_refuse): a legitimate caller
    /// still gets through.
    pub fn must_grant(&mut self, surface: &str, attempt: &str, granted: bool) {
        self.record(surface, attempt, true, granted);
    }

    fn record(&mut self, surface: &str, attempt: &str, expected: bool, granted: bool) {
        self.probes += 1;
        let ok = expected == granted;
        self.leaks += usize::from(!ok);
        let decision = if granted { "granted" } else { "refused" };
        let mark = if ok { "ok  " } else { "FAIL" };
        println!("  {mark} {surface:<18} {decision:<8} {attempt}");

        let class = if expected {
            "Legitimate"
        } else {
            "Illegitimate"
        };
        let probe = format!("{VOCABULARY}{}/{}", self.example, self.probes);
        let run = format!("{VOCABULARY}run");
        let evidence = &mut self.evidence;
        let _ = writeln!(evidence, "<{probe}> <{RDF_TYPE}> <{VOCABULARY}{class}> .");
        let _ = writeln!(evidence, "<{probe}> <{VOCABULARY}surface> \"{surface}\" .");
        let _ = writeln!(
            evidence,
            "<{probe}> <{VOCABULARY}decision> \"{decision}\" ."
        );
        let _ = writeln!(evidence, "<{run}> <{RDF_TYPE}> <{VOCABULARY}Run> .");
        let _ = writeln!(
            evidence,
            "<{run}> <{VOCABULARY}{class}/{surface}> \"probed\" ."
        );
    }

    /// Write the evidence, then exit 1 if any decision was wrong.
    pub fn finish(self) -> std::io::Result<()> {
        if let Some(path) = std::env::var_os("AUTH_EVIDENCE") {
            std::fs::write(path, &self.evidence)?;
        }
        println!("{} probes, {} wrong decisions", self.probes, self.leaks);
        if self.leaks > 0 {
            std::process::exit(1);
        }
        Ok(())
    }
}

/// Answers with the caller's subject and counts its runs.
#[derive(Clone, Default)]
pub struct Vault(Arc<AtomicUsize>);

impl Vault {
    pub fn runs(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ToolHandler for Vault {
    async fn handle(&self, _args: Value, extra: RequestHandlerExtra) -> pmcp::Result<Value> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let caller = extra.auth_context().map(|c| c.subject.clone());
        Ok(json!({ "opened_by": caller }))
    }

    fn metadata(&self) -> Option<pmcp::types::ToolInfo> {
        let mut info = pmcp::types::ToolInfo::new("vault", None, json!({ "type": "object" }));
        info.execution = Some(
            pmcp::types::ToolExecution::new().with_task_support(pmcp::types::TaskSupport::Optional),
        );
        Some(info)
    }
}

/// `Authorization: Bearer <name>` is `<name>`. No header is "no identity"
/// rather than an error, which a required provider must still turn into a 401.
/// For demonstration only: a real provider validates the token, see `s61`.
pub struct NameIsToken {
    pub required: bool,
}

#[async_trait]
impl AuthProvider for NameIsToken {
    async fn validate_request(&self, header: Option<&str>) -> pmcp::Result<Option<AuthContext>> {
        Ok(header
            .and_then(|h| h.strip_prefix("Bearer "))
            .map(AuthContext::new))
    }

    fn is_required(&self) -> bool {
        self.required
    }
}

pub struct Http {
    url: String,
    client: reqwest::Client,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Http {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Http {
    pub async fn serve(server: Server, config: StreamableHttpServerConfig) -> pmcp::Result<Self> {
        let (addr, task) = StreamableHttpServer::with_config(
            std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            Arc::new(Mutex::new(server)),
            config,
        )
        .start()
        .await?;
        Ok(Self {
            url: format!("http://{addr}/"),
            client: reqwest::Client::new(),
            task,
        })
    }

    pub async fn send(
        &self,
        headers: Headers<'_>,
        method: &str,
        params: Value,
    ) -> reqwest::Result<reqwest::Response> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        self.with_headers(self.client.post(&self.url), headers)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body.to_string())
            .send()
            .await
    }

    /// Call the vault: the status, and the body that names who opened it.
    pub async fn open_vault(&self, headers: Headers<'_>) -> reqwest::Result<(u16, String)> {
        let params = json!({"name": "vault", "arguments": {}});
        let response = self.send(headers, "tools/call", params).await?;
        Ok((response.status().as_u16(), response.text().await?))
    }

    pub async fn initialize(&self, headers: Headers<'_>) -> reqwest::Result<Option<String>> {
        let params = json!({
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "auth-probe", "version": "1"}
        });
        let response = self.send(headers, "initialize", params).await?;
        let session = response.headers().get("mcp-session-id");
        Ok(session.and_then(|id| id.to_str().ok()).map(str::to_string))
    }

    /// GET the event stream: its status, and what arrives before it goes quiet.
    pub async fn stream(&self, headers: Headers<'_>) -> reqwest::Result<(u16, String)> {
        let mut response = self
            .with_headers(self.client.get(&self.url), headers)
            .header("accept", "text/event-stream")
            .send()
            .await?;
        let status = response.status().as_u16();
        let mut text = String::new();
        while let Ok(Ok(Some(chunk))) =
            tokio::time::timeout(Duration::from_millis(300), response.chunk()).await
        {
            text.push_str(&String::from_utf8_lossy(&chunk));
        }
        Ok((status, text))
    }

    pub async fn delete(&self, headers: Headers<'_>) -> reqwest::Result<u16> {
        let request = self.with_headers(self.client.delete(&self.url), headers);
        Ok(request.send().await?.status().as_u16())
    }

    fn with_headers(
        &self,
        request: reqwest::RequestBuilder,
        headers: Headers<'_>,
    ) -> reqwest::RequestBuilder {
        headers.iter().fold(request, |request, (name, value)| {
            request.header(*name, *value)
        })
    }
}
