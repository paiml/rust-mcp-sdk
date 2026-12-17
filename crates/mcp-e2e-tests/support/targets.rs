//! The servers that the examples, the browser tests and the benches attack.
#![allow(dead_code)]

use mcp_preview::{PreviewConfig, PreviewServer};
use pmcp::Server;
use pmcp_openapi_server::{build_server, dispatch};
use pmcp_server_toolkit::config::ServerConfig;
use pmcp_server_toolkit::sql::SqliteConnector;
use std::sync::Arc;

pub type AnyError = Box<dyn std::error::Error>;

/// A script that code mode accepts.
pub const SCRIPT: &str = "const line = await api.get('/lines/1');\nreturn line;";

/// Nested as deeply as the default 10,000 character limit allows.
pub fn deep_scripts() -> Vec<(&'static str, String)> {
    let fill = |open: &str, close: &str| {
        let n = 9_900 / (open.len() + close.len());
        format!(
            "const x = {}a{};\nreturn x;",
            open.repeat(n),
            close.repeat(n)
        )
    };
    vec![
        ("not", fill("!", "")),
        ("parentheses", fill("(", ")")),
        ("sum", fill("", "+a")),
        ("member", fill("", ".b")),
        ("array", fill("[", "]")),
        ("arrow", fill("a=>", "")),
        (
            "pattern",
            format!("const {}a{} = b;", "[".repeat(4_900), "]".repeat(4_900)),
        ),
    ]
}

/// A query that code mode accepts.
pub const QUERY: &str = "SELECT id FROM lines LIMIT 1";

/// A column type nested as deeply as the default limit allows.
pub fn deep_query() -> String {
    let (open, close) = ("ARRAY<".repeat(1_400), ">".repeat(1_400));
    format!("SELECT CAST(a AS {open}INT{close}) LIMIT 1")
}

/// An OpenAPI server with code mode on. Its backend does not exist: validating
/// a script does not call it.
pub async fn openapi_server() -> Result<Server, AnyError> {
    std::env::set_var("E2E_CODE_MODE_SECRET", "an-example-secret-of-32-characters");
    let config = ServerConfig::from_toml_strict_validated(
        r#"
[server]
name = "openapi"
version = "1.0.0"

[backend]
base_url = "http://127.0.0.1:9"

[code_mode]
enabled = true
token_secret = "${E2E_CODE_MODE_SECRET}"

[[tools]]
name = "get_line"
description = "One line"
path = "/lines/1"
method = "GET"
"#,
    )?;
    let (connector, executor) = dispatch(&config).await?;
    Ok(build_server(
        &config,
        connector,
        executor,
        None,
        &Default::default(),
    )?)
}

/// A SQL server with code mode on, over an empty database.
pub fn sql_server() -> Result<Server, AnyError> {
    std::env::set_var("E2E_CODE_MODE_SECRET", "an-example-secret-of-32-characters");
    let config = ServerConfig::from_toml_strict_validated(
        r#"
[server]
name = "sql"
version = "1.0.0"
type = "sql-api"

[database]
type = "sqlite"
file_path = ":memory:"

[code_mode]
enabled = true
token_secret = "${E2E_CODE_MODE_SECRET}"
"#,
    )?;
    let connector = Arc::new(SqliteConnector::open_in_memory()?);
    let schema = "CREATE TABLE lines (id INTEGER);";
    Ok(pmcp_sql_server::build_server(
        &config,
        connector,
        schema.into(),
    )?)
}

/// A widgets directory beside a file that must stay unreadable.
pub struct Widgets(tempfile::TempDir);

pub const SECRET: &str = "TOP-SECRET";

impl Widgets {
    pub fn create() -> std::io::Result<Self> {
        let root = tempfile::tempdir()?;
        let widgets = root.path().join("widgets");
        std::fs::create_dir_all(widgets.join("charts"))?;
        std::fs::write(root.path().join("secret.html"), SECRET)?;
        std::fs::write(widgets.join("board.html"), "<p>the board</p>")?;
        std::fs::write(widgets.join("charts/bar.html"), "<p>the bar</p>")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink("../secret.html", widgets.join("link-out.html"))?;
            symlink("board.html", widgets.join("link-in.html"))?;
        }
        Ok(Self(root))
    }

    pub fn dir(&self) -> std::path::PathBuf {
        self.0.path().join("widgets")
    }

    /// The secret's absolute path, as a widget name.
    pub fn absolute_secret(&self) -> String {
        self.0.path().join("secret").display().to_string()
    }

    /// Serve the directory with mcp-preview, and return its URL.
    pub async fn preview(&self) -> Result<String, AnyError> {
        let config = PreviewConfig {
            mcp_url: String::new(),
            port: 0,
            widgets_dir: Some(self.dir()),
            ..Default::default()
        };
        let (address, serve) = PreviewServer::bind(config).await?;
        tokio::spawn(serve);
        Ok(format!("http://{address}"))
    }
}
