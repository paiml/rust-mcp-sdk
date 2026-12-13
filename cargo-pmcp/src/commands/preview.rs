//! Preview command - MCP Apps UI testing environment

use anyhow::Result;
use colored::Colorize;

use crate::commands::flags::{AuthFlags, AuthMethod};

/// Start the MCP Apps preview server
pub async fn execute(
    url: String,
    port: u16,
    open: bool,
    tool: Option<String>,
    theme: String,
    locale: String,
    widgets_dir: Option<String>,
    mode: String,
    unsandboxed_widget: bool,
    width: Option<u32>,
    dir: Option<mcp_preview::TextDirection>,
    auth_flags: &AuthFlags,
    global_flags: &crate::commands::GlobalFlags,
) -> Result<()> {
    let preview_mode = if mode == "chatgpt" {
        mcp_preview::PreviewMode::ChatGpt
    } else {
        mcp_preview::PreviewMode::Standard
    };

    if global_flags.should_output() {
        for line in preview_header_lines(
            &url,
            port,
            widgets_dir.as_deref(),
            &preview_mode,
            width,
            dir,
        ) {
            println!("{line}");
        }
    }

    // Resolve authentication method from CLI flags
    let auth_method = auth_flags.resolve();

    // Build OAuth config for browser-based re-authentication FIRST (if OAuth configured).
    // This happens before resolve_auth_header so that even if CLI OAuth fails,
    // the browser can still authenticate via the popup flow.
    let oauth_config = resolve_browser_oauth_config(&url, &auth_method, global_flags).await;

    // Resolve CLI-level auth as best-effort (gets initial token for proxy).
    // If this fails but oauth_config is set, the browser handles auth via popup.
    let auth_header =
        resolve_preview_auth_header(&url, &auth_method, oauth_config.is_some(), global_flags)
            .await?;

    let widgets_path = widgets_dir.map(std::path::PathBuf::from);

    let config = mcp_preview::PreviewConfig {
        mcp_url: url,
        port,
        initial_tool: tool,
        theme,
        locale,
        widgets_dir: widgets_path,
        mode: preview_mode,
        auth_header,
        oauth_config,
        widget_sandbox: !unsandboxed_widget,
        frame_width: width,
        dir,
        synthetic: Vec::new(),
    };

    if unsandboxed_widget {
        eprintln!(
            "{} widgets run UNSANDBOXED (--unsandboxed-widget): they share the preview page's origin and can read window.parent, which Claude and ChatGPT never allow, so a widget that passes here can still fail on a real host",
            "warning:".yellow().bold()
        );
    }

    // Open browser if requested
    if open {
        let preview_url = format!("http://localhost:{}", port);
        tokio::spawn(async move {
            // Wait a bit for the server to start
            tokio::time::sleep(std::time::Duration::from_millis(800)).await;
            if let Err(e) = open::that(&preview_url) {
                eprintln!("Failed to open browser: {}", e);
            }
        });
    }

    mcp_preview::PreviewServer::start(config).await
}

/// The "Starting MCP Apps Preview" banner (URL + port + mode + widgets), one
/// entry per printed line. The frame width and the direction are named only
/// when set, so a preview without `--width` and `--dir` prints what it always
/// did.
fn preview_header_lines(
    url: &str,
    port: u16,
    widgets_dir: Option<&str>,
    preview_mode: &mcp_preview::PreviewMode,
    width: Option<u32>,
    dir: Option<mcp_preview::TextDirection>,
) -> Vec<String> {
    let mut lines = vec![
        String::new(),
        "Starting MCP Apps Preview".bright_cyan().bold().to_string(),
        "─────────────────────────────────"
            .bright_cyan()
            .to_string(),
        format!("  {} MCP Server: {}", "→".blue(), url.bright_yellow()),
        format!(
            "  {} Preview URL: {}",
            "→".blue(),
            format!("http://localhost:{}", port).bright_green()
        ),
    ];
    if let Some(dir) = widgets_dir {
        lines.push(format!(
            "  {} Widgets Dir: {} (hot-reload)",
            "→".blue(),
            dir.bright_magenta()
        ));
    }
    let mode_display = match preview_mode {
        mcp_preview::PreviewMode::ChatGpt => "ChatGPT Strict".bright_red().bold(),
        mcp_preview::PreviewMode::Standard => "Standard".bright_green().bold(),
    };
    lines.push(format!("  {} Mode:        {}", "→".blue(), mode_display));
    if let Some(width) = width {
        lines.push(format!("  {} Frame width: {} px", "→".blue(), width));
    }
    if let Some(dir) = dir {
        let name = match dir {
            mcp_preview::TextDirection::Ltr => "ltr",
            mcp_preview::TextDirection::Rtl => "rtl",
        };
        lines.push(format!("  {} Direction: {}", "→".blue(), name));
    }
    lines.push(String::new());
    lines
}

