// pmcp visual-scenario layout checks (plan 130-27, G-130-R3-04).
//
// A list of function declarations with one entry point,
// pmcpLayout(scopeCss, spec). The Chrome driver evaluates it in the LIVE
// widget document inside an arrow function, as
// `(() => { <this file> return pmcpLayout(scopeCss, spec); })()`, so it
// defines no globals. Each check is its own top-level function, so each is
// measured on its own by the complexity gate.
//
// READ-ONLY by contract (T-130-108): it reads geometry
// (getBoundingClientRect, client and scroll sizes) and computed styles, and
// never writes to the document, an element, its styles, the scroll position
// or the keyboard selection. A detached Range is created to measure a first
// line box; a Range is not part of the document.
//
// Every string it returns goes through clean(): control and bidi-override
// characters removed, at most TEXT_CAP characters (T-130-109). At most
// MAX_FINDINGS findings are returned; `count` is how many were found and
// `truncated` says whether some were left out.
//
// pmcpLayout arguments:
// - scopeCss: a CSS selector for the scope element, or null for the whole
//   document. The executor has already checked that it matches exactly once;
//   when it matches nothing here the function returns null.
// - spec: { checks: [ { check: 'root_overflow' } | { check: 'interactive_visible' }
//   | { check: 'tap_targets', min_tap_px } | { check: 'clamp', css, max_lines }
//   | { check: 'accessible_names' } ] }. Thresholds come only from the spec;
//   no check has a numeric default.
//
// Returns { width, height, count, findings: [{check, element, detail,
// measured, limit}], truncated }, where width and height are the frame's
// innerWidth and innerHeight and measured and limit are numbers (CSS pixels
// or lines). Whole-pixel rounding: a part counts once at least 1 CSS pixel is
// cut off.
const MAX_FINDINGS = 50;
const MAX_OVERFLOW_ELEMENTS = 10;
const TEXT_CAP = 120;
const DESCRIBE_TEXT = 40;
// The interactive elements, as one selector list (the plan's definition).
const INTERACTIVE = [
  'a[href]',
  'button',
  'input:not([type="hidden" i])',
  'select',
  'textarea',
  'summary',
  '[contenteditable]:not([contenteditable="false" i])',
  '[tabindex]:not([tabindex="-1"])',
  '[role="button"]',
  '[role="link"]',
  '[role="checkbox"]',
  '[role="radio"]',
  '[role="switch"]',
  '[role="tab"]',
  '[role="menuitem"]',
  '[role="option"]',
  '[role="textbox"]',
].join(', ');
const SCROLLS = ['auto', 'scroll'];
const CLIPS = ['hidden', 'clip'];

