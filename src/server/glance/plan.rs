//! Which slots a widget of each size shows.
//!
//! The Rust twin of `plan` in `tests/glance-conformance/reference/glance.js`.
//! The rules are part of the contract, so every phone shows the same parts of
//! the same descriptor.

use super::contract::{cut, limits};
use super::descriptor::{
    Delta, Gauge, GlanceDescriptor, GlanceRow, GlanceSize, GlanceStatus, Headline,
};
use serde::Serialize;

/// What one widget size shows of one descriptor, with over-long text cut.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct GlancePlan {
    /// The size this plan is for.
    pub size: GlanceSize,
    /// The title, cut to its limit.
    pub title: String,
    /// The overall status.
    pub status: Option<GlanceStatus>,
    /// The link for the whole widget.
    pub open: Option<String>,
    /// When the data was read. Home-screen sizes only.
    pub as_of: Option<String>,
    /// The headline, with the parts this size drops removed.
    pub headline: Option<Headline>,
    /// The gauge.
    pub gauge: Option<Gauge>,
    /// The line's points.
    pub series: Option<Vec<f64>>,
    /// The rows this size has room for.
    pub rows: Vec<GlanceRow>,
    /// One line of text under the headline.
    pub caption: Option<String>,
    /// The last line.
    pub footnote: Option<String>,
    /// The single line of the lock-screen inline size.
    pub inline: Option<String>,
    /// The number of rows, shown by the lock-screen circle when there is
    /// neither a gauge nor a headline.
    pub count: Option<usize>,
}

impl GlancePlan {
    /// The names of the parts that are shown, in the contract's order.
    pub fn shown(&self) -> Vec<&'static str> {
        let parts = [
            ("headline", self.headline.is_some()),
            ("gauge", self.gauge.is_some()),
            (
                "series",
                self.series.as_ref().is_some_and(|s| !s.is_empty()),
            ),
            ("rows", !self.rows.is_empty()),
            ("caption", self.caption.is_some()),
            ("footnote", self.footnote.is_some()),
            ("inline", self.inline.is_some()),
            ("count", self.count.is_some()),
            ("asOf", self.as_of.is_some()),
        ];
        parts
            .into_iter()
            .filter_map(|(name, shown)| shown.then_some(name))
            .collect()
    }

    /// How many images the phone downloads before it can draw this size.
    pub fn images_fetched(&self) -> usize {
        self.rows.iter().filter(|row| row.image.is_some()).count()
    }
}

fn cut_option(text: Option<&String>, max: usize) -> Option<String> {
    text.map(|text| cut(text, max))
}

fn cut_headline(headline: &Headline) -> Headline {
    let mut cut_to = Headline::new(cut(&headline.value, limits::HEADLINE_VALUE));
    cut_to.unit = cut_option(headline.unit.as_ref(), limits::UNIT);
    cut_to.label = cut_option(headline.label.as_ref(), limits::TEXT);
    cut_to.delta = headline.delta.as_ref().map(|delta| {
        let mut cut_delta = Delta::new(cut(&delta.text, limits::DELTA_TEXT));
        cut_delta.direction = delta.direction;
        cut_delta.sentiment = delta.sentiment;
        cut_delta
    });
    cut_to
}

fn cut_row(row: &GlanceRow) -> GlanceRow {
    let mut cut_to = row.clone();
    cut_to.title = cut(&row.title, limits::TEXT);
    cut_to.subtitle = cut_option(row.subtitle.as_ref(), limits::TEXT);
    cut_to.value = cut_option(row.value.as_ref(), limits::ROW_VALUE);
    cut_to
}

/// The descriptor's parts after cutting, shared by every size's rule.
struct Parts {
    headline: Option<Headline>,
    gauge: Option<Gauge>,
    series: Option<Vec<f64>>,
    rows: Vec<GlanceRow>,
}

impl Parts {
    fn first_title(&self) -> Option<String> {
        self.rows.first().map(|row| row.title.clone())
    }
}