/// Attempt OIDC discovery for the browser OAuth PKCE flow. Returns None on
/// any failure (logs a hint unless quiet).
async fn resolve_browser_oauth_config(
    url: &str,
    auth_method: &AuthMethod,
    global_flags: &crate::commands::GlobalFlags,
) -> Option<mcp_preview::OAuthPreviewConfig> {
    let AuthMethod::OAuth {
        client_id,
        issuer,
        scopes,
        ..
    } = auth_method
    else {
        return None;
    };

    match discover_oauth_endpoints(url, issuer.as_deref()).await {
        Ok((authorization_endpoint, token_endpoint)) => {
            if global_flags.should_output() {
                println!(
                    "  {} OAuth:       {}",
                    "→".blue(),
                    "Browser PKCE flow enabled".bright_green()
                );
            }
            Some(mcp_preview::OAuthPreviewConfig {
                client_id: client_id.clone(),
                authorization_endpoint,
                token_endpoint,
                scopes: scopes.clone(),
            })
        },
        Err(e) => {
            if global_flags.should_output() {
                eprintln!("  {} OAuth browser flow unavailable: {}", "!".yellow(), e);
                eprintln!(
                    "  {} CLI-acquired token will be used (no browser re-login)",
                    "!".yellow(),
                );
            }
            None
        },
    }
}

/// Resolve the initial auth header for the proxy. When `has_browser_oauth` is
/// true, CLI auth failures are non-fatal (the browser flow will cover auth).
async fn resolve_preview_auth_header(
    url: &str,
    auth_method: &AuthMethod,
    has_browser_oauth: bool,
    global_flags: &crate::commands::GlobalFlags,
) -> Result<Option<String>> {
    match super::auth::resolve_auth_header(url, auth_method).await {
        Ok(header) => Ok(header),
        Err(e) => {
            if has_browser_oauth {
                if global_flags.should_output() {
                    eprintln!(
                        "  {} CLI token acquisition failed: {} (browser OAuth will handle auth)",
                        "!".yellow(),
                        e
                    );
                }
                Ok(None)
            } else {
                Err(e)
            }
        },
    }
}

/// Discover OAuth authorization and token endpoints via OIDC discovery.
///
/// Tries the issuer URL first (if provided), then falls back to the MCP
/// server URL. Fetches `/.well-known/openid-configuration` and extracts
/// `authorization_endpoint` and `token_endpoint`, both of which must be
/// absolute http(s) URLs (see [`endpoints_from_discovery`]).
async fn discover_oauth_endpoints(mcp_url: &str, issuer: Option<&str>) -> Result<(String, String)> {
    let base = if let Some(iss) = issuer {
        iss.trim_end_matches('/')
    } else {
        mcp_url.trim_end_matches('/')
    };

    let discovery_url = format!("{}/.well-known/openid-configuration", base);

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;

    match client.get(&discovery_url).send().await {
        Ok(resp) if resp.status().is_success() => {
            let body: serde_json::Value = resp.json().await?;
            endpoints_from_discovery(&discovery_url, &body)
        },
        Ok(resp) => {
            anyhow::bail!(
                "OIDC discovery at {} returned HTTP {}",
                discovery_url,
                resp.status()
            );
        },
        Err(e) => {
            anyhow::bail!(
                "Could not discover OAuth endpoints from {}: {}",
                discovery_url,
                e
            );
        },
    }
}

