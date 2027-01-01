//! The glance contract's rules, as a checker over JSON.
//!
//! This is the Rust twin of `tests/glance-conformance/reference/glance.js`
//! (`validate`). Both must give the same reasons for the same descriptor;
//! `tests/glance_conformance.rs` holds them to `cases.json`.

use serde_json::{Map, Value};

/// The limits of contract v1, revision 3.
pub mod limits {
    /// Largest descriptor, in bytes of UTF-8 JSON text.
    pub const BYTES: usize = 4096;
    /// `title`, in characters.
    pub const TITLE: usize = 28;
    /// `headline.value`, in characters.
    pub const HEADLINE_VALUE: usize = 9;
    /// `headline.label`, a row's `title` and `subtitle`, and `footnote`.
    pub const TEXT: usize = 60;
    /// `headline.unit`, in characters.
    pub const UNIT: usize = 6;
    /// `headline.delta.text`, in characters.
    pub const DELTA_TEXT: usize = 10;
    /// `gauge.label`, in characters.
    pub const GAUGE_LABEL: usize = 8;
    /// A row's `value`, in characters.
    pub const ROW_VALUE: usize = 10;
    /// The lock-screen inline text, in characters.
    pub const INLINE: usize = 40;
    /// `prompt`, in characters. Over-long prompts are refused, not cut.
    pub const PROMPT: usize = 240;
    /// Most rows in a descriptor.
    pub const ROWS: usize = 6;
    /// Most points in `series`.
    pub const SERIES: usize = 48;
    /// Most rows that carry an `image`.
    pub const IMAGES: usize = 4;
    /// Smallest `ttlSeconds`.
    pub const MIN_TTL_SECONDS: u64 = 60;
    /// A list entry's `description`, in characters.
    pub const ENTRY_DESCRIPTION: usize = 120;
    /// A glance's name, in characters.
    pub const NAME: usize = 64;
}

const STATUS: [&str; 4] = ["ok", "watch", "problem", "unknown"];
const SENTIMENT: [&str; 3] = ["good", "bad", "neutral"];
const DIRECTION: [&str; 3] = ["up", "down", "flat"];

const TOP_KEYS: [&str; 12] = [
    "v",
    "title",
    "status",
    "asOf",
    "ttlSeconds",
    "open",
    "prompt",
    "headline",
    "gauge",
    "series",
    "rows",
    "footnote",
];
const HEADLINE_KEYS: [&str; 4] = ["value", "unit", "label", "delta"];
const DELTA_KEYS: [&str; 3] = ["text", "direction", "sentiment"];
const GAUGE_KEYS: [&str; 2] = ["value", "label"];
const ROW_KEYS: [&str; 6] = ["title", "subtitle", "value", "status", "image", "open"];

/// What the checker found in one descriptor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlanceReport {
    /// Reasons the descriptor is refused. Empty when it is accepted.
    pub errors: Vec<String>,
    /// Texts that are longer than their limit and will be cut when drawn.
    pub warnings: Vec<String>,
    /// The size that was measured against the 4096-byte limit.
    pub bytes: usize,
}

