//! Shared widget utilities for PMCP SDK.
//!
//! Provides common widget loading and HTML functions used by both the core `pmcp` crate
//! and the `mcp-preview` crate, eliminating code duplication.

use std::io;
use std::path::{Component, Path};

/// Read `{name}.html` from `dir`, refusing any name that leads outside it.
///
/// `name` usually comes from a client, as the tail of a `ui://app/{name}` URI.
/// A name in a subdirectory (`charts/bar`) is allowed.
///
/// # Errors
///
/// [`io::ErrorKind::PermissionDenied`] when the name, or a symbolic link it
/// resolves through, leaves `dir`; otherwise whatever reading the file returns.
pub fn read_widget_file(dir: &Path, name: &str) -> io::Result<String> {
    let refused = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "widget name leaves the widgets directory",
        )
    };

    // Checked before touching the disk, so the answer for an outside path does
    // not depend on whether that path exists.
    let file = format!("{name}.html");
    if !Path::new(&file)
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(refused());
    }

    let path = dir.join(&file).canonicalize()?;
    if !path.starts_with(dir.canonicalize()?) {
        return Err(refused());
    }
    std::fs::read_to_string(path)
}

/// Escape text for use in HTML element content or a quoted attribute.
///
/// ```
/// assert_eq!(pmcp_widget_utils::escape_html("<b a='1'>"), "&lt;b a=&#39;1&#39;&gt;");
/// ```
pub fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// Inject a bridge script tag into widget HTML.
///
/// Inserts `<script type="module" src="{bridge_url}"></script>` at the best
/// location in the HTML document:
///
/// 1. Before `</head>` if present
/// 2. After `<body>` opening tag if present
/// 3. Prepended to the document otherwise
///
/// # Example
///
/// ```
/// use pmcp_widget_utils::inject_bridge_script;
///
/// let html = r#"<html><head><title>Widget</title></head><body>Hello</body></html>"#;
/// let result = inject_bridge_script(html, "/assets/widget-runtime.mjs");
/// assert!(result.contains(r#"<script type="module" src="/assets/widget-runtime.mjs"></script>"#));
/// ```
pub fn inject_bridge_script(html: &str, bridge_url: &str) -> String {
    let script_tag = format!(r#"<script type="module" src="{}"></script>"#, bridge_url);

    if let Some(pos) = html.find("</head>") {
        // Insert before </head>
        let mut result = String::with_capacity(html.len() + script_tag.len() + 1);
        result.push_str(&html[..pos]);
        result.push_str(&script_tag);
        result.push('\n');
        result.push_str(&html[pos..]);
        result
    } else if let Some(pos) = html.find("<body") {
        // Find the closing '>' of the <body> tag
        if let Some(close) = html[pos..].find('>') {
            let insert_at = pos + close + 1;
            let mut result = String::with_capacity(html.len() + script_tag.len() + 1);
            result.push_str(&html[..insert_at]);
            result.push('\n');
            result.push_str(&script_tag);
            result.push_str(&html[insert_at..]);
            result
        } else {
            format!("{}\n{}", script_tag, html)
        }
    } else {
        // No </head> or <body> — prepend
        format!("{}\n{}", script_tag, html)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A widgets directory beside a file that must stay unreadable.
    fn widgets_beside_a_secret(test: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("pmcp-widgets-{}-{test}", std::process::id()));
        let widgets = root.join("widgets");
        std::fs::create_dir_all(widgets.join("charts")).unwrap();
        std::fs::write(root.join("secret.html"), "secret").unwrap();
        std::fs::write(widgets.join("board.html"), "board").unwrap();
        std::fs::write(widgets.join("charts/bar.html"), "bar").unwrap();
        widgets
    }

    #[test]
    fn reads_widgets_inside_the_directory() {
        let dir = widgets_beside_a_secret("inside");
        assert_eq!(read_widget_file(&dir, "board").unwrap(), "board");
        assert_eq!(read_widget_file(&dir, "charts/bar").unwrap(), "bar");
        assert_eq!(
            read_widget_file(&dir, "absent").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn refuses_names_that_leave_the_directory() {
        let dir = widgets_beside_a_secret("outside");
        let absolute = dir.parent().unwrap().join("secret");
        for name in [
            "../secret",
            "charts/../../secret",
            "../does-not-exist",
            absolute.to_str().unwrap(),
        ] {
            assert_eq!(
                read_widget_file(&dir, name).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied,
                "{name}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symbolic_link_out_of_the_directory() {
        let dir = widgets_beside_a_secret("symlink");
        let link = dir.join("link.html");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(dir.parent().unwrap().join("secret.html"), &link).unwrap();
        assert_eq!(
            read_widget_file(&dir, "link").unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn injects_before_head_close() {
        let html = "<html><head><title>T</title></head><body></body></html>";
        let result = inject_bridge_script(html, "/bridge.mjs");
        assert!(result.contains(r#"<script type="module" src="/bridge.mjs"></script>"#));
        assert!(result.find("bridge.mjs").unwrap() < result.find("</head>").unwrap());
    }

    #[test]
    fn injects_after_body_open_when_no_head() {
        let html = "<body><div>Content</div></body>";
        let result = inject_bridge_script(html, "/bridge.mjs");
        assert!(result.contains(r#"<script type="module" src="/bridge.mjs"></script>"#));
        assert!(result.find("bridge.mjs").unwrap() > result.find("<body>").unwrap());
    }

    #[test]
    fn prepends_when_no_head_or_body() {
        let html = "<div>Simple widget</div>";
        let result = inject_bridge_script(html, "/bridge.mjs");
        assert!(result.starts_with(r#"<script type="module" src="/bridge.mjs"></script>"#));
    }
}
