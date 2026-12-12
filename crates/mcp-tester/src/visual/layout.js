// pmcp visual-scenario layout checks (plan 130-27, G-130-R3-04).
//
// One function expression, evaluated in the LIVE widget document by the
// Chrome driver as `(<this file>)(scopeCss, spec)`. It defines no globals.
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
// Arguments:
// - scopeCss: a CSS selector for the scope element, or null for the whole
//   document. The executor has already checked that it matches exactly once;
//   when it matches nothing here the function returns null.
// - spec: { checks: [ { check: 'root_overflow' } ] }. Thresholds come only
//   from the spec; no check has a numeric default.
//
// Returns { width, height, count, findings: [{check, element, detail,
// measured, limit}], truncated }, where width and height are the frame's
// innerWidth and innerHeight and measured and limit are numbers (CSS pixels
// or lines). Whole-pixel rounding: a part counts once at least 1 CSS pixel is
// cut off.
(scopeCss, spec) => {
  const MAX_FINDINGS = 50;
  const MAX_OVERFLOW_ELEMENTS = 10;
  const TEXT_CAP = 120;
  const DESCRIBE_TEXT = 40;

  // C0, DEL, C1, and the bidi embedding, override and isolate controls.
  const UNSAFE = /[\u0000-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;
  const clean = (s) => String(s == null ? '' : s).replace(UNSAFE, '').slice(0, TEXT_CAP);
  const squash = (s) => String(s == null ? '' : s).replace(/\s+/g, ' ').trim();

  const describe = (el) => {
    let tag = el.tagName ? el.tagName.toLowerCase() : 'node';
    const testid = el.getAttribute && el.getAttribute('data-testid');
    if (testid) tag += `[data-testid="${testid}"]`;
    else if (el.id) tag += `#${el.id}`;
    // innerText leaves out script and style text and hidden elements.
    const text = squash(typeof el.innerText === 'string' ? el.innerText : el.textContent).slice(0, DESCRIBE_TEXT);
    return clean(text ? `${tag} "${text}"` : tag);
  };

  const px = (n) => Math.round(Number(n) || 0);
  const styleOf = (el) => getComputedStyle(el);

  const scope = scopeCss === null ? document.documentElement : document.querySelector(scopeCss);
  if (!scope) return null;
  const docEl = document.documentElement;

  // The padding box of `el` in viewport coordinates.
  const paddingBox = (el) => {
    const r = el.getBoundingClientRect();
    const left = r.left + el.clientLeft;
    const top = r.top + el.clientTop;
    return { left, top, right: left + el.clientWidth, bottom: top + el.clientHeight };
  };

  // The box everything is measured against: the viewport for the document,
  // else the scope's padding box.
  const scopeBox = () => {
    if (scope === docEl) return { left: 0, top: 0, right: docEl.clientWidth, bottom: docEl.clientHeight };
    return paddingBox(scope);
  };

  // True when some ancestor of `el` below `stop` has a horizontal overflow
  // other than visible (a scroller or a clip): its content does not overflow
  // the scope.
  const insideHorizontalBox = (el, stop) => {
    for (let a = el.parentElement; a && a !== stop && a !== docEl; a = a.parentElement) {
      if (styleOf(a).overflowX !== 'visible') return true;
    }
    return false;
  };

  const finding = (check, el, detail, measured, limit) => ({
    check,
    element: describe(el),
    detail: clean(detail),
    measured,
    limit,
  });

  // root_overflow: the scope is wider than its box (scrollWidth >
  // clientWidth). The outermost elements that cross its left or right edge,
  // outside any scroller or clip, are listed (up to MAX_OVERFLOW_ELEMENTS);
  // when none is found the scope itself is the finding.
  const rootOverflow = () => {
    const over = scope.scrollWidth - scope.clientWidth;
    if (over < 1) return [];
    const box = scopeBox();
    const crossing = [];
    for (const el of scope.querySelectorAll('*')) {
      if (insideHorizontalBox(el, scope)) continue;
      if (crossing.some((c) => c.contains(el))) continue;
      const r = el.getBoundingClientRect();
      if (r.width === 0 && r.height === 0) continue;
      const past = Math.max(px(r.right - box.right), px(box.left - r.left));
      if (past >= 1) crossing.push(el);
      if (crossing.length >= MAX_OVERFLOW_ELEMENTS) break;
    }
    if (crossing.length === 0) {
      return [finding('root_overflow', scope, `content is ${over} px wider than its box`, scope.scrollWidth, scope.clientWidth)];
    }
    return crossing.map((el) => {
      const r = el.getBoundingClientRect();
      const reach = px(Math.max(r.right - box.left, box.right - r.left));
      const width = px(box.right - box.left);
      return finding('root_overflow', el, `reaches ${reach} px across a ${width} px box`, reach, width);
    });
  };

  const run = (check) => {
    switch (check && check.check) {
      case 'root_overflow': return rootOverflow();
      default: return [finding('unknown', scope, `unknown check ${clean(check && check.check)}`, 0, 0)];
    }
  };

  const all = [];
  for (const check of (spec && Array.isArray(spec.checks) ? spec.checks : [])) {
    for (const f of run(check)) all.push(f);
  }
  return {
    width: window.innerWidth,
    height: window.innerHeight,
    count: all.length,
    findings: all.slice(0, MAX_FINDINGS),
    truncated: all.length > MAX_FINDINGS,
  };
}
