// Glance contract v1, revision 3: the reference checker. The contract is docs/glance/contract-v1.md.
// validate() says whether a descriptor is acceptable, plan() says which parts a widget of a given
// size shows, render() draws that plan as HTML (a stand-in for the SwiftUI / Jetpack Glance renderers).
// The Rust implementation in src/server/glance/ and both phone apps must give the same answers; the
// cases in ../cases.json are generated from this file by ../generate.js.
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.Glance = api;
})(typeof self !== 'undefined' ? self : this, function () {
  'use strict';

  const LIMITS = {
    bytes: 4096, // the whole descriptor as UTF-8 JSON
    title: 28,
    headlineValue: 9,
    text: 60, // labels, row titles, subtitles, footnote
    rows: 6,
    series: 48,
    images: 4, // every image is fetched before the widget is drawn, so they are rationed
    unit: 6,
    deltaText: 10,
    gaugeLabel: 8,
    rowValue: 10,
    inline: 40,
    // The phone may add " @name" (the server's name in the user's chat app) after the prompt.
    // 240 + 40 keeps the whole message within the 280 characters tested in chat links.
    prompt: 240,
    mention: 40,
  };
  const REVISION = 3;
  const STATUS = ['ok', 'watch', 'problem', 'unknown'];
  const SENTIMENT = ['good', 'bad', 'neutral'];
  const DIRECTION = ['up', 'down', 'flat'];

  // Widget sizes. Points are an iPhone's; Android cells are close enough for a contract check.
  const FAMILIES = {
    small: { w: 170, h: 170, rows: 0, taps: 'each' },
    medium: { w: 364, h: 170, rows: 3, taps: 'each' },
    large: { w: 364, h: 382, rows: 6, taps: 'each' },
    lockRectangular: { w: 172, h: 76, rows: 0, taps: 'one', mono: true },
    lockCircular: { w: 76, h: 76, rows: 0, taps: 'one', mono: true },
    lockInline: { w: 260, h: 26, rows: 0, taps: 'one', mono: true },
  };

  const SHAPE = {
    top: ['v', 'title', 'status', 'asOf', 'ttlSeconds', 'open', 'prompt', 'headline', 'gauge', 'series', 'rows', 'footnote'],
    headline: ['value', 'unit', 'label', 'delta'],
    delta: ['text', 'direction', 'sentiment'],
    gauge: ['value', 'label'],
    row: ['title', 'subtitle', 'value', 'status', 'image', 'open'],
  };

  function isHttps(u) {
    return typeof u === 'string' && /^https:\/\/[^\s/@]+(\/|$)/.test(u);
  }

  // RFC 3339 date-time with a zone, checked field by field so that every implementation agrees
  // (Date.parse alone accepts "yesterday"-like text in some engines and day 31 in any month).
  function isTime(s) {
    const m = typeof s === 'string' && /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(\.\d{1,9})?(Z|[+-](\d{2}):(\d{2}))$/.exec(s);
    if (!m) return false;
    const [y, mo, day, h, mi, sec] = m.slice(1, 7).map(Number);
    const leap = (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0;
    const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][mo - 1];
    if (!days || day < 1 || day > days || h > 23 || mi > 59 || sec > 59) return false;
    return m[8] === 'Z' || (Number(m[9]) <= 23 && Number(m[10]) <= 59);
  }
  const isObject = (o) => !!o && typeof o === 'object' && !Array.isArray(o);
  // A word that starts with "@" would be read as an app mention by a chat app.
  const hasMention = (s) => /(^|\s)@\S/.test(s);

  function validate(d) {
    const errors = [];
    const warnings = [];
    const err = (m) => errors.push(m);
    const unknownKeys = (obj, allowed, where) =>
      Object.keys(obj).forEach((k) => allowed.includes(k) || err(`${where}: unknown key "${k}"`));
    const text = (v, max, where, required) => {
      if (v === undefined || v === null) return required && err(`${where}: required`);
      if (typeof v !== 'string') return err(`${where}: must be a string`);
      if (required && !v.trim()) return err(`${where}: empty`);
      if ([...v].length > max) warnings.push(`${where}: ${[...v].length} characters, cut to ${max}`);
    };

    if (!isObject(d)) return { ok: false, errors: ['not an object'], warnings, bytes: 0 };
    const bytes = new TextEncoder().encode(JSON.stringify(d)).length;
    if (bytes > LIMITS.bytes) err(`descriptor is ${bytes} bytes; the limit is ${LIMITS.bytes}`);
    unknownKeys(d, SHAPE.top, 'descriptor');
    if (d.v !== 1) err('v: must be 1');
    text(d.title, LIMITS.title, 'title', true);
    if (d.status !== undefined && !STATUS.includes(d.status)) err(`status: must be one of ${STATUS.join(', ')}`);
    if (d.asOf !== undefined && !isTime(d.asOf)) err('asOf: must be an RFC 3339 time with a zone');
    if (d.ttlSeconds !== undefined && !(Number.isInteger(d.ttlSeconds) && d.ttlSeconds >= 60)) err('ttlSeconds: must be an integer of at least 60');
    if (d.open !== undefined && !isHttps(d.open)) err('open: must be an https URL');
    text(d.footnote, LIMITS.text, 'footnote');
    if (d.prompt !== undefined) {
      // A cut question is worse than none, so an over-long prompt is refused, not cut.
      if (typeof d.prompt !== 'string') err('prompt: must be a string');
      else if (!d.prompt.trim()) err('prompt: empty');
      else if ([...d.prompt].length > LIMITS.prompt) err(`prompt: ${[...d.prompt].length} characters; the limit is ${LIMITS.prompt}`);
      else if (hasMention(d.prompt)) err('prompt: must not contain an @name; the phone adds it');
    }

    if (d.headline !== undefined) {
      const h = d.headline;
      if (!isObject(h)) err('headline: must be an object');
      else {
        unknownKeys(h, SHAPE.headline, 'headline');
        text(h.value, LIMITS.headlineValue, 'headline.value', true);
        text(h.unit, LIMITS.unit, 'headline.unit');
        text(h.label, LIMITS.text, 'headline.label');
        if (h.delta !== undefined) {
          if (!isObject(h.delta)) err('headline.delta: must be an object');
          else {
            unknownKeys(h.delta, SHAPE.delta, 'headline.delta');
            text(h.delta.text, LIMITS.deltaText, 'headline.delta.text', true);
            if (h.delta.direction !== undefined && !DIRECTION.includes(h.delta.direction)) err('headline.delta.direction: invalid');
            if (h.delta.sentiment !== undefined && !SENTIMENT.includes(h.delta.sentiment)) err('headline.delta.sentiment: invalid');
          }
        }
      }
    }
    if (d.gauge !== undefined) {
      const g = d.gauge;
      if (!isObject(g)) err('gauge: must be an object');
      else {
        unknownKeys(g, SHAPE.gauge, 'gauge');
        if (!(typeof g.value === 'number' && g.value >= 0 && g.value <= 1)) err('gauge.value: must be a number from 0 to 1');
        text(g.label, LIMITS.gaugeLabel, 'gauge.label');
      }
    }
    if (d.series !== undefined) {
      if (!Array.isArray(d.series) || d.series.some((n) => typeof n !== 'number' || !Number.isFinite(n))) err('series: must be an array of numbers');
      else if (d.series.length < 2) err('series: needs at least 2 points');
      else if (d.series.length > LIMITS.series) err(`series: ${d.series.length} points; the limit is ${LIMITS.series}`);
    }
    let images = 0;
    if (d.rows !== undefined) {
      if (!Array.isArray(d.rows)) err('rows: must be an array');
      else {
        if (d.rows.length > LIMITS.rows) err(`rows: ${d.rows.length}; the limit is ${LIMITS.rows}`);
        d.rows.forEach((r, i) => {
          const at = `rows[${i}]`;
          if (!isObject(r)) return err(`${at}: must be an object`);
          unknownKeys(r, SHAPE.row, at);
          text(r.title, LIMITS.text, `${at}.title`, true);
          text(r.subtitle, LIMITS.text, `${at}.subtitle`);
          text(r.value, LIMITS.rowValue, `${at}.value`);
          if (r.status !== undefined && !STATUS.includes(r.status)) err(`${at}.status: invalid`);
          if (r.open !== undefined && !isHttps(r.open)) err(`${at}.open: must be an https URL`);
          if (r.image !== undefined) {
            images += 1;
            if (!isHttps(r.image)) err(`${at}.image: must be an https URL`);
          }
        });
      }
    }
    if (images > LIMITS.images) err(`images: ${images}; the limit is ${LIMITS.images}`);
    if (!d.headline && !d.gauge && !(d.rows && d.rows.length)) err('nothing to show: give a headline, a gauge or at least one row');
    return { ok: errors.length === 0, errors, warnings, bytes };
  }

  const cut = (s, max) => {
    if (s === undefined || s === null) return undefined;
    const chars = [...String(s)];
    return chars.length > max ? chars.slice(0, max - 1).join('') + '…' : String(s);
  };

  // What a widget of this size shows. Pure data: the native renderers implement exactly this table.
  function plan(d, familyName) {
    const f = FAMILIES[familyName];
    if (!f) throw new Error(`unknown family ${familyName}`);
    // Everything validate() warns about is cut here, so the two never disagree.
    const rows = (d.rows || []).map((r) => {
      const row = { ...r, title: cut(r.title, LIMITS.text), subtitle: cut(r.subtitle, LIMITS.text), value: cut(r.value, LIMITS.rowValue) };
      Object.keys(row).forEach((k) => row[k] === undefined && delete row[k]);
      return row;
    });
    const tidy = (o) => (Object.keys(o).forEach((k) => (o[k] === undefined || o[k] === null) && delete o[k]), o);
    const headline = d.headline && tidy({
      value: cut(d.headline.value, LIMITS.headlineValue),
      unit: cut(d.headline.unit, LIMITS.unit),
      label: cut(d.headline.label, LIMITS.text),
      delta: d.headline.delta && { ...d.headline.delta, text: cut(d.headline.delta.text, LIMITS.deltaText) },
    });
    const gauge = d.gauge && tidy({ value: d.gauge.value, label: cut(d.gauge.label, LIMITS.gaugeLabel) });
    const home = familyName === 'small' || familyName === 'medium' || familyName === 'large';
    const p = { family: familyName, title: cut(d.title, LIMITS.title), status: d.status, open: d.open, taps: f.taps, mono: !!f.mono };
    // The time the data was read is shown at the three home-screen sizes, beside the title.
    if (home && d.asOf !== undefined) p.asOf = d.asOf;
    const first = rows[0];
    switch (familyName) {
      case 'small':
        p.headline = headline;
        if (gauge) p.gauge = gauge;
        else if (d.series) p.series = d.series;
        // A ring or a line plus a number is all 170 points holds: the label goes (seen in the first draw).
        if (headline && (gauge || d.series)) p.headline = { value: headline.value, unit: headline.unit, delta: headline.delta };
        if (!headline && !gauge && first) p.rows = [first];
        else if (headline && !gauge && !d.series && first) p.caption = first.title;
        break;
      case 'medium':
        p.headline = headline;
        p.gauge = gauge;
        p.rows = rows.slice(0, headline || gauge ? 3 : 4);
        if (!p.rows.length) p.series = d.series;
        break;
      case 'large':
        p.headline = headline;
        p.gauge = gauge;
        p.series = d.series;
        p.rows = rows.slice(0, d.series ? 5 : 6);
        p.footnote = cut(d.footnote, LIMITS.text);
        break;
      case 'lockRectangular':
        p.headline = headline;
        p.caption = headline ? headline.label || (first && first.title) : first && first.title;
        if (!headline && gauge) p.gauge = gauge;
        break;
      case 'lockCircular':
        if (gauge) p.gauge = gauge;
        else if (headline) p.headline = { value: headline.value, unit: headline.unit };
        else p.count = rows.length;
        break;
      case 'lockInline':
        p.inline = cut(
          headline ? `${p.title}: ${headline.value}${headline.unit ? ' ' + headline.unit : ''}` : `${p.title}: ${first ? first.title : ''}`,
          LIMITS.inline,
        );
        break;
    }
    p.imagesFetched = (p.rows || []).filter((r) => r.image).length;
    p.shown = ['headline', 'gauge', 'series', 'rows', 'caption', 'footnote', 'inline', 'count', 'asOf'].filter(
      (k) => p[k] !== undefined && !(Array.isArray(p[k]) && !p[k].length),
    );
    return p;
  }

  // ---- HTML stand-in for the native renderer -------------------------------------------------
  const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

  function sparkline(series, w, h) {
    const min = Math.min(...series);
    const span = Math.max(...series) - min || 1;
    const pts = series.map((n, i) => `${((i / (series.length - 1)) * w).toFixed(1)},${(h - 2 - ((n - min) / span) * (h - 4)).toFixed(1)}`);
    return `<svg class="spark" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}"><polyline fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" points="${pts.join(' ')}"/></svg>`;
  }
  function ring(g, size) {
    const r = size / 2 - 5;
    const c = 2 * Math.PI * r;
    return `<svg class="ring" width="${size}" height="${size}"><circle cx="${size / 2}" cy="${size / 2}" r="${r}" fill="none" stroke="currentColor" stroke-opacity=".18" stroke-width="6"/><circle cx="${size / 2}" cy="${size / 2}" r="${r}" fill="none" stroke="currentColor" stroke-width="6" stroke-linecap="round" stroke-dasharray="${(c * g.value).toFixed(1)} ${c.toFixed(1)}" transform="rotate(-90 ${size / 2} ${size / 2})"/><text x="50%" y="50%" dominant-baseline="central" text-anchor="middle" font-size="${size / 4.2}" font-weight="600" fill="currentColor">${esc(g.label ?? Math.round(g.value * 100) + '%')}</text></svg>`;
  }
  function headlineHtml(h) {
    if (!h) return '';
    const d = h.delta;
    const arrow = d ? { up: '▲', down: '▼', flat: '■' }[d.direction] || '' : '';
    return `<div class="hl"><span class="val">${esc(h.value)}</span>${h.unit ? `<span class="unit">${esc(h.unit)}</span>` : ''}${
      d ? `<span class="delta ${esc(d.sentiment || 'neutral')}">${arrow} ${esc(d.text)}</span>` : ''
    }</div>${h.label ? `<div class="lbl">${esc(h.label)}</div>` : ''}`;
  }
  function rowsHtml(rows) {
    return (rows || [])
      .map(
        (r) =>
          `<div class="row">${r.image ? `<img src="${esc(r.image)}" alt="" loading="lazy">` : r.status ? `<i class="dot ${esc(r.status)}"></i>` : ''}<div class="rt"><b>${esc(r.title)}</b>${
            r.subtitle ? `<span>${esc(r.subtitle)}</span>` : ''
          }</div>${r.value ? `<em>${esc(r.value)}</em>` : ''}</div>`,
      )
      .join('');
  }

  function render(d, familyName) {
    const f = FAMILIES[familyName];
    const p = plan(d, familyName);
    const head = `<div class="ttl">${p.status ? `<i class="dot ${esc(p.status)}"></i>` : ''}${esc(p.title)}</div>`;
    let body;
    if (familyName === 'lockInline') body = `<div class="inline">${esc(p.inline)}</div>`;
    else if (familyName === 'lockCircular')
      body = p.gauge ? ring(p.gauge, 66) : `<div class="circ"><b>${esc(p.headline ? p.headline.value : p.count)}</b><span>${esc((p.headline && p.headline.unit) || '')}</span></div>`;
    else if (familyName === 'lockRectangular')
      body = `${head}${p.headline ? `<div class="hl"><span class="val">${esc(p.headline.value)}</span><span class="unit">${esc(p.headline.unit || '')}</span></div>` : ''}<div class="lbl">${esc(p.caption || '')}</div>`;
    else if (familyName === 'small')
      body = `${head}<div class="grow">${p.gauge ? ring(p.gauge, 70) : ''}${headlineHtml(p.headline)}${p.series ? sparkline(p.series, 138, 34) : ''}${rowsHtml(p.rows)}${
        p.caption ? `<div class="cap">${esc(p.caption)}</div>` : ''
      }</div>`;
    else if (familyName === 'medium')
      body = `${head}<div class="cols"><div class="left">${p.gauge ? ring(p.gauge, 64) : ''}${headlineHtml(p.headline)}${p.series ? sparkline(p.series, 130, 40) : ''}</div><div class="right">${rowsHtml(p.rows)}</div></div>`;
    else
      body = `${head}<div class="cols top"><div class="left">${headlineHtml(p.headline)}</div>${p.gauge ? ring(p.gauge, 64) : ''}</div>${p.series ? sparkline(p.series, 332, 56) : ''}<div class="list">${rowsHtml(p.rows)}</div>${
        p.footnote ? `<div class="foot">${esc(p.footnote)}</div>` : ''
      }`;
    return `<div class="w ${familyName}${f.mono ? ' mono' : ''}" style="width:${f.w}px;height:${f.h}px">${body}</div>`;
  }

  return { REVISION, LIMITS, FAMILIES, STATUS, validate, plan, render };
});