// C0, DEL, C1, and the bidi embedding, override and isolate controls.
const UNSAFE = /[\u0000-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;

function clean(s) {
  return String(s == null ? '' : s).replace(UNSAFE, '').slice(0, TEXT_CAP);
}

function squash(s) {
  return String(s == null ? '' : s).replace(/\s+/g, ' ').trim();
}

function describe(el) {
  let tag = el.tagName ? el.tagName.toLowerCase() : 'node';
  const testid = el.getAttribute && el.getAttribute('data-testid');
  if (testid) tag += `[data-testid="${testid}"]`;
  else if (el.id) tag += `#${el.id}`;
  // innerText leaves out script and style text and hidden elements.
  const shown = el.innerText;
  const text = squash(typeof shown === 'string' ? shown : el.textContent).slice(0, DESCRIBE_TEXT);
  return clean(text ? `${tag} "${text}"` : tag);
}

function px(n) {
  return Math.round(Number(n) || 0);
}

function rendered(el) {
  if (el.getClientRects().length === 0) return false;
  const s = getComputedStyle(el);
  if (s.visibility === 'hidden' || s.visibility === 'collapse') return false;
  const r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
}

// The elements of `scope` (the scope itself included) matching `css`.
function within(scope, css) {
  const found = Array.from(scope.querySelectorAll(css));
  if (scope !== document.documentElement && scope.matches(css)) found.unshift(scope);
  return found;
}

// The rendered interactive elements of `scope`.
function interactive(scope) {
  return within(scope, INTERACTIVE).filter(rendered);
}

// The padding box of `el` in viewport coordinates.
function paddingBox(el) {
  const r = el.getBoundingClientRect();
  const left = r.left + el.clientLeft;
  const top = r.top + el.clientTop;
  return { left, top, right: left + el.clientWidth, bottom: top + el.clientHeight };
}

// The box everything is measured against: the viewport for the document,
// else the scope's padding box.
function scopeBox(scope) {
  const docEl = document.documentElement;
  if (scope === docEl) return { left: 0, top: 0, right: docEl.clientWidth, bottom: docEl.clientHeight };
  return paddingBox(scope);
}

// The ancestors of `el` below the document element, nearest first.
function ancestors(el) {
  const out = [];
  for (let a = el.parentElement; a && a !== document.documentElement; a = a.parentElement) out.push(a);
  return out;
}

// True when some ancestor of `el` below `stop` has a horizontal overflow
// other than visible (a scroller or a clip): its content does not overflow
// the scope.
function insideHorizontalBox(el, stop) {
  const docEl = document.documentElement;
  for (let a = el.parentElement; a && a !== stop && a !== docEl; a = a.parentElement) {
    if (getComputedStyle(a).overflowX !== 'visible') return true;
  }
  return false;
}

function finding(check, el, detail, measured, limit) {
  return { check, element: describe(el), detail: clean(detail), measured, limit };
}

// [left, right] of `el` from the content-box origin of `scope`, whose box
// and scroll offset are `box` and `scrolled`.
function span(el, box, scrolled) {
  const r = el.getBoundingClientRect();
  const left = r.left - box.left + scrolled;
  return { left, right: left + r.width, empty: r.width === 0 && r.height === 0 };
}

// The outermost elements of `scope` crossing its left or right edge outside
// any scroller or clip, at most MAX_OVERFLOW_ELEMENTS.
function crossingElements(scope, box, scrolled) {
  const width = scope.clientWidth;
  const crossing = [];
  for (const el of scope.querySelectorAll('*')) {
    if (crossing.length >= MAX_OVERFLOW_ELEMENTS) break;
    if (crossing.some((c) => c.contains(el)) || insideHorizontalBox(el, scope)) continue;
    const at = span(el, box, scrolled);
    if (!at.empty && Math.max(px(at.right - width), px(-at.left)) >= 1) crossing.push(el);
  }
  return crossing;
}

// root_overflow: the scope is wider than its box (scrollWidth >
// clientWidth). The outermost elements that cross its left or right edge,
// outside any scroller or clip, are listed (up to MAX_OVERFLOW_ELEMENTS);
// when none is found the scope itself is the finding. Edges are measured in
// the scope's content coordinates (its scroll offset added back), so a
// scrolled document or scope reports the same elements as an unscrolled one.
function rootOverflow(scope) {
  const over = scope.scrollWidth - scope.clientWidth;
  if (over < 1) return [];
  const box = scopeBox(scope);
  const scrolled = scope === document.documentElement ? window.scrollX : scope.scrollLeft;
  const width = scope.clientWidth;
  const crossing = crossingElements(scope, box, scrolled);
  if (crossing.length === 0) {
    return [finding('root_overflow', scope, `content is ${over} px wider than its box`, scope.scrollWidth, width)];
  }
  return crossing.map((el) => {
    const at = span(el, box, scrolled);
    const reach = px(Math.max(at.right, width - at.left));
    return finding('root_overflow', el, `reaches ${reach} px across a ${width} px box`, reach, width);
  });
}

// How many CSS pixels of `r` lie outside `box` on one axis.
function cutX(r, box) {
  return Math.max(0, box.left - r.left) + Math.max(0, r.right - box.right);
}

function cutY(r, box) {
  return Math.max(0, box.top - r.top) + Math.max(0, r.bottom - box.bottom);
}

// The first ancestor that clips `el` (overflow hidden or clip on an axis),
// per axis, stopping an axis at its first scroller (auto or scroll).
// Returns {cut, by, scrolls}: `by` is null when nothing clips, and `scrolls`
// says whether a horizontal scroller was met.
function clipOf(el, r) {
  const open = { x: true, y: true, scrolls: false };
  for (const a of ancestors(el)) {
    const s = getComputedStyle(a);
    const box = paddingBox(a);
    if (open.x && SCROLLS.includes(s.overflowX)) Object.assign(open, { x: false, scrolls: true });
    if (open.y && SCROLLS.includes(s.overflowY)) open.y = false;
    const cx = open.x && CLIPS.includes(s.overflowX) ? px(cutX(r, box)) : 0;
    const cy = open.y && CLIPS.includes(s.overflowY) ? px(cutY(r, box)) : 0;
    if (cx >= 1 || cy >= 1) return { cut: Math.max(cx, cy), by: a, scrolls: open.scrolls };
    if (!open.x && !open.y) break;
  }
  return { cut: 0, by: null, scrolls: open.scrolls };
}

// The interactive_visible finding for one element, or null.
function visibilityFinding(el) {
  const r = el.getBoundingClientRect();
  const clip = clipOf(el, r);
  if (clip.by) {
    return finding('interactive_visible', el, `${clip.cut} px cut off by ${describe(clip.by)}`, clip.cut, 0);
  }
  if (clip.scrolls) return null;
  const frameRight = document.documentElement.clientWidth;
  const left = r.left + window.scrollX;
  const right = r.right + window.scrollX;
  const off = px(Math.max(0, -left) + Math.max(0, right - frameRight));
  if (off < 1) return null;
  return finding('interactive_visible', el, `${off} px outside the ${frameRight} px frame`, off, 0);
}

// interactive_visible: a rendered interactive element that is clipped by
// an ancestor whose overflow is hidden or clip, or that lies (partly) left
// or right of the frame outside any horizontal scroller.
function interactiveVisible(scope) {
  return interactive(scope).map(visibilityFinding).filter(Boolean);
}

// tap_targets: a rendered interactive element whose smaller side is below
// the step's min_tap_px.
function tapTargets(scope, min) {
  const out = [];
  for (const el of interactive(scope)) {
    const r = el.getBoundingClientRect();
    const side = px(Math.min(r.width, r.height));
    if (side < min) {
      out.push(finding('tap_targets', el, `${px(r.width)}x${px(r.height)} px is below ${min} px`, side, min));
    }
  }
  return out;
}

// The height of the first line box of the first non-blank text node of
// `el`, or 0. A detached Range is not part of the document.
function firstLineBox(el) {
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT, {
    acceptNode: (t) => (t.nodeValue.trim() ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP),
  });
  const text = walker.nextNode();
  if (!text) return 0;
  const range = document.createRange();
  range.selectNodeContents(text);
  const first = range.getClientRects()[0];
  return first && first.height > 0 ? first.height : 0;
}