impl GlanceReport {
    /// Whether the descriptor is accepted.
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Check a descriptor given as JSON text, as it travels in `resources/read`.
///
/// The byte limit is applied to the text itself.
///
/// ```
/// use pmcp::server::glance::check_text;
///
/// let report = check_text(r#"{"v":1,"title":"Queue","headline":{"value":"3"}}"#);
/// assert!(report.is_ok());
///
/// let report = check_text(r#"{"v":1,"title":"Queue","headline":{"value":"3"},"html":"<b>"}"#);
/// assert_eq!(report.errors, ["descriptor: unknown key \"html\""]);
/// ```
pub fn check_text(text: &str) -> GlanceReport {
    match serde_json::from_str::<Value>(text) {
        Ok(value) => check(&value, text.len()),
        Err(_) => GlanceReport {
            errors: vec!["not JSON".to_string()],
            warnings: Vec::new(),
            bytes: text.len(),
        },
    }
}

/// Check a descriptor given as a parsed value.
///
/// The byte limit is applied to the value's compact JSON.
pub fn check_value(descriptor: &Value) -> GlanceReport {
    let bytes = serde_json::to_string(descriptor).map_or(0, |text| text.len());
    check(descriptor, bytes)
}

fn check(descriptor: &Value, bytes: usize) -> GlanceReport {
    let Some(d) = descriptor.as_object() else {
        return GlanceReport {
            errors: vec!["not an object".to_string()],
            warnings: Vec::new(),
            bytes: 0,
        };
    };
    let mut c = Checker::default();
    if bytes > limits::BYTES {
        c.err(format!(
            "descriptor is {bytes} bytes; the limit is {}",
            limits::BYTES
        ));
    }
    c.unknown_keys(d, &TOP_KEYS, "descriptor");
    c.top_fields(d);
    c.prompt(d.get("prompt"));
    c.headline(d.get("headline"));
    c.gauge(d.get("gauge"));
    c.series(d.get("series"));
    c.rows(d.get("rows"));
    if !truthy(d.get("headline")) && !truthy(d.get("gauge")) && !has_length(d.get("rows")) {
        c.err("nothing to show: give a headline, a gauge or at least one row");
    }
    GlanceReport {
        errors: c.errors,
        warnings: c.warnings,
        bytes,
    }
}

#[derive(Default)]
struct Checker {
    errors: Vec<String>,
    warnings: Vec<String>,
}

impl Checker {
    fn err(&mut self, reason: impl Into<String>) {
        self.errors.push(reason.into());
    }

    fn unknown_keys(&mut self, object: &Map<String, Value>, allowed: &[&str], at: &str) {
        for key in object.keys() {
            if !allowed.contains(&key.as_str()) {
                self.err(format!("{at}: unknown key \"{key}\""));
            }
        }
    }

    /// A text field. `null` counts as absent.
    fn text(&mut self, value: Option<&Value>, max: usize, at: &str, required: bool) {
        let text = match value {
            None | Some(Value::Null) => {
                if required {
                    self.err(format!("{at}: required"));
                }
                return;
            },
            Some(Value::String(text)) => text,
            Some(_) => return self.err(format!("{at}: must be a string")),
        };
        if required && text.trim().is_empty() {
            return self.err(format!("{at}: empty"));
        }
        let length = text.chars().count();
        if length > max {
            self.warnings
                .push(format!("{at}: {length} characters, cut to {max}"));
        }
    }

    fn one_of(&mut self, value: Option<&Value>, allowed: &[&str], reason: &str) {
        if let Some(value) = value {
            if !value.as_str().is_some_and(|s| allowed.contains(&s)) {
                self.err(reason);
            }
        }
    }

    fn https(&mut self, value: Option<&Value>, at: &str) {
        if let Some(value) = value {
            if !value.as_str().is_some_and(is_https) {
                self.err(format!("{at}: must be an https URL"));
            }
        }
    }

    fn top_fields(&mut self, d: &Map<String, Value>) {
        if d.get("v").and_then(Value::as_f64) != Some(1.0) {
            self.err("v: must be 1");
        }
        self.text(d.get("title"), limits::TITLE, "title", true);
        self.one_of(
            d.get("status"),
            &STATUS,
            "status: must be one of ok, watch, problem, unknown",
        );
        if let Some(as_of) = d.get("asOf") {
            if !as_of.as_str().is_some_and(is_time) {
                self.err("asOf: must be an RFC 3339 time with a zone");
            }
        }
        if let Some(ttl) = d.get("ttlSeconds") {
            #[allow(clippy::cast_precision_loss)]
            let least = limits::MIN_TTL_SECONDS as f64;
            if !ttl.as_f64().is_some_and(|n| n.fract() == 0.0 && n >= least) {
                self.err("ttlSeconds: must be an integer of at least 60");
            }
        }
        self.https(d.get("open"), "open");
        self.text(d.get("footnote"), limits::TEXT, "footnote", false);
    }

