// Writes cases.json: what reference/glance.js answers for a fixed set of descriptors.
//   plans     plan() for each accepted descriptor at each of the six sizes
//   refusals  validate()'s reasons for each broken descriptor
//   warnings  validate()'s warnings for accepted descriptors with over-long text
// The Rust implementation (tests/glance_conformance.rs) and both phone apps compare with this file.
// Run `node tests/glance-conformance/generate.js` after changing reference/glance.js, and commit
// the result. `node tests/glance-conformance/check.js` fails when cases.json is out of date.
// The case list began in the iOS project (tools/contract-cases/generate.js).
const fs = require('node:fs');
const path = require('node:path');
const G = require('./reference/glance.js');
const load = (n) => JSON.parse(fs.readFileSync(path.join(__dirname, `descriptors/${n}.json`), 'utf8'));

const rows = (n) => Array.from({ length: n }, (_, i) => ({ title: `Row ${i + 1}` }));
const weather = load('weather');
const accepted = {
  podcast: load('podcast'), envHealth: load('envHealth'), weather,
  rowsOnly: { v: 1, title: 'Rows', rows: rows(6) },
  gaugeOnly: { v: 1, title: 'Gauge', gauge: { value: 0.5 } },
  headlineOnly: { v: 1, title: 'Number', asOf: '2026-12-29T16:20:00+01:00', headline: { value: '7', label: '' } },
  headlineSeries: { v: 1, title: 'Line', headline: { value: '7', label: 'gone at small' }, series: [1, 2, 3] },
  sixRowsAndSeries: { v: 1, title: 'Both', headline: { value: '7' }, series: [1, 2], rows: rows(6) },
  fourRowsNoHeadline: { v: 1, title: 'Four', series: [1, 2.5], rows: rows(5) },
  longText: { v: 1, title: 'T'.repeat(40), headline: { value: '1234567890', label: '😀'.repeat(61) }, rows: [{ title: 'r'.repeat(61), subtitle: 's'.repeat(60) }], footnote: 'f'.repeat(70) },
  longSmallText: { v: 1, title: 'Cuts', headline: { value: '1', unit: 'episodes', delta: { text: 'up by twelve' } }, gauge: { value: 1, label: 'nine chars' }, rows: [{ title: 'x', value: 'eleven char' }] },
  withPrompt: { ...weather, prompt: 'Should I take an umbrella today? Write to a@b.example if unsure.' },
  longestPrompt: { v: 1, title: 'Prompt', headline: { value: '1' }, prompt: 'p'.repeat(G.LIMITS.prompt) },
  nullsAreAbsent: { v: 1, title: 'Nulls', footnote: null, headline: { value: '3', unit: null, label: null }, rows: [{ title: 'x', subtitle: null, value: null }] },
};
const plans = [];
const warnings = [];
for (const [name, glance] of Object.entries(accepted)) {
  const v = G.validate(glance);
  if (!v.ok) throw new Error(`${name}: ${v.errors}`);
  if (v.warnings.length) warnings.push({ name, glance, warnings: v.warnings });
  for (const size of Object.keys(G.FAMILIES)) {
    const p = G.plan(glance, size);
    plans.push({ name, size, glance, expected: {
      shown: p.shown, title: p.title, asOf: p.asOf,
      headlineValue: p.headline?.value, headlineUnit: p.headline?.unit, headlineLabel: p.headline?.label, delta: p.headline?.delta?.text,
      gaugeValue: p.gauge?.value, gaugeLabel: p.gauge?.label, seriesPoints: p.series?.length,
      caption: p.caption, footnote: p.footnote, inline: p.inline, count: p.count, imagesFetched: p.imagesFetched,
      rowTitles: (p.rows || []).map((r) => r.title), rowSubtitles: (p.rows || []).map((r) => r.subtitle ?? null),
      rowValues: (p.rows || []).map((r) => r.value ?? null) } });
  }
}