// The height of one line of `el`: a numeric computed line-height as is;
// `normal` measured from its first line box, else 1.2 times its font size.
function lineHeight(el, s) {
  const n = parseFloat(s.lineHeight);
  if (Number.isFinite(n) && n > 0) return n;
  const measured = firstLineBox(el);
  if (measured > 0) return measured;
  const size = parseFloat(s.fontSize);
  return Number.isFinite(size) && size > 0 ? size * 1.2 : 0;
}

// The clamp finding for one element, or null.
function clampFinding(el, maxLines) {
  const s = getComputedStyle(el);
  const line = lineHeight(el, s);
  if (!(line > 0)) return null;
  const frame = ['paddingTop', 'paddingBottom', 'borderTopWidth', 'borderBottomWidth']
    .reduce((sum, k) => sum + (parseFloat(s[k]) || 0), 0);
  const content = el.getBoundingClientRect().height - frame;
  if (content <= maxLines * line + 1) return null;
  const lines = Math.round((content / line) * 100) / 100;
  return finding('clamp', el, `${lines} lines of ${px(line)} px; at most ${maxLines}`, lines, maxLines);
}

// clamp: an element of the named target taller than max_lines line boxes
// (content height above max_lines line heights by more than 1 px).
function clamp(scope, css, maxLines) {
  let targets;
  try {
    targets = Array.from(document.querySelectorAll(css));
  } catch (e) {
    return [];
  }
  return targets
    .filter((el) => (scope === el || scope.contains(el)) && rendered(el))
    .map((el) => clampFinding(el, maxLines))
    .filter(Boolean);
}