    /// An over-long prompt is refused: a cut question is worse than none.
    fn prompt(&mut self, value: Option<&Value>) {
        let Some(value) = value else { return };
        let Some(prompt) = value.as_str() else {
            return self.err("prompt: must be a string");
        };
        let length = prompt.chars().count();
        if prompt.trim().is_empty() {
            self.err("prompt: empty");
        } else if length > limits::PROMPT {
            self.err(format!(
                "prompt: {length} characters; the limit is {}",
                limits::PROMPT
            ));
        } else if has_mention(prompt) {
            self.err("prompt: must not contain an @name; the phone adds it");
        }
    }

    fn headline(&mut self, value: Option<&Value>) {
        let Some(value) = value else { return };
        let Some(h) = value.as_object() else {
            return self.err("headline: must be an object");
        };
        self.unknown_keys(h, &HEADLINE_KEYS, "headline");
        self.text(
            h.get("value"),
            limits::HEADLINE_VALUE,
            "headline.value",
            true,
        );
        self.text(h.get("unit"), limits::UNIT, "headline.unit", false);
        self.text(h.get("label"), limits::TEXT, "headline.label", false);
        let Some(delta) = h.get("delta") else { return };
        let Some(delta) = delta.as_object() else {
            return self.err("headline.delta: must be an object");
        };
        self.unknown_keys(delta, &DELTA_KEYS, "headline.delta");
        self.text(
            delta.get("text"),
            limits::DELTA_TEXT,
            "headline.delta.text",
            true,
        );
        self.one_of(
            delta.get("direction"),
            &DIRECTION,
            "headline.delta.direction: invalid",
        );
        self.one_of(
            delta.get("sentiment"),
            &SENTIMENT,
            "headline.delta.sentiment: invalid",
        );
    }

    fn gauge(&mut self, value: Option<&Value>) {
        let Some(value) = value else { return };
        let Some(g) = value.as_object() else {
            return self.err("gauge: must be an object");
        };
        self.unknown_keys(g, &GAUGE_KEYS, "gauge");
        let in_range = g
            .get("value")
            .filter(|v| v.is_number())
            .and_then(Value::as_f64)
            .is_some_and(|n| (0.0..=1.0).contains(&n));
        if !in_range {
            self.err("gauge.value: must be a number from 0 to 1");
        }
        self.text(g.get("label"), limits::GAUGE_LABEL, "gauge.label", false);
    }

    fn series(&mut self, value: Option<&Value>) {
        let Some(value) = value else { return };
        let points = value
            .as_array()
            .filter(|points| points.iter().all(Value::is_number));
        let Some(points) = points else {
            return self.err("series: must be an array of numbers");
        };
        if points.len() < 2 {
            self.err("series: needs at least 2 points");
        } else if points.len() > limits::SERIES {
            self.err(format!(
                "series: {} points; the limit is {}",
                points.len(),
                limits::SERIES
            ));
        }
    }

    fn rows(&mut self, value: Option<&Value>) {
        let Some(value) = value else { return };
        let Some(rows) = value.as_array() else {
            return self.err("rows: must be an array");
        };
        if rows.len() > limits::ROWS {
            self.err(format!(
                "rows: {}; the limit is {}",
                rows.len(),
                limits::ROWS
            ));
        }
        let mut images = 0;
        for (index, row) in rows.iter().enumerate() {
            images += usize::from(self.row(row, &format!("rows[{index}]")));
        }
        if images > limits::IMAGES {
            self.err(format!("images: {images}; the limit is {}", limits::IMAGES));
        }
    }

