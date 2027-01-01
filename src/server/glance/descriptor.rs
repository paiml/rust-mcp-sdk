//! The glance descriptor as Rust types.

use super::contract::GlanceReport;
use crate::{Error, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::str::FromStr;

/// How things are: drawn as a coloured dot beside a title or a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlanceStatus {
    /// All is well.
    Ok,
    /// Worth a look.
    Watch,
    /// Something is wrong.
    Problem,
    /// The server cannot tell.
    Unknown,
}

/// Which way a headline number moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// It rose.
    Up,
    /// It fell.
    Down,
    /// It did not move.
    Flat,
}

/// Whether a move is good news. A rising error count is `Up` and `Bad`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sentiment {
    /// Good news.
    Good,
    /// Bad news.
    Bad,
    /// Neither.
    Neutral,
}

/// A widget size. The contract fixes what each one shows; see [`super::plan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GlanceSize {
    /// Home screen, small square.
    Small,
    /// Home screen, wide.
    Medium,
    /// Home screen, large.
    Large,
    /// Lock screen, rectangle. One colour.
    LockRectangular,
    /// Lock screen, circle. One colour.
    LockCircular,
    /// Lock screen, one line of text.
    LockInline,
}

impl GlanceSize {
    /// Every size, in the contract's order.
    pub const ALL: [Self; 6] = [
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::LockRectangular,
        Self::LockCircular,
        Self::LockInline,
    ];

    /// The size's name in the contract.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
            Self::LockRectangular => "lockRectangular",
            Self::LockCircular => "lockCircular",
            Self::LockInline => "lockInline",
        }
    }

    /// Whether this is one of the three home-screen sizes.
    pub const fn is_home(self) -> bool {
        matches!(self, Self::Small | Self::Medium | Self::Large)
    }
}

impl fmt::Display for GlanceSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl FromStr for GlanceSize {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|size| size.as_str() == name)
            .ok_or_else(|| Error::validation(format!("unknown glance size \"{name}\"")))
    }
}

/// The change shown beside a headline number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Delta {
    /// For example `+2`. Up to 10 characters.
    pub text: String,
    /// Which way it moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    /// Whether that is good news.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentiment: Option<Sentiment>,
}

impl Delta {
    /// A change with its text, for example `+2`.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            direction: None,
            sentiment: None,
        }
    }

    /// Say which way it moved.
    #[must_use]
    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = Some(direction);
        self
    }

    /// Say whether the move is good news.
    #[must_use]
    pub fn sentiment(mut self, sentiment: Sentiment) -> Self {
        self.sentiment = Some(sentiment);
        self
    }
}

/// The one big number (or word) of a glance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Headline {
    /// The number or word. Up to 9 characters.
    pub value: String,
    /// Its unit, for example `min`. Up to 6 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// What the number is. Up to 60 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// How it changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<Delta>,
}

impl Headline {
    /// A headline with its value.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            unit: None,
            label: None,
            delta: None,
        }
    }

    /// Set the unit.
    #[must_use]
    pub fn unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    /// Say what the number is.
    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Say how it changed.
    #[must_use]
    pub fn delta(mut self, delta: Delta) -> Self {
        self.delta = Some(delta);
        self
    }
}

/// A ring that is part full.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Gauge {
    /// How full, from 0 to 1.
    pub value: f64,
    /// The text inside the ring, for example `80%`. Up to 8 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl Gauge {
    /// A gauge that is `value` full, from 0 to 1.
    pub fn new(value: f64) -> Self {
        Self { value, label: None }
    }

    /// Set the text inside the ring.
    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// One line of a glance's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct GlanceRow {
    /// The row's main text. Up to 60 characters.
    pub title: String,
    /// A second line. Up to 60 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// A short value at the row's end. Up to 10 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// A status dot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<GlanceStatus>,
    /// An https image. At most four rows may have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// An https link for this row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
}

