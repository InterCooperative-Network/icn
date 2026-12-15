/* ICN member-shell — kernel-evidence presenter v0 tests (`?mode=demo&surface=effect`).
 *
 * DEV/TEST TOOL — NOT part of the member shell, NOT loaded by index.html, NOT
 * shipped. Dependency-free: plain node, no npm, no browser. The pure
 * validate/render module is required directly (each checker is tested alone,
 * with its own positive control, so a refusal by ANOTHER checker cannot mask a
 * weakened one); the rendered surface is driven through dom-harness.cjs.
 *
 *   node web/member-shell/effect-evidence.test.cjs
 *   MS_DIR=/path/to/copy node web/member-shell/effect-evidence.test.cjs   # mutation runs
 *
 * Exits 0 and prints ALL_TESTS_PASSED only if every assertion holds.
 *
 * CI: this file is NOT required from decision-walkthrough.test.cjs and no
 * workflow step runs it. It is a local gate until a step is separately
 * authorized.
 *
 * The node DOM harness is NOT a browser: it proves rendering logic, text and
 * request behaviour, not layout, focus visibility, contrast or
 * assistive-technology behaviour.
 */
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');

const MS = path.resolve(process.env.MS_DIR || __dirname);
const { loadShell } = require(path.join(__dirname, 'dom-harness.cjs'));
const FIXTURE_REL = 'fixtures/effect-evidence/kernel-export.json';
const FIXTURE = path.join(MS, FIXTURE_REL);
const QUERY = '?mode=demo&surface=effect';

// Independent literals (NOT read from the module under test).
const PIN = 'bdcc295bd0881e34369c4af26f2a02693a195b6733f5076b4df33a1571e1ee7a';
const PRODUCER_HEAD = '0ef6a0089d83d733c939502742f6665989dccc6c';
const FORBIDDEN_LITERAL = ['completed', 'fulfilled', 'settled', 'paid', 'ledger', 'token', 'payment', 'accepted-by-provider', 'consent', 'accepted', 'approved', 'approval', 'provider accepted'];
const NOT_ESTABLISHED_LITERAL = [
  'provider acceptance: NOT REPRESENTED',
  'pin consistency is not institutional identity',
  'histories: SYNTHETIC only',
  'this is not application integration',
  'uniqueness: per custodian only',
  'settlement: not represented',
  'durability: clean close/reopen in one process; no crash or power-loss evidence',
  'remote execution: NEVER; no consumer-side verification'
];
const DECLARED_BASE = 's47-accepted-m3c (declared constant, not measured)';
const PROVENANCE_PRODUCER = 'This file was written by a test on a separate branch that is not on main. That test is feature-gated and is not run by default CI; nothing on this page re-checks the file against it.';
const OPAQUE_NOTE = 'The request commitment is opaque: nothing readable about this request is bound by this record.';
const LABEL_NO_NOTE = 'A "No" on a label row is only the rehearsal\'s own assertion about how this step was produced. It is not evidence that anything is real, live or independently checked.';
const BASE_NOTE = 'That is the name of a code tag written into the file. It is not a status of anything shown on this page.';
const REFUSED_HEADING = 'The recorded rehearsal output could not be shown';
const REFUSED_LEAD = 'This page is read-only and has no control that sends anything. Nothing on it is live.';
const NOTHING_SHOWN = 'No part of the file is shown. One read of the pinned file was made; nothing was sent.';
const SHOWN_HEADING = 'What the custodian\'s library returned in one rehearsal run';
const NO_PART = 'You took no part in this decision. The votes shown were cast with synthetic keys held by the test that produced this file.';
const RECORDED = 'Recorded output of a local library run. Not live. Unsigned. Custodian-local; you cannot verify it from here.';
const SYNTH_REFUSAL = 'This viewer only shows synthetic rehearsals.';
// The pinned "does not mean" catalog (the ONLY text naming the excluded concepts).
const DNM_HEADING = 'What this does not show';
const DNM_INTRO = 'Each word on this page has one meaning here. This is what each word does not mean, and it is the only place these ideas are named.';
const DNM = {
  decided: ['Decided', 'Does not mean that you voted, that a real institution decided, or a vote by any real person.'],
  authorized: ['Authorized', 'Does not mean an obligation on anyone, that a provider agreed, or a guarantee that the attempt succeeds.'],
  reserved: ['Reserved', 'Does not mean delivery, fulfilment, settlement, that anyone was notified, or that a provider consented.'],
  readBack: ['Read back and reconciled', 'Does not mean verification by you, durability beyond a clean reopen, or remote execution.'],
  refused: ['Refused (pool changed)', 'Does not mean a bug to retry around, or a refresh. There is none.'],
  acceptedByMe: ['Accepted by me', 'There is no such state on this page. No control or text offers it, and provider acceptance is not represented anywhere in this run.'],
  labels: ['Five-way label', 'Does not mean a property this page checked. Each label is asserted by the rehearsal that produced the file.']
};

let EE = null;
let loadError = null;
try { EE = require(path.join(MS, 'effect-evidence.js')); } catch (e) { loadError = e; }
function mod() { if (!EE) { throw new Error('effect-evidence.js did not load: ' + (loadError && loadError.message)); } return EE; }

const tests = [];
function test(name, fn) { tests.push({ name, fn }); }
function ok(cond, msg) { if (!cond) { throw new Error(msg || 'assertion failed'); } }
function eq(a, b, msg) {
  const sa = JSON.stringify(a), sb = JSON.stringify(b);
  if (sa !== sb) { throw new Error((msg || 'not equal') + ': got ' + sa + ', want ' + sb); }
}

const TEXT = () => fs.readFileSync(FIXTURE, 'utf8');
const pristine = () => JSON.parse(TEXT());
function mutated(fn) { const v = pristine(); fn(v); return v; }
const code = (v) => mod().validate(v).code;
const stepFacts = (v, i) => v.steps[i].facts;

// ---------------------------------------------------------------------------
// A. The pinned fixture
// ---------------------------------------------------------------------------
test('pin: the committed fixture is byte-for-byte the pinned file (SHA-256 literal in this test)', () => {
  const bytes = fs.readFileSync(FIXTURE);
  eq(crypto.createHash('sha256').update(bytes).digest('hex'), PIN, 'fixture sha256 (node crypto)');
  eq(mod().sha256Hex(bytes.toString('utf8')), PIN, 'fixture sha256 (page implementation)');
  eq(mod().PINNED_SHA256, PIN, 'the module pins the same value as this test');
  ok(!/[^\x00-\x7f]/.test(bytes.toString('latin1')), 'ASCII only');
  ok(bytes.indexOf(13) === -1, 'LF only');
  ok(bytes[bytes.length - 1] === 10 && bytes[bytes.length - 2] !== 10, 'exactly one trailing newline');
});

test('pin: the regenerate-and-copy note names the producer head and both hashes', () => {
  const readme = fs.readFileSync(path.join(MS, 'fixtures', 'effect-evidence', 'README.md'), 'utf8');
  ok(readme.indexOf(PRODUCER_HEAD) !== -1, 'producer head named');
  ok(readme.split(PIN).length >= 2, 'the pinned hash is named');
  ok(/PINNED_SHA256/.test(readme) && /PIN\b/.test(readme) && /manual/i.test(readme), 'both consumer pins and the manual step named');
  ok(/not run|does \*\*not\*\* run/i.test(readme), 'CI limit stated');
});

