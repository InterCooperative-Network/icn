/* ICN member-shell — node DOM harness + decision-walkthrough snapshot: parser and snapshot safety tests.
 *
 * DEV/TEST TOOL — NOT part of the member shell, NOT loaded by index.html, NOT
 * shipped. Dependency-free: plain node (v22), no npm, no browser, no network.
 *
 *   node web/member-shell/dom-harness-safety.test.cjs
 *   MS_DIR=/path/to/copy node web/member-shell/dom-harness-safety.test.cjs     # mutation runs
 *
 * Covers the three static-analysis findings on the harness (icn#3022):
 *  - dom-harness.cjs start-tag parsing took EXPONENTIAL time on a start tag that
 *    never closes (nested optional groups in one regular expression). The tag
 *    scanner is now one linear pass; the timing tests run the parser in a CHILD
 *    PROCESS with a hard timeout, because a catastrophic regular expression
 *    cannot be interrupted in-process (run against the old harness, the child is
 *    killed and the test fails).
 *  - walkthrough-decision.cjs removed <script> from the snapshot with a pattern
 *    over serialized text. It now omits script elements by structure and
 *    RE-PARSES the result to prove no script element and no "<script" text
 *    (any letter case) is left.
 * Exits 0 and prints ALL_TESTS_PASSED only if every assertion holds.
 */
'use strict';

const path = require('node:path');
const cp = require('node:child_process');

const MS = path.resolve(process.env.MS_DIR || __dirname);
const HARNESS = path.join(MS, 'dom-harness.cjs');
const WALK = path.join(MS, 'walkthrough-decision.cjs');
const H = require(HARNESS);

const tests = [];
function test(name, fn) { tests.push({ name, fn }); }
function ok(cond, msg) { if (!cond) { throw new Error(msg || 'assertion failed'); } }
function eq(a, b, msg) {
  const sa = JSON.stringify(a), sb = JSON.stringify(b);
  if (sa !== sb) { throw new Error((msg || 'not equal') + ': got ' + sa + ', want ' + sb); }
}

function parse(html) { const d = new H.Document({ violations: [] }); H.parseInto(d, d, html); return d; }
function tryParse(html) { try { return { doc: parse(html) }; } catch (e) { return { error: String(e.message) }; } }

// Run the parser on `html` in a child with a hard timeout. Returns { status, signal, ms, out }.
function inChild(html, timeoutMs) {
  // the input goes through stdin: one argv string is limited to 128 KiB
  const script = "const H=require(process.argv[1]);const html=require('node:fs').readFileSync(0,'latin1');const t=process.hrtime.bigint();" +
    "let out;try{const d=new H.Document({violations:[]});H.parseInto(d,d,html);out='PARSED';}catch(e){out='THROW '+e.message.replace(/ at \\d+.*/,'');}" +
    "console.log(JSON.stringify({ms:Number(process.hrtime.bigint()-t)/1e6,out}));";
  const r = cp.spawnSync(process.execPath, ['-e', script, HARNESS], { input: Buffer.from(html, 'latin1'), timeout: timeoutMs, encoding: 'utf8', maxBuffer: 1 << 20 });
  let parsed = null;
  try { parsed = JSON.parse(String(r.stdout).trim()); } catch (e) { /* killed */ }
  return { status: r.status, signal: r.signal, ms: parsed && parsed.ms, out: parsed && parsed.out };
}

// ---------------------------------------------------------------------------
// A. dom-harness.cjs: the start-tag scanner
// ---------------------------------------------------------------------------
test('redos: a start tag that never closes ("<A !=" then many repetitions of \'"" !=\') is rejected in linear time', () => {
  // The old expression needed ~12 s at 24 repetitions (it doubled with each one). 5000 repetitions finish in milliseconds.
  for (const n of [40, 5000, 100000]) {
    const html = '<A !=' + '"" !='.repeat(n);
    const r = inChild(html, 10000);
    ok(r.status === 0 && r.signal === null, 'child did not finish within 10 s for n=' + n + ' (status ' + r.status + ', signal ' + r.signal + ')');
    ok(typeof r.ms === 'number' && r.ms < 1500, 'n=' + n + ' took ' + r.ms + ' ms (bound 1500)');
    ok(/^THROW dom-harness: cannot parse tag/.test(r.out), 'named parse error, got ' + r.out);
  }
  // the same shape, closed: parses (and the attributes are read, not lost)
  const closed = inChild('<A !=' + '"" !='.repeat(2000) + '"">', 10000);
  ok(closed.status === 0 && closed.out === 'PARSED' && closed.ms < 1500, 'closed form parses fast: ' + JSON.stringify(closed));
});

