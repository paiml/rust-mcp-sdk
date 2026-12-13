//! Preview command - MCP Apps UI testing environment

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use colored::Colorize;
use mcp_tester::scenario::TestScenario;

use crate::commands::flags::{AuthFlags, AuthMethod};
use crate::commands::test::visual_run::{prepare_scenario, Unusable};

/// The preview server's direction for a `--dir` value: the one conversion
/// from the scenario format's direction to mcp-preview's.
pub fn text_direction(dir: mcp_tester::scenario::TextDirection) -> mcp_preview::TextDirection {
    match dir {
        mcp_tester::scenario::TextDirection::Ltr => mcp_preview::TextDirection::Ltr,
        mcp_tester::scenario::TextDirection::Rtl => mcp_preview::TextDirection::Rtl,
    }
}

/// Start the MCP Apps preview server.
///
/// `url` is `None` for a server-less preview (`--widgets-dir` or
/// `--scenarios` without a URL, G-130-R3-03; an empty URL counts as none):
/// the server's MCP URL is then empty, which the proxy refuses without any
/// network request, and no authentication is resolved. Each `--scenarios` file's server-less
/// `ui_open` steps are listed in the page for delivery; a file that cannot
/// give any stops `preview` before the server starts.
pub async fn execute(
    url: Option<String>,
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
    scenarios: &[PathBuf],
    auth_flags: &AuthFlags,
    global_flags: &crate::commands::GlobalFlags,
) -> Result<()> {
    let preview_mode = if mode == "chatgpt" {
        mcp_preview::PreviewMode::ChatGpt
    } else {
        mcp_preview::PreviewMode::Standard
    };
    // Server-less (G-130-R3-03): no URL, or an empty one.
    let url = url.filter(|u| !u.is_empty());
    let widgets_path = widgets_dir.as_deref().map(PathBuf::from);
    let synthetic = synthetic_entries(scenarios, widgets_path.as_deref(), url.is_some())?;

    if global_flags.should_output() {
        let mut lines = preview_header_lines(
            url.as_deref(),
            port,
            widgets_dir.as_deref(),
            &preview_mode,
            width,
            dir,
        );
        if !scenarios.is_empty() {
            add_synthetic_header_line(&mut lines, synthetic.len(), scenarios);
        }
        for line in lines {
            println!("{line}");
        }
    }

    let (oauth_config, auth_header) =
        resolve_server_auth(url.as_deref(), auth_flags, global_flags).await?;

    let config = mcp_preview::PreviewConfig {
        // An empty `mcp_url` is mcp-preview's "no server".
        mcp_url: url.unwrap_or_default(),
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
        synthetic,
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

/// Resolve the proxy's authentication for `url`: the browser OAuth config
/// (130-20, unchanged) and the CLI auth header. A server-less preview (no
/// `url`) has no server to authenticate to, so nothing is resolved and no
/// discovery request is made; auth flags given anyway are reported as
/// ignored.
async fn resolve_server_auth(
    url: Option<&str>,
    auth_flags: &AuthFlags,
    global_flags: &crate::commands::GlobalFlags,
) -> Result<(Option<mcp_preview::OAuthPreviewConfig>, Option<String>)> {
    // Resolve authentication method from CLI flags
    let auth_method = auth_flags.resolve();

    let Some(url) = url else {
        if !matches!(auth_method, AuthMethod::None) && global_flags.should_output() {
            eprintln!(
                "{} authentication flags are ignored: there is no MCP server URL",
                "warning:".yellow().bold()
            );
        }
        return Ok((None, None));
    };

    // Build OAuth config for browser-based re-authentication FIRST (if OAuth configured).
    // This happens before resolve_auth_header so that even if CLI OAuth fails,
    // the browser can still authenticate via the popup flow.
    let oauth_config = resolve_browser_oauth_config(url, &auth_method, global_flags).await;

    // Resolve CLI-level auth as best-effort (gets initial token for proxy).
    // If this fails but oauth_config is set, the browser handles auth via popup.
    let auth_header =
        resolve_preview_auth_header(url, &auth_method, oauth_config.is_some(), global_flags)
            .await?;
    Ok((oauth_config, auth_header))
}

/// The synthetic results `cargo pmcp preview --scenarios` lists (G-130-R3-03):
/// one entry per server-less `ui_open` of each file, in file order, labelled
/// by step name, with the host spec of the conversion the CI runner uses
/// (`TestScenario::synthetic_opens`, then `SyntheticOpen::host_spec`).
///
/// Each file is loaded as `test run` loads it ([`TestScenario::from_file`],
/// then [`prepare_scenario`]: validated, its path-form widgets resolved
/// against the file's directory), and those widgets are read (a missing file
/// is an error naming it). A `ui://` widget needs `widgets_dir` or a server URL (`has_url`), and
/// a file with no server-less `ui_open` is refused, so `preview` stops
/// before the server starts with a message naming the cause. Other steps are
/// ignored: `preview` is not a runner.
pub(crate) fn synthetic_entries(
    files: &[PathBuf],
    widgets_dir: Option<&Path>,
    has_url: bool,
) -> Result<Vec<mcp_preview::SyntheticEntry>> {
    let mut entries = Vec::new();
    for file in files {
        entries.extend(file_entries(file, widgets_dir.is_some() || has_url)?);
    }
    Ok(entries)
}

/// The entries of one `--scenarios` file; `can_read_uri` is whether a
/// `ui://` widget has somewhere to come from.
fn file_entries(file: &Path, can_read_uri: bool) -> Result<Vec<mcp_preview::SyntheticEntry>> {
    let shown = file.display();
    let scenario = TestScenario::from_file(file)
        .with_context(|| format!("cannot load scenario file {shown}"))?;
    let scenario = prepare_scenario(scenario, file).map_err(|e| match e {
        Unusable::Invalid(e) => e.context(format!("invalid scenario file {shown}")),
        Unusable::Widget(e) => anyhow::anyhow!("{shown}: {e}"),
    })?;
    let opens = scenario
        .synthetic_opens()
        .map_err(|e| anyhow::anyhow!("{shown}: {e}"))?;
    if opens.is_empty() {
        anyhow::bail!("{shown} has no server-less ui_open step (a `ui_open` with `widget`)");
    }
    // Every URI widget counts, a `${var}` one included: preview
    // substitutes no variables, so such a widget can only be read as written.
    if let (false, Some(uri)) = (can_read_uri, scenario.uri_widgets().next()) {
        anyhow::bail!(scenario.uri_widget_refusal(file, uri));
    }
    Ok(opens
        .into_iter()
        .map(|(label, open)| mcp_preview::SyntheticEntry {
            label,
            spec: open.host_spec(),
        })
        .collect())
}

/// Add the "Synthetic results" line (the entry count and the files) to a
/// header from [`preview_header_lines`], before its closing blank line.
fn add_synthetic_header_line(lines: &mut Vec<String>, count: usize, files: &[PathBuf]) {
    let names: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    let line = format!(
        "  {} Synthetic results: {} from {}",
        "→".blue(),
        count,
        names.join(", ")
    );
    let at = lines.len().saturating_sub(1);
    lines.insert(at, line);
}

/// The "Starting MCP Apps Preview" banner (URL + port + mode + widgets), one
/// entry per printed line. The frame width and the direction are named only
/// when set, so a preview without `--width` and `--dir` prints what it always
/// did. No `url` (a server-less preview, G-130-R3-03) is shown as
/// `none (widgets and synthetic results only)`.
fn preview_header_lines(
    url: Option<&str>,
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
        match url {
            Some(url) => format!("  {} MCP Server: {}", "→".blue(), url.bright_yellow()),
            None => format!(
                "  {} MCP Server: {}",
                "→".blue(),
                "none (widgets and synthetic results only)".bright_yellow()
            ),
        },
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
        lines.push(format!("  {} Direction: {}", "→".blue(), dir.as_str()));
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
        let plain = preview_header_lines(
            Some("http://127.0.0.1:9/mcp"),
            18765,
            None,
            &standard,
            None,
            None,
        );
        assert_eq!(printed(&plain), before, "the default header is unchanged");

        let set = preview_header_lines(
            Some("http://127.0.0.1:9/mcp"),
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
            Some("http://127.0.0.1:9/mcp"),
            18765,
            None,
            &standard,
            None,
            Some(mcp_preview::TextDirection::Ltr),
        ));
        assert!(dir_only.contains("Direction: ltr"), "{dir_only}");
        assert!(!dir_only.contains("Frame width"), "{dir_only}");
    }

    /// The shipped visual fixtures directory (episode-states and its widgets).
    fn fixtures() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/fixtures/visual")
    }

    /// G-130-R3-03 (130-29): `synthetic_entries` turns each server-less
    /// `ui_open` of a scenario file into an entry labelled by its step name,
    /// whose spec is the shared conversion's host spec; it refuses a URI
    /// widget with no widget source, a file with no server-less `ui_open`,
    /// and a missing widget file, each naming the cause.
    #[test]
    fn preview_synthetic_entries_from_scenarios() {
        let states = fixtures().join("episode-states.visual.yaml");
        let widgets = fixtures().join("widgets");
        let entries = synthetic_entries(std::slice::from_ref(&states), Some(&widgets), false)
            .expect("episode-states with --widgets-dir");
        assert_eq!(entries.len(), 11, "{entries:?}");
        assert_eq!(entries[0].label, "1 open a long title");
        assert_eq!(entries[10].label, "11 open while the tool is still running");
        assert_eq!(
            entries[0].spec["source"],
            serde_json::json!({"uri": "ui://app/episode"})
        );
        assert_eq!(entries[8].spec["delivery"], serde_json::json!("malformed"));
        assert_eq!(
            entries[8].spec["raw"],
            serde_json::json!({"structuredContent": "oops"})
        );
        assert_eq!(entries[10].spec["delivery"], serde_json::json!("loading"));

        let with_url = synthetic_entries(std::slice::from_ref(&states), None, true)
            .expect("a server URL can serve ui:// widgets");
        assert_eq!(with_url, entries, "the same entries with a URL");

        let err = synthetic_entries(std::slice::from_ref(&states), None, false)
            .expect_err("no widget source")
            .to_string();
        assert!(err.contains("ui://app/episode"), "{err}");
        assert!(err.contains("--widgets-dir"), "{err}");

        let dir = tempfile::tempdir().expect("temp dir");
        let tool_only = dir.path().join("tool-only.visual.yaml");
        std::fs::write(
            &tool_only,
            "name: tool only\nselectors: { list: '[data-testid=\"list\"]' }\nsteps:\n  \
             - name: open\n    operation: { type: ui_open, tool: show, ready: list }\n",
        )
        .expect("write the tool-only scenario");
        let err = synthetic_entries(&[tool_only.clone()], Some(&widgets), true)
            .expect_err("no server-less ui_open")
            .to_string();
        assert!(err.contains("has no server-less ui_open"), "{err}");
        assert!(err.contains("tool-only.visual.yaml"), "{err}");

        let missing = dir.path().join("missing.visual.yaml");
        std::fs::write(
            &missing,
            "name: missing widget\nselectors: { list: '[data-testid=\"list\"]' }\nsteps:\n  \
             - name: open\n    operation: { type: ui_open, widget: gone.html, loading: true, \
             ready: list }\n",
        )
        .expect("write the missing-widget scenario");
        let err = synthetic_entries(&[missing], None, false)
            .expect_err("a missing widget file")
            .to_string();
        assert!(
            err.contains(&dir.path().join("gone.html").display().to_string()),
            "{err}"
        );
    }

    /// `preview --scenarios` loads a file as `test run` does
    /// (`TestScenario::from_file`, then `prepare_scenario`), so a JSON
    /// scenario is accepted too and its path-form widget is resolved against
    /// the file's directory.
    #[test]
    fn preview_synthetic_entries_load_json_like_test_run() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            dir.path().join("card.html"),
            "<p data-testid=\"list\">x</p>",
        )
        .expect("write the widget");
        let file = dir.path().join("card.json");
        let scenario = serde_json::json!({
            "name": "json card",
            "selectors": { "list": "[data-testid=\"list\"]" },
            "steps": [{
                "name": "open",
                "operation": { "type": "ui_open", "widget": "card.html", "loading": true, "ready": "list" }
            }]
        });
        std::fs::write(&file, scenario.to_string()).expect("write the JSON scenario");
        let entries = synthetic_entries(&[file], None, false).expect("a JSON scenario loads");
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].label, "open");
        assert_eq!(entries[0].spec["delivery"], serde_json::json!("loading"));
    }

    /// G-130-R3-03 (130-29): with no server URL the header says so in place of
    /// the server line, and scenarios add one line naming the entry count and
    /// the files; both lines appear only then.
    #[test]
    fn preview_header_names_serverless_and_synthetic() {
        colored::control::set_override(false);
        let standard = mcp_preview::PreviewMode::Standard;
        let mut lines = preview_header_lines(None, 18765, Some("w"), &standard, None, None);
        add_synthetic_header_line(&mut lines, 11, &[std::path::PathBuf::from("s.yaml")]);
        let text = printed(&lines);
        assert!(
            text.contains("MCP Server: none (widgets and synthetic results only)"),
            "{text}"
        );
        assert!(text.contains("Synthetic results: 11 from s.yaml"), "{text}");
        assert!(
            text.ends_with("\n\n"),
            "the closing blank line stays last: {text}"
        );

        let with_url = printed(&preview_header_lines(
            Some("http://127.0.0.1:9/mcp"),
            18765,
            None,
            &standard,
            None,
            None,
        ));
        assert!(!with_url.contains("none (widgets"), "{with_url}");
        assert!(!with_url.contains("Synthetic results"), "{with_url}");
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
