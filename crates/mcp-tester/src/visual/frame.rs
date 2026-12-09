//! Page and widget-frame primitives over CDP (D-01).
//!
//! The widget is reached through its frame's execution context, never through
//! `iframe.contentDocument`, so the same code works when the frame is
//! sandboxed. Every value interpolated into evaluated JavaScript is
//! JSON-encoded by the caller with `serde_json::to_string`.

use std::time::{Duration, Instant};

use anyhow::anyhow;
use chromiumoxide::cdp::js_protocol::runtime::{EvaluateParams, ExecutionContextId};
use chromiumoxide::layout::Point;
use chromiumoxide::Page;
use serde_json::Value;

use crate::visual_core::{SelectorError, SelectorErrorKind};

/// How often waits poll the page.
pub const POLL: Duration = Duration::from_millis(40);

/// Wrap an expression so that `undefined` comes back as `null`.
fn wrap(js: &str) -> String {
    format!("(() => {{ const v = ({js}); return v === undefined ? null : v; }})()")
}

/// Evaluate `js` (an expression) in `ctx`, or in the top page when `ctx` is
/// `None`, awaiting a returned promise.
async fn evaluate(page: &Page, ctx: Option<ExecutionContextId>, js: &str) -> anyhow::Result<Value> {
    let mut params = EvaluateParams::builder()
        .expression(wrap(js))
        .return_by_value(true)
        .await_promise(true);
    if let Some(ctx) = ctx {
        params = params.context_id(ctx);
    }
    let params = params
        .build()
        .map_err(|e| anyhow!("evaluate parameters: {e}"))?;
    let result = page.evaluate(params).await?;
    Ok(result.into_value::<Value>().unwrap_or(Value::Null))
}

/// Evaluate an expression in the host (top) page.
pub async fn eval_host(page: &Page, js: &str) -> anyhow::Result<Value> {
    evaluate(page, None, js).await
}

/// Evaluate an expression in the execution context `ctx` (a frame).
pub async fn eval_in(page: &Page, ctx: ExecutionContextId, js: &str) -> anyhow::Result<Value> {
    evaluate(page, Some(ctx), js).await
}

/// The execution contexts of every frame except the main one.
pub async fn child_contexts(page: &Page) -> anyhow::Result<Vec<ExecutionContextId>> {
    let main = page.mainframe().await?;
    let mut out = Vec::new();
    for frame in page.frames().await? {
        if Some(&frame) == main.as_ref() {
            continue;
        }
        if let Ok(Some(ctx)) = page.frame_execution_context(frame).await {
            out.push(ctx);
        }
    }
    Ok(out)
}

/// Mark every current child document stale, so that a wait for the next
/// widget document cannot return the one about to be replaced.
pub async fn mark_widgets_stale(page: &Page) {
    if let Ok(contexts) = child_contexts(page).await {
        for ctx in contexts {
            let _ = eval_in(page, ctx, "(window.__pmcpStale = true)").await;
        }
    }
}

/// The JS probe counting `css` matches in a live (not stale) document:
/// `null` when stale, `-1` when the browser rejects the CSS.
fn ready_probe(css: &str) -> anyhow::Result<String> {
    let sel = serde_json::to_string(css)?;
    Ok(format!(
        "(() => {{ if (window.__pmcpStale) return null; \
         try {{ return document.querySelectorAll({sel}).length; }} catch (e) {{ return -1; }} }})()"
    ))
}

/// What one pass over the child frames found.
enum ReadyScan {
    /// The context whose live document has exactly one match
    Found(ExecutionContextId),
    /// The browser rejected the CSS
    Syntax,
    /// The largest match count seen in a live document
    Seen(usize),
}

async fn scan_ready(page: &Page, probe: &str) -> anyhow::Result<ReadyScan> {
    let mut best = 0usize;
    for ctx in child_contexts(page).await? {
        let Ok(Value::Number(n)) = eval_in(page, ctx, probe).await else {
            continue;
        };
        match n.as_i64() {
            Some(1) => return Ok(ReadyScan::Found(ctx)),
            Some(-1) => return Ok(ReadyScan::Syntax),
            Some(k) if k > 1 => best = best.max(usize::try_from(k).unwrap_or(usize::MAX)),
            _ => {},
        }
    }
    Ok(ReadyScan::Seen(best))
}

/// Wait until exactly one element matches `ready_css` in a live (not stale)
/// widget document and return that document's execution context.
///
/// When the timeout ends, fails with a [`SelectorError`] of kind `NotFound`
/// or `Ambiguous(n)`; a CSS string the browser rejects fails at once with
/// kind `Syntax`. The name is left empty for the executor to fill in.
pub async fn widget_context(
    page: &Page,
    ready_css: &str,
    timeout: Duration,
) -> anyhow::Result<ExecutionContextId> {
    let probe = ready_probe(ready_css)?;
    let deadline = Instant::now() + timeout;
    loop {
        let seen = match scan_ready(page, &probe).await? {
            ReadyScan::Found(ctx) => return Ok(ctx),
            ReadyScan::Syntax => {
                return Err(SelectorError::new("", ready_css, SelectorErrorKind::Syntax).into())
            },
            ReadyScan::Seen(n) => n,
        };
        if Instant::now() >= deadline {
            let kind = if seen > 1 {
                SelectorErrorKind::Ambiguous(seen)
            } else {
                SelectorErrorKind::NotFound
            };
            return Err(SelectorError::new("", ready_css, kind).into());
        }
        tokio::time::sleep(POLL).await;
    }
}

/// A trusted mouse click (CDP `Input.dispatchMouseEvent`) at `point` in
/// top-page coordinates.
pub async fn click_at(page: &Page, point: Point) -> anyhow::Result<()> {
    page.click(point).await?;
    Ok(())
}

/// Parse `{x, y}` from an evaluation result.
pub fn point_of(v: &Value) -> Option<Point> {
    Some(Point {
        x: v.get("x")?.as_f64()?,
        y: v.get("y")?.as_f64()?,
    })
}

/// Scroll the host element found by `finder_js` (an expression yielding an
/// element or null) into view and return its centre.
pub async fn host_center(page: &Page, finder_js: &str) -> anyhow::Result<Option<Point>> {
    let v = eval_host(
        page,
        &format!(
            "(() => {{ const el = ({finder_js}); if (!el) return null; \
             el.scrollIntoView({{block: 'center'}}); const r = el.getBoundingClientRect(); \
             return {{x: r.left + r.width / 2, y: r.top + r.height / 2}}; }})()"
        ),
    )
    .await?;
    Ok(point_of(&v))
}

/// Poll a host expression until it is truthy; `None` when the timeout ends.
pub async fn wait_host(page: &Page, js: &str, timeout: Duration) -> Option<Value> {
    let deadline = Instant::now() + timeout;
    loop {
        let v = eval_host(page, js).await.unwrap_or(Value::Null);
        if truthy(&v) {
            return Some(v);
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(POLL).await;
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