// One change to the weather example per rule; `undefined` removes the key.
const x = (over) => ({ title: 'x', ...over });
const changes = {
  'wrong version': { v: 2 }, 'version as text': { v: '1' }, 'version as true': { v: true },
  'no title': { title: undefined }, 'blank title': { title: ' ' }, 'title is a number': { title: 7 },
  'nothing to show': { headline: undefined, gauge: undefined, rows: undefined },
  'nothing but empty rows': { headline: undefined, gauge: undefined, rows: [] },
  'unknown status': { status: 'broken' }, 'null status': { status: null },
  'asOf is not a time': { asOf: 'yesterday' }, 'asOf in month 13': { asOf: '2026-13-01T00:00:00Z' },
  'asOf without a zone': { asOf: '2026-12-29T16:20:00' }, 'asOf is a date only': { asOf: '2026-12-29' },
  'asOf on 30 February': { asOf: '2028-02-30T00:00:00Z' }, 'asOf at hour 24': { asOf: '2026-12-29T24:00:00Z' },
  'asOf is a number': { asOf: 1798561200 },
  'ttl too short': { ttlSeconds: 59 }, 'ttl not whole': { ttlSeconds: 90.5 }, 'ttl as text': { ttlSeconds: '900' },
  'custom-scheme link': { open: 'myapp://x' }, 'http link': { open: 'http://a.example/' },
  'link with no host': { open: 'https:///x' }, 'footnote is a number': { footnote: 1 },
  'prompt is a number': { prompt: 7 }, 'blank prompt': { prompt: '  ' },
  'prompt one character too long': { prompt: 'p'.repeat(G.LIMITS.prompt + 1) },
  'prompt with an @name': { prompt: 'Ask @weather what to wear' }, 'prompt that starts with an @name': { prompt: '@weather what should I wear?' },
  'null headline': { headline: null }, 'headline is a list': { headline: [] }, 'headline without a value': { headline: { label: 'x' } },
  'delta is text': { headline: { value: '1', delta: 'up' } }, 'delta without text': { headline: { value: '1', delta: { direction: 'up' } } },
  'bad direction': { headline: { value: '1', delta: { text: 'x', direction: 'sideways' } } },
  'bad sentiment': { headline: { value: '1', delta: { text: 'x', sentiment: 'meh' } } },
  'gauge over 1': { gauge: { value: 1.4 } }, 'gauge below 0': { gauge: { value: -0.1 } }, 'gauge as text': { gauge: { value: '0.5' } },
  'gauge without a value': { gauge: {} }, 'gauge is a list': { gauge: [] },
  'series of text': { series: ['a', 'b'] }, 'one point': { series: [1] }, '49 points': { series: Array(49).fill(1) },
  'series is a number': { series: 3 },
  'rows not a list': { rows: 'x' }, 'seven rows': { rows: Array(7).fill(x()) }, 'row is text': { rows: ['x'] }, 'row is a list': { rows: [[]] },
  'row without a title': { rows: [{ subtitle: 'x' }] }, 'bad row status': { rows: [x({ status: 'meh' })] },
  'five images': { rows: Array(5).fill(x({ image: 'https://a.example/1.png' })) },
  'http image': { rows: [x({ image: 'http://a.example/1.png' })] },
  'row link with userinfo': { rows: [x({ open: 'https://good.example@evil.example/' })] },
  'row link with a space in the host': { rows: [x({ open: 'https://a b.example/' })] },
  'unknown key': { html: '<b>x</b>' }, 'unknown key in headline': { headline: { value: '1', size: 2 } },
  'unknown key in delta': { headline: { value: '1', delta: { text: 'x', color: 'red' } } },
  'unknown key in gauge': { gauge: { value: 0.5, max: 2 } }, 'unknown key in a row': { rows: [x({ icon: 'y' })] },
  'too large': { footnote: 'x'.repeat(5000) }, 'too large with slashes and emoji': { footnote: '/😀é'.repeat(700) },
  'two faults at once': { v: 2, ttlSeconds: 5 },
};
const refusals = Object.entries(changes).map(([name, change]) => {
  const glance = JSON.parse(JSON.stringify({ ...weather, ...change }));
  const reasons = G.validate(glance).errors;
  if (!reasons.length) throw new Error(`${name}: accepted`);
  return { name, glance, reasons };
});
for (const [name, glance] of [['a list', []], ['text', 'glance'], ['null', null]])
  refusals.push({ name, glance, reasons: G.validate(glance).errors });

const text = JSON.stringify({ contract: 1, revision: G.REVISION, limits: G.LIMITS, sizes: Object.keys(G.FAMILIES), plans, refusals, warnings }, null, 1) + '\n';
const out = path.join(__dirname, 'cases.json');
if (process.argv.includes('--check')) {
  if (fs.readFileSync(out, 'utf8') !== text) { console.error('cases.json is out of date: run node tests/glance-conformance/generate.js'); process.exit(1); }
} else fs.writeFileSync(out, text);
console.log(`${plans.length} plans, ${refusals.length} refusals, ${warnings.length} with warnings`);