impl GlanceRow {
    /// A row with its title.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            value: None,
            status: None,
            image: None,
            open: None,
        }
    }

    /// Set the second line.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Set the short value at the row's end.
    #[must_use]
    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// Set the status dot.
    #[must_use]
    pub fn status(mut self, status: GlanceStatus) -> Self {
        self.status = Some(status);
        self
    }

    /// Set the image. It must be an https URL.
    #[must_use]
    pub fn image(mut self, url: impl Into<String>) -> Self {
        self.image = Some(url.into());
        self
    }

    /// Set the row's link. It must be an https URL.
    #[must_use]
    pub fn open(mut self, url: impl Into<String>) -> Self {
        self.open = Some(url.into());
        self
    }
}

/// What a phone shows for one glance: contract v1.
///
/// The server fills named slots and each phone lays them out per widget size.
/// Give at least one of a headline, a gauge or a row.
///
/// ```
/// use pmcp::server::glance::{GlanceDescriptor, GlanceRow, GlanceStatus, Headline};
///
/// let glance = GlanceDescriptor::new("Listening queue")
///     .status(GlanceStatus::Ok)
///     .as_of("2026-12-29T16:20:00Z")
///     .ttl_seconds(900)
///     .headline(Headline::new("3").unit("eps").label("saved to listen to"))
///     .row(GlanceRow::new("Learning Rust, ep. 41").subtitle("next up"))
///     .prompt("What should I listen to next from my queue?");
///
/// let report = glance.check();
/// assert!(report.is_ok(), "{:?}", report.errors);
/// assert!(glance.to_text().unwrap().starts_with("{\"v\":1,"));
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[non_exhaustive]
pub struct GlanceDescriptor {
    /// The contract version. Always 1.
    #[serde(deserialize_with = "whole_number")]
    pub v: u64,
    /// The widget's title. Up to 28 characters.
    pub title: String,
    /// How things are overall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<GlanceStatus>,
    /// When the data was read: RFC 3339 with a zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    /// How long the phone may keep showing this before asking again. 60 or more.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_whole_number"
    )]
    pub ttl_seconds: Option<u64>,
    /// An https link for the whole glance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    /// A suggested opening message for the chat a tap opens. Up to 240
    /// characters, with no `@name`: the phone adds that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The one big number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headline: Option<Headline>,
    /// A ring that is part full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gauge: Option<Gauge>,
    /// 2 to 48 points, drawn as a line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<Vec<f64>>,
    /// Up to 6 rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<GlanceRow>,
    /// A last line, shown only at the large size. Up to 60 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footnote: Option<String>,
}

fn whole(number: f64) -> Option<u64> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    // `as` saturates, so a whole number too large for `u64` becomes `u64::MAX`.
    (number.fract() == 0.0 && number >= 0.0).then_some(number as u64)
}

/// JSON has one number type, so `1.0` is as good as `1`.
fn whole_number<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<u64, D::Error> {
    let number = f64::deserialize(deserializer)?;
    whole(number).ok_or_else(|| serde::de::Error::custom("must be a whole number"))
}

fn optional_whole_number<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<u64>, D::Error> {
    Option::<f64>::deserialize(deserializer)?
        .map(|number| {
            whole(number).ok_or_else(|| serde::de::Error::custom("must be a whole number"))
        })
        .transpose()
}