// The text of the elements an aria-labelledby names.
function labelledBy(el) {
  const ids = squash(el.getAttribute('aria-labelledby')).split(' ').filter(Boolean);
  return ids.map((id) => {
    const ref = document.getElementById(id);
    return ref ? squash(ref.textContent) : '';
  }).join(' ');
}

// An approximation of the accessible-name computation: aria-labelledby,
// aria-label, associated labels, the value (or default label) of a
// submit/button/reset input, text content, a contained image's alt, title,
// and a placeholder.
function accessibleName(el) {
  const tag = el.tagName.toLowerCase();
  const type = (el.getAttribute('type') || '').toLowerCase();
  const isInput = tag === 'input';
  const candidates = [
    () => (el.hasAttribute('aria-labelledby') ? labelledBy(el) : ''),
    () => squash(el.getAttribute('aria-label')),
    () => (el.labels ? Array.from(el.labels).map((l) => squash(l.textContent)).join(' ') : ''),
    () => (isInput && ['submit', 'button', 'reset'].includes(type) ? squash(el.value) : ''),
    () => (isInput && ['submit', 'reset'].includes(type) ? type : ''),
    () => (isInput || tag === 'select' || tag === 'textarea' ? '' : squash(el.textContent)),
    () => {
      const img = el.querySelector('img[alt]');
      return img ? squash(img.getAttribute('alt')) : '';
    },
    () => squash(el.getAttribute('title')),
    () => squash(el.getAttribute('placeholder')),
  ];
  for (const get of candidates) {
    const name = get();
    if (name) return name;
  }
  return '';
}

// accessible_names: a rendered interactive element with no accessible name.
function accessibleNames(scope) {
  return interactive(scope)
    .filter((el) => !accessibleName(el))
    .map((el) => finding('accessible_names', el, 'has no accessible name', 0, 1));
}

// The findings of one check of the spec over `scope`.
function runCheck(scope, check) {
  switch (check && check.check) {
    case 'root_overflow': return rootOverflow(scope);
    case 'interactive_visible': return interactiveVisible(scope);
    case 'tap_targets': return tapTargets(scope, Number(check.min_tap_px));
    case 'clamp': return clamp(scope, String(check.css), Number(check.max_lines));
    case 'accessible_names': return accessibleNames(scope);
    default: return [finding('unknown', scope, `unknown check ${clean(check && check.check)}`, 0, 0)];
  }
}

// The entry point: every check of `spec` over the scope `scopeCss` names (the
// whole document when null), or null when it names nothing.
function pmcpLayout(scopeCss, spec) {
  const scope = scopeCss === null ? document.documentElement : document.querySelector(scopeCss);
  if (!scope) return null;
  const checks = spec && Array.isArray(spec.checks) ? spec.checks : [];
  const all = checks.flatMap((check) => runCheck(scope, check));
  return {
    width: window.innerWidth,
    height: window.innerHeight,
    count: all.length,
    findings: all.slice(0, MAX_FINDINGS),
    truncated: all.length > MAX_FINDINGS,
  };
}