test('sha256: the pure-JS hash equals node crypto on boundary lengths, unicode and the fixture', () => {
  const vectors = ['', 'abc', 'a'.repeat(55), 'a'.repeat(56), 'a'.repeat(63), 'a'.repeat(64), 'a'.repeat(65), 'a'.repeat(1000), 'café ☃ 😀', TEXT()];
  vectors.forEach((s) => eq(mod().sha256Hex(s), crypto.createHash('sha256').update(s, 'utf8').digest('hex'), 'sha256 of length ' + s.length));
  eq(mod().sha256Hex('abc'), 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad', 'the standard "abc" vector');
});

// ---------------------------------------------------------------------------
// B. The fixture-only GET guard
// ---------------------------------------------------------------------------
test('guard: exactly one path is accepted; every look-alike is refused', () => {
  const g = (p) => mod().isEffectFixturePath(p);
  eq(g(FIXTURE_REL), true, 'the pinned path');
  const bad = ['', 'fixtures/effect-evidence/', 'fixtures/effect-evidence/other.json', 'fixtures/effect-evidence/kernel-export.json?x=1',
    'fixtures/effect-evidence/kernel-export.json#a', '/fixtures/effect-evidence/kernel-export.json', './fixtures/effect-evidence/kernel-export.json',
    'fixtures/effect-evidence/../effect-evidence/kernel-export.json', 'fixtures/effect-evidence/x/../kernel-export.json',
    'https://example.test/fixtures/effect-evidence/kernel-export.json', '//example.test/fixtures/effect-evidence/kernel-export.json',
    'Fixtures/effect-evidence/kernel-export.json', 'fixtures/effect-evidence/kernel-export.json ', ' fixtures/effect-evidence/kernel-export.json',
    'fixtures/decision-walkthrough/context.json', '../pilot-ui/fixtures/icn-organizer-demo/standing.json', '/v1/gov/me/standing',
    null, undefined, 7, {}, ['fixtures/effect-evidence/kernel-export.json']];
  bad.forEach((p) => eq(g(p), false, 'refused: ' + JSON.stringify(p)));
});

// ---------------------------------------------------------------------------
// C. Checkers, one at a time (positive control + refusal each)
// ---------------------------------------------------------------------------
test('control: the pristine export passes every checker, scans >= 40 strings, and analyzeText accepts the exact bytes', () => {
  const v = pristine();
  eq(mod().validate(v), { ok: true, code: null, detail: '' });
  eq(mod().checkSchema(v), null);
  eq(mod().checkNumbers(v), null);
  eq(mod().longHexInValue(v), false);
  const scan = mod().forbiddenHits(v);
  eq(scan.hits, [], 'no hits');
  ok(scan.scanned >= mod().MIN_STRINGS && scan.scanned >= 100, 'non-vacuous scan: ' + scan.scanned);
  const a = mod().analyzeText(TEXT());
  eq([a.ok, a.sha256], [true, PIN]);
});

test('word list: the module scans exactly the producer\'s thirteen words, and the scan is a case-insensitive SUBSTRING scan', () => {
  eq(mod().FORBIDDEN, FORBIDDEN_LITERAL, 'forbidden list');
  FORBIDDEN_LITERAL.forEach((w) => {
    [w, w.toUpperCase(), w[0].toUpperCase() + w.slice(1), 'x' + w + 'y'].forEach((spelling) => {
      const v = mutated((m) => { m.steps[0].name = 'the ' + spelling + ' step'; });
      ok(mod().forbiddenHits(v).hits.length >= 1, 'a step name containing ' + spelling + ' is flagged');
      eq(code(v), 'forbidden_word', 'validate refuses a name containing ' + spelling);
      const k = mutated((m) => { m.steps[0].facts['x ' + spelling] = 1; });
      ok(mod().forbiddenHits(k).hits.length >= 1, 'a KEY containing ' + spelling + ' is flagged');
    });
  });
  // Positive control: an equally long, harmless name is not flagged by this checker.
  eq(mod().forbiddenHits(mutated((m) => { m.steps[0].name = 'the harmless step'; })).hits, []);
  eq(code(mutated((m) => { m.steps[0].name = 'the harmless step'; })), null, 'a harmless name passes validate (names are open strings; only the scan guards them)');
  // plain-text scan used over rendered text
  eq(mod().forbiddenInText('nothing to see here'), []);
  ok(mod().forbiddenInText('It was Settled').indexOf('settled') !== -1, 'text scan is case-insensitive');
});

test('word scan: its one exemption is the exact declared_base at provenance.declared_base, nothing else', () => {
  const v = pristine();
  eq(v.provenance.declared_base, DECLARED_BASE);
  eq(mod().forbiddenHits(v).hits, [], 'the exact string, in its slot, is exempt');
  const alt = mutated((m) => { m.provenance.declared_base = DECLARED_BASE + ' accepted'; });
  ok(mod().forbiddenHits(alt).hits.length >= 1, 'an altered declared_base is scanned in full');
  eq(code(alt), 'forbidden_word', 'validate reports the word, not the provenance mismatch');
  ['S47-ACCEPTED-M3C (declared constant, not measured)', DECLARED_BASE.replace('accepted', 'accepted '), 'x' + DECLARED_BASE].forEach((s) => {
    ok(mod().forbiddenHits(mutated((m) => { m.provenance.declared_base = s; })).hits.length >= 1, 'inexact: ' + s);
  });
  // The exact string anywhere ELSE is not exempt (stricter than the producer's any-slot exemption).
  ok(mod().forbiddenHits(mutated((m) => { m.steps[0].name = DECLARED_BASE; })).hits.length >= 1, 'exact string in a step name is scanned');
  ok(mod().forbiddenHits(mutated((m) => { m.provenance.run_mode = DECLARED_BASE; })).hits.length >= 1, 'exact string in another provenance slot is scanned');
  ok(mod().forbiddenHits(mutated((m) => { m.not_established[0] = DECLARED_BASE; })).hits.length >= 1, 'exact string in not_established is scanned');
  ok(mod().forbiddenHits(mutated((m) => { m['steps'][1].facts[DECLARED_BASE] = 1; })).hits.length >= 1, 'exact string as a key is scanned');
});

test('word scan: refuses a vacuous scan (an export with too few strings)', () => {
  const tiny = { format: mod().FORMAT, provenance: { synthetic: true }, steps: [{ n: 1 }] };
  eq(mod().validate(tiny).code, 'empty_export', 'too few strings');
  ok(mod().forbiddenHits(tiny).scanned < mod().MIN_STRINGS, 'the tiny export scans few strings');
  eq(mod().MIN_STRINGS, 40, 'threshold as the producer');
});

test('long hex: 9+ hex digits anywhere (keys and values) is refused; 8-hex hashes are fine', () => {
  const h = (s) => mod().hasLongHexRun(s, 9);
  eq([h('0123456789'), h('abcdef012'), h('ABCDEF012'), h('0123456'), h('abcdef01'), h('abcd efab cdef'), h('abcdefgh0123456'), h('x'.repeat(30))], [true, true, true, false, false, false, false, false]);
  eq(h('a'.repeat(64)), true, 'a 64-hex key');
  eq(mod().HEX_RUN_MIN, 9);
  const hash64 = 'a'.repeat(64);
  eq(code(mutated((m) => { stepFacts(m, 2).operation = hash64; })), 'long_hex', 'a full-length value in a hash fact');
  eq(code(mutated((m) => { stepFacts(m, 2).operation = '090909090'; })), 'long_hex', 'nine hex digits');
  eq(code(mutated((m) => { m.steps[0].name = 'run ' + hash64; })), 'long_hex', 'in a name');
  eq(code(mutated((m) => { m.provenance.generator = 'g' + hash64; })), 'long_hex', 'in provenance');
  eq(code(mutated((m) => { m.not_established.push('k ' + hash64); })), 'long_hex', 'in the not_established list');
  eq(code(mutated((m) => { m.steps[0].facts[hash64] = 1; })), 'long_hex', 'as a KEY');
  eq(code(mutated((m) => { stepFacts(m, 2).operation = '09090909'; })), null, 'control: an 8-hex hash passes');
  // "anywhere in the export" includes numbers: a 9+ digit number is as key-like as a 9+ hex string.
  eq(code(mutated((m) => { stepFacts(m, 0).deciders_eligible = 123456789; })), 'long_hex', 'a 9-digit number');
  eq(code(mutated((m) => { stepFacts(m, 0).deciders_eligible = 1234567890123; })), 'long_hex', 'a 13-digit number');
  eq(code(mutated((m) => { stepFacts(m, 0).deciders_eligible = 12345678; })), null, 'control: an 8-digit number passes');
  eq(mod().longHexInValue({ n: [123456789] }), true, 'a number inside a list');
  ok(!mod().longHexInValue(pristine()), 'control: the pristine export has no long run');
});

test('refusal not_synthetic: missing or not-exactly-true provenance.synthetic', () => {
  eq(code(mutated((m) => { m.provenance.synthetic = false; })), 'not_synthetic');
  eq(code(mutated((m) => { delete m.provenance.synthetic; })), 'not_synthetic');
  eq(code(mutated((m) => { m.provenance.synthetic = 'true'; })), 'not_synthetic');
  eq(code(mutated((m) => { m.provenance.synthetic = 1; })), 'not_synthetic');
  eq(code(mutated((m) => { delete m.provenance; })), 'not_synthetic');
  eq(code(mutated((m) => { m.provenance = 'synthetic'; })), 'not_synthetic');
  eq(code(pristine()), null, 'control: synthetic === true passes');
});

test('refusal unknown_format: unknown format or version string', () => {
  ['icn.m3c-presentation-export.v1', 'icn.m3c-presentation-export.v0-rehearsal ', 'ICN.M3C-PRESENTATION-EXPORT.V0-REHEARSAL', '', 7, null].forEach((f) => {
    eq(code(mutated((m) => { m.format = f; })), 'unknown_format', 'format ' + JSON.stringify(f));
  });
  eq(code(mutated((m) => { delete m.format; })), 'unknown_format', 'missing format');
  eq(code(pristine()), null, 'control');
});

test('refusal unknown_key: an extra key at EVERY depth (checked by the schema checker itself)', () => {
  const where = {
    top: (m) => { m.extra = 'x'; },
    provenance: (m) => { m.provenance.extra = 'x'; },
    step: (m) => { m.steps[3].extra = 'x'; },
    facts: (m) => { m.steps[5].facts.extra = 1; },
    factsEveryStep: null,
    labels: (m) => { m.steps[6].asserted_labels.extra = 'x'; },
    disclosure: (m) => { m.disclosure.extra = false; }
  };
  Object.keys(where).filter((k) => where[k]).forEach((k) => {
    const v = mutated(where[k]);
    eq(mod().checkSchema(v).code, 'unknown_key', 'checkSchema: ' + k);
    eq(code(v), 'unknown_key', 'validate: ' + k);
  });
  for (let i = 0; i < 7; i++) {
    eq(mod().checkSchema(mutated((m) => { m.steps[i].facts.extra = 1; })).code, 'unknown_key', 'extra fact in step ' + (i + 1));
    eq(mod().checkSchema(mutated((m) => { m.steps[i].extra = 1; })).code, 'unknown_key', 'extra key in step ' + (i + 1));
    eq(mod().checkSchema(mutated((m) => { m.steps[i].asserted_labels.extra = 'NEVER'; })).code, 'unknown_key', 'extra label in step ' + (i + 1));
  }
  // an extra key carrying a whole log-like blob is also refused (by whichever earlier check it trips)
  ok(code(mutated((m) => { m.context_log = ['aa'.repeat(40)]; })) !== null, 'a smuggled log field is refused');
  eq(mod().checkSchema(pristine()), null, 'control');
});

test('refusal labels_incomplete: any of the five labels missing, or the labels object missing', () => {
  mod().LABEL_KEYS.forEach((k) => {
    for (const i of [0, 3, 6]) {
      const v = mutated((m) => { delete m.steps[i].asserted_labels[k]; });
      eq(mod().checkSchema(v).code, 'labels_incomplete', 'step ' + (i + 1) + ' lacks ' + k);
      eq(code(v), 'labels_incomplete');
    }
  });
  eq(code(mutated((m) => { delete m.steps[2].asserted_labels; })), 'schema', 'a step without the labels key is a missing step key');
  eq(code(mutated((m) => { m.steps[2].asserted_labels = null; })), 'labels_incomplete');
  eq(code(mutated((m) => { m.steps[2].asserted_labels = {}; })), 'labels_incomplete');
  eq(code(pristine()), null, 'control');
});

test('refusal remote_not_never: remotely_executed must be exactly NEVER on every step', () => {
  for (let i = 0; i < 7; i++) {
    ['YES', 'no', 'never', 'NEVER ', '', null, true].forEach((val) => {
      const v = mutated((m) => { m.steps[i].asserted_labels.remotely_executed = val; });
      eq(mod().checkSchema(v).code, 'remote_not_never', 'step ' + (i + 1) + ' = ' + JSON.stringify(val));
    });
  }
  eq(code(mutated((m) => { m.steps[4].asserted_labels.remotely_executed = 'YES'; })), 'remote_not_never');
  eq(code(pristine()), null, 'control');
});

test('refusal schema: label values outside the closed set, malformed facts and shapes', () => {
  const sch = (fn) => code(mutated(fn));
  eq(sch((m) => { m.steps[0].asserted_labels.fixture_only = 'YES'; }), 'schema');
  eq(sch((m) => { m.steps[0].asserted_labels.locally_executed = 'no'; }), 'schema');
  eq(sch((m) => { m.steps[0].asserted_labels.simulated = 'maybe'; }), 'schema');
  eq(sch((m) => { m.steps[0].asserted_labels.durably_verified = 'yes'; }), 'schema');
  eq(sch((m) => { stepFacts(m, 2).operation = '0909090'; }), 'schema', '7-hex hash');
  eq(sch((m) => { stepFacts(m, 2).operation = '0909090G'; }), 'schema', 'non-hex');
  eq(sch((m) => { stepFacts(m, 2).operation = '0909090A'; }), 'schema', 'uppercase hex');
  eq(sch((m) => { stepFacts(m, 2).quantity = -1; }), 'schema', 'negative');
  eq(sch((m) => { stepFacts(m, 2).quantity = 1.5; }), 'schema', 'fraction');
  eq(sch((m) => { stepFacts(m, 2).quantity = '4'; }), 'schema', 'string number');
  eq(mod().checkSchema(mutated((m) => { stepFacts(m, 2).quantity = 9007199254740993; })).code, 'schema', 'beyond safe integer (validate reports long_hex first; the schema checker alone refuses it too)');
  eq(code(mutated((m) => { stepFacts(m, 2).quantity = 9007199254740993; })), 'long_hex', 'and validate names the long number');
  eq(sch((m) => { stepFacts(m, 2).unit = 'tons'; }), 'schema', 'unknown unit');
  eq(sch((m) => { stepFacts(m, 3).record_equals_reserved = 'true'; }), 'schema', 'bool as string');
  eq(sch((m) => { stepFacts(m, 0).verdict = 'maybe'; }), 'schema', 'closed verdict');
  eq(sch((m) => { stepFacts(m, 5).reconcile = 'present'; }), 'schema', 'closed reconcile');
  eq(sch((m) => { delete stepFacts(m, 2).quantity; }), 'schema', 'missing fact');
  eq(sch((m) => { m.steps[0].name = 7; }), 'schema', 'non-string name');
  eq(mod().checkSchema(mutated((m) => { m.steps = 'none'; })).code, 'schema', 'steps not a list');
  eq(sch((m) => { delete m.steps[1].n; }), 'schema', 'missing step key');
  eq(sch((m) => { delete m.provenance.hashes; }), 'schema', 'missing provenance key');
  eq(mod().checkSchema(mutated((m) => { delete m.steps; })).code, 'schema', 'missing steps');
  eq(mod().validate([]).code, 'schema', 'an array is not an export');
  eq(mod().validate(null).code, 'schema');
  eq(mod().validate('x').code, 'schema');
  eq(sch((m) => { m.provenance.generator = 'someone else'; }), 'provenance_values');
  eq(sch((m) => { m.provenance.run_mode = 'live'; }), 'provenance_values');
  eq(sch((m) => { m.provenance.label_basis = 'verified by the viewer'; }), 'provenance_values');
  eq(sch((m) => { m.provenance.hashes = 'full hashes'; }), 'provenance_values');
  eq(sch((m) => { m.provenance.declared_base = 'main'; }), 'provenance_values', 'a declared base that is not the pinned one');
  eq(code(pristine()), null, 'control');
});

test('refusal not_established: missing, altered, reordered, extended or reduced is refused (compared verbatim)', () => {
  eq(mod().NOT_ESTABLISHED, NOT_ESTABLISHED_LITERAL, 'the module holds the producer\'s eight lines');
  eq(pristine().not_established, NOT_ESTABLISHED_LITERAL, 'the fixture carries exactly them');
  const ne = (fn) => code(mutated(fn));
  eq(ne((m) => { delete m.not_established; }), 'not_established', 'missing');
  eq(ne((m) => { m.not_established = []; }), 'not_established', 'empty');
  eq(ne((m) => { m.not_established.pop(); }), 'not_established', 'a line dropped');
  eq(ne((m) => { m.not_established.push('extra line'); }), 'not_established', 'a line added');
  eq(ne((m) => { m.not_established[0] = 'provider acceptance: represented'; }), 'not_established', 'a line altered');
  eq(ne((m) => { m.not_established[5] = 'settlement: represented'; }), 'not_established');
  eq(ne((m) => { m.not_established[7] = 'remote execution: possible'; }), 'not_established');
  eq(ne((m) => { m.not_established.reverse(); }), 'not_established', 'reordered');
  eq(ne((m) => { m.not_established[1] = m.not_established[1].toUpperCase(); }), 'not_established', 'case changed');
  eq(ne((m) => { m.not_established = 'none'; }), 'not_established', 'not a list');
  eq(ne((m) => { m.not_established[2] = 7; }), 'not_established', 'a non-string line');
  eq(code(pristine()), null, 'control');
});

test('refusal disclosure: every flag must be present and exactly false', () => {
  ['contains_full_context_log', 'contains_vote_bundles', 'contains_device_or_founder_keys'].forEach((k) => {
    eq(code(mutated((m) => { m.disclosure[k] = true; })), 'disclosure', k + ' true');
    eq(code(mutated((m) => { m.disclosure[k] = 'false'; })), 'disclosure', k + ' string');
    eq(code(mutated((m) => { m.disclosure[k] = 0; })), 'disclosure', k + ' zero');
    eq(code(mutated((m) => { m.disclosure[k] = null; })), 'disclosure', k + ' null');
    eq(code(mutated((m) => { delete m.disclosure[k]; })), 'disclosure', k + ' missing');
  });
  eq(code(mutated((m) => { delete m.disclosure; })), 'disclosure', 'section missing');
  eq(code(mutated((m) => { m.disclosure = []; })), 'disclosure', 'not an object');
  eq(code(pristine()), null, 'control');
});

test('refusal empty_export: an empty or step-less export is refused, never shown as "nothing wrong"', () => {
  eq(code({}), 'empty_export');
  eq(code(mutated((m) => { m.steps = []; })), 'empty_export');
  eq(mod().analyzeText('{}').code, 'empty_export');
  eq(code(pristine()), null, 'control');
});

test('refusal not_json: text that is not JSON', () => {
  ['', '{', 'not json', '<html></html>', '{"a":1,}'].forEach((s) => eq(mod().analyzeText(s).code, 'not_json', JSON.stringify(s)));
  eq(mod().analyzeText('null').code, 'schema', 'valid JSON that is not an export');
  eq(mod().analyzeText(TEXT()).ok, true, 'control');
});

test('refusal inconsistent_export: step order and count (a reservation without its read back and reconciliation)', () => {
  const inc = (fn) => code(mutated(fn));
  eq(inc((m) => { m.steps.splice(3, 2); }), 'inconsistent_export', 'read back and reconciliation dropped');
  eq(inc((m) => { m.steps.splice(3, 1); }), 'inconsistent_export', 'read back dropped');
  eq(inc((m) => { m.steps.splice(4, 1); }), 'inconsistent_export', 'reconciliation dropped');
  eq(inc((m) => { const s = m.steps; [s[3], s[4]] = [s[4], s[3]]; }), 'inconsistent_export', 'swapped');
  eq(inc((m) => { m.steps.push(JSON.parse(JSON.stringify(m.steps[2]))); }), 'inconsistent_export', 'an extra step');
  eq(inc((m) => { m.steps[5].result = 'reserved'; }), 'inconsistent_export', 'the refusal reported as a reservation');
  eq(inc((m) => { m.steps[5].kind = 'reservation'; }), 'inconsistent_export', 'the refusal reported with the reservation kind');
  eq(inc((m) => { m.steps[2].result = 'committed'; }), 'inconsistent_export', 'result outside the pair');
  eq(inc((m) => { m.steps[4].n = 9; }), 'inconsistent_export', 'wrong step number');
  eq(code(pristine()), null, 'control');
});

test('refusal inconsistent_export: every number rule, each on its own (shown as inconsistent, never as a result)', () => {
  const inc = (name, fn) => { const v = mutated(fn); eq(mod().checkSchema(v), null, name + ': stays schema-valid'); eq(mod().validate(v).code, 'inconsistent_export', name); return mod().checkNumbers(v).detail; };
  inc('step 3 available_after + quantity != available_before', (m) => { stepFacts(m, 2).available_after = 15; });
  inc('step 7 available_after + quantity != available_before', (m) => { stepFacts(m, 6).available_after = 12; });
  inc('step 3 revision_after != before + 1', (m) => { stepFacts(m, 2).pool_revision_after = 2; });
  inc('step 3 revision_after == before', (m) => { stepFacts(m, 2).pool_revision_after = 0; });
  inc('step 7 revision_after != before + 1', (m) => { stepFacts(m, 6).pool_revision_after = 5; });
  inc('step 3 quantity zero', (m) => { const f = stepFacts(m, 2); f.quantity = 0; f.available_after = f.available_before; });
  inc('step 7 quantity zero', (m) => { const f = stepFacts(m, 6); f.quantity = 0; f.available_after = f.available_before; });
  inc('stale expected == actual', (m) => { stepFacts(m, 5).actual_pool_revision = stepFacts(m, 5).expected_pool_revision; });
  inc('stale actual != expected + 1', (m) => { stepFacts(m, 5).actual_pool_revision = 4; });
  inc('stale expected != read back revision', (m) => { stepFacts(m, 5).expected_pool_revision = 0; stepFacts(m, 5).actual_pool_revision = 1; });
  inc('stale store_unchanged false', (m) => { stepFacts(m, 5).store_unchanged = false; });
  inc('stale operation_consumed true', (m) => { stepFacts(m, 5).operation_consumed = true; });
  inc('stale new_decision_required false', (m) => { stepFacts(m, 5).new_decision_required = false; });
  inc('step 7 starts at a revision other than the refusal named', (m) => { const f = stepFacts(m, 6); f.pool_revision_before = 1; f.pool_revision_after = 2; });
  inc('step 7 operation differs from the refused one', (m) => { stepFacts(m, 6).operation = 'deadbeef'; });
  inc('step 7 custodian differs', (m) => { stepFacts(m, 6).custodian = 'deadbeef'; });
  inc('read back operation differs', (m) => { stepFacts(m, 3).operation = 'deadbeef'; });
  inc('read back quantity differs', (m) => { stepFacts(m, 3).quantity = 3; });
  inc('read back pool_available differs', (m) => { stepFacts(m, 3).pool_available = 17; });
  inc('read back pool_revision differs', (m) => { stepFacts(m, 3).pool_revision = 2; });
  inc('read back record_equals_reserved false', (m) => { stepFacts(m, 3).record_equals_reserved = false; });
  inc('reconcile record_available_after differs', (m) => { stepFacts(m, 4).record_available_after = 15; });
  inc('reconcile pool_available differs', (m) => { stepFacts(m, 4).pool_available = 15; });
  inc('reconcile consumed_authentic false', (m) => { stepFacts(m, 4).consumed_authentic = false; });
  inc('reconcile record_equals_reserved false', (m) => { stepFacts(m, 4).record_equals_reserved = false; });
  inc('authorization revision != the reservation start', (m) => { stepFacts(m, 1).authorized_pool_revision = 1; });
  inc('more voters than eligible deciders', (m) => { stepFacts(m, 0).deciders_voted = 4; });
  inc('no eligible deciders', (m) => { const f = stepFacts(m, 0); f.deciders_eligible = 0; f.deciders_voted = 0; });
  inc('a failing verdict followed by reservations', (m) => { stepFacts(m, 0).verdict = 'fail'; });
  inc('narrow durability asserted on the reservation step', (m) => { m.steps[2].asserted_labels.durably_verified = 'narrow (clean close/reopen, one process)'; });
  inc('read back without the narrow durability label', (m) => { m.steps[3].asserted_labels.durably_verified = 'no'; });
  inc('reconciliation without the narrow durability label', (m) => { m.steps[4].asserted_labels.durably_verified = 'no'; });
  inc('narrow durability asserted on the refusal', (m) => { m.steps[5].asserted_labels.durably_verified = 'narrow (clean close/reopen, one process)'; });
  eq(mod().checkNumbers(pristine()), null, 'control');
});

test('refusal inconsistent_export: each cross-step rule fires when it is the ONLY rule violated (named by its own detail)', () => {
  // Each case edits every downstream number so that exactly one rule is left refusing.
  const only = (name, want, fn) => {
    const v = mutated(fn);
    eq(mod().checkSchema(v), null, name + ': schema-valid');
    const r = mod().checkNumbers(v);
    ok(r && r.code === 'inconsistent_export', name + ': refused');
    ok(want.test(r.detail), name + ': refused by the intended rule, not another: ' + r.detail);
  };
  const shiftStale = (m, expected) => { const s = stepFacts(m, 5), a = stepFacts(m, 6); s.expected_pool_revision = expected; s.actual_pool_revision = expected + 1; a.pool_revision_before = expected + 1; a.pool_revision_after = expected + 2; };
  only('step 3 sum', /^step 3: available_after \+ quantity/, (m) => { const r = stepFacts(m, 2); r.available_after = 15; stepFacts(m, 3).pool_available = 15; stepFacts(m, 4).record_available_after = 15; stepFacts(m, 4).pool_available = 15; });
  only('step 3 revision', /^step 3: pool_revision_after/, (m) => { stepFacts(m, 2).pool_revision_after = 2; stepFacts(m, 3).pool_revision = 2; shiftStale(m, 2); });
  only('step 3 quantity zero', /^step 3: quantity is zero/, (m) => { const r = stepFacts(m, 2); r.quantity = 0; r.available_after = 20; stepFacts(m, 3).quantity = 0; stepFacts(m, 3).pool_available = 20; stepFacts(m, 4).record_available_after = 20; stepFacts(m, 4).pool_available = 20; });
  only('step 7 sum', /^step 7: available_after \+ quantity/, (m) => { stepFacts(m, 6).available_after = 12; });
  only('step 7 revision', /^step 7: pool_revision_after/, (m) => { stepFacts(m, 6).pool_revision_after = 5; });
  only('step 7 quantity zero', /^step 7: quantity is zero/, (m) => { const r = stepFacts(m, 6); r.quantity = 0; r.available_after = r.available_before; });
  only('read back pool_available', /^step 4:/, (m) => { stepFacts(m, 3).pool_available = 17; stepFacts(m, 4).pool_available = 17; });
  only('read back pool_revision', /^step 4:/, (m) => { stepFacts(m, 3).pool_revision = 2; shiftStale(m, 2); });
  only('stale expected is not the read back revision', /^step 6: stale numbers/, (m) => { shiftStale(m, 0); });
  only('stale actual is not expected + 1', /^step 6: stale numbers/, (m) => { const s = stepFacts(m, 5), a = stepFacts(m, 6); s.actual_pool_revision = 5; a.pool_revision_before = 5; a.pool_revision_after = 6; });
  only('step 7 starts elsewhere', /^step 7:/, (m) => { const a = stepFacts(m, 6); a.pool_revision_before = 3; a.pool_revision_after = 4; });
  only('step 2 authorized revision', /^step 2:/, (m) => { stepFacts(m, 1).authorized_pool_revision = 3; });
  only('stale flags', /^step 6: the refusal is not described/, (m) => { stepFacts(m, 5).new_decision_required = false; });
  only('durability label on the wrong step', /durability label/, (m) => { m.steps[0].asserted_labels.durably_verified = 'narrow (clean close/reopen, one process)'; });
  only('durability label missing on the reconciliation step', /^step 5: durability/, (m) => { m.steps[4].asserted_labels.durably_verified = 'no'; });
  only('durability label missing on the read back step', /^step 4: durability/, (m) => { m.steps[3].asserted_labels.durably_verified = 'no'; });
  // Redundancy note (pinned so it is not mistaken for a gap): "expected == actual" is also an
  // "actual != expected + 1" violation, so the dedicated rule can never be the only one refusing.
  eq(mod().checkNumbers(mutated((m) => { const s = stepFacts(m, 5); s.actual_pool_revision = s.expected_pool_revision; })).code, 'inconsistent_export');
  eq(mod().checkNumbers(pristine()), null, 'control');
});

test('order of checks: the first refusing checker names the file (synthetic, then format, then long hex, then words, then schema)', () => {
  const both = (fn) => code(mutated(fn));
  eq(both((m) => { m.provenance.synthetic = false; m.format = 'x'; m.extra = 1; }), 'not_synthetic');
  eq(both((m) => { m.format = 'x'; m.extra = 1; }), 'unknown_format');
  eq(both((m) => { m.extra = 'a'.repeat(40); }), 'long_hex');
  eq(both((m) => { m.extra = 'consent'; }), 'forbidden_word');
  eq(both((m) => { m.extra = 'plain'; }), 'unknown_key');
});

// ---------------------------------------------------------------------------
// D. analyzeText: the page-level pin is the LAST gate
// ---------------------------------------------------------------------------
test('pin gate: a schema-valid file that is not the pinned bytes is refused as "not the pinned file"', () => {
  const text = TEXT();
  const variants = {
    pretty4: JSON.stringify(JSON.parse(text), null, 4) + '\n',
    compact: JSON.stringify(JSON.parse(text)),
    trailingSpace: text.replace(/\n$/, ' \n'),
    crlf: text.replace(/\n/g, '\r\n'),
    noTrailingNewline: text.replace(/\n$/, ''),
    numberTweak: text.replace('"deciders_voted": 2', '"deciders_voted": 3'),
    reorderedKeys: JSON.stringify(Object.assign({ steps: JSON.parse(text).steps }, JSON.parse(text)), null, 2) + '\n'
  };
  Object.keys(variants).forEach((k) => {
    const v = JSON.parse(variants[k]);
    eq(mod().validate(v), { ok: true, code: null, detail: '' }, k + ' is schema-valid and consistent');
    const a = mod().analyzeText(variants[k]);
    eq([a.ok, a.code], [false, 'not_pinned_file'], k);
  });
  eq(mod().analyzeText(text).ok, true, 'control: the exact bytes pass');
});

test('pin gate: a duplicated key cannot hide behind JSON.parse (the byte pin refuses it)', () => {
  const text = TEXT();
  const dup = text.replace('"synthetic": true', '"synthetic": false,\n    "synthetic": true');
  ok(dup !== text, 'the duplicate was inserted');
  eq(mod().validate(JSON.parse(dup)).ok, true, 'JSON.parse keeps only the last value, so the parsed value validates');
  eq(mod().analyzeText(dup).code, 'not_pinned_file', 'but the bytes are not the pinned bytes');
});

// ---------------------------------------------------------------------------
// E. The rendered surface (node DOM harness)
// ---------------------------------------------------------------------------
async function open(opts) {
  const page = await loadShell(Object.assign({ msDir: MS, query: QUERY }, opts || {}));
  ok(page.errors.length === 0, 'script errors: ' + page.errors.join(' | '));
  return page;
}
const serve = (text) => ({ routes: (url) => (url.pathname.endsWith('/kernel-export.json') ? { status: 200, body: text } : null) });
const root = (x) => (x.document ? x.document : x);
const q = (x, sel) => root(x).querySelector(sel);
const qa = (x, sel) => root(x).querySelectorAll(sel);
function walk(node, fn) { node.childNodes.forEach((c) => { if (c.nodeType === 1) { fn(c); walk(c, fn); } }); }
function allEls(page) { const out = []; walk(page.document, (e) => out.push(e)); return out; }
function inside(el, pred) { for (let a = el; a && a.nodeType === 1; a = a.parentNode) { if (pred(a)) { return true; } } return false; }
// Text of a subtree, leaving out the two exempt nodes (the "does not show" catalog and the declared-base element).
function textExcludingExempt(root) {
  const out = [];
  (function go(n) {
    n.childNodes.forEach((c) => {
      if (c.nodeType === 3) { out.push(c.data); }
      else if (c.nodeType === 1) {
        if (c.getAttribute('id') === 'effect-does-not-show' || c.getAttribute('data-exempt') === 'declared-base') { out.push(' '); return; }
        go(c);
      }
    });
    out.push(' ');
  })(root);
  return out.join('').replace(/\s+/g, ' ').trim();
}
const secText = (page) => textExcludingExempt(page.byId('effect-section'));
const stepEls = (page) => qa(page, 'li[data-step]');
const polite = (page) => page.byId('effect-announce').textContent;
const assertive = (page) => page.byId('effect-alert').textContent;
const refusal = (page) => q(page, '#effect-refusal');

function refusalCases() {
  return {
    not_json: 'this is not json',
    empty_export: '{}',
    not_synthetic: JSON.stringify(mutated((m) => { m.provenance.synthetic = false; })),
    unknown_format: JSON.stringify(mutated((m) => { m.format = 'icn.other.v9'; })),
    long_hex: JSON.stringify(mutated((m) => { stepFacts(m, 2).operation = 'f'.repeat(64); })),
    forbidden_word: JSON.stringify(mutated((m) => { m.steps[0].name = 'a consent step'; })),
    unknown_key: JSON.stringify(mutated((m) => { m.steps[2].facts.note = 7; })),
    schema: JSON.stringify(mutated((m) => { stepFacts(m, 2).quantity = -4; })),
    provenance_values: JSON.stringify(mutated((m) => { m.provenance.run_mode = 'somewhere else'; })),
    labels_incomplete: JSON.stringify(mutated((m) => { delete m.steps[1].asserted_labels.simulated; })),
    remote_not_never: JSON.stringify(mutated((m) => { m.steps[4].asserted_labels.remotely_executed = 'YES'; })),
    not_established: JSON.stringify(mutated((m) => { m.not_established.pop(); })),
    disclosure: JSON.stringify(mutated((m) => { m.disclosure.contains_full_context_log = true; })),
    inconsistent_export: JSON.stringify(mutated((m) => { stepFacts(m, 2).available_after = 15; })),
    not_pinned_file: JSON.stringify(pristine(), null, 4) + '\n'
  };
}

const ANNOUNCE_SHOWN = 'Recorded rehearsal output shown: 7 steps from a synthetic run. Not live, unsigned. You took no part in this decision.';

test('surface: the pinned file is shown after exactly one same-origin GET of its own fixture', async () => {
  const page = await open();
  const sec = page.byId('effect-section');
  ok(sec && !sec.hidden, 'effect section visible');
  eq(page.requests.map((r) => [r.method, r.kind, r.path]), [['GET', 'fetch', '/member-shell/' + FIXTURE_REL]], 'the one request');
  eq(page.violations, [], 'no innerHTML / storage violations');
  eq(stepEls(page).length, 7, 'seven steps');
  eq(stepEls(page).map((s) => [s.getAttribute('data-kind'), s.getAttribute('data-result')]), mod().STEP_SPEC.map((s) => [s.kind, s.result]), 'in the closed order');
  ok(!refusal(page), 'not refused');
  const banner = page.byId('honesty-banner').textContent;
  ok(/Not live/.test(banner) && /unsigned/.test(banner) && /nothing on this page can be sent/.test(banner), 'banner: ' + banner);
  ok(page.byId('sync-section').hidden, 'the records-status panel (live sync) is hidden');
  ['standing-section', 'cards-section', 'decision-section'].forEach((id) => ok(page.byId(id).hidden, id + ' stays hidden'));
});

test('surface: the fixed "no part" statement is exact and sits above the first step and the provenance', async () => {
  const page = await open();
  const p = q(page, '#effect-no-part');
  eq(p.textContent, NO_PART);
  const order = allEls(page);
  const idx = (el) => order.indexOf(el);
  ok(idx(p) < idx(q(page, '#effect-provenance')) && idx(p) < idx(stepEls(page)[0]), 'document order');
  eq(qa(page, '#effect-no-part').length, 1, 'stated once');
});

test('surface: provenance — synthetic, declared base (exempt element), the computed SHA-256 and what it proves, recorded/not live/unsigned/custodian-local', async () => {
  const page = await open();
  const prov = q(page, '#effect-provenance');
  eq(q(page, '[data-provenance="recorded"]').textContent, RECORDED);
  ok(/^Synthetic: yes\./.test(q(page, '[data-provenance="synthetic"]').textContent), 'synthetic stated');
  eq(q(page, '[data-exempt="declared-base"]').textContent, DECLARED_BASE);
  eq(qa(page, '[data-exempt]').length, 1, 'exactly one exempt element');
  eq(q(page, '[data-sha256]').textContent, PIN, 'the hash shown is the computed (pinned) one');
  ok(/proves only that this is the pinned file/.test(q(page, '[data-provenance="hashmeaning"]').textContent), 'what the hash proves');
  ok(/producer's statement/.test(q(page, '[data-provenance="disclosure"]').textContent), 'disclosure flags are the producer\'s statement');
  eq(q(page, '[data-provenance="producer"]').textContent, PROVENANCE_PRODUCER, 'the producer is off main, feature-gated, not run by default CI');
  ok(prov.parentNode === page.byId('effect-body'), 'inside the body');
});

const EXPECTED_WORDS = ['Decided', 'Authorized', 'Reserved', 'Read back', 'Reconciled', 'Refused (pool changed)', 'Reserved after a new decision'];
const EXPECTED_SENTENCES = [
  'In this synthetic run, 2 of 3 synthetic deciders voted, and the custodian\'s library re-derived the verdict from the recorded votes: Pass.',
  'As recorded by the run, the authorization the custodian\'s library checked permitted ONE specific reservation attempt, once, before time 1500 on the run\'s own clock, at pool revision 0.',
  'The custodian\'s local store recorded the reservation: 4 units. Available went from 20 to 16, and the pool revision from 0 to 1. Capacity was reduced and the operation was used up, in one local transaction.',
  'The same store, read again after a clean close and reopen in one process, shows that record: 4 units, pool available 16, pool revision 1.',
  'On the reopened store, the reconcile step reports the record as committed and consistent with the pool (pool available 16).',
  'The pool changed after the authorization was made: it expected revision 1 and the pool was at revision 2, so the custodian refused. Nothing was written and the operation was not used up. A new decision is required; this page offers no retry and no refresh.',
  'After the refusal, a new decision and authorization were made in the same synthetic run, and the custodian\'s local store recorded a reservation: 2 units. Available went from 13 to 11, and the pool revision from 2 to 3.'
];
// (simulated, durable) per step as asserted in the export; fixture-only no, locally yes, remote never throughout.
const EXPECTED_LABELS = [['Yes', 'No'], ['Yes', 'No'], ['No', 'No'], ['No', 'N'], ['No', 'N'], ['No', 'No'], ['Yes', 'No']];
const NARROW = 'Narrow (after a clean close and reopen in one process)';

test('surface: each step shows its closed word, its exact sentence, and the staleness refusal is a refusal', async () => {
  const page = await open();
  const els = stepEls(page);
  eq(els.map((s) => q(s, '[data-result-word]').textContent.replace(/^\S+ /, '')), EXPECTED_WORDS, 'closed words, in order');
  eq(els.map((s) => q(s, 'p.explain').textContent), EXPECTED_SENTENCES, 'exact sentences');
  eq(els.map((s) => s.getAttribute('data-step')), ['1', '2', '3', '4', '5', '6', '7']);
  eq(els.map((s) => q(s, 'h3').textContent), [1, 2, 3, 4, 5, 6, 7].map((n) => 'Step ' + n + ' of 7'));
  // Glyph plus words, never colour alone; only the refusal carries the warning glyph.
  eq(els.map((s) => q(s, '[data-result-word]').textContent.charAt(0)), ['●', '●', '●', '●', '●', '⚠', '●']);
  els.forEach((s) => ok(/^\S+ \S/.test(q(s, '[data-result-word]').textContent), 'glyph then words'));
  const stale = els[5];
  eq(stale.getAttribute('data-result'), 'stale_pool');
  ok(/decision-state warn/.test(q(stale, '[data-result-word]').getAttribute('class')), 'warn tone');
  ok(/Nothing was written/.test(q(stale, 'p.explain').textContent) && /A new decision is required/.test(q(stale, 'p.explain').textContent), 'a refusal that changed nothing and needs a new decision');
  ok(!/Reserved/.test(q(stale, '[data-result-word]').textContent), 'never rendered as a reservation');
  // positive control: the reservation steps are rendered as reservations, not refusals
  [2, 6].forEach((i) => ok(/Reserved/.test(q(els[i], '[data-result-word]').textContent) && !/warn/.test(q(els[i], '[data-result-word]').getAttribute('class')), 'step ' + (i + 1)));
});

test('surface: the request commitment is shown with the opaque note (and only there)', async () => {
  const page = await open();
  const notes = qa(page, '[data-note="opaque"]');
  eq(notes.map((n) => n.textContent), [OPAQUE_NOTE]);
  eq(notes[0].parentNode.getAttribute('data-kind'), 'authorization', 'inside the authorization step');
});

test('surface: numeric facts appear exactly as in the export; hashes in code elements; closed words through the catalog', async () => {
  const page = await open();
  const data = pristine();
  stepEls(page).forEach((li, i) => {
    const dts = li.querySelectorAll('dl[data-facts] dt'), dds = li.querySelectorAll('dl[data-facts] dd');
    const names = mod().STEP_SPEC[i].facts;
    eq(dts.length, names.length, 'step ' + (i + 1) + ' fact rows');
    names.forEach((name, k) => {
      const val = data.steps[i].facts[name];
      const want = typeof val === 'boolean' ? (val ? 'Yes' : 'No') : name === 'verdict' ? 'Pass' : name === 'unit' ? 'units' : name === 'reconcile' ? 'Absent' : String(val);
      eq(dds[k].textContent, want, 'step ' + (i + 1) + ' ' + name);
      if (typeof val === 'string' && /^[0-9a-f]{8}$/.test(val)) { eq(dds[k].children[0].localName, 'code', name + ' is a code element'); }
    });
  });
});

test('surface: every step shows the five-way label as "Asserted by the rehearsal", never as verified', async () => {
  const page = await open();
  stepEls(page).forEach((li, i) => {
    const rows = li.querySelectorAll('dl[data-labels] dd');
    eq(rows.length, 5, 'step ' + (i + 1) + ' has five label rows');
    eq(rows.map((r) => r.getAttribute('data-label')), ['fixture_only', 'simulated', 'locally_executed', 'durably_verified', 'remotely_executed']);
    const [sim, dur] = EXPECTED_LABELS[i];
    eq(rows.map((r) => r.textContent), [
      'Asserted by the rehearsal: No', 'Asserted by the rehearsal: ' + sim, 'Asserted by the rehearsal: Yes',
      'Asserted by the rehearsal: ' + (dur === 'N' ? NARROW : dur), 'Asserted by the rehearsal: Never'], 'step ' + (i + 1) + ' labels');
    rows.forEach((r) => ok(!/verified/i.test(r.textContent), 'no "verified" in a label row'));
    li.querySelectorAll('dl[data-labels] dt').forEach((d) => ok(!/verified/i.test(d.textContent), 'no "verified" in a label name'));
  });
});

test('surface: the not_established block is rendered verbatim and in order', async () => {
  const page = await open();
  const items = qa(page, '#effect-not-established li').map((l) => l.textContent);
  eq(items, NOT_ESTABLISHED_LITERAL);
  eq(items, pristine().not_established);
  eq(q(page, '#effect-not-established h3').textContent, 'What this run did not establish');
});

test('surface: the "What this does not show" catalog is pinned verbatim in the page AND the i18n catalog', async () => {
  const page = await open();
  const sec = q(page, '#effect-does-not-show');
  eq(q(sec, 'h3').textContent, DNM_HEADING);
  eq(q(sec, 'p.explain').textContent, DNM_INTRO);
  const rows = qa(page, '#effect-does-not-show dd');
  eq(rows.map((r) => r.getAttribute('data-dnm')), Object.keys(DNM), 'rows in order');
  eq(rows.map((r) => r.textContent), Object.keys(DNM).map((k) => DNM[k][1]), 'texts');
  eq(qa(page, '#effect-does-not-show dt').map((r) => r.textContent), Object.keys(DNM).map((k) => DNM[k][0]), 'terms');
  eq(mod().DNM_ROWS, Object.keys(DNM));
  const en = page.window.ICNI18n.MESSAGES.en;
  const keys = Object.keys(en).filter((k) => k.indexOf('effect.dnm.') === 0).sort();
  const want = ['effect.dnm.heading', 'effect.dnm.intro'].concat(...Object.keys(DNM).map((k) => ['effect.dnm.' + k + '.term', 'effect.dnm.' + k + '.text'])).sort();
  eq(keys, want, 'the catalog keys');
  eq(en['effect.dnm.heading'], DNM_HEADING);
  eq(en['effect.dnm.intro'], DNM_INTRO);
  Object.keys(DNM).forEach((k) => { eq(en['effect.dnm.' + k + '.term'], DNM[k][0]); eq(en['effect.dnm.' + k + '.text'], DNM[k][1]); });
  // It is the block that makes the page fail the scan: removing the exemption would flag it.
  ok(mod().forbiddenInText(textExcludingExempt(q(page, '#effect-body')) + ' ' + sec.textContent).length >= 1, 'the catalog really names excluded concepts');
});

test('exempt text appears nowhere else: not in any other rendered text, announcement, refusal, catalog string or source', async () => {
  const exempt = [DNM_INTRO].concat(Object.keys(DNM).map((k) => DNM[k][1]));
  const page = await open();
  const en = page.window.ICNI18n.MESSAGES.en;
  const outside = [secText(page), polite(page), assertive(page), page.byId('honesty-banner').textContent];
  Object.keys(en).filter((k) => /^(effect\.|banner\.effect)/.test(k) && k.indexOf('effect.dnm.') !== 0).forEach((k) => outside.push(en[k]));
  // refused states too
  for (const text of ['{}', '', JSON.stringify(mutated((m) => { m.provenance.synthetic = false; }))]) {
    const p = await open(serve(text));
    outside.push(p.byId('effect-section').textContent, assertive(p), polite(p));
  }
  exempt.forEach((ex) => {
    outside.forEach((s) => ok(s.indexOf(ex) === -1, 'exempt text found outside the block: ' + ex.slice(0, 40) + ' in ' + s.slice(0, 60)));
    ok(page.byId('effect-does-not-show').textContent.indexOf(ex) !== -1, 'but it IS inside the block');
  });
  // And in the catalog source: each exempt value is defined exactly once (under its own key), nowhere reused.
  const src = fs.readFileSync(path.join(MS, 'i18n.js'), 'utf8');
  exempt.forEach((ex) => eq(src.split(ex).length - 1, 1, 'defined once in i18n.js: ' + ex.slice(0, 40)));
  const jsSrc = fs.readFileSync(path.join(MS, 'effect-evidence.js'), 'utf8') + fs.readFileSync(path.join(MS, 'shell.js'), 'utf8');
  exempt.forEach((ex) => ok(jsSrc.indexOf(ex) === -1, 'not hard-coded in a script: ' + ex.slice(0, 40)));
});

test('words: no forbidden word in any rendered state (shown and every refusal), outside the two exempt nodes', async () => {
  const states = {
    shown: TEXT(),
    empty: '{}', notJson: 'nope',
    notSynthetic: JSON.stringify(mutated((m) => { m.provenance.synthetic = false; }))
  };
  let scanned = 0;
  for (const k of Object.keys(states)) {
    const page = await open(serve(states[k]));
    const text = secText(page) + ' ' + polite(page) + ' ' + assertive(page);
    scanned += text.length;
    eq(mod().forbiddenInText(text), [], k + ': module list');
    FORBIDDEN_LITERAL.forEach((w) => ok(text.toLowerCase().indexOf(w) === -1, k + ': literal list has ' + w));
    ok(text.length > 200, k + ': a non-vacuous amount of text was scanned (' + text.length + ')');
  }
  ok(scanned > 3000, 'scanned ' + scanned);
  // Control: the scan DOES fire on text that contains a word (so "none found" is not vacuous).
  ok(mod().forbiddenInText('payment accepted').length === 2);
});

test('words: every effect.* catalog string except the exempt catalog is free of the forbidden words; every announcement template too', async () => {
  const page = await open();
  const en = page.window.ICNI18n.MESSAGES.en;
  const keys = Object.keys(en).filter((k) => /^(effect\.|banner\.effect$)/.test(k) && k.indexOf('effect.dnm.') !== 0);
  ok(keys.length > 80, 'catalog found: ' + keys.length);
  const bad = keys.filter((k) => mod().forbiddenInText(en[k]).length);
  eq(bad, [], 'catalog strings with a forbidden word');
  // every refusal reason, expanded, and both announcement templates expanded
  mod().REFUSAL_CODES.forEach((c) => ok(typeof en['effect.refuse.' + c] === 'string', 'reason for ' + c));
  const announced = mod().REFUSAL_CODES.map((c) => en['effect.announce.refused'].replace('{reason}', en['effect.refuse.' + c].replace('{error}', 'HTTP 404')))
    .concat([en['effect.announce.shown'].replace('{steps}', '7')]);
  announced.forEach((a) => eq(mod().forbiddenInText(a), [], 'announcement: ' + a));
  // no unreplaced placeholders in the strings the page fills (all params are supplied)
  const states = [TEXT(), '{}', JSON.stringify(mutated((m) => { m.disclosure.contains_vote_bundles = true; }))];
  for (const s of states) { const p = await open(serve(s)); ok(!/\{\w+\}/.test(p.byId('effect-section').textContent), 'no placeholder left'); }
});

test('words: no completion, fulfilment, delivery, acceptance, consent, approval or live claim; no approval/accept control or state', async () => {
  const page = await open();
  const text = textExcludingExempt(page.byId('effect-body')).replace(textExcludingExempt(page.byId('effect-not-established')), ' ');
  [/\bcomplet/i, /\bfulfil/i, /\bdeliver/i, /\bsettl(ed|ement)\b/i, /\bconsent/i, /\bapprov/i, /\baccept/i, /\bagree/i, /\bconfirm/i, /\bsubmit/i, /\bpaid\b/i].forEach((re) => {
    ok(!re.test(text), 'rendered text matches ' + re + ': ' + (text.match(re) || [])[0]);
  });
  // "settlement: not represented" is a closed not_established line (it is allowed there, verbatim); everything else is clean.
  ok(/settlement: not represented/.test(page.byId('effect-section').textContent), 'the not_established line is shown');
  // Live claims: "Not live" is the only place the word appears, and it is negated.
  (text.match(/[^.]*\blive\b[^.]*\./gi) || []).forEach((s) => ok(/not live|nothing on it is live|nothing here is live|not evidence that anything is real, live/i.test(s), 'live is only ever negated: ' + s));
  const section = page.byId('effect-section');
  eq(section.querySelectorAll('button, input, select, textarea, form, a, [role="button"], [onclick], [data-action]').length, 0, 'no control of any kind');
  eq(section.querySelectorAll('[tabindex]').length, 0, 'nothing focusable by tabindex');
  // The stale-pool step offers no refresh or retry control (D-INT-8).
  eq(stepEls(page)[5].querySelectorAll('button, a, input, form').length, 0);
});

test('surface: clicking anything on the page sends nothing and changes nothing', async () => {
  const page = await open();
  const before = page.serialize(page.byId('effect-section'));
  const n = page.requests.length;
  const els = [];
  walk(page.byId('effect-section'), (e) => els.push(e));
  for (const e of els) { await page.click(e); }
  eq(page.requests.length, n, 'no new request');
  eq(page.serialize(page.byId('effect-section')), before, 'unchanged');
  eq(page.violations, []);
});

test('a11y basics: one h1, landmarks, the section is a labelled region, heading order and document order', async () => {
  const page = await open();
  eq(qa(page, 'h1').length, 1, 'one h1');
  ok(q(page, 'main#main') && q(page, 'header') && q(page, 'footer') && qa(page, 'nav').length === 2, 'landmarks');
  const sec = page.byId('effect-section');
  eq(sec.localName, 'section');
  eq(sec.getAttribute('aria-labelledby'), 'effect-h');
  ok(page.byId('effect-h') && page.byId('effect-h').localName === 'h2', 'labelled by an h2');
  eq(qa(page, '#effect-section h2').length, 1, 'one h2');
  ['effect-steps', 'effect-not-established', 'effect-does-not-show'].forEach((id) => ok(page.byId(id).getAttribute('aria-labelledby') && page.byId(page.byId(id).getAttribute('aria-labelledby')), id + ' labelled'));
  // heading levels never skip: h2 -> h3 -> h4
  const levels = [];
  walk(sec, (e) => { if (/^h[1-6]$/.test(e.localName)) { levels.push(Number(e.localName[1])); } });
  let prev = 2;
  levels.forEach((l) => { ok(l <= prev + 1, 'heading level jumps: ' + levels.join(',')); prev = l; });
  eq(levels[0], 2);
  // focus order = document order, with no positive tabindex and no focusable control inside the surface
  const order = allEls(page);
  const at = (id) => order.indexOf(page.byId(id));
  const seq = ['effect-h', 'effect-no-part', 'effect-provenance', 'effect-steps-h', 'effect-steps', 'effect-not-established', 'effect-does-not-show', 'effect-announce', 'effect-alert'].map(at);
  ok(seq.every((x) => x > -1) && seq.every((x, i) => i === 0 || x > seq[i - 1]), 'document order: ' + seq.join(','));
  ok(order.every((e) => !(e.hasAttribute('tabindex') && Number(e.getAttribute('tabindex')) > 0)), 'no positive tabindex anywhere');
  eq(qa(page, '#effect-section h3, #effect-section h4').filter((h) => !h.textContent.trim()).length, 0, 'no empty headings');
});

test('announce: persistent regions exist in the static page; exactly one message per state (polite when shown, assertive when refused)', async () => {
  const html = fs.readFileSync(path.join(MS, 'index.html'), 'utf8');
  ok(/<p id="effect-announce"[^>]*role="status"[^>]*aria-live="polite"[^>]*aria-atomic="true"/.test(html), 'polite region in static index.html');
  ok(/<p id="effect-alert"[^>]*role="alert"[^>]*aria-live="assertive"[^>]*aria-atomic="true"/.test(html), 'assertive region in static index.html');
  const shown = await open();
  eq([polite(shown), assertive(shown)], [ANNOUNCE_SHOWN, ''], 'shown: one polite message');
  ok(shown.byId('effect-announce').parentNode === shown.byId('effect-section') && shown.byId('effect-alert').parentNode === shown.byId('effect-section'), 'regions live outside the re-rendered body');
  const refused = await open(serve(JSON.stringify(mutated((m) => { m.provenance.synthetic = false; }))));
  eq([polite(refused), assertive(refused)], ['', 'Nothing is shown. ' + SYNTH_REFUSAL], 'refused: one assertive message');
  // decision-surface regions are never touched by this surface
  eq(['decision-announce', 'decision-alert', 'decision-status'].map((id) => shown.byId(id).textContent), ['', '', '']);
});

test('refusals: every refusal code, rendered — exact code, exact reason, nothing from the file shown, one assertive message, a visible positive control', async () => {
  const en = (await open()).window.ICNI18n.MESSAGES.en;
  const cases = refusalCases();
  eq(Object.keys(cases).sort(), mod().REFUSAL_CODES.filter((c) => c !== 'load_failed').sort(), 'every refusal code has a rendered case');
  const secret = ['e402fa74', '408ad2bb', '99eb4a06', 'Decided', 'Reconciled', PIN, DECLARED_BASE];
  for (const c of Object.keys(cases)) {
    const page = await open(serve(cases[c]));
    const r = refusal(page);
    ok(r, c + ': refusal shown');
    eq(r.getAttribute('data-refusal-code'), c, c + ': code');
    eq(r.textContent, '⚠ ' + en['effect.refuse.' + c], c + ': exact visible reason with a warning glyph');
    eq(stepEls(page).length, 0, c + ': no step rendered');
    eq(qa(page, '#effect-provenance, #effect-not-established, #effect-does-not-show, #effect-no-part').length, 0, c + ': no provenance or catalog block rendered');
    const text = page.byId('effect-section').textContent;
    secret.forEach((s) => ok(text.indexOf(s) === -1, c + ': nothing from the file is shown (' + s + ')'));
    eq([polite(page), assertive(page)], ['', 'Nothing is shown. ' + en['effect.refuse.' + c]], c + ': one assertive message');
    eq(page.requests.length, 1, c + ': still exactly one request');
    eq(page.violations, [], c + ': no violations');
    // positive control: the SAME route mechanism serving the pristine text shows the steps
    const good = await open(serve(TEXT()));
    eq(stepEls(good).length, 7, c + ' control: pristine through the same mechanism is shown');
  }
  eq(en['effect.refuse.not_synthetic'], SYNTH_REFUSAL);
});

test('refusals: load failures (404, network reject, non-ok) are refused visibly with no content and nothing else requested', async () => {
  const en = (await open()).window.ICNI18n.MESSAGES.en;
  for (const [name, route] of [['404', { status: 404, body: 'Not Found' }], ['500', { status: 500, body: 'x' }], ['reject', 'reject']]) {
    const page = await open({ routes: (url) => (url.pathname.endsWith('/kernel-export.json') ? route : null) });
    const r = refusal(page);
    ok(r && r.getAttribute('data-refusal-code') === 'load_failed', name + ': load_failed');
    ok(/^⚠ The recorded output could not be loaded, so nothing is shown\. Technical detail: /.test(r.textContent), name + ': ' + r.textContent);
    eq(stepEls(page).length, 0, name + ': no steps');
    eq(page.requests.length, 1, name + ': one request');
    eq(polite(page), '', name + ': polite silent');
    ok(/^Nothing is shown\. The recorded output could not be loaded/.test(assertive(page)), name + ': assertive message');
  }
  void en;
});

test('guard in the page: run() refuses any other path BEFORE a request, and calls fetch exactly once for the pinned path', async () => {
  const page = await open({ query: '?mode=live' });   // module loaded, surface not mounted
  const EEp = page.window.ICNEffectEvidence;
  const t = page.window.ICNI18n.t;
  const mk = () => {
    const doc = page.document;
    const mkp = () => doc.createElement('p'), body = doc.createElement('div');
    return { document: doc, t, body, announce: mkp(), alert: mkp() };
  };
  const calls = [];
  for (const bad of ['fixtures/decision-walkthrough/context.json', '/v1/gov/me/standing', FIXTURE_REL + '?x', undefined]) {
    const env = Object.assign(mk(), { path: bad, fetch: (p) => { calls.push(p); return Promise.resolve({ ok: true, text: () => Promise.resolve(TEXT()) }); } });
    const res = await EEp.run(env);
    eq(res, { state: 'refused', code: 'load_failed' }, 'refused: ' + bad);
  }
  eq(calls, [], 'fetch never called for a refused path');
  const env = Object.assign(mk(), { path: FIXTURE_REL, fetch: (p) => { calls.push(p); return Promise.resolve({ ok: true, text: () => Promise.resolve(TEXT()) }); } });
  eq(await EEp.run(env), { state: 'shown', code: null });
  eq(calls, [FIXTURE_REL], 'fetch called once with the pinned path');
  const throwing = Object.assign(mk(), { path: FIXTURE_REL, fetch: () => { throw new Error('boom'); } });
  eq(await EEp.run(throwing), { state: 'refused', code: 'load_failed' }, 'a synchronous fetch failure is a visible refusal');
});

test('reachability: the surface exists only for ?mode=demo&surface=effect; no other URL shows it or requests its fixture, and nothing links to it', async () => {
  const others = ['?mode=live&surface=effect', '?surface=effect', '?mode=live', '', '?mode=demo', '?mode=demo&set=community', '?mode=demo&surface=decision',
    '?mode=live&surface=organizer', '?mode=demo&surface=Effect', '?mode=demo&surface=effect2', '?mode=demo&surface=', '?mode=live&surface=decision'];
  for (const qs of others) {
    const page = await open({ query: qs });
    ok(page.byId('effect-section').hidden, qs + ': effect section hidden');
    eq(page.byId('effect-body').childNodes.length, 0, qs + ': nothing rendered');
    eq([polite(page), assertive(page)], ['', ''], qs + ': silent');
    ok(!page.requests.some((r) => /effect-evidence/.test(r.path)), qs + ': no effect fixture request');
    ok(!qa(page, 'a').some((a) => /surface=effect/.test(a.getAttribute('href') || '')), qs + ': no link points at the surface');
  }
  const live = await open({ query: '?mode=live&surface=effect' });
  eq(live.requests.length, 0, 'live mode with the parameter makes no request at all');
  const demo = await open({ query: '?mode=demo' });
  ok(!demo.byId('standing-section').hidden && !demo.byId('cards-section').hidden, 'default demo still renders standing + cards');
  const dec = await open({ query: '?mode=demo&surface=decision' });
  ok(!dec.byId('decision-section').hidden && dec.byId('effect-section').hidden, 'the decision walkthrough is unaffected and the effect surface is not shown with it');
  const html = fs.readFileSync(path.join(MS, 'index.html'), 'utf8');
  ok(!/href="[^"]*surface=effect/.test(html), 'index.html carries no link to the surface');
  const shellCode = fs.readFileSync(path.join(MS, 'shell.js'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '').replace(/(^|[^:\w"'])\/\/[^\n]*/g, '$1');
  ok(!/surface=effect/.test(shellCode), 'shell.js builds no link or URL to the surface (comments aside)');
});

test('network: no network-ish call other than the one fixture GET (fetch, XHR, beacon, websocket, form, navigation), no storage', async () => {
  const page = await open();
  eq(page.requests.filter((r) => r.kind !== 'fetch' || r.method !== 'GET').length, 0);
  eq(page.requests.length, 1);
  eq(page.violations, []);
  const src = fs.readFileSync(path.join(MS, 'effect-evidence.js'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '').replace(/(^|[^:\w"'])\/\/[^\n]*/g, '$1');
  // static lint of the module: no direct network, storage, timers, markup injection or listeners
  [/\binnerHTML\b/, /\bouterHTML\b/, /\binsertAdjacentHTML\b/, /\blocalStorage\b/, /\bsessionStorage\b/, /\bXMLHttpRequest\b/, /\bsendBeacon\b/, /\bWebSocket\b/, /\bEventSource\b/,
    /\bsetTimeout\b/, /\bsetInterval\b/, /\baddEventListener\b/, /\bDate\b/, /\bMath\.random\b/, /\blocation\b/, /\bwindow\.fetch\b/, /\bcrypto\.subtle\b/].forEach((re) => ok(!re.test(src), 'effect-evidence.js matches ' + re));
  eq((src.match(/\bfetch\b/g) || []).filter(Boolean).length > 0, true, 'the module reaches fetch only through env.fetch');
  ok(!/[^.\w]fetch\(/.test(src), 'no bare fetch( call in the module');
});

test('i18n: pseudo-locale flips every chrome string (no English left on screen); data stays as data', async () => {
  const page = await open({ query: QUERY + '&lang=qps-ploc' });
  const sec = page.byId('effect-section');
  ok(/^⟦.*⟧$/.test(page.byId('effect-h').textContent), 'heading wrapped');
  const chrome = qa(page, '#effect-section h2, #effect-section h3, #effect-section h4, #effect-section dt, #effect-section summary, #effect-section p');
  ok(chrome.length > 80, 'chrome elements found: ' + chrome.length);
  const unflipped = chrome.filter((e) => e.textContent.trim() !== '' && e.textContent.indexOf('⟦') === -1).map((e) => e.textContent.slice(0, 50));
  eq(unflipped, [], 'unextracted strings');
  ok(/^⟦.*⟧$/.test(polite(page)), 'the announcement is flipped too');
  eq(q(page, '[data-sha256]').textContent, PIN, 'the data (hash) is untouched');
  eq(qa(page, '#effect-not-established li').map((l) => l.textContent), NOT_ESTABLISHED_LITERAL, 'file lines are data, not translated');
  void sec;
});

test('i18n: every catalog key the module can ask for exists in English', async () => {
  const page = await open();
  const en = page.window.ICNI18n.MESSAGES.en;
  const need = ['effect.step.heading', 'effect.labels.heading', 'effect.label.row', 'effect.verdict.pass', 'effect.verdict.fail', 'effect.unit.units', 'effect.reconcile.absent',
    'effect.bool.yes', 'effect.bool.no', 'effect.labelvalue.yes', 'effect.labelvalue.no', 'effect.labelvalue.never', 'effect.labelvalue.narrow',
    'effect.noPart', 'effect.loading', 'effect.announce.shown', 'effect.announce.refused', 'effect.refuse.nothingShown', 'banner.effect', 'effect.heading', 'effect.explain'];
  mod().STEP_SPEC.forEach((s) => { need.push('effect.step.' + s.vocab + '.word', 'effect.step.' + s.vocab + '.meaning'); s.facts.forEach((f) => need.push('effect.fact.' + f)); });
  mod().LABEL_KEYS.forEach((k) => need.push('effect.label.' + k));
  mod().REFUSAL_CODES.forEach((c) => need.push('effect.refuse.' + c));
  eq(need.filter((k) => typeof en[k] !== 'string' || en[k] === ''), [], 'missing catalog keys');
  eq(en['effect.noPart'], NO_PART);
});

test('regression: the decision walkthrough and ordinary demo are untouched in structure (script order, the shared live regions, section ids)', async () => {
  const page = await open({ query: '?mode=demo&surface=decision' });
  const i = page.scripts.indexOf('decision-walkthrough.js'), j = page.scripts.indexOf('effect-evidence.js'), k = page.scripts.indexOf('shell.js');
  ok(i !== -1 && j !== -1 && k !== -1 && i < k && j < k, 'both pure modules load before shell.js: ' + page.scripts.join(','));
  ok(page.byId('decision-announce') && page.byId('decision-alert') && page.byId('decision-status'), 'decision regions intact');
  eq(qa(page, 'h1').length, 1);
});


// ---------------------------------------------------------------------------
// Follow-up (independent review F1-F5)
// ---------------------------------------------------------------------------
const prevSib = (n) => { const k = n.parentNode.childNodes; return k[k.indexOf(n) - 1] || null; };
const AFFORDANCE = /\b(retry|re-?try|refresh|try again|reload|resubmit|update|resend|submit)\b/i;
const STALE_SENTENCE_TAIL = 'this page offers no retry and no refresh.';
const INTERACTIVE = 'button, input, select, textarea, form, a, area, summary, details, [role="button"], [role="link"], [tabindex], [onclick], [data-action], [contenteditable]';

// Every rendered state of the surface: shown, every refusal, load failures, empty, and loading.
async function everyState() {
  const out = [];
  out.push(['shown', await open()]);
  const cases = refusalCases();
  for (const c of Object.keys(cases)) { out.push(['refused:' + c, await open(serve(cases[c]))]); }
  out.push(['refused:zero-byte', await open(serve(''))]);
  for (const [name, route] of [['404', { status: 404, body: 'Not Found' }], ['500', { status: 500, body: 'x' }], ['reject', 'reject']]) {
    out.push(['load:' + name, await open({ routes: (url) => (url.pathname.endsWith('/kernel-export.json') ? route : null) })]);
  }
  // loading: a fetch that never resolves, driven through run() on a fresh document
  const live = await open({ query: '?mode=live' });
  const doc = live.document;
  const body = doc.createElement('div'), announce = doc.createElement('p'), alert = doc.createElement('p');
  doc.body.appendChild(body);
  live.window.ICNEffectEvidence.run({ document: doc, t: live.window.ICNI18n.t, body, announce, alert, path: FIXTURE_REL, fetch: () => new Promise(() => {}) });
  out.push(['loading', { loading: body, document: doc, requests: [], serialize: (n) => live.serialize(n) }]);
  return out;
}

test('F1 no control in ANY state: only a bare native details/summary is allowed (refusal states), no handler attribute, no retry/refresh/update affordance or wording', async () => {
  const states = await everyState();
  eq(states.length, 1 + 15 + 1 + 3 + 1, 'every state was exercised');
  for (const [name, page] of states) {
    const root = page.loading || page.byId('effect-section');
    const els = [];
    walk(root, (e) => els.push(e));
    // 1. interactive elements: none, except exactly one details with exactly one leading summary, both attribute-free, in refusal/load states only.
    const inter = els.filter((e) => e.matches(INTERACTIVE));
    const refusedState = /^(refused|load):/.test(name);
    if (refusedState) {
      eq(inter.map((e) => e.localName), ['details', 'summary'], name + ': only the native details + summary');
      const [det, sum] = inter;
      eq([det.attrs.size, sum.attrs.size], [0, 0], name + ': details and summary carry no attribute (no open, no handler)');
      ok(det.children[0] === sum, name + ': the summary is the details\' first child');
      ok(sum.textContent === 'Show technical detail' && sum.children.length === 0, name + ': summary is plain text');
      eq(det.querySelectorAll(INTERACTIVE).length, 1, name + ': nothing interactive inside the details besides the summary');
    } else {
      eq(inter.map((e) => e.localName), [], name + ': no interactive element at all');
    }
    // 2. no inline handler of any kind and no script/style/img/iframe/object/embed/link element anywhere in the surface
    els.forEach((e) => {
      e.attrs.forEach((v, k) => ok(!/^on/i.test(k), name + ': handler attribute ' + k + ' on <' + e.localName + '>'));
      ok(!/^(script|style|img|iframe|object|embed|link|video|audio|canvas|svg)$/.test(e.localName), name + ': <' + e.localName + '> in the surface');
    });
    // 3. no retry / refresh / update wording or affordance (D-INT-8), in the rendered text outside the exempt catalog;
    //    the only allowed occurrence is the pinned negation in the stale-pool step.
    let text = textExcludingExempt(root);
    text = text.split(STALE_SENTENCE_TAIL).join(' ');
    ok(!AFFORDANCE.test(text), name + ': affordance wording: ' + (text.match(AFFORDANCE) || [])[0]);
    // 4. the surface sends nothing and clicking every element changes nothing
    if (page.byId) {
      const before = page.serialize(root), n = page.requests.length;
      for (const e of els) { await page.click(e); }
      eq(page.requests.length, n, name + ': click-everything made no request');
      eq(page.serialize(root), before, name + ': click-everything changed nothing');
      eq(page.violations, [], name + ': no violations');
    }
  }
  // positive controls for the scan itself
  ok(AFFORDANCE.test('Try again') && AFFORDANCE.test('please refresh') && AFFORDANCE.test('Retry'), 'the wording scan fires on the words');
  const shown = states[0][1];
  ok(shown.byId('effect-section').matches('section') && shown.byId('effect-body').querySelectorAll('li[data-step]').length === 7, 'the shown state really is the full state');
});

test('F1 the allowance is pinned: a refusal contains exactly one details, and the shown state none', async () => {
  const states = await everyState();
  states.forEach(([name, page]) => {
    if (page.loading) { eq(page.loading.querySelectorAll('details, summary').length, 0, name); return; }
    eq(page.byId('effect-section').querySelectorAll('details').length, /^(refused|load):/.test(name) ? 1 : 0, name + ': details count');
  });
});

test('F2 the "No" label rows carry one fixed plain sentence on every step, pinned verbatim in the page and the catalog', async () => {
  const page = await open();
  const notes = qa(page, '[data-note="label-no"]');
  eq(notes.map((n) => n.textContent), new Array(7).fill(LABEL_NO_NOTE), 'one per step');
  notes.forEach((n) => { eq(n.parentNode.getAttribute('data-step') !== null, true); eq(prevSib(n).textContent, 'Five-way label for this step', 'directly under the label heading'); eq(n.nextSibling.getAttribute('data-labels'), '', 'directly above the label rows'); });
  eq(page.window.ICNI18n.MESSAGES.en['effect.labels.noMeaning'], LABEL_NO_NOTE);
  eq(mod().forbiddenInText(LABEL_NO_NOTE), [], 'inside the word scan rules');
  // it must not use the exempt catalog's words
  ok(!/verified/i.test(LABEL_NO_NOTE), 'no "verified"');
});

test('F3 refusal states say nothing was shown: heading, lead-in and the read/sent wording; the shown state keeps its own', async () => {
  const shown = await open();
  eq(shown.byId('effect-h').textContent, SHOWN_HEADING);
  eq(shown.byId('effect-explain').textContent, "This page shows the recorded output of one local run with synthetic keys. It is read-only: it has no control that sends anything, and nothing on it is live.");
  const cases = refusalCases();
  for (const c of Object.keys(cases)) {
    const page = await open(serve(cases[c]));
    eq(page.byId('effect-h').textContent, REFUSED_HEADING, c + ': heading');
    eq(page.byId('effect-explain').textContent, REFUSED_LEAD, c + ': lead-in');
    eq(q(page, '#effect-refusal').nextSibling.textContent, NOTHING_SHOWN, c + ': read/sent wording');
    ok(!/returned|shows the recorded/i.test(page.byId('effect-section').textContent), c + ': no wording that implies content was shown');
    ok(!/anywhere/.test(page.byId('effect-section').textContent), c + ': the loose "nowhere/anywhere" wording is gone');
    // The fixed "no part" statement is NOT shown here: it says "The votes shown ...", which would imply a decision was displayed.
    eq(qa(page, '#effect-no-part').length, 0, c + ': no "no part" statement in a refusal (truthfulness: no votes are shown)');
  }
  const failed = await open({ routes: (url) => (url.pathname.endsWith('/kernel-export.json') ? 'reject' : null) });
  eq([failed.byId('effect-h').textContent, failed.byId('effect-explain').textContent], [REFUSED_HEADING, REFUSED_LEAD], 'load failure too');
  const en = shown.window.ICNI18n.MESSAGES.en;
  eq([en['effect.heading.refused'], en['effect.explain.refused'], en['effect.refuse.nothingShown']], [REFUSED_HEADING, REFUSED_LEAD, NOTHING_SHOWN]);
});

test('F4 the hash gate is described as covering the decoded text, in the page, the READMEs and the module', async () => {
  const page = await open();
  eq(q(page, '[data-provenance="sha256"] span').textContent, 'File SHA-256 (computed by this page from the decoded text of the file): ');
  const r1 = fs.readFileSync(path.join(MS, 'README.md'), 'utf8'), r2 = fs.readFileSync(path.join(MS, 'fixtures', 'effect-evidence', 'README.md'), 'utf8');
  ok(/decoded text/.test(r1) && /byte-order mark/.test(r1) && /invalid UTF-8/.test(r1), 'member-shell README states the decoding caveat');
  ok(!/refuses any other bytes/.test(r1) && !/is not the pinned bytes/.test(r1), 'the byte claim is gone');
  ok(/decoded text/.test(r2) && /BOM/.test(r2) && /U\+FFFD/.test(r2), 'fixture README states the caveat');
});

test('F5 step 2 reads as what the run recorded; the declared base sits beside a note saying it is a tag name, not a status', async () => {
  const page = await open();
  ok(/^As recorded by the run, the authorization .* permitted ONE specific reservation attempt/.test(q(stepEls(page)[1], 'p.explain').textContent), 'past, recorded sense');
  ok(!/\bpermits\b/.test(secText(page)), 'no present-tense "permits" anywhere');
  const note = q(page, '[data-provenance="basenote"]');
  eq(note.textContent, BASE_NOTE);
  eq(prevSib(note).getAttribute('data-provenance'), 'base', 'directly after the declared-base line');
  eq(mod().forbiddenInText(BASE_NOTE), [], 'inside the word scan rules');
});

// ---------------------------------------------------------------------------
(async () => {
  let pass = 0;
  const failures = [];
  for (const t of tests) {
    try { await t.fn(); pass++; console.log('  PASS', t.name); }
    catch (e) {
      const msg = String(e && e.message).length > 400 ? String(e.message).slice(0, 400) + '…' : String(e && e.message);
      failures.push(t.name + ' — ' + msg); console.log('  FAIL', t.name, '—', msg);
    }
  }
  console.log('\n' + pass + ' passed, ' + failures.length + ' failed, ' + tests.length + ' total');
  if (failures.length) { console.log('TESTS_FAILED'); process.exit(1); }
  console.log('ALL_TESTS_PASSED');
})();