impl GlanceDescriptor {
    /// A descriptor with its title. Add at least a headline, a gauge or a row.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            v: 1,
            title: title.into(),
            status: None,
            as_of: None,
            ttl_seconds: None,
            open: None,
            prompt: None,
            headline: None,
            gauge: None,
            series: None,
            rows: Vec::new(),
            footnote: None,
        }
    }

    /// Say how things are overall.
    #[must_use]
    pub fn status(mut self, status: GlanceStatus) -> Self {
        self.status = Some(status);
        self
    }

    /// Say when the data was read: RFC 3339 with a zone, such as
    /// `2026-12-29T16:20:00Z`.
    #[must_use]
    pub fn as_of(mut self, time: impl Into<String>) -> Self {
        self.as_of = Some(time.into());
        self
    }

    /// Say the data was read now.
    #[must_use]
    pub fn as_of_now(self) -> Self {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        self.as_of(now)
    }

    /// Say how long the phone may keep showing this. 60 seconds or more.
    #[must_use]
    pub fn ttl_seconds(mut self, seconds: u64) -> Self {
        self.ttl_seconds = Some(seconds);
        self
    }

    /// Set the https link for the whole glance.
    #[must_use]
    pub fn open(mut self, url: impl Into<String>) -> Self {
        self.open = Some(url.into());
        self
    }

    /// Suggest the opening message for the chat a tap opens.
    #[must_use]
    pub fn prompt(mut self, prompt: impl Into<String>) -> Self {
        self.prompt = Some(prompt.into());
        self
    }

    /// Set the one big number.
    #[must_use]
    pub fn headline(mut self, headline: Headline) -> Self {
        self.headline = Some(headline);
        self
    }

    /// Set the gauge.
    #[must_use]
    pub fn gauge(mut self, gauge: Gauge) -> Self {
        self.gauge = Some(gauge);
        self
    }

    /// Set the line's points: 2 to 48 of them.
    #[must_use]
    pub fn series(mut self, points: impl IntoIterator<Item = f64>) -> Self {
        self.series = Some(points.into_iter().collect());
        self
    }

    /// Add a row. Up to 6.
    #[must_use]
    pub fn row(mut self, row: GlanceRow) -> Self {
        self.rows.push(row);
        self
    }

    /// Add a row only when the descriptor still passes the contract with it.
    ///
    /// A descriptor that breaks one rule is not sent at all, so a row whose
    /// link is refused, or that takes the descriptor over its 4096 bytes,
    /// would leave the widget empty. With this the row is left out and the
    /// reasons are returned, and the caller can try a smaller row: without
    /// its image, or without its link.
    ///
    /// The whole descriptor is checked, so set the other fields first: a
    /// fault elsewhere refuses every row.
    ///
    /// ```
    /// use pmcp::server::glance::{GlanceDescriptor, GlanceRow};
    ///
    /// let mut glance = GlanceDescriptor::new("Listening queue");
    /// let with_feed_link = GlanceRow::new("Episode 41").open("https://user:pw@example.com/feed");
    /// assert!(glance.try_row(with_feed_link).is_err());
    /// assert!(glance.try_row(GlanceRow::new("Episode 41")).is_ok());
    /// assert_eq!(glance.rows.len(), 1);
    /// ```
    pub fn try_row(&mut self, row: GlanceRow) -> std::result::Result<(), GlanceReport> {
        self.rows.push(row);
        let report = self.check();
        if report.is_ok() {
            return Ok(());
        }
        self.rows.pop();
        Err(report)
    }

    /// Set the last line, shown only at the large size.
    #[must_use]
    pub fn footnote(mut self, footnote: impl Into<String>) -> Self {
        self.footnote = Some(footnote.into());
        self
    }

    /// Write the descriptor once and check that text, so the bytes that are
    /// measured are the bytes that are sent.
    pub(super) fn checked_text(&self) -> (GlanceReport, String) {
        match serde_json::to_string(self) {
            Ok(text) => (super::contract::check_text(&text), text),
            Err(error) => (
                GlanceReport {
                    errors: vec![format!("cannot be written as JSON: {error}")],
                    warnings: Vec::new(),
                    bytes: 0,
                },
                String::new(),
            ),
        }
    }

    /// Check this descriptor against the contract.
    pub fn check(&self) -> GlanceReport {
        self.checked_text().0
    }

    /// The JSON text a server sends, or the reasons the contract refuses it.
    pub fn to_text(&self) -> Result<String> {
        let (report, text) = self.checked_text();
        if !report.is_ok() {
            return Err(Error::validation(format!(
                "glance \"{}\" breaks the contract: {}",
                self.title,
                report.errors.join("; ")
            )));
        }
        Ok(text)
    }

    /// Read a descriptor from JSON text, refusing what the contract refuses.
    pub fn from_text(text: &str) -> Result<Self> {
        let report = super::contract::check_text(text);
        if !report.is_ok() {
            return Err(Error::validation(format!(
                "not a valid glance: {}",
                report.errors.join("; ")
            )));
        }
        Ok(serde_json::from_str(text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_row_keeps_a_descriptor_sendable() {
        let mut glance = GlanceDescriptor::new("Queue");
        // A feed address with credentials, and one far over the byte limit.
        let with_credentials = GlanceRow::new("One").open("https://user:pw@example.com/feed");
        let report = glance.try_row(with_credentials).unwrap_err();
        assert!(
            report.errors[0].contains("must be an https URL"),
            "{report:?}"
        );
        let long = format!("https://example.com/{}", "a".repeat(5000));
        let report = glance
            .try_row(GlanceRow::new("Two").open(long))
            .unwrap_err();
        assert!(report.errors[0].contains("bytes"), "{report:?}");
        assert_eq!(glance.rows.len(), 0);
        for n in 0..6 {
            glance.try_row(GlanceRow::new(format!("Row {n}"))).unwrap();
        }
        // A seventh row is over the limit of six.
        assert!(glance.try_row(GlanceRow::new("Row 7")).is_err());
        assert_eq!(glance.rows.len(), 6);
        assert!(glance.check().is_ok());
    }

    #[test]
    fn size_names_round_trip() {
        for size in GlanceSize::ALL {
            assert_eq!(size.as_str().parse::<GlanceSize>().unwrap(), size);
            assert_eq!(
                serde_json::to_value(size).unwrap(),
                serde_json::json!(size.as_str())
            );
        }
        assert!("huge".parse::<GlanceSize>().is_err());
    }

    #[test]
    fn empty_descriptor_is_refused_with_the_reason() {
        let error = GlanceDescriptor::new("Empty").to_text().unwrap_err();
        assert!(error.to_string().contains("nothing to show"), "{error}");
    }

    #[test]
    fn a_number_that_is_not_finite_is_refused() {
        let glance = GlanceDescriptor::new("Line")
            .headline(Headline::new("1"))
            .series([1.0, f64::NAN]);
        assert_eq!(
            glance.check().errors,
            ["series: must be an array of numbers"]
        );
    }

    #[test]
    fn now_is_a_valid_time() {
        let glance = GlanceDescriptor::new("Now")
            .headline(Headline::new("1"))
            .as_of_now();
        assert!(glance.check().is_ok(), "{:?}", glance.as_of);
    }

    #[test]
    fn text_round_trips() {
        let glance = GlanceDescriptor::new("Round trip")
            .status(GlanceStatus::Watch)
            .ttl_seconds(60)
            .gauge(Gauge::new(0.5).label("50%"))
            .headline(
                Headline::new("7").delta(
                    Delta::new("+2")
                        .direction(Direction::Up)
                        .sentiment(Sentiment::Bad),
                ),
            )
            .row(GlanceRow::new("a").status(GlanceStatus::Problem));
        let text = glance.to_text().unwrap();
        assert_eq!(GlanceDescriptor::from_text(&text).unwrap(), glance);
    }

    #[test]
    fn whole_floats_are_read_as_whole_numbers() {
        let glance = GlanceDescriptor::from_text(
            r#"{"v":1.0,"title":"t","ttlSeconds":900.0,"headline":{"value":"1"}}"#,
        )
        .unwrap();
        assert_eq!((glance.v, glance.ttl_seconds), (1, Some(900)));
    }

    #[test]
    fn from_text_refuses_what_the_contract_refuses() {
        let error = GlanceDescriptor::from_text(r#"{"v":1,"title":"t","rows":[]}"#).unwrap_err();
        assert!(error.to_string().contains("nothing to show"), "{error}");
    }
}