/// Work out what a widget of `size` shows of `descriptor`.
///
/// The descriptor should already have passed
/// [`GlanceDescriptor::check`]; the plan cuts over-long text but does not
/// refuse anything.
///
/// ```
/// use pmcp::server::glance::{plan, Gauge, GlanceDescriptor, GlanceSize, Headline};
///
/// let glance = GlanceDescriptor::new("Seattle")
///     .headline(Headline::new("7°").label("Light rain"))
///     .gauge(Gauge::new(0.8).label("80%"));
///
/// // A small widget has no room for the label beside a gauge.
/// let small = plan(&glance, GlanceSize::Small);
/// assert_eq!(small.shown(), ["headline", "gauge"]);
/// assert_eq!(small.headline.unwrap().label, None);
///
/// let inline = plan(&glance, GlanceSize::LockInline);
/// assert_eq!(inline.inline.as_deref(), Some("Seattle: 7°"));
/// ```
pub fn plan(descriptor: &GlanceDescriptor, size: GlanceSize) -> GlancePlan {
    let parts = Parts {
        headline: descriptor.headline.as_ref().map(cut_headline),
        gauge: descriptor.gauge.as_ref().map(|gauge| {
            let mut cut_to = Gauge::new(gauge.value);
            cut_to.label = cut_option(gauge.label.as_ref(), limits::GAUGE_LABEL);
            cut_to
        }),
        series: descriptor.series.clone(),
        rows: descriptor.rows.iter().map(cut_row).collect(),
    };
    let mut p = GlancePlan {
        size,
        title: cut(&descriptor.title, limits::TITLE),
        status: descriptor.status,
        open: descriptor.open.clone(),
        as_of: descriptor.as_of.clone().filter(|_| size.is_home()),
        headline: None,
        gauge: None,
        series: None,
        rows: Vec::new(),
        caption: None,
        footnote: None,
        inline: None,
        count: None,
    };
    match size {
        GlanceSize::Small => small(&mut p, parts),
        GlanceSize::Medium => medium(&mut p, parts),
        GlanceSize::Large => {
            let room = if parts.series.is_some() { 5 } else { 6 };
            p.rows = parts.rows.into_iter().take(room).collect();
            p.headline = parts.headline;
            p.gauge = parts.gauge;
            p.series = parts.series;
            p.footnote = cut_option(descriptor.footnote.as_ref(), limits::TEXT);
        },
        GlanceSize::LockRectangular => lock_rectangular(&mut p, parts),
        GlanceSize::LockCircular => lock_circular(&mut p, parts),
        GlanceSize::LockInline => p.inline = Some(inline(&p.title, &parts)),
    }
    p
}

/// A ring or a line plus a number is all a small widget holds, so the label goes.
fn small(p: &mut GlancePlan, parts: Parts) {
    let first = parts.rows.first().cloned();
    let has_chart = parts.gauge.is_some() || parts.series.is_some();
    match (&parts.headline, first) {
        (None, Some(row)) if parts.gauge.is_none() => p.rows = vec![row],
        (Some(_), Some(row)) if !has_chart => p.caption = Some(row.title),
        _ => {},
    }
    p.headline = parts.headline.map(|mut headline| {
        if has_chart {
            headline.label = None;
        }
        headline
    });
    if parts.gauge.is_some() {
        p.gauge = parts.gauge;
    } else {
        p.series = parts.series;
    }
}

fn medium(p: &mut GlancePlan, parts: Parts) {
    let room = if parts.headline.is_some() || parts.gauge.is_some() {
        3
    } else {
        4
    };
    p.rows = parts.rows.into_iter().take(room).collect();
    if p.rows.is_empty() {
        p.series = parts.series;
    }
    p.headline = parts.headline;
    p.gauge = parts.gauge;
}

fn lock_rectangular(p: &mut GlancePlan, parts: Parts) {
    let first_title = parts.first_title();
    if let Some(headline) = parts.headline {
        let label = headline.label.clone().filter(|label| !label.is_empty());
        p.caption = label.or(first_title);
        p.headline = Some(headline);
    } else {
        p.caption = first_title;
        p.gauge = parts.gauge;
    }
}

fn lock_circular(p: &mut GlancePlan, parts: Parts) {
    if parts.gauge.is_some() {
        p.gauge = parts.gauge;
    } else if let Some(headline) = parts.headline {
        let mut number = Headline::new(headline.value);
        number.unit = headline.unit;
        p.headline = Some(number);
    } else {
        p.count = Some(parts.rows.len());
    }
}

fn inline(title: &str, parts: &Parts) -> String {
    let text = match &parts.headline {
        Some(headline) => {
            let unit = headline.unit.as_deref().filter(|unit| !unit.is_empty());
            let unit = unit.map(|unit| format!(" {unit}")).unwrap_or_default();
            format!("{title}: {}{unit}", headline.value)
        },
        None => format!("{title}: {}", parts.first_title().unwrap_or_default()),
    };
    cut(&text, limits::INLINE)
}
