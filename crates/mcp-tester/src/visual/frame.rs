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

use crate::visual_core::{
    settle_decision, BridgeLogSlice, SelectorError, SelectorErrorKind, SettleState, TapPoint,
    SETTLE_QUIET_MS,
};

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

/// Clear the stale mark in every child document: after a host call that
/// loaded no new document, the previous widget is the current one again.
pub async fn unmark_widgets_stale(page: &Page) {
    if let Ok(contexts) = child_contexts(page).await {
        for ctx in contexts {
            let _ = eval_in(page, ctx, "(window.__pmcpStale = false)").await;
        }
    }
}

/// What the host has done: tool runs finished and widget documents loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostProgress {
    /// `automation.hostCallsDone()`: host tool runs finished
    pub calls_done: u64,
    /// `automation.epoch()`: widget documents loaded
    pub epoch: u64,
}

const NO_HOST_CALLS_DONE: &str =
    "the host page's automation API has no hostCallsDone(); mcp-preview 0.4.0 or later is required";

/// Read [`HostProgress`] from the host page.
pub async fn host_progress(page: &Page) -> anyhow::Result<HostProgress> {
    let v = eval_host(
        page,
        "(() => { const a = window.previewRuntime && window.previewRuntime.automation; \
         if (!a) return null; \
         return {calls: typeof a.hostCallsDone === 'function' ? a.hostCallsDone() : null, \
                 epoch: a.epoch()}; })()",
    )
    .await?;
    if v.is_null() {
        return Err(anyhow!(NO_AUTOMATION));
    }
    let calls_done = v["calls"]
        .as_u64()
        .ok_or_else(|| anyhow!(NO_HOST_CALLS_DONE))?;
    Ok(HostProgress {
        calls_done,
        epoch: v["epoch"].as_u64().unwrap_or(0),
    })
}