test('redos: other shapes that make a backtracking tag expression expensive stay linear (unterminated quotes, long attribute runs, deep whitespace)', () => {
  const shapes = {
    'many unterminated single quotes': "<a b='" + "x='".repeat(20000),
    'many valueless attributes then no close': '<a' + ' b'.repeat(50000),
    'whitespace around equals, never closed': '<a' + ' b = "c"'.repeat(30000),
    'glued quotes, never closed': '<a' + " b='x'y".repeat(30000),
    'unquoted runs, never closed': '<a' + ' b=c/d'.repeat(30000)
  };
  Object.keys(shapes).forEach((name) => {
    const r = inChild(shapes[name], 10000);
    ok(r.status === 0 && r.signal === null, name + ': child did not finish (status ' + r.status + ', signal ' + r.signal + ')');
    ok(r.ms < 2000, name + ' took ' + r.ms + ' ms');
    ok(/^THROW dom-harness: cannot parse tag/.test(r.out), name + ': ' + r.out);
  });
});

test('parser: unterminated declarations, end tags and raw-text end tags throw by name instead of looping forever', () => {
  const cases = [
    ['<div><!doctype', /^THROW dom-harness: unterminated declaration/],
    ['<div></div', /^THROW dom-harness: unterminated end tag/],
    ['<div></', /^THROW dom-harness: unterminated end tag/],
    ['<style>p{}</style', /^THROW dom-harness: unterminated end tag of <style>/],
    ['<script>x</script', /^THROW dom-harness: unterminated end tag of <script>/],
    ['<div><!-- never closed', /^THROW dom-harness: unterminated comment/]
  ];
  cases.forEach(([html, re]) => {
    const r = inChild(html, 8000);
    ok(r.status === 0 && r.signal === null, JSON.stringify(html) + ': the parser hung or crashed (signal ' + r.signal + ')');
    ok(re.test(r.out), JSON.stringify(html) + ': ' + r.out);
  });
});

test('parser grammar: attributes, quoting, valueless and self-closing tags read exactly as before', () => {
  const t = (html) => { const el = parse(html).documentElement || parse(html).childNodes[0]; return el; };
  const a = t('<p id=one class="two three" data-x=\'four\' hidden data-y = "five" data-z=six/seven>text</p>');
  eq(a.getAttribute('id'), 'one');
  eq(a.getAttribute('class'), 'two three');
  eq(a.getAttribute('data-x'), 'four');
  eq(a.hasAttribute('hidden') && a.getAttribute('hidden'), '');
  eq(a.getAttribute('data-y'), 'five', 'whitespace around the equals sign');
  eq(a.getAttribute('data-z'), 'six/seven', 'an unquoted value runs to whitespace or ">"');
  eq(a.textContent, 'text');
  // entity decoding in values
  eq(t('<p title="a &amp; b &lt;c&gt;"></p>').getAttribute('title'), 'a & b <c>');
  // a quoted value may contain ">" and the other quote
  eq(t('<p title="a > b \'c\'"></p>').getAttribute('title'), "a > b 'c'");
  // self-closing: no child is pushed; void elements need no slash
  const d = parse('<div><span a="1"/>x<br>y<img src=q></div>');
  const div = d.childNodes[0];
  eq(div.childNodes.map((c) => c.nodeType === 1 ? c.localName : c.data), ['span', 'x', 'br', 'y', 'img'], 'span/> and the void tags hold no children');
  // upper-case tag names are lower-cased by the element
  eq(parse('<DIV ID=Q></DIV>').childNodes[0].localName, 'div');
  // errors: the exact shapes the old expression refused still throw by name
  ['<p =x>', '<p a=>', '<p', '<p a b', '<p/ >', '<p / a>', '<p_x>', '<p.x>', '<p"x">'].forEach((bad) => {
    const r = tryParse(bad + '</p>');
    ok(r.error && /cannot parse tag/.test(r.error), JSON.stringify(bad) + ' should be refused: ' + (r.error || 'it parsed'));
  });
  // shapes the old expression accepted by backtracking are still accepted: an unclosed quote is an unquoted run
  eq(t('<p a="x>text</p>').getAttribute('a'), '"x');
  // a quote glued to a following character is read as one unquoted run (single reading; documented divergence on malformed input)
  eq(t("<p a=''b c=d></p>").getAttribute('a'), "''b");
});