    /// Check one row. Returns whether it carries an image.
    fn row(&mut self, value: &Value, at: &str) -> bool {
        let Some(row) = value.as_object() else {
            self.err(format!("{at}: must be an object"));
            return false;
        };
        self.unknown_keys(row, &ROW_KEYS, at);
        self.text(row.get("title"), limits::TEXT, &format!("{at}.title"), true);
        self.text(
            row.get("subtitle"),
            limits::TEXT,
            &format!("{at}.subtitle"),
            false,
        );
        self.text(
            row.get("value"),
            limits::ROW_VALUE,
            &format!("{at}.value"),
            false,
        );
        self.one_of(row.get("status"), &STATUS, &format!("{at}.status: invalid"));
        self.https(row.get("open"), &format!("{at}.open"));
        self.https(row.get("image"), &format!("{at}.image"));
        row.contains_key("image")
    }
}

/// JavaScript truthiness, which the reference uses for "is there anything to show".
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

fn has_length(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

/// Whether a glance may carry `url` as a link or an image: `https://`, then a
/// host with no `@` and no white space.
///
/// An address with credentials (`https://user:pw@host/..`) is refused, and a
/// descriptor with one such link is refused whole, so test a link that comes
/// from a feed or a user before adding it.
///
/// ```
/// use pmcp::server::glance::is_https_link;
///
/// assert!(is_https_link("https://example.com/episode/41"));
/// assert!(!is_https_link("http://example.com/"));
/// assert!(!is_https_link("https://user:pw@example.com/feed"));
/// ```
pub fn is_https_link(url: &str) -> bool {
    is_https(url)
}

/// `https://`, then a host with no `@` and no white space.
pub(super) fn is_https(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    !host.is_empty() && !host.chars().any(|c| c == '@' || c.is_whitespace())
}

/// A word that starts with `@` would be read as an app mention by a chat app.
pub(super) fn has_mention(text: &str) -> bool {
    let mut after_space = true;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '@' && after_space && chars.peek().is_some_and(|next| !next.is_whitespace()) {
            return true;
        }
        after_space = c.is_whitespace();
    }
    false
}

/// An RFC 3339 date-time with a zone, on a real calendar date.
pub(super) fn is_time(text: &str) -> bool {
    parse_time(text.as_bytes()).is_some()
}

fn digits(bytes: &[u8], at: usize, count: usize) -> Option<u32> {
    let slice = bytes.get(at..at + count)?;
    slice.iter().try_fold(0_u32, |sum, b| {
        b.is_ascii_digit().then(|| sum * 10 + u32::from(b - b'0'))
    })
}

fn byte_is(bytes: &[u8], at: usize, expected: u8) -> Option<()> {
    (bytes.get(at) == Some(&expected)).then_some(())
}

/// Three two-digit numbers (four digits for the first when `wide`) with a
/// separator between them, starting at `at`: a date or a clock time.
fn triple(b: &[u8], at: usize, wide: bool, separator: u8) -> Option<[u32; 3]> {
    let first_len = if wide { 4 } else { 2 };
    let first = digits(b, at, first_len)?;
    byte_is(b, at + first_len, separator)?;
    let second = digits(b, at + first_len + 1, 2)?;
    byte_is(b, at + first_len + 3, separator)?;
    let third = digits(b, at + first_len + 4, 2)?;
    Some([first, second, third])
}

fn days_in_month(year: u32, month: u32) -> Option<u32> {
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if leap { 29 } else { 28 }),
        _ => None,
    }
}

