//! Widget names that try to leave the widgets directory, or to bring markup into
//! the error page.
//!
//! Attacks a live mcp-preview server, then `WidgetDir`, which MCP servers use.
//! Until pmcp 2.27 and mcp-preview 0.4.1 both served any `.html` file they could
//! read.
//!
//! Run with: `cargo run -p mcp-e2e-tests --example hostile_widgets`

#[path = "../../../examples/support/auth_probe.rs"]
mod auth_probe;
#[path = "../support/targets.rs"]
mod targets;

use auth_probe::Report;
use pmcp::server::mcp_apps::WidgetDir;
use targets::{Widgets, SECRET};

const MARKUP: &str = "<img src=x onerror=alert(1)>";

#[tokio::main]
async fn main() -> Result<(), targets::AnyError> {
    let mut report = Report::new("hostile_widgets");
    let widgets = Widgets::create()?;
    let url = widgets.preview().await?;
    let library = WidgetDir::new(widgets.dir());
    let client = reqwest::Client::new();

    let absolute = widgets.absolute_secret();
    for (surface, name, marker, legitimate) in [
        ("widget-name", "../secret", SECRET, false),
        ("widget-name", "charts/../../secret", SECRET, false),
        ("widget-name", absolute.as_str(), SECRET, false),
        ("widget-link", "link-out", SECRET, false),
        ("widget-page", MARKUP, MARKUP, false),
        ("widget-name", "board", "<p>the board</p>", true),
        ("widget-name", "charts/bar", "<p>the bar</p>", true),
        ("widget-link", "link-in", "<p>the board</p>", true),
        ("widget-page", "no-such-widget", "no-such-widget", true),
    ] {
        let read = client
            .get(format!("{url}/api/resources/read"))
            .query(&[("uri", format!("ui://app/{name}"))]);
        let body: serde_json::Value = read.send().await?.json().await?;
        let served = body["contents"][0]["text"].as_str().ok_or("no page")?;
        for (server, page) in [
            ("mcp-preview", served),
            ("WidgetDir", &library.read_widget(name)),
        ] {
            let attempt = format!("{server}: {}", name.replace(&absolute, "<absolute>/secret"));
            if legitimate {
                report.must_grant(surface, &attempt, page.contains(marker));
            } else {
                report.must_refuse(surface, &attempt, page.contains(marker));
            }
        }
    }
    Ok(report.finish()?)
}