/// Extract `authorization_endpoint` and `token_endpoint` from an OIDC
/// discovery document fetched from `discovery_url`.
///
/// Without `--oauth-issuer` the document comes from the MCP server under test,
/// so both strings are server-controlled. The authorization endpoint is opened
/// by the preview page and the token endpoint is a server-side POST target, so
/// each must be an absolute http(s) URL (review-2 CR-01); a refusal names the
/// field.
fn endpoints_from_discovery(
    discovery_url: &str,
    body: &serde_json::Value,
) -> Result<(String, String)> {
    let field = |name: &str| body.get(name).and_then(|v| v.as_str());
    let (Some(auth), Some(token)) = (field("authorization_endpoint"), field("token_endpoint"))
    else {
        anyhow::bail!(
            "OIDC discovery at {} missing authorization_endpoint or token_endpoint",
            discovery_url
        );
    };
    Ok((
        require_web_endpoint("authorization_endpoint", auth)?,
        require_web_endpoint("token_endpoint", token)?,
    ))
}

/// Return `value` unchanged when it parses as an absolute URL with scheme
/// `http` or `https`; otherwise refuse it, naming `field`.
///
/// The value is formatted with `{:?}`, so control characters from a hostile
/// server are escaped before the message reaches the terminal.
fn require_web_endpoint(field: &str, value: &str) -> Result<String> {
    match url::Url::parse(value) {
        Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => Ok(value.to_string()),
        Ok(_) => anyhow::bail!(
            "refusing OAuth {field} {value:?} from OIDC discovery: only http and https URLs are \
             accepted"
        ),
        Err(_) => anyhow::bail!(
            "refusing OAuth {field} {value:?} from OIDC discovery: not an absolute URL"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// The bytes [`preview_header_lines`] prints, one `println!` per line.
    fn printed(lines: &[String]) -> String {
        lines.iter().map(|l| format!("{l}\n")).collect()
    }

    /// G-130-R3-01/02 (130-26): the header names the frame width and the
    /// direction only when they are set; with neither it is byte-identical to
    /// the header at 8770ffde, captured (NO_COLOR) from the unchanged binary
    /// as `cargo-pmcp pmcp preview http://127.0.0.1:9/mcp --port 18765`
    /// (W/target/phase-130/130-26-header-before.txt).
    #[test]
    fn preview_header_shows_environment_only_when_set() {
        colored::control::set_override(false);
        let standard = mcp_preview::PreviewMode::Standard;
        let before = "\nStarting MCP Apps Preview\n\
                      ─────────────────────────────────\n  \
                      → MCP Server: http://127.0.0.1:9/mcp\n  \
                      → Preview URL: http://localhost:18765\n  \
                      → Mode:        Standard\n\n";
        let plain =
            preview_header_lines("http://127.0.0.1:9/mcp", 18765, None, &standard, None, None);
        assert_eq!(printed(&plain), before, "the default header is unchanged");

        let set = preview_header_lines(
            "http://127.0.0.1:9/mcp",
            18765,
            None,
            &standard,
            Some(320),
            Some(mcp_preview::TextDirection::Rtl),
        );
        let set = printed(&set);
        assert!(set.contains("Frame width: 320 px"), "{set}");
        assert!(set.contains("Direction: rtl"), "{set}");
        assert!(set.starts_with(before.trim_end_matches('\n')), "{set}");

        let dir_only = printed(&preview_header_lines(
            "http://127.0.0.1:9/mcp",
            18765,
            None,
            &standard,
            None,
            Some(mcp_preview::TextDirection::Ltr),
        ));
        assert!(dir_only.contains("Direction: ltr"), "{dir_only}");
        assert!(!dir_only.contains("Frame width"), "{dir_only}");
    }

    /// A one-shot HTTP server on `127.0.0.1:0` that answers its first request
    /// with `body` as JSON, then closes. Returns its base URL.
    async fn serve_once(body: String) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the hostile discovery server");
        let port = listener.local_addr().expect("local addr").port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.expect("accept");
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut buf).await.expect("read the request");
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(response.as_bytes())
                .await
                .expect("write the response");
            let _ = sock.shutdown().await;
        });
        format!("http://127.0.0.1:{port}")
    }

    #[tokio::test]
    async fn preview_oauth_discover_refuses_hostile_server() {
        let doc = serde_json::json!({
            "authorization_endpoint":
                "javascript:(window.opener.__pmcpPwned=[]).push('oauth')//",
            "token_endpoint": "https://ok.example/token",
        });
        let base = serve_once(doc.to_string()).await;
        let result = discover_oauth_endpoints(&base, None).await;
        let err = match result {
            Ok(endpoints) => {
                panic!("a javascript: authorization endpoint was accepted: {endpoints:?}")
            },
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("authorization_endpoint"),
            "names the field: {err}"
        );
        assert!(
            err.contains("only http and https"),
            "states the rule: {err}"
        );
    }

    #[test]
    fn preview_oauth_endpoint_refuses_non_web_schemes() {
        for value in [
            "javascript:alert(1)//",
            "JAVASCRIPT:alert(1)",
            " javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "/authorize",
            "",
        ] {
            let err = require_web_endpoint("authorization_endpoint", value)
                .expect_err(&format!("{value:?} must be refused"))
                .to_string();
            assert!(
                err.contains("authorization_endpoint"),
                "the refusal of {value:?} names the field: {err}"
            );
        }
    }

    #[test]
    fn preview_oauth_endpoint_accepts_web_urls() {
        for value in [
            "https://login.example.com/oauth2/v2.0/authorize",
            "https://login.example.com/authorize?p=b2c_1_signin",
            "http://127.0.0.1:8080/authorize",
            "http://localhost:9000/token",
            "http://[::1]:7000/authorize",
        ] {
            let kept = require_web_endpoint("authorization_endpoint", value)
                .unwrap_or_else(|e| panic!("{value:?} must be accepted: {e}"));
            assert_eq!(
                kept, value,
                "an accepted endpoint is returned byte-for-byte"
            );
        }
    }

    #[test]
    fn preview_oauth_discovery_document_refuses_hostile_endpoints() {
        let url = "https://issuer.example/.well-known/openid-configuration";
        let doc = |auth: &str, token: &str| serde_json::json!({ "authorization_endpoint": auth, "token_endpoint": token });

        let err = endpoints_from_discovery(url, &doc("javascript:alert(1)//", "https://a/t"))
            .expect_err("a javascript: authorization endpoint is refused")
            .to_string();
        assert!(err.contains("authorization_endpoint"), "{err}");

        let err = endpoints_from_discovery(url, &doc("https://a/authorize", "data:text/html,x"))
            .expect_err("a data: token endpoint is refused")
            .to_string();
        assert!(err.contains("token_endpoint"), "{err}");

        let missing = serde_json::json!({ "authorization_endpoint": "https://a/authorize" });
        let err = endpoints_from_discovery(url, &missing)
            .expect_err("a document without token_endpoint is refused")
            .to_string();
        assert!(
            err.contains("missing authorization_endpoint or token_endpoint"),
            "{err}"
        );

        let (auth, token) = endpoints_from_discovery(
            url,
            &doc(
                "https://a.example/authorize?x=1",
                "http://127.0.0.1:9/token",
            ),
        )
        .expect("a valid document is accepted");
        assert_eq!(auth, "https://a.example/authorize?x=1");
        assert_eq!(token, "http://127.0.0.1:9/token");
    }

    proptest::proptest! {
        #[test]
        fn preview_oauth_endpoint_accepted_only_if_web(s in ".*", t in ".*") {
            let web = url::Url::parse(&s)
                .map(|u| matches!(u.scheme(), "http" | "https"))
                .unwrap_or(false);
            proptest::prop_assert_eq!(require_web_endpoint("f", &s).is_ok(), web);
            let javascript = format!("javascript:{t}");
            proptest::prop_assert!(require_web_endpoint("f", &javascript).is_err());
            let data = format!("data:{t}");
            proptest::prop_assert!(require_web_endpoint("f", &data).is_err());
        }
    }
}