/// Where the text continues after an optional `.` and one to nine digits.
fn after_fraction(b: &[u8], at: usize) -> Option<usize> {
    if b.get(at) != Some(&b'.') {
        return Some(at);
    }
    let fraction = b[at + 1..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    (1..=9).contains(&fraction).then_some(at + 1 + fraction)
}

/// The zone, `Z` or `+hh:mm` / `-hh:mm`, which must end the text.
fn zone(b: &[u8], at: usize) -> Option<()> {
    match b.get(at)? {
        b'Z' => (b.len() == at + 1).then_some(()),
        b'+' | b'-' => {
            let zone_hour = digits(b, at + 1, 2)?;
            byte_is(b, at + 3, b':')?;
            let zone_minute = digits(b, at + 4, 2)?;
            (b.len() == at + 6 && zone_hour <= 23 && zone_minute <= 59).then_some(())
        },
        _ => None,
    }
}

fn parse_time(b: &[u8]) -> Option<()> {
    let [year, month, day] = triple(b, 0, true, b'-')?;
    byte_is(b, 10, b'T')?;
    let [hour, minute, second] = triple(b, 11, false, b':')?;
    let real_date = (1..=days_in_month(year, month)?).contains(&day);
    let real_clock = hour <= 23 && minute <= 59 && second <= 59;
    if !(real_date && real_clock) {
        return None;
    }
    zone(b, after_fraction(b, 19)?)
}

/// Cut a text to `max` characters the way a phone does: a text over the limit
/// keeps `max - 1` characters and ends with `…`.
///
/// A server whose text comes from a feed or a user can cut it with this, with
/// a limit from [`limits`], so that nothing is cut later and the check has no
/// warning.
///
/// ```
/// use pmcp::server::glance::{cut, limits};
///
/// assert_eq!(cut("Short", limits::TEXT), "Short");
/// assert_eq!(cut("A long title", 6), "A lon…");
/// ```
pub fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut kept: String = text.chars().take(max.saturating_sub(1)).collect();
    kept.push('…');
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times() {
        for good in [
            "2026-12-29T16:20:00Z",
            "2028-02-29T23:59:59.123456789+14:00",
            "2026-01-01T00:00:00-00:30",
        ] {
            assert!(is_time(good), "{good}");
        }
        for bad in [
            "",
            "yesterday",
            "2026-12-29",
            "2026-12-29T16:20:00",
            "2026-12-29t16:20:00Z",
            "2026-12-29T16:20:00z",
            "2026-02-29T00:00:00Z",
            "2026-00-10T00:00:00Z",
            "2026-12-29T24:00:00Z",
            "2026-12-29T16:20:00.Z",
            "2026-12-29T16:20:00.1234567890Z",
            "2026-12-29T16:20:00+24:00",
            "2026-12-29T16:20:00Z ",
            "2026-12-29T16:20:00+01:0",
            "٢٠٢٦-12-29T16:20:00Z",
        ] {
            assert!(!is_time(bad), "{bad}");
        }
    }

    #[test]
    fn links() {
        assert!(is_https("https://a.example"));
        assert!(is_https("https://a.example/x y?z=@"));
        for bad in [
            "http://a.example/",
            "https://",
            "https:///x",
            "https://u@a.example/",
            "https://a b/",
            "HTTPS://a.example/",
        ] {
            assert!(!is_https(bad), "{bad}");
        }
    }

    #[test]
    fn mentions() {
        assert!(has_mention("@weather now"));
        assert!(has_mention("ask @weather"));
        assert!(has_mention("ask\n@w"));
        assert!(!has_mention("mail a@b.example"));
        assert!(!has_mention("a lone @ sign"));
        assert!(!has_mention("ends with @"));
    }

    #[test]
    fn cuts_on_characters_not_bytes() {
        assert_eq!(cut("😀😀😀", 3), "😀😀😀");
        assert_eq!(cut("😀😀😀😀", 3), "😀😀…");
        assert_eq!(cut("abc", 0), "…");
    }

    #[test]
    fn text_measures_the_text_and_value_measures_compact_json() {
        let spaced = format!(
            "{{\"v\":1,\"title\":\"t\",\"headline\":{{\"value\":\"1\"}}{}}}",
            " ".repeat(5000)
        );
        assert!(!check_text(&spaced).is_ok());
        let value: Value = serde_json::from_str(&spaced).unwrap();
        assert!(check_value(&value).is_ok());
    }

    #[test]
    fn not_json_is_refused() {
        assert_eq!(check_text("{").errors, ["not JSON"]);
    }

    #[test]
    fn a_float_one_is_version_one() {
        let d = json!({"v": 1.0, "title": "t", "gauge": {"value": 1}});
        assert!(check_value(&d).is_ok());
    }
}
