//! One target selection per invocation, per-environment logins, and project
//! settings, exercised through the built binary.
//!
//! Each pmcp.run environment is a local mock server. Every other host is
//! unreachable: the child process gets a proxy that records the connection and
//! hangs up, so a test fails on a request to an unselected host instead of
//! making it.
//!
//! Contract: `provable-contracts/contracts/cargo-pmcp/target-environments-v1.yaml`.

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use cargo_pmcp::test_support::endpoint_key::{endpoint_key, normalize_api_url};
use mockito::{Matcher, Mock, Server, ServerGuard};

/// Records the first line of every connection it receives, then hangs up.
struct RecordingProxy {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
}

impl RecordingProxy {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy");
        let url = format!("http://{}", listener.local_addr().expect("proxy address"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let _ = BufReader::new(stream).read_line(&mut line);
                sink.lock().unwrap().push(line.trim().to_string());
            }
        });
        Self { url, seen }
    }

    fn assert_unused(&self) {
        let seen = self.seen.lock().unwrap();
        assert!(seen.is_empty(), "connections to other hosts: {seen:?}");
    }
}

/// One mock pmcp.run environment.
struct Environment {
    server: ServerGuard,
    discovery: Mock,
}

impl Environment {
    fn start() -> Self {
        let mut server = Server::new();
        let url = server.url();
        let discovery = server
            .mock("GET", "/.well-known/pmcp-config")
            .with_header("content-type", "application/json")
            .with_body(
                serde_json::json!({
                    "cognito_client_id": "client-1",
                    "cognito_domain": url,
                    "graphql_url": format!("{url}/graphql"),
                    "api_type": "graphql",
                })
                .to_string(),
            )
            .expect_at_least(0)
            .create();
        Self { server, discovery }
    }

    fn url(&self) -> String {
        self.server.url()
    }

    /// Answer GraphQL requests carrying `token`, expecting exactly `hits`.
    fn graphql(&mut self, token: &str, hits: usize) -> Mock {
        let data = serde_json::json!({"data": {
            "setServerSecret": {
                "success": true, "serverId": "chess", "secretName": "KEY",
                "error": null, "warning": null
            },
            "getServerSecret": {
                "serverId": "chess", "secretName": "KEY", "secretValue": "v", "exists": true
            },
            "listServerSecrets": {"serverId": "chess", "secrets": "[]"},
            "deleteServerSecret": {"success": true, "error": null},
        }});
        self.server
            .mock("POST", "/graphql")
            .match_header("authorization", token)
            .with_header("content-type", "application/json")
            .with_body(data.to_string())
            .expect(hits)
            .create()
    }

    /// Fail the test if any GraphQL request arrives here.
    fn no_graphql(&mut self) -> Mock {
        self.server
            .mock("POST", "/graphql")
            .match_header("authorization", Matcher::Any)
            .expect(0)
            .create()
    }

    /// Exchange `refresh` for `access`, expecting exactly `hits` exchanges.
    fn token_endpoint(&mut self, refresh: &str, access: &str, hits: usize) -> Mock {
        self.server
            .mock("POST", "/oauth2/token")
            .match_body(Matcher::UrlEncoded("refresh_token".into(), refresh.into()))
            .with_header("content-type", "application/json")
            .with_body(
                serde_json::json!({
                    "access_token": access, "token_type": "Bearer", "expires_in": 3600
                })
                .to_string(),
            )
            .expect(hits)
            .create()
    }
}

/// An isolated home and project directory for the child process.
struct Workspace {
    home: tempfile::TempDir,
    project: tempfile::TempDir,
    proxy: RecordingProxy,
}