/// Wait until the host has finished a tool run begun after `before`
/// (`hostCallsDone()` greater than `before`), and return its progress then.
pub async fn wait_host_call_done(
    page: &Page,
    before: u64,
    timeout: Duration,
) -> anyhow::Result<HostProgress> {
    let deadline = Instant::now() + timeout;
    loop {
        let progress = host_progress(page).await?;
        if progress.calls_done > before {
            return Ok(progress);
        }
        if Instant::now() >= deadline {
            return Err(anyhow!(
                "preview host did not finish running the tool within {} ms",
                timeout.as_millis()
            ));
        }
        tokio::time::sleep(POLL).await;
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

/// True in a widget document that is not stale and carries the recorder.
const LIVE_PROBE: &str = "!window.__pmcpStale && typeof window.__pmcpStates === 'function'";

/// True when `ctx` is a live widget document: not stale and recorded. An
/// evaluation error (a destroyed context, say) is false.
pub async fn context_is_live(page: &Page, ctx: ExecutionContextId) -> bool {
    matches!(eval_in(page, ctx, LIVE_PROBE).await, Ok(Value::Bool(true)))
}

/// The first child document that is not stale: the current widget document.
pub async fn live_context(page: &Page) -> anyhow::Result<Option<ExecutionContextId>> {
    for ctx in child_contexts(page).await? {
        if context_is_live(page, ctx).await {
            return Ok(Some(ctx));
        }
    }
    Ok(None)
}

/// Poll [`live_context`] until a live widget document exists; `None` when
/// the timeout ends without one.
pub async fn wait_live_context(
    page: &Page,
    timeout: Duration,
) -> anyhow::Result<Option<ExecutionContextId>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(ctx) = live_context(page).await? {
            return Ok(Some(ctx));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Tap the first element matching `css` in the widget context `ctx` with a
/// trusted CDP mouse click.
///
/// The element is scrolled into view and its centre taken in the widget's
/// coordinates; the iframe's rect plus its client border (`clientLeft`,
/// `clientTop`) in the host page translates that to top-page coordinates.
/// Returns the point in widget-frame coordinates.
pub async fn tap_in_widget(
    page: &Page,
    ctx: ExecutionContextId,
    css: &str,
) -> anyhow::Result<TapPoint> {
    let sel = serde_json::to_string(css)?;
    let inner = eval_in(
        page,
        ctx,
        &format!(
            "(() => {{ const el = document.querySelector({sel}); if (!el) return null; \
             el.scrollIntoView({{block: 'center'}}); const r = el.getBoundingClientRect(); \
             return {{x: r.left + r.width / 2, y: r.top + r.height / 2}}; }})()"
        ),
    )
    .await?;
    let inner =
        point_of(&inner).ok_or_else(|| anyhow!("no element matches {css} in the widget"))?;
    let origin = eval_host(
        page,
        "(() => { const f = document.getElementById('widget-frame'); if (!f) return null; \
         const r = f.getBoundingClientRect(); return {x: r.left + f.clientLeft, y: r.top + f.clientTop}; })()",
    )
    .await?;
    let origin = point_of(&origin).ok_or_else(|| anyhow!("the host page has no #widget-frame"))?;
    click_at(
        page,
        Point {
            x: origin.x + inner.x,
            y: origin.y + inner.y,
        },
    )
    .await?;
    Ok(TapPoint {
        x: inner.x,
        y: inner.y,
    })
}

/// Every value `attr` took on the element matching `css`, from the recorder:
/// the initial value first, the current value last.
pub async fn attr_history(
    page: &Page,
    ctx: ExecutionContextId,
    css: &str,
    attr: &str,
) -> anyhow::Result<Vec<Value>> {
    let sel = serde_json::to_string(css)?;
    let name = serde_json::to_string(attr)?;
    let v = eval_in(
        page,
        ctx,
        &format!(
            "(typeof window.__pmcpStates === 'function' ? window.__pmcpStates({sel}, {name}) : undefined)"
        ),
    )
    .await?;
    match v {
        Value::Array(values) => Ok(values),
        Value::Null => Err(anyhow!(
            "no element matches {css}, or the state recorder is not installed in the widget"
        )),
        other => Err(anyhow!("state history of {css} returned {other}")),
    }
}

/// The host automation log's position: the last `seq` and the page clock.
#[derive(Debug, Clone, Copy)]
pub struct Mark {
    /// `automation.lastSeq()`
    pub seq: u64,
    /// `automation.now()`
    pub now: u64,
}

const NO_AUTOMATION: &str = "the host page has no window.previewRuntime.automation";

/// Read the host log position before an action.
pub async fn mark(page: &Page) -> anyhow::Result<Mark> {
    let v = eval_host(
        page,
        "(() => { const a = window.previewRuntime && window.previewRuntime.automation; \
         return a ? {seq: a.lastSeq(), now: a.now()} : null; })()",
    )
    .await?;
    match (v["seq"].as_u64(), v["now"].as_u64()) {
        (Some(seq), Some(now)) => Ok(Mark { seq, now }),
        _ => Err(anyhow!(NO_AUTOMATION)),
    }
}

/// `automation.since(seq)`: the shared log slice after `seq`.
pub async fn log_since(page: &Page, seq: u64) -> anyhow::Result<BridgeLogSlice> {
    let v = eval_host(
        page,
        &format!(
            "(() => {{ const a = window.previewRuntime && window.previewRuntime.automation; \
             return a ? a.since({seq}) : null; }})()"
        ),
    )
    .await?;
    if v.is_null() {
        return Err(anyhow!(NO_AUTOMATION));
    }
    Ok(serde_json::from_value(v)?)
}

/// One settle poll: the slice after `seq`, the current epoch and the clock.
/// It reads `entries` (no message bodies): the settle decision looks only at
/// kind, id, method and timing, and the poll runs every 40 ms.
async fn settle_poll(page: &Page, seq: u64) -> anyhow::Result<(BridgeLogSlice, u64, u64)> {
    let mut v = eval_host(
        page,
        &format!(
            "(() => {{ const a = window.previewRuntime && window.previewRuntime.automation; \
             return a ? {{slice: a.entries({seq}), epoch: a.epoch(), now: a.now()}} : null; }})()"
        ),
    )
    .await?;
    if v.is_null() {
        return Err(anyhow!(NO_AUTOMATION));
    }
    let slice: BridgeLogSlice = serde_json::from_value(v["slice"].take())?;
    let epoch = v["epoch"].as_u64().unwrap_or(0);
    let now = v["now"].as_u64().unwrap_or(0);
    Ok((slice, epoch, now))
}

/// Wait until the action taken at `before` has settled (D-04): every widget
/// request in the current epoch is answered and the bridge has been quiet for
/// [`SETTLE_QUIET_MS`] since the action.
///
/// Polls `automation.entries(before.seq)` every 40 ms and decides with
/// [`settle_decision`]. A truncated log fails at once; otherwise the wait
/// fails after `timeout`, naming the unanswered methods.
pub async fn settle(page: &Page, before: Mark, timeout: Duration) -> anyhow::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut pending: Vec<String> = Vec::new();
    loop {
        let (slice, epoch, now) = settle_poll(page, before.seq).await?;
        match settle_decision(&slice, epoch, before.now, now, SETTLE_QUIET_MS) {
            SettleState::Settled => return Ok(()),
            SettleState::Truncated { dropped } => {
                return Err(anyhow!("bridge log truncated ({dropped} entries)"))
            },
            SettleState::Pending(methods) => pending = methods,
            SettleState::NotQuiet => pending.clear(),
        }
        if Instant::now() >= deadline {
            return Err(anyhow!(
                "bridge did not settle within {} ms; unanswered widget requests: {pending:?}",
                timeout.as_millis()
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}
