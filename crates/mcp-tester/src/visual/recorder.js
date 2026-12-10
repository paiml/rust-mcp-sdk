// pmcp visual-scenario state recorder (plan 130-06; spike 020's observer half).
//
// Installed with CDP Page.addScriptToEvaluateOnNewDocument, so it runs at
// document start in every child frame (the widget), before the widget's own
// scripts. States are RECORDED, never polled (D-04).
//
// Lossless by construction:
// - the observer has no attribute filter, so any attribute a scenario names
//   is observed;
// - each record's oldValue is the value before THAT change, so the history of
//   one (element, attribute) pair is: the first record's oldValue (the initial
//   value), each later record's oldValue (the value the previous change
//   produced), and, once per batch, the live value closing the chain. Two or
//   more changes in one tick are therefore all kept. Consecutive duplicates
//   are dropped.
// - each pair keeps at most CAP values, so a hostile widget cannot grow the
//   store without bound; past the cap only the live value is appended on read.
//
// The code sits in a guarded block rather than an IIFE: every helper is a
// block-scoped `const`, so nothing leaks into the widget's global scope and
// each helper stays a small function of its own.
if (window !== window.top && !window.__pmcpStates) {
  const CAP = 1000;
  const store = new Map(); // Element -> Map(attribute -> values[])

  const historyOf = (el, attr) => {
    if (!store.has(el)) store.set(el, new Map());
    const attrs = store.get(el);
    if (!attrs.has(attr)) attrs.set(attr, []);
    return attrs.get(attr);
  };

  const append = (values, value) => {
    const last = values.length > 0 ? values[values.length - 1] : undefined;
    if (last === value || values.length >= CAP) return;
    values.push(value);
  };

  const record = (records) => {
    const touched = new Map(); // values[] -> [element, attribute]
    for (const r of records) {
      if (r.type !== 'attributes') continue;
      const values = historyOf(r.target, r.attributeName);
      append(values, r.oldValue);
      touched.set(values, [r.target, r.attributeName]);
    }
    touched.forEach(([el, attr], values) => append(values, el.getAttribute(attr)));
  };

  const observer = new MutationObserver(record);
  observer.observe(document, {
    subtree: true,
    attributes: true,
    attributeOldValue: true,
    childList: true,
    characterData: true,
  });

  const flush = () => {
    const pending = observer.takeRecords();
    if (pending.length > 0) record(pending);
  };

  const withLive = (values, el, attr) => {
    const out = values.slice();
    const live = el.getAttribute(attr);
    if (out.length === 0 || out[out.length - 1] !== live) out.push(live);
    return out;
  };

  const describe = (el) => ({
    tag: el.tagName.toLowerCase(),
    testid: el.getAttribute('data-testid'),
    id: el.id || null,
  });

  // Every value `attr` took on the element matching `css`: the initial value
  // first, the current value last. null when nothing matches.
  window.__pmcpStates = (css, attr) => {
    flush();
    const el = document.querySelector(css);
    if (!el) return null;
    const attrs = store.get(el);
    return withLive((attrs && attrs.get(attr)) || [], el, attr);
  };

  const entriesOf = (el, attrs) =>
    Array.from(attrs, ([attr, values]) => ({ element: describe(el), attr, values: withLive(values, el, attr) }));

  // The whole store, or only the element matching `css`.
  window.__pmcpStateStore = (css) => {
    flush();
    const only = css ? document.querySelector(css) : null;
    if (css && !only) return [];
    const out = [];
    store.forEach((attrs, el) => {
      if (!only || el === only) out.push(...entriesOf(el, attrs));
    });
    return out;
  };
}