impl Workspace {
    fn new() -> Self {
        let ws = Self {
            home: tempfile::tempdir().expect("home"),
            project: tempfile::tempdir().expect("project"),
            proxy: RecordingProxy::start(),
        };
        std::fs::write(
            ws.project.path().join("Cargo.toml"),
            "[package]\nname = \"x\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();
        ws
    }

    fn write(&self, path: PathBuf, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn global_targets(&self, targets: &[(&str, &str)]) {
        self.write(
            self.home.path().join(".pmcp/config.toml"),
            &targets_toml(targets),
        );
    }

    fn project_targets(&self, targets: &[(&str, &str)]) {
        self.write(
            self.project.path().join(".pmcp/targets.toml"),
            &targets_toml(targets),
        );
    }

    fn marker(&self, name: &str) {
        self.write(self.project.path().join(".pmcp/active-target"), name);
    }

    fn deploy_toml(&self) {
        self.write(
            self.project.path().join(".pmcp/deploy.toml"),
            r#"[target]
type = "pmcp-run"
version = "1.0"

[aws]
region = "us-west-2"

[server]
name = "chess"
memory_mb = 128
timeout_seconds = 30

[environment]

[auth]
enabled = false
provider = "none"

[observability]
log_retention_days = 7
enable_xray = false
create_dashboard = false
"#,
        );
    }

    fn session_path(&self, api_url: &str) -> PathBuf {
        let key = endpoint_key(&normalize_api_url(api_url).unwrap());
        self.home
            .path()
            .join(".pmcp/sessions")
            .join(format!("{key}.toml"))
    }

    fn session(&self, api_url: &str, access: &str, refresh: &str, expires_in_secs: i64) {
        let expires = chrono::Utc::now() + chrono::Duration::seconds(expires_in_secs);
        let api_url_key = normalize_api_url(api_url).unwrap();
        self.write(
            self.session_path(api_url),
            &format!(
                "api_url = \"{api_url_key}\"\nclient_id = \"client-1\"\n\
                 access_token = \"{access}\"\nrefresh_token = \"{refresh}\"\n\
                 id_token = \"\"\nexpires_at = \"{}\"\n",
                expires.to_rfc3339()
            ),
        );
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-pmcp"));
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy();
            if name.starts_with("PMCP_") || name.starts_with("AWS_") {
                cmd.env_remove(&key);
            }
        }
        cmd.args(args)
            .current_dir(self.project.path())
            .env("HOME", self.home.path())
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost");
        for key in [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
        ] {
            cmd.env(key, &self.proxy.url);
        }
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run cargo-pmcp")
    }
}

fn targets_toml(targets: &[(&str, &str)]) -> String {
    let mut body = String::from("schema_version = 1\n");
    for (name, url) in targets {
        body.push_str(&format!(
            "\n[targets.{name}]\ntype = \"pmcp-run\"\napi_url = \"{url}\"\n"
        ));
    }
    body
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[track_caller]
fn assert_ok(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(output)
    );
}

#[track_caller]
fn assert_refused(output: &Output, expected: &[&str]) {
    let err = stderr(output);
    assert!(!output.status.success(), "must fail; stderr: {err}");
    for text in expected {
        assert!(err.contains(text), "missing {text:?} in: {err}");
    }
}

const SECRET_COMMANDS: &[&[&str]] = &[
    &["secret", "set", "chess/KEY", "--value", "v"],
    &["secret", "get", "chess/KEY"],
    &["secret", "list", "--server", "chess"],
    &["secret", "delete", "chess/KEY", "--yes"],
];

/// Store a discovery answer older than the cache lifetime that points at `stale`.
fn write_expired_discovery(ws: &Workspace, api_url: &str, stale: &str) {
    let key = endpoint_key(&normalize_api_url(api_url).unwrap());
    let body = serde_json::json!({
        "config": {
            "cognito_client_id": "client-1",
            "cognito_domain": stale,
            "graphql_url": format!("{stale}/graphql"),
            "api_type": "graphql",
        },
        "cached_at": (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339(),
        "source_api_url": api_url,
    })
    .to_string();
    let dir = ws.home.path().join(".pmcp");
    ws.write(dir.join("discovery").join(format!("{key}.json")), &body);
    ws.write(dir.join("pmcp-run-config.json"), &body);
}

/// FALSIFY-CPTE-001.
#[test]
fn secret_commands_contact_only_the_selected_host() {
    for expired_cache in [false, true] {
        let mut dev = Environment::start();
        let mut stale = Environment::start();
        let hits = dev.graphql("tok", SECRET_COMMANDS.len());
        let none = stale.no_graphql();
        let ws = Workspace::new();
        ws.global_targets(&[("dev", &dev.url())]);
        if expired_cache {
            write_expired_discovery(&ws, &dev.url(), &stale.url());
        }

        for args in SECRET_COMMANDS {
            let output = ws
                .command(args)
                .env("PMCP_ACCESS_TOKEN", "tok")
                .output()
                .unwrap();
            ws.proxy.assert_unused();
            assert_ok(&output);
        }
        hits.assert();
        none.assert();
        dev.discovery.assert();
    }
}

/// FALSIFY-CPTE-002.
#[test]
fn target_flag_after_the_subcommand_beats_the_marker() {
    let mut dev = Environment::start();
    let mut prod = Environment::start();
    let dev_hits = dev.no_graphql();
    let prod_hits = prod
        .server
        .mock("POST", "/graphql")
        .with_header("content-type", "application/json")
        .with_body(r#"{"errors":[{"message":"stop here"}]}"#)
        .expect_at_least(1)
        .create();
    let ws = Workspace::new();
    ws.global_targets(&[("dev", &dev.url()), ("prod", &prod.url())]);
    ws.marker("dev");
    ws.deploy_toml();

    let output = ws
        .command(&["deploy", "outputs", "--target", "prod"])
        .env("PMCP_ACCESS_TOKEN", "tok")
        .output()
        .unwrap();

    dev_hits.assert();
    prod_hits.assert();
    assert!(
        stderr(&output).contains("Using target: prod (pmcp-run)"),
        "{}",
        stderr(&output)
    );
    ws.proxy.assert_unused();
}

/// FALSIFY-CPTE-003.
#[test]
fn project_file_hides_global_targets() {
    let mut global = Environment::start();
    let mut project = Environment::start();
    let global_hits = global.no_graphql();
    let project_hits = project.graphql("tok", 1);
    let ws = Workspace::new();
    ws.global_targets(&[("shared", &global.url())]);
    ws.project_targets(&[("dev", &project.url())]);

    let list = ["secret", "list", "--server", "chess"];
    let output = ws
        .command(&list)
        .env("PMCP_ACCESS_TOKEN", "tok")
        .output()
        .unwrap();
    assert_ok(&output);

    let output = ws
        .command(&["--target", "shared", "secret", "list", "--server", "chess"])
        .env("PMCP_ACCESS_TOKEN", "tok")
        .output()
        .unwrap();
    assert_refused(&output, &["'shared'", "targets.toml", "dev"]);

    global_hits.assert();
    project_hits.assert();
    ws.proxy.assert_unused();
}

/// FALSIFY-CPTE-004.
#[test]
fn two_environments_keep_their_own_login() {
    let mut dev = Environment::start();
    let mut prod = Environment::start();
    let dev_hits = dev.graphql("dev-token", 2);
    let prod_hits = prod.graphql("prod-token", 1);
    let ws = Workspace::new();
    ws.global_targets(&[("dev", &dev.url()), ("prod", &prod.url())]);
    ws.session(&dev.url(), "dev-token", "dev-refresh", 3600);
    ws.session(&prod.url(), "prod-token", "prod-refresh", 3600);

    for name in ["dev", "prod", "dev"] {
        assert_ok(&ws.run(&["configure", "use", name]));
        assert_ok(&ws.run(&["secret", "list", "--server", "chess"]));
    }
    dev_hits.assert();
    prod_hits.assert();
    ws.proxy.assert_unused();

    // Logging out of dev leaves the prod login untouched.
    let before = std::fs::read(ws.session_path(&prod.url())).unwrap();
    assert_ok(&ws.run(&["deploy", "logout", "--target", "dev"]));
    assert!(!ws.session_path(&dev.url()).exists());
    assert_eq!(std::fs::read(ws.session_path(&prod.url())).unwrap(), before);
}

/// Parallel commands on two environments with expired tokens: one exchange per
/// environment, and neither login is lost.
#[test]
fn parallel_refreshes_lose_nothing() {
    let mut dev = Environment::start();
    let mut prod = Environment::start();
    let dev_exchange = dev.token_endpoint("dev-refresh", "dev-new", 1);
    let prod_exchange = prod.token_endpoint("prod-refresh", "prod-new", 1);
    let dev_hits = dev.graphql("dev-new", 3);
    let prod_hits = prod.graphql("prod-new", 3);
    let ws = Workspace::new();
    ws.global_targets(&[("dev", &dev.url()), ("prod", &prod.url())]);
    ws.session(&dev.url(), "dev-old", "dev-refresh", -60);
    ws.session(&prod.url(), "prod-old", "prod-refresh", -60);

    let children: Vec<_> = ["dev", "prod", "dev", "prod", "dev", "prod"]
        .iter()
        .map(|name| {
            ws.command(&["secret", "list", "--server", "chess", "--target", name])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for child in children {
        assert_ok(&child.wait_with_output().unwrap());
    }

    dev_exchange.assert();
    prod_exchange.assert();
    dev_hits.assert();
    prod_hits.assert();
    for (url, token) in [(dev.url(), "dev-new"), (prod.url(), "prod-new")] {
        let path = ws.session_path(&url);
        assert!(std::fs::read_to_string(&path).unwrap().contains(token));
        assert_owner_only(&path);
    }
    ws.proxy.assert_unused();
}

#[cfg(unix)]
#[track_caller]
fn assert_owner_only(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(path), 0o600, "{}", path.display());
    assert_eq!(mode(path.parent().unwrap()), 0o700, "{}", path.display());
}

#[cfg(not(unix))]
fn assert_owner_only(_path: &Path) {}

/// A type name on `--target` names the right flag, in either position.
#[test]
fn a_type_name_on_target_points_at_target_type() {
    let ws = Workspace::new();
    ws.global_targets(&[("dev", "https://dev.example.com")]);
    ws.deploy_toml();
    for args in [
        &["deploy", "outputs", "--target", "pmcp-run"][..],
        &["--target", "pmcp-run", "secret", "list"][..],
    ] {
        assert_refused(
            &ws.run(args),
            &["is a target type", "--target-type pmcp-run", "dev"],
        );
    }
    ws.proxy.assert_unused();
}

/// Several targets and no selection: fail and list them.
#[test]
fn several_targets_without_a_selection_are_refused() {
    let ws = Workspace::new();
    ws.global_targets(&[
        ("dev", "https://dev.example.com"),
        ("prod", "https://prod.example.com"),
    ]);
    let output = ws
        .command(&["secret", "list", "--server", "chess"])
        .env("PMCP_ACCESS_TOKEN", "tok")
        .output()
        .unwrap();
    assert_refused(&output, &["dev", "prod", "--target"]);
    ws.proxy.assert_unused();
}

/// Without a login the same choice must not fall back to the local store.
#[test]
fn an_unselected_target_never_stores_the_secret_locally() {
    let ws = Workspace::new();
    ws.global_targets(&[
        ("dev", "https://dev.example.com"),
        ("prod", "https://prod.example.com"),
    ]);
    let output = ws.run(&["secret", "set", "chess/KEY", "--value", "v"]);
    assert_refused(&output, &["dev", "prod", "--target"]);
    ws.proxy.assert_unused();
}

/// `PMCP_TARGET` wins over `--target`, and says so even with `--quiet`.
#[test]
fn an_ignored_target_flag_is_reported() {
    let mut dev = Environment::start();
    let hits = dev.graphql("tok", 1);
    let ws = Workspace::new();
    ws.global_targets(&[("dev", &dev.url()), ("prod", "https://prod.example.com")]);
    let output = ws
        .command(&[
            "--quiet", "secret", "list", "--server", "chess", "--target", "prod",
        ])
        .env("PMCP_ACCESS_TOKEN", "tok")
        .env("PMCP_TARGET", "dev")
        .output()
        .unwrap();
    assert_ok(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("PMCP_TARGET=dev overrides --target prod"),
        "{stderr}"
    );
    hits.assert();
}

/// An environment variable that disagrees with the selected target is refused.
#[test]
fn a_disagreeing_endpoint_variable_is_refused() {
    let ws = Workspace::new();
    ws.global_targets(&[("dev", "https://dev.example.com")]);
    let output = ws
        .command(&["secret", "list", "--server", "chess"])
        .env("PMCP_ACCESS_TOKEN", "tok")
        .env("PMCP_API_URL", "https://other.example.com")
        .output()
        .unwrap();
    assert_refused(
        &output,
        &[
            "PMCP_API_URL",
            "https://other.example.com",
            "https://dev.example.com",
        ],
    );
    ws.proxy.assert_unused();
}

/// A discovery failure names the target and its URL and never moves on to the
/// public service.
#[test]
fn a_failed_discovery_does_not_fall_back() {
    let mut server = Server::new();
    let _gone = server
        .mock("GET", "/.well-known/pmcp-config")
        .with_status(404)
        .create();
    let ws = Workspace::new();
    ws.global_targets(&[("dev", &server.url())]);
    let output = ws
        .command(&["secret", "list", "--server", "chess"])
        .env("PMCP_ACCESS_TOKEN", "tok")
        .output()
        .unwrap();
    ws.proxy.assert_unused();
    assert_refused(&output, &["dev", &server.url()]);
}