test('parser: index.html parses and round-trips (parse -> serialize -> parse -> serialize is stable)', () => {
  const html = require('node:fs').readFileSync(path.join(MS, 'index.html'), 'utf8');
  const once = H.serialize(parse(html));
  ok(once.length > 1000, 'index.html produced a real tree');
  eq(H.serialize(parse(once)), once, 'serialization is a fixed point');
  ok(parse(html).documentElement.querySelectorAll('script').length >= 3, 'the page scripts are parsed as elements');
});

// ---------------------------------------------------------------------------
// B. walkthrough-decision.cjs: the snapshot
// ---------------------------------------------------------------------------
const { snapshotHtml } = require(WALK);
const CSS = 'body { color: black; }';

function pageWith(build) {
  const doc = parse('<!DOCTYPE html><html><head><link rel="stylesheet" href="shell.css"><title>t</title></head><body><main id="m"><p>hello</p></main></body></html>');
  build(doc);
  return { document: doc, serialize: (node, omit) => H.serialize(node || doc, omit) };
}
function addRaw(doc, parentSel, html) { const holder = parse(html); const target = doc.querySelector(parentSel); holder.childNodes.slice().forEach((c) => target.appendChild(c)); }

test('snapshot: script elements are omitted by structure, whatever their spelling in the source (<script>, <SCRIPT>, <ScRiPt src=...>)', () => {
  const page = pageWith((doc) => {
    addRaw(doc, 'body', '<script>var a = 1;</script><SCRIPT>var b = 2;</SCRIPT><ScRiPt src="x.js"></ScRiPt><sCrIpT type="module">var c = 3;</sCrIpT>');
    addRaw(doc, '#m', '<script>inside = 1;</script><p>kept</p>');
  });
  // positive control: the unfiltered serialization DOES contain the scripts (so the test can see what it removes)
  const raw = page.serialize(page.document.documentElement);
  eq((raw.match(/<script/g) || []).length, 5, 'five script elements are present before filtering');
  const html = snapshotHtml(page, CSS);
  eq(parse(html).documentElement.querySelectorAll('script').length, 0, 'no script element in the re-parsed snapshot');
  ok(!/<script/i.test(html), 'no "<script" in any letter case');
  ok(/<p>kept<\/p>/.test(html) && /<p>hello<\/p>/.test(html), 'everything else is kept');
  ok(/^<!DOCTYPE html>\n/.test(html) && html.indexOf('<style>\nbody { color: black; }\n</style>') !== -1 && html.indexOf('<link rel="stylesheet"') === -1, 'stylesheet inlined');
  ok(html.indexOf('<body>\n<!-- STATIC SNAPSHOT from the node DOM harness') !== -1, 'the snapshot note is present');
});

test('serialize(node, omit): the predicate applies to the children of a Document and of an element, not only below the page element', () => {
  const isScript = (n) => n.nodeType === 1 && n.localName === 'script';
  const d = parse('<script>top()</script><p>a<SCRIPT>inner()</SCRIPT>b</p>');
  eq(H.serialize(d, isScript), '<p>ab</p>', 'a top-level script (document children) and a nested one (element children) are both omitted');
  eq(H.serialize(d), '<script>top()</script><p>a<script>inner()</script>b</p>', 'without a predicate nothing is omitted');
});

test('snapshot: script-looking TEXT is escaped by the serializer; nested "<scr<script>ipt>" and mixed-case text never survive as markup', () => {
  const page = pageWith((doc) => {
    const p = doc.createElement('p');
    p.textContent = '<scr<script>ipt>alert(1)</scr</script>ipt> and <ScRiPt>x</ScRiPt>';
    doc.querySelector('#m').appendChild(p);
    const q = doc.createElement('p');
    q.setAttribute('title', '<ScRiPt>');
    doc.querySelector('#m').appendChild(q);
  });
  const html = snapshotHtml(page, CSS);
  ok(!/<script/i.test(html), 'no raw "<script" survives');
  ok(html.indexOf('&lt;scr&lt;script&gt;ipt&gt;') !== -1, 'the nested form is present only as escaped text');
  const back = parse(html);
  eq(back.documentElement.querySelectorAll('script').length, 0, 'no script element after re-parsing');
  eq(back.documentElement.querySelectorAll('p')[1].textContent, '<scr<script>ipt>alert(1)</scr</script>ipt> and <ScRiPt>x</ScRiPt>', 'the text round-trips as text');
});

test('snapshot: fail-closed - a raw-text element (style) that carries "<ScRiPt" or "</SCRIPT>" makes the snapshot throw instead of passing it through', () => {
  [['style containing an opening tag', '<style>a{} /* <ScRiPt> */</style>'], ['style containing a nested form', '<style>/* <scr<script>ipt> */</style>']].forEach(([name, markup]) => {
    const page = pageWith((doc) => { addRaw(doc, 'body', markup); });
    let err = null;
    try { snapshotHtml(page, CSS); } catch (e) { err = e; }
    ok(err && /snapshot still contains the text "<script"/.test(err.message), name + ': ' + (err && err.message));
  });
  // and a serializer that FAILS to omit scripts (a page object whose serialize ignores the predicate) is caught by the re-parse
  const leaky = pageWith((doc) => { addRaw(doc, 'body', '<script>x</script>'); });
  leaky.serialize = (node) => H.serialize(node || leaky.document);
  let err2 = null;
  try { snapshotHtml(leaky, CSS); } catch (e) { err2 = e; }
  ok(err2 && /snapshot still contains a <script> element/.test(err2.message), 'leaky serializer: ' + (err2 && err2.message));
});

test('walkthrough-decision.cjs: requiring it has no side effects (no output directory, no run); the module exports the snapshot function only', () => {
  const os = require('node:os'), fs = require('node:fs');
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), 'dom-harness-safety-'));   // a fresh, empty working directory
  const r = cp.spawnSync(process.execPath, ['-e', "const m=require(process.argv[1]);console.log(Object.keys(m).sort().join(','));", WALK], { encoding: 'utf8', cwd, timeout: 20000 });
  eq(r.status, 0, 'require ok: ' + r.stderr);
  eq(r.stdout.trim(), 'isScriptElement,snapshotHtml');
  eq(fs.readdirSync(cwd), [], 'requiring the module created nothing in the working directory');
  fs.rmdirSync(cwd);
});

// ---------------------------------------------------------------------------
(async () => {
  let pass = 0;
  const failures = [];
  for (const t of tests) {
    try { await t.fn(); pass++; console.log('  PASS', t.name); }
    catch (e) {
      const msg = String(e && e.message).length > 500 ? String(e.message).slice(0, 500) + '…' : String(e && e.message);
      failures.push(t.name + ' — ' + msg); console.log('  FAIL', t.name, '—', msg);
    }
  }
  console.log('\n' + pass + ' passed, ' + failures.length + ' failed, ' + tests.length + ' total');
  if (failures.length) { console.log('TESTS_FAILED'); process.exit(1); }
  console.log('ALL_TESTS_PASSED');
})();
