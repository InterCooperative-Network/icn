/* ICN member-shell — readable-requirement presenter v0 tests (`?mode=demo&surface=requirement`).
 *
 * DEV/TEST TOOL — NOT part of the member shell, NOT loaded by index.html, NOT
 * shipped. Dependency-free: plain node (v22), no npm, no browser, no network.
 * The pure decode/check/evaluate core is required directly (each checker is
 * tested alone, with a positive control and an ISOLATION proof: the one thing
 * flipped is refused by exactly one checker and every other checker still
 * passes); the rendered surface is driven through dom-harness.cjs.
 *
 *   node web/member-shell/requirement-evidence.test.cjs
 *   MS_DIR=/path/to/copy node web/member-shell/requirement-evidence.test.cjs   # mutation runs
 *
 * Exits 0 and prints ALL_TESTS_PASSED only if every assertion holds.
 *
 * CI: no workflow step runs this file. It is a local gate until a step is
 * separately authorized. The node DOM harness is NOT a browser: it proves
 * rendering logic, text and request behaviour, not layout, focus visibility,
 * contrast or assistive-technology behaviour.
 *
 * All expectations below are INDEPENDENT literals or are recomputed with
 * node:crypto here; nothing is read back from the module under test as its own
 * oracle (the module's own constants are compared against these literals).
 */
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const cp = require('node:child_process');

const MS = path.resolve(process.env.MS_DIR || __dirname);
const { loadShell } = require(path.join(__dirname, 'dom-harness.cjs'));
const FIXTURE_REL = 'fixtures/requirement-evidence/export.json';
const FIXTURE = path.join(MS, FIXTURE_REL);
const QUERY = '?mode=demo&surface=requirement';

// ---------------------------------------------------------------------------
// Independent literals (NOT read from the module under test).
// ---------------------------------------------------------------------------
const PIN = '238045273d1d56e0f4215168580b27e18c2861751ab177ad64082502a4dbebc1';
// IA-R0 pinned vector (t_ia_02_pinned_vector, tag s47-accepted-ia-r0).
const PIN_BYTES = '010010726573657276652d636170616369747900000000000000040005756e6974737171717171717171717171717171717171717171717171717171717171717171000d50696e6e656420766563746f720027466978656420726571756972656d656e7420666f722074686520656e636f64696e672070696e2e';
const PIN_RH = '3464823ff90bb5275a2b69b375eb6be9c249ebd1139e64700018b8f6949727c4';
const PIN_REQUEST_COMMITMENT = '56f429daa1f12c57da9517c36f6edbb84ef8e54057d841c487c3a6b3308fdf6b';
const PIN_EFFECT_COMMITMENT = '9add422b728b6c39a8cba4c5cfacceee0977e9bf75dda787705710ba4e55a96a';
const FORMAT = 'icn.ia-r0-requirement-export.v0-rehearsal';
const BANNER = 'synthetic rehearsal; no human voted';
const DECLARED_BASE = 's47-accepted-ia-r0 (declared constant, not measured)';
const REQ_DOMAIN = 'icn.rehearsal.requirement.v0';
const COMMIT_DOMAIN = 'icn.authz-store.v0.reservation-request';
const H = (b) => Buffer.alloc(32, b).toString('hex');

// Pinned page sentences (also pinned in the i18n catalog below).
const S = {
  heading: 'A requirement checked against the record that carries its hash (synthetic rehearsal)',
  explain: 'This is a synthetic rehearsal. The page decodes one requirement from recorded bytes and compares those bytes with the hash a kernel record carries. It is read-only: it has no control that sends anything, and nothing on it is live.',
  syntheticNote: 'Synthetic rehearsal: every name, id and number below was invented for the rehearsal. This is a derived, unsigned, custodian-local summary.',
  noPerson: 'This page says nothing about any person. Nothing here records that anyone read this requirement or made any choice about it.',
  canonHeading: 'Canonical requirement, decoded from the exact bytes the kernel record commits to',
  explHeading: 'Explanation, not part of what was committed',
  explLead: 'The sentence below was written by this page from the decoded values above. It is not in the committed bytes, and no hash covers it.',
  explSentence: 'In plain words: a request to reserve 4 units from the pool whose id begins 71717171.',
  agreeMeaning: 'AGREE means only that the displayed bytes hash to the value the kernel record carries. For a number or an id it means only that the two values match.',
  holder: "This page's own reminder, not from the file: if a holder shows one requirement and signs another, the kernel takes what was signed. This page cannot detect that.",
  effectNote: 'The effect commitment is shown only. This page has no way to recompute it, so no comparison is made on it.',
  withheld: 'The displayed bytes do not match what the kernel record carries, so the requirement text is not shown. The comparisons below show which values differ.',
  refusedLead: 'This is a synthetic rehearsal viewer and it is read-only. No part of the file is shown, and nothing here is live.',
  refusedRead: 'One read of the pinned file was made. No data from you was sent.',
  announceShown: 'Checked: all 6 comparisons AGREE. Synthetic rehearsal; this says nothing about any person.',
  announceDisagree: 'A comparison DISAGREES. The requirement text is not shown. Synthetic rehearsal.',
  banner: 'Demo — a checked reading of one requirement from a synthetic rehearsal. Not live, unsigned, and nothing on this page can be sent.'
};

let RE = null;
let loadError = null;
try { RE = require(path.join(MS, 'requirement-evidence.js')); } catch (e) { loadError = e; }
function mod() { if (!RE) { throw new Error('requirement-evidence.js did not load: ' + (loadError && loadError.message)); } return RE; }

const tests = [];
function test(name, fn) { tests.push({ name, fn }); }
function ok(cond, msg) { if (!cond) { throw new Error(msg || 'assertion failed'); } }
function eq(a, b, msg) {
  const sa = JSON.stringify(a), sb = JSON.stringify(b);
  if (sa !== sb) { throw new Error((msg || 'not equal') + ': got ' + sa + ', want ' + sb); }
}

const BYTES = () => fs.readFileSync(FIXTURE);
const TEXT = () => BYTES().toString('latin1');
const pristine = () => JSON.parse(TEXT());
function mutated(fn) { const v = pristine(); fn(v); return v; }

// ---- independent preimage/digest helpers (node:crypto, Buffer) -------------
const sha = (buf) => crypto.createHash('sha256').update(buf).digest('hex');
const u16 = (n) => { const b = Buffer.alloc(2); b.writeUInt16BE(n); return b; };
const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b; };
const u64 = (n) => { const b = Buffer.alloc(8); b.writeBigUInt64BE(BigInt(n)); return b; };
const rhOfHex = (hex, domain) => sha(Buffer.concat([u32(Buffer.byteLength(domain || REQ_DOMAIN)), Buffer.from(domain || REQ_DOMAIN), Buffer.from(hex, 'hex')]));
function commitOf(e) {
  const d = Buffer.from(COMMIT_DOMAIN), k = e.kernel.decoded_request, u = Buffer.from(k.unit);
  return sha(Buffer.concat([u32(d.length), d, u16(0), Buffer.from(e.context.context_id_hex, 'hex'), Buffer.from(e.operation.operation_id_hex, 'hex'),
    Buffer.from(k.pool_id_hex, 'hex'), u64(e.operation.pool_revision_before), u64(k.quantity), u32(u.length), u, Buffer.from(e.kernel.request_params_hash_hex, 'hex'),
    Buffer.from(k.policy_hash_hex, 'hex')]));
}
const ZERO = '0'.repeat(64);
function safeDigests(e) {
  let rh = ZERO, cm = ZERO;
  try { rh = rhOfHex(e.requirement.bytes_hex, e.requirement.domain); } catch (x) { /* malformed: refused before hashing */ }
  try { cm = commitOf(e); } catch (x) { /* ditto */ }
  return [rh, cm];
}
const ev = (e) => { const d = safeDigests(e); return mod().evaluate(e, d[0], d[1]); };
const codes = (r) => (r.refusals || []).map((x) => x.code);
const disagreeing = (e) => { const r = ev(e); ok(r.ok, 'evaluate refused: ' + JSON.stringify(r.refusals)); return r.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id); };

// A "consistent forger": rewrites bytes AND every hash that covers them.
function rebind(e) {
  e.requirement.asserted_rh_hex = rhOfHex(e.requirement.bytes_hex);
  e.kernel.request_params_hash_hex = e.requirement.asserted_rh_hex;
  e.kernel.request_commitment_hex = commitOf(e);
  return e;
}

// ---- a requirement encoder with every override the negative tests need ------
function lp(b) { return Buffer.concat([u16(b.length), b]); }
function enc(o) {
  o = Object.assign({ version: 1, kind: 'reserve-capacity', qty: 4n, unit: 'units', pool: Buffer.alloc(32, 0x71), title: 'Pinned vector', desc: 'Fixed requirement for the encoding pin.' }, o || {});
  const b = (x) => (Buffer.isBuffer(x) ? x : Buffer.from(x, 'latin1'));
  return Buffer.concat([Buffer.from([o.version]), lp(b(o.kind)), u64(o.qty), lp(b(o.unit)), o.pool, lp(b(o.title)), lp(b(o.desc))]);
}
const dec = (buf) => mod().decodeRequirement(new Uint8Array(buf));

// ---- digest-path doubles -----------------------------------------------------
const realSubtle = () => globalThis.crypto.subtle;
function recordingSubtle(corrupt) {
  const calls = [];
  const s = {
    calls,
    digest(alg, data) {
      const i = calls.length;
      calls.push({ alg, bytes: Buffer.from(data) });
      return realSubtle().digest(alg, data).then((buf) => {
        if (corrupt && corrupt[i]) { const u = new Uint8Array(buf); u[0] ^= 1; return u.buffer; }
        return buf;
      });
    }
  };
  return s;
}

// ---------------------------------------------------------------------------
// A. The pinned fixture and the vectors
// ---------------------------------------------------------------------------
test('pin: the committed fixture is byte-for-byte the pinned file (SHA-256 literal in this test); ASCII, LF, one trailing newline', () => {
  const bytes = BYTES();
  eq(sha(bytes), PIN, 'fixture sha256 (node crypto, raw bytes)');
  eq(mod().PINNED_SHA256, PIN, 'the module pins the same value as this test');
  ok(bytes.every((b) => b < 0x80), 'ASCII only');
  ok(bytes.indexOf(13) === -1, 'LF only');
  ok(bytes[bytes.length - 1] === 10 && bytes[bytes.length - 2] !== 10, 'exactly one trailing newline');
  ok(!(bytes[0] === 0xef && bytes[1] === 0xbb), 'no byte-order mark');
  eq(JSON.stringify(pristine(), null, 2) + '\n', bytes.toString('latin1'), '2-space indent, fixed key order, no floats');
});

test('pin: the vector literals in the fixture are the IA-R0 pinned vector, and RH / request commitment recompute here', () => {
  const f = pristine();
  eq(f.requirement.bytes_hex, PIN_BYTES);
  eq(f.requirement.asserted_rh_hex, PIN_RH);
  eq(f.kernel.request_params_hash_hex, PIN_RH);
  eq(f.kernel.request_commitment_hex, PIN_REQUEST_COMMITMENT);
  eq(f.kernel.effect_commitment_hex, PIN_EFFECT_COMMITMENT);
  eq(rhOfHex(PIN_BYTES), PIN_RH, 'RH recomputed with node:crypto equals PIN_RH');
  eq(commitOf(f), PIN_REQUEST_COMMITMENT, 'the request commitment recomputed from the fixture fields equals the pin');
  eq([f.context.context_id_hex, f.operation.operation_id_hex, f.kernel.decoded_request.pool_id_hex, f.kernel.decoded_request.policy_hash_hex], [H(0x11), H(0x09), H(0x71), H(0x72)]);
  eq(enc().toString('hex'), PIN_BYTES, 'the test-side encoder reproduces the pinned bytes');
  eq(mod().commitmentPreimage(f).length, Buffer.from(mod().commitmentPreimage(f)).length);
  eq(Buffer.from(mod().commitmentPreimage(f)).toString('hex'), Buffer.concat([u32(38), Buffer.from(COMMIT_DOMAIN), u16(0), Buffer.alloc(32, 0x11), Buffer.alloc(32, 0x09), Buffer.alloc(32, 0x71), u64(0), u64(4), u32(5), Buffer.from('units'), Buffer.from(PIN_RH, 'hex'), Buffer.alloc(32, 0x72)]).toString('hex'), 'commitment preimage');
  eq(Buffer.from(mod().rhPreimage(REQ_DOMAIN, mod().hexToBytes(PIN_BYTES))).toString('hex'), Buffer.concat([u32(28), Buffer.from(REQ_DOMAIN), Buffer.from(PIN_BYTES, 'hex')]).toString('hex'), 'RH preimage = u32be(len(domain)) || domain || bytes');
});

test('pin: the spec fixture is labelled as such and the builder reproduces it byte-for-byte; both pins and the replace procedure are written down', () => {
  const readme = fs.readFileSync(path.join(MS, 'fixtures', 'requirement-evidence', 'README.md'), 'utf8');
  ok(readme.indexOf('spec-fixture-pre-producer, to be replaced byte-for-byte by the producer export') !== -1, 'label present verbatim');
  ok(readme.split(PIN).length >= 2, 'the pinned hash is named');
  ok(/PINNED_SHA256/.test(readme) && /\bPIN\b/.test(readme) && /Producer pin/.test(readme), 'both consumer pins and the producer pin named');
  ok(/placeholders, not run results/.test(readme), 'outcomes disclosed as placeholders');
  ok(/RAW BYTES/.test(readme) && /not\s+decoded text|never\s+decoded text/.test(readme), 'raw-byte gate stated');
  ok(/does \*\*not\*\* run/.test(readme) && /Node 20/.test(readme) && /digest_unavailable/.test(readme), 'CI / Node 20 / WebCrypto limits stated');
  const out = cp.execFileSync(process.execPath, [path.join(MS, 'fixtures', 'requirement-evidence', 'build-spec-fixture.cjs')], { encoding: 'utf8' });
  ok(out.indexOf(PIN) !== -1, 'a dry run of the builder prints the pinned sha: ' + out.trim());
});

test('sha256 gate input: the module hashes bytes, so a text-level hash cannot stand in (byte-level facts)', () => {
  // A BOM-prefixed copy decodes to the same text but hashes differently.
  const withBom = Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), BYTES()]);
  ok(sha(withBom) !== PIN && withBom.toString('utf8').replace(/^﻿/, '') === BYTES().toString('utf8'), 'same text, different bytes, different hash');
});

// ---------------------------------------------------------------------------
// B. The fixture-only GET guard
// ---------------------------------------------------------------------------
test('guard: exactly one path is accepted; every look-alike is refused', () => {
  const g = (p) => mod().isRequirementFixturePath(p);
  eq(g(FIXTURE_REL), true, 'the pinned path');
  const bad = ['', 'fixtures/requirement-evidence/', 'fixtures/requirement-evidence/other.json', 'fixtures/requirement-evidence/export.json?x=1',
    'fixtures/requirement-evidence/export.json#a', '/fixtures/requirement-evidence/export.json', './fixtures/requirement-evidence/export.json',
    'fixtures/requirement-evidence/../requirement-evidence/export.json', 'https://example.test/fixtures/requirement-evidence/export.json',
    '//example.test/fixtures/requirement-evidence/export.json', 'Fixtures/requirement-evidence/export.json', 'fixtures/requirement-evidence/export.json ',
    ' fixtures/requirement-evidence/export.json', 'fixtures/effect-evidence/kernel-export.json', 'fixtures/decision-walkthrough/context.json',
    '/v1/gov/me/standing', null, undefined, 7, {}, ['fixtures/requirement-evidence/export.json']];
  bad.forEach((p) => eq(g(p), false, 'refused: ' + JSON.stringify(p)));
});

// ---------------------------------------------------------------------------
// C. The strict decoder (equal to the Rust RehearsalReadableRequirementV0::decode)
// ---------------------------------------------------------------------------
test('decoder: the pinned bytes decode to the pinned requirement (u64 as BigInt, text exact)', () => {
  const r = dec(Buffer.from(PIN_BYTES, 'hex'));
  ok(r.ok, 'decodes');
  eq([r.value.kind, r.value.quantityText, r.value.unit, r.value.poolIdHex, r.value.title, r.value.description],
    ['reserve-capacity', '4', 'units', H(0x71), 'Pinned vector', 'Fixed requirement for the encoding pin.']);
  ok(typeof r.value.quantity === 'bigint', 'quantity is a BigInt');
});

test('decoder: the T-IA-13 table, each case with its exact Rust variant (name and Debug text)', () => {
  const good = enc();
  const cases = [
    ['trailing byte', Buffer.concat([good, Buffer.from([0])]), 'TrailingBytes', 'TrailingBytes { extra: 1 }'],
    ['trailing bytes (3)', Buffer.concat([good, Buffer.from([1, 2, 3])]), 'TrailingBytes', 'TrailingBytes { extra: 3 }'],
    ['bad version 2', enc({ version: 2 }), 'BadVersion', 'BadVersion(2)'],
    ['bad version 0', enc({ version: 0 }), 'BadVersion', 'BadVersion(0)'],
    ['truncated by one byte', good.subarray(0, good.length - 1), 'Truncated', 'Truncated'],
    ['empty', Buffer.alloc(0), 'Truncated', 'Truncated'],
    ['version byte only', Buffer.from([1]), 'Truncated', 'Truncated'],
    ['control char in title', enc({ title: '\x01a' }), 'ControlChar', 'ControlChar { field: "title", offset: 0 }'],
    ['high byte in title', enc({ title: 'a\x80' }), 'HighByte', 'HighByte { field: "title", offset: 1 }'],
    ['DEL in title', enc({ title: 'ab\x7f' }), 'ControlChar', 'ControlChar { field: "title", offset: 2 }'],
    ['newline in description', enc({ desc: '\nd' }), 'ControlChar', 'ControlChar { field: "description", offset: 0 }'],
    ['high byte in description', enc({ desc: 'ab\xff' }), 'HighByte', 'HighByte { field: "description", offset: 2 }'],
    ['tab in description', enc({ desc: 'a\tb' }), 'ControlChar', 'ControlChar { field: "description", offset: 1 }'],
    ['over-length title (65)', enc({ title: 'x'.repeat(65) }), 'TextTooLong', 'TextTooLong { field: "title", max: 64 }'],
    ['over-length description (513)', enc({ desc: 'd'.repeat(513) }), 'TextTooLong', 'TextTooLong { field: "description", max: 512 }'],
    ['over-length kind label (33)', enc({ kind: 'k'.repeat(33) }), 'TextTooLong', 'TextTooLong { field: "kind", max: 32 }'],
    ['over-length unit label (33)', enc({ unit: 'u'.repeat(33) }), 'TextTooLong', 'TextTooLong { field: "unit", max: 32 }'],
    ['unknown kind', enc({ kind: 'transfer-credit' }), 'UnknownKind', 'UnknownKind'],
    ['empty kind label (UnknownKind, not TextEmpty)', enc({ kind: '' }), 'UnknownKind', 'UnknownKind'],
    ['kind with a high byte (UnknownKind)', enc({ kind: 'reserve\x80capacity' }), 'UnknownKind', 'UnknownKind'],
    ['kind in the wrong case', enc({ kind: 'Reserve-Capacity' }), 'UnknownKind', 'UnknownKind'],
    ['unknown unit', enc({ unit: 'furlongs' }), 'UnknownUnit', 'UnknownUnit'],
    ['unit in the wrong case', enc({ unit: 'Units' }), 'UnknownUnit', 'UnknownUnit'],
    ['zero quantity', enc({ qty: 0n }), 'ZeroQuantity', 'ZeroQuantity'],
    ['empty title', enc({ title: '' }), 'TextEmpty', 'TextEmpty { field: "title" }'],
    ['empty description', enc({ desc: '' }), 'TextEmpty', 'TextEmpty { field: "description" }'],
    ['0x1f in title (the last control char below space)', enc({ title: 'a\x1fb' }), 'ControlChar', 'ControlChar { field: "title", offset: 1 }'],
    ['0x80 in description (the first high byte)', enc({ desc: 'a\x80' }), 'HighByte', 'HighByte { field: "description", offset: 1 }']
  ];
  cases.forEach(([name, bytes, error, detail]) => {
    const r = dec(bytes);
    eq([r.ok, r.error, r.detail], [false, error, detail], name);
  });
});

test('decoder: check ORDER matches the Rust decoder (length bound before take; high byte before control; zero quantity before the unit is read)', () => {
  // A length field above the bound is TextTooLong even though the body is missing (truncated).
  const overTitleTruncated = Buffer.concat([enc().subarray(0, 1 + 2 + 16 + 8 + 2 + 5 + 32), u16(65)]);
  eq(dec(overTitleTruncated).detail, 'TextTooLong { field: "title", max: 64 }', 'bound before take');
  // ... but a length within bounds with a missing body is Truncated.
  const shortTitleTruncated = Buffer.concat([enc().subarray(0, 1 + 2 + 16 + 8 + 2 + 5 + 32), u16(64), Buffer.from('abc')]);
  eq(dec(shortTitleTruncated).detail, 'Truncated', 'in-bound length, missing body');
  // A byte that is both >= 0x80: HighByte (not ControlChar).
  eq(dec(enc({ title: '\x80' })).error, 'HighByte');
  // Zero quantity is raised before the unit label is read: nothing after the quantity.
  const zeroThenNothing = Buffer.concat([Buffer.from([1]), lp(Buffer.from('reserve-capacity')), u64(0)]);
  eq(dec(zeroThenNothing).detail, 'ZeroQuantity', 'zero quantity precedes the unit');
  // Unknown kind is raised before the quantity is read.
  eq(dec(Buffer.concat([Buffer.from([1]), lp(Buffer.from('transfer-credit'))])).detail, 'UnknownKind', 'kind precedes the quantity');
  // Unknown unit is raised before the pool is read.
  eq(dec(Buffer.concat([Buffer.from([1]), lp(Buffer.from('reserve-capacity')), u64(4), lp(Buffer.from('furlongs'))])).detail, 'UnknownUnit', 'unit precedes the pool');
  // Version is checked first.
  eq(dec(Buffer.from([2])).detail, 'BadVersion(2)');
  // A control char in the title wins over an over-length description that comes after it.
  eq(dec(enc({ title: '\x01', desc: 'd'.repeat(513) })).error, 'ControlChar');
  // Trailing bytes are only reported once everything else is fine.
  eq(dec(Buffer.concat([enc({ title: '\x01' }), Buffer.from([0])])).error, 'ControlChar');
});

test('decoder: boundaries accepted exactly as in the Rust codec (0x20, 0x7E, 64 / 512, max u64, both kinds, all units)', () => {
  const edge = dec(enc({ title: ' ~ ', desc: '~~ ~~' }));
  ok(edge.ok, 'space and tilde accepted');
  eq([edge.value.title, edge.value.description], [' ~ ', '~~ ~~']);
  ok(dec(enc({ title: 't'.repeat(64) })).ok, '64-byte title');
  ok(dec(enc({ desc: 'd'.repeat(512) })).ok, '512-byte description');
  const maxq = dec(enc({ qty: 18446744073709551615n }));
  ok(maxq.ok, 'u64::MAX accepted');
  eq(maxq.value.quantityText, '18446744073709551615', 'exact decimal beyond 2^53');
  eq(dec(enc({ qty: 9007199254740993n })).value.quantityText, '9007199254740993', '2^53 + 1 is not rounded');
  eq(dec(enc({ kind: 'release-capacity' })).value.kind, 'release-capacity');
  ['units', 'hours', 'kilograms'].forEach((u) => eq(dec(enc({ unit: u })).value.unit, u));
  eq(mod().KINDS, ['reserve-capacity', 'release-capacity']);
  eq(mod().UNITS, ['units', 'hours', 'kilograms']);
  eq(mod().MAX_BYTES, 1 + 2 + 32 + 8 + 2 + 32 + 32 + 2 + 64 + 2 + 512, 'the longest canonical requirement');
});

// ---------------------------------------------------------------------------
// D. Checkers, one at a time: positive control + refusal + ISOLATION
// ---------------------------------------------------------------------------
const CHECKERS = {
  top: (e) => mod().checkTop(e),
  provenance: (e) => mod().checkProvenance(e),
  requirement: (e) => mod().checkRequirement(e),
  bytes: (e) => mod().checkBytes(e).refusals,
  context: (e) => mod().checkContext(e),
  operation: (e) => mod().checkOperation(e),
  kernel: (e) => mod().checkKernel(e),
  outcomes: (e) => mod().checkOutcomes(e),
  limits: (e) => mod().checkLimits(e)
};
// Flip ONE thing; the named checker refuses it with exactly `want` codes; every other checker still passes;
// check() reports exactly the same codes; evaluate refuses (never a view).
function only(name, e, want, detailRe) {
  Object.keys(CHECKERS).forEach((k) => {
    const got = CHECKERS[k](e).map((x) => x.code);
    eq(got, k === name ? want : [], name + ': checker "' + k + '" for ' + JSON.stringify(want));
  });
  eq(mod().check(e).refusals.map((x) => x.code), want, name + ': check() reports exactly these');
  const r = ev(e);
  ok(!r.ok, name + ': evaluate refuses');
  if (detailRe) { ok(detailRe.test(mod().check(e).refusals[0].detail), name + ': detail ' + mod().check(e).refusals[0].detail + ' !~ ' + detailRe); }
}

test('control: the pristine export passes every checker; all six comparisons AGREE', () => {
  const e = pristine();
  Object.keys(CHECKERS).forEach((k) => eq(CHECKERS[k](e), [], k + ' on the pristine export'));
  eq(mod().check(e).refusals, []);
  const r = ev(e);
  ok(r.ok, 'evaluate ok');
  eq(r.view.checks.map((c) => [c.id, c.result]), [['rh_vs_kernel', 'AGREE'], ['rh_vs_asserted', 'AGREE'], ['quantity', 'AGREE'], ['unit', 'AGREE'], ['pool', 'AGREE'], ['request_commitment', 'AGREE']]);
  eq(r.view.overall, 'AGREE');
  eq(mod().CHECK_IDS, r.view.checks.map((c) => c.id), 'the closed list of comparisons');
  eq([r.view.requirement.recomputed_rh_hex, r.view.requirement.byte_length, r.view.recomputed_commitment_hex], [PIN_RH, 122, PIN_REQUEST_COMMITMENT]);
});

test('refusal unknown_format / not_synthetic / bad_banner: each alone', () => {
  only('top', mutated((m) => { m.format = 'icn.ia-r0-requirement-export.v1-rehearsal'; }), ['unknown_format']);
  only('top', mutated((m) => { m.format = 'icn.m3c-presentation-export.v0-rehearsal'; }), ['unknown_format']);
  only('top', mutated((m) => { m.format = FORMAT + ' '; }), ['unknown_format']);
  only('top', mutated((m) => { m.synthetic = false; }), ['not_synthetic']);
  only('top', mutated((m) => { m.synthetic = 'true'; }), ['not_synthetic']);
  only('top', mutated((m) => { m.synthetic = 1; }), ['not_synthetic']);
  only('top', mutated((m) => { m.banner = 'synthetic rehearsal'; }), ['bad_banner']);
  only('top', mutated((m) => { m.banner = BANNER.toUpperCase(); }), ['bad_banner']);
  only('top', mutated((m) => { m.banner = ''; }), ['bad_banner']);
});

test('refusal unknown_layout_version / unknown_domain / bad_declared_base: each alone', () => {
  only('requirement', mutated((m) => { m.requirement.layout_version = 2; }), ['unknown_layout_version']);
  only('requirement', mutated((m) => { m.requirement.layout_version = 0; }), ['unknown_layout_version']);
  only('requirement', mutated((m) => { m.requirement.layout_version = '1'; }), ['bad_field']);
  only('requirement', mutated((m) => { m.requirement.layout_version = 1.5; }), ['unknown_layout_version']);
  only('requirement', mutated((m) => { m.requirement.domain = 'icn.rehearsal.requirement.v1'; }), ['unknown_domain']);
  only('requirement', mutated((m) => { m.requirement.domain = 'icn.session.sign-in.v0'; }), ['unknown_domain']);
  only('requirement', mutated((m) => { m.requirement.domain = ''; }), ['unknown_domain']);
  only('requirement', mutated((m) => { m.requirement.domain = 7; }), ['bad_field']);
  only('provenance', mutated((m) => { m.provenance.declared_base = 's47-accepted-ia-r0'; }), ['bad_declared_base']);
  only('provenance', mutated((m) => { m.provenance.declared_base = DECLARED_BASE + ' '; }), ['bad_declared_base']);
});

test('refusal unexpected_key: an extra key at EVERY depth is refused by its own checker alone', () => {
  const add = (fn, name) => only(name, mutated(fn), ['unexpected_key'], /: \w+$/);
  add((m) => { m.extra = 1; }, 'top');
  add((m) => { m.provenance.x = 'a'; }, 'provenance');
  add((m) => { m.requirement.x = 1; }, 'requirement');
  add((m) => { m.context.x = 'a'; }, 'context');
  add((m) => { m.operation.x = 1; }, 'operation');
  add((m) => { m.kernel.x = 'a'; }, 'kernel');
  add((m) => { m.kernel.decoded_request.x = 1; }, 'kernel');
  add((m) => { m.outcomes[0].x = 1; }, 'outcomes');
  add((m) => { m.outcomes[6].x = 1; }, 'outcomes');
  // a key that is NOT in the schema but is a real-looking field (a smuggled signature)
  add((m) => { m.signature = 'x'; }, 'top');
  // ... and it never changes what the closed-schema checkers say about the legitimate fields
  eq(mod().check(mutated((m) => { m.extra = 1; m.provenance.x = 'a'; })).refusals.map((x) => x.code), ['unexpected_key', 'unexpected_key'], 'two flips, two refusals');
});

test('refusal missing_key: each required key removed at every depth is refused by its own checker alone', () => {
  const del = (name, fn) => only(name, mutated(fn), ['missing_key'], /: /);
  ['format', 'synthetic', 'banner'].forEach((k) => del('top', (m) => { delete m[k]; }));
  ['generator', 'run_mode', 'declared_base', 'hash_family', 'layout_status', 'text_limit'].forEach((k) => del('provenance', (m) => { delete m.provenance[k]; }));
  ['layout_version', 'domain', 'bytes_hex', 'asserted_rh_hex'].forEach((k) => del('requirement', (m) => { delete m.requirement[k]; }));
  ['context_id_hex', 'institution_label', 'domain_label'].forEach((k) => del('context', (m) => { delete m.context[k]; }));
  ['operation_id_hex', 'pool_revision_before', 'pool_revision_after'].forEach((k) => del('operation', (m) => { delete m.operation[k]; }));
  ['request_params_hash_hex', 'request_commitment_hex', 'effect_commitment_hex', 'decoded_request'].forEach((k) => del('kernel', (m) => { delete m.kernel[k]; }));
  ['quantity', 'unit', 'pool_id_hex', 'policy_hash_hex'].forEach((k) => del('kernel', (m) => { delete m.kernel.decoded_request[k]; }));
  ['name', 'kind', 'detail_code', 'message', 'state_changed'].forEach((k) => del('outcomes', (m) => { delete m.outcomes[0][k]; }));
  // whole sections missing
  ['provenance', 'requirement', 'context', 'operation', 'kernel', 'outcomes', 'limits'].forEach((k) => {
    const e = mutated((m) => { delete m[k]; });
    eq(mod().check(e).refusals.map((x) => x.code), ['missing_key'], k + ' section missing: exactly one named refusal');
  });
});

test('refusal bad_hex: uppercase, odd length, wrong length, non-hex - every *_hex field, each alone', () => {
  const fields = [
    ['requirement', (m) => m.requirement, 'asserted_rh_hex'], ['context', (m) => m.context, 'context_id_hex'], ['operation', (m) => m.operation, 'operation_id_hex'],
    ['kernel', (m) => m.kernel, 'request_params_hash_hex'], ['kernel', (m) => m.kernel, 'request_commitment_hex'], ['kernel', (m) => m.kernel, 'effect_commitment_hex'],
    ['kernel', (m) => m.kernel.decoded_request, 'pool_id_hex'], ['kernel', (m) => m.kernel.decoded_request, 'policy_hash_hex']
  ];
  fields.forEach(([name, get, key]) => {
    const orig = get(pristine())[key];
    const variants = { uppercase: orig.replace(/[a-f]/g, (c) => c.toUpperCase()).replace(/^(.)/, (c) => (/[0-9]/.test(c) ? 'A' : c)), odd: orig.slice(0, 63), short: orig.slice(0, 62), long: orig + '00', nonhex: 'g' + orig.slice(1), empty: '', prefixed: '0x' + orig.slice(2), spaced: orig.slice(0, 63) + ' ' };
    Object.keys(variants).forEach((v) => {
      if (variants[v] === orig) { return; }
      only(name, mutated((m) => { get(m)[key] = variants[v]; }), ['bad_hex'], /.*/);
    });
  });
  // bytes_hex: whole bytes, lowercase, bounded
  only('requirement', mutated((m) => { m.requirement.bytes_hex = PIN_BYTES.slice(0, -1); }), ['bad_hex']);
  only('requirement', mutated((m) => { m.requirement.bytes_hex = PIN_BYTES.toUpperCase(); }), ['bad_hex']);
  only('requirement', mutated((m) => { m.requirement.bytes_hex = PIN_BYTES.replace('7171', 'zz71'); }), ['bad_hex']);
  only('requirement', mutated((m) => { m.requirement.bytes_hex = 'ab'.repeat(mod().MAX_BYTES + 1); }), ['bad_hex']);
  // one uppercase digit is enough
  eq(PIN_BYTES[10], '7');
  only('requirement', mutated((m) => { m.requirement.bytes_hex = PIN_BYTES.slice(0, 10) + 'A' + PIN_BYTES.slice(11); }), ['bad_hex']);
});

test('refusal bad_field: wrong types and shapes, each alone', () => {
  only('requirement', mutated((m) => { m.requirement.bytes_hex = 7; }), ['bad_field']);
  only('requirement', mutated((m) => { m.requirement.asserted_rh_hex = 7; }), ['bad_field']);
  only('context', mutated((m) => { m.context.institution_label = ''; }), ['bad_field']);
  only('context', mutated((m) => { m.context.domain_label = 'x'.repeat(65); }), ['bad_field']);
  only('context', mutated((m) => { m.context.institution_label = 'café'; }), ['bad_field']);
  only('context', mutated((m) => { m.context = []; }), ['bad_field']);
  only('operation', mutated((m) => { m.operation.pool_revision_before = -1; m.operation.pool_revision_after = 0; }), ['bad_field']);
  only('operation', mutated((m) => { m.operation.pool_revision_before = 1.5; m.operation.pool_revision_after = 2.5; }), ['bad_field', 'bad_field']);
  only('operation', mutated((m) => { m.operation.pool_revision_after = '1'; }), ['bad_field']);
  only('kernel', mutated((m) => { m.kernel.decoded_request.quantity = 0; }), ['bad_field']);
  only('kernel', mutated((m) => { m.kernel.decoded_request.quantity = 4.5; }), ['bad_field']);
  only('kernel', mutated((m) => { m.kernel.decoded_request.quantity = 9007199254740993; }), ['bad_field']);
  only('kernel', mutated((m) => { m.kernel.decoded_request.quantity = '4'; }), ['bad_field']);
  only('kernel', mutated((m) => { m.kernel.decoded_request.unit = ''; }), ['bad_field']);
  only('kernel', mutated((m) => { m.kernel.decoded_request.unit = 'u'.repeat(33); }), ['bad_field']);
  only('kernel', mutated((m) => { m.kernel.decoded_request = 7; }), ['bad_field']);
  only('provenance', mutated((m) => { m.provenance.generator = ''; }), ['bad_field']);
  only('provenance', mutated((m) => { m.provenance.text_limit = 'x'.repeat(301); }), ['bad_field']);
  only('provenance', mutated((m) => { m.provenance.run_mode = 'a\nb'; }), ['bad_field']);
  only('limits', mutated((m) => { m.limits = []; }), ['bad_field']);
  only('limits', mutated((m) => { m.limits = 'a'; }), ['bad_field']);
  only('limits', mutated((m) => { m.limits[2] = ''; }), ['bad_field']);
  only('limits', mutated((m) => { m.limits[0] = 'x'.repeat(401); }), ['bad_field']);
  only('limits', mutated((m) => { m.limits[1] = 'café'; }), ['bad_field']);
  only('limits', mutated((m) => { m.limits = new Array(17).fill('x'); }), ['bad_field']);
  only('outcomes', mutated((m) => { m.outcomes = []; }), ['bad_field']);
  only('outcomes', mutated((m) => { m.outcomes[1] = 'x'; }), ['bad_field']);
  only('outcomes', mutated((m) => { m.outcomes[1].kind = 'refused'; }), ['bad_field']);
  only('outcomes', mutated((m) => { m.outcomes[1].state_changed = 'false'; }), ['bad_field']);
  only('outcomes', mutated((m) => { m.outcomes[1].message = 'x'.repeat(601); }), ['bad_field']);
  only('outcomes', mutated((m) => { m.outcomes[1].detail_code = 'x'.repeat(97); }), ['bad_field']);
  only('outcomes', mutated((m) => { m.outcomes[1].name = ''; }), ['bad_field']);
  eq(mod().check(mutated((m) => { m.provenance = 'x'; })).refusals.map((x) => x.code), ['bad_field']);
  eq(mod().check(mutated((m) => { m.kernel = 7; })).refusals.map((x) => x.code), ['bad_field']);
});

test('refusal not_object: a file that is not a JSON object (null, list, number, text)', () => {
  [null, [], 7, 'x', true].forEach((v) => eq(mod().check(v).refusals.map((x) => x.code), ['not_object'], JSON.stringify(v)));
});

test('refusal requirement_bytes: every malformed encoding, through bytes_hex, with the exact Rust variant', () => {
  const via = (buf, detail) => {
    const e = mutated((m) => { m.requirement.bytes_hex = buf.toString('hex'); });
    only('bytes', e, ['requirement_bytes']);
    eq(mod().check(e).refusals[0].detail, detail);
  };
  via(Buffer.from(PIN_BYTES, 'hex').subarray(0, 100), 'Truncated');
  via(Buffer.from(PIN_BYTES, 'hex').subarray(0, 121), 'Truncated');
  via(Buffer.alloc(0), 'Truncated');
  via(Buffer.concat([Buffer.from(PIN_BYTES, 'hex'), Buffer.from([0])]), 'TrailingBytes { extra: 1 }');
  via(enc({ version: 2 }), 'BadVersion(2)');
  via(enc({ kind: 'transfer-credit' }), 'UnknownKind');
  via(enc({ unit: 'furlongs' }), 'UnknownUnit');
  via(enc({ qty: 0n }), 'ZeroQuantity');
  via(enc({ title: '\x01x' }), 'ControlChar { field: "title", offset: 0 }');
  via(enc({ title: 'x\x80' }), 'HighByte { field: "title", offset: 1 }');
  via(enc({ desc: 'x'.repeat(513) }), 'TextTooLong { field: "description", max: 512 }');
  via(enc({ title: 'x'.repeat(65) }), 'TextTooLong { field: "title", max: 64 }');
  via(enc({ title: '' }), 'TextEmpty { field: "title" }');
  // the malformed bytes are NOT hidden by matching hashes: a producer that hashes malformed bytes consistently is still refused
  const forged = rebind(mutated((m) => { m.requirement.bytes_hex = Buffer.concat([Buffer.from(PIN_BYTES, 'hex'), Buffer.from([0])]).toString('hex'); }));
  eq(mod().check(forged).refusals.map((x) => x.code), ['requirement_bytes'], 'consistent hashes do not rescue non-canonical bytes');
});

test('refusal operation_revision: the pool revision must advance by exactly one (and is isolated from the other fields)', () => {
  only('operation', mutated((m) => { m.operation.pool_revision_after = 0; }), ['operation_revision']);
  only('operation', mutated((m) => { m.operation.pool_revision_after = 2; }), ['operation_revision']);
  only('operation', mutated((m) => { m.operation.pool_revision_before = 1; }), ['operation_revision']);
  const ok2 = mutated((m) => { m.operation.pool_revision_before = 7; m.operation.pool_revision_after = 8; });
  eq(CHECKERS.operation(ok2), [], 'a consistent pair other than 0 -> 1 passes this checker');
});

test('refusal outcomes_inconsistent: accepted with state_changed false; a refusal with state_changed true; a refusal without a detail_code - each alone', () => {
  only('outcomes', mutated((m) => { m.outcomes[0].state_changed = false; }), ['outcomes_inconsistent'], /accepted but state_changed is false/);
  only('outcomes', mutated((m) => { m.outcomes[1].state_changed = true; }), ['outcomes_inconsistent'], /a refusal with state_changed true/);
  only('outcomes', mutated((m) => { m.outcomes[4].state_changed = true; }), ['outcomes_inconsistent'], /a refusal with state_changed true/);
  only('outcomes', mutated((m) => { m.outcomes[1].detail_code = ''; }), ['outcomes_inconsistent'], /without a detail code/);
  only('outcomes', mutated((m) => { m.outcomes[5].detail_code = ''; }), ['outcomes_inconsistent'], /without a detail code/);
  // an accepted outcome MAY have an empty detail code (the pristine one does)
  eq(pristine().outcomes[0].detail_code, '');
  eq(CHECKERS.outcomes(pristine()), []);
  // two defects in one outcome: two named refusals (so one flip never hides another)
  eq(mod().checkOutcomes(mutated((m) => { m.outcomes[1].detail_code = ''; m.outcomes[1].state_changed = true; })).map((x) => x.code), ['outcomes_inconsistent', 'outcomes_inconsistent']);
  // a kind relabelled to match its flag is fine for THIS checker (it is a shape rule, not a truth claim)
  eq(CHECKERS.outcomes(mutated((m) => { m.outcomes[1].kind = 'refused_by_holder'; })), []);
});

// ---------------------------------------------------------------------------
// E. evaluate(): AGREE / DISAGREE as data; each cross-check isolated
// ---------------------------------------------------------------------------
test('evaluate: altered QUANTITY in the bytes - the hashes and the quantity disagree, nothing else', () => {
  const e = mutated((m) => { m.requirement.bytes_hex = enc({ qty: 5n }).toString('hex'); });
  eq(disagreeing(e), ['rh_vs_kernel', 'rh_vs_asserted', 'quantity']);
  eq(ev(e).view.overall, 'DISAGREE');
  const q = ev(e).view.checks.filter((c) => c.id === 'quantity')[0];
  eq([q.left, q.right], ['5', '4'], 'the two values are data');
  // a consistent forger who re-derives every hash still disagrees on the quantity alone
  eq(disagreeing(rebind(mutated((m) => { m.requirement.bytes_hex = enc({ qty: 5n }).toString('hex'); }))), ['quantity']);
});

test('evaluate: altered UNIT in the bytes', () => {
  const mk = () => mutated((m) => { m.requirement.bytes_hex = enc({ unit: 'hours' }).toString('hex'); });
  eq(disagreeing(mk()), ['rh_vs_kernel', 'rh_vs_asserted', 'unit']);
  eq(disagreeing(rebind(mk())), ['unit']);
});

test('evaluate: altered POOL ID in the bytes, and (separately) in kernel.decoded_request', () => {
  const mk = () => mutated((m) => { m.requirement.bytes_hex = enc({ pool: Buffer.alloc(32, 0x72) }).toString('hex'); });
  eq(disagreeing(mk()), ['rh_vs_kernel', 'rh_vs_asserted', 'pool'], 'in the bytes');
  eq(disagreeing(rebind(mk())), ['pool'], 'in the bytes, hashes re-derived');
  // in the kernel's decoded request: the bytes still hash right, but the pool differs AND the request commitment (which covers the pool) no longer matches
  const k = mutated((m) => { m.kernel.decoded_request.pool_id_hex = H(0x72); });
  eq(disagreeing(k), ['pool', 'request_commitment'], 'in kernel.decoded_request');
  const k2 = mutated((m) => { m.kernel.decoded_request.pool_id_hex = H(0x72); m.kernel.request_commitment_hex = commitOf(m); });
  eq(disagreeing(k2), ['pool'], 'in kernel.decoded_request, commitment re-derived');
});

test('evaluate: altered quantity / unit in kernel.decoded_request, separately', () => {
  eq(disagreeing(mutated((m) => { m.kernel.decoded_request.quantity = 5; })), ['quantity', 'request_commitment']);
  eq(disagreeing(mutated((m) => { m.kernel.decoded_request.quantity = 5; m.kernel.request_commitment_hex = commitOf(m); })), ['quantity']);
  eq(disagreeing(mutated((m) => { m.kernel.decoded_request.unit = 'hours'; })), ['unit', 'request_commitment']);
  eq(disagreeing(mutated((m) => { m.kernel.decoded_request.unit = 'hours'; m.kernel.request_commitment_hex = commitOf(m); })), ['unit']);
  // a quantity beyond 2^53 cannot hide behind float rounding: the kernel's number is a safe integer, the bytes' u64 is exact
  const big = rebind(mutated((m) => { m.requirement.bytes_hex = enc({ qty: 9007199254740993n }).toString('hex'); }));
  eq(disagreeing(big), ['quantity']);
});

test('evaluate: altered TITLE / DESCRIPTION text changes the hashes only (not a numeric comparison)', () => {
  eq(disagreeing(mutated((m) => { m.requirement.bytes_hex = enc({ title: 'Pinned vectoR' }).toString('hex'); })), ['rh_vs_kernel', 'rh_vs_asserted']);
  eq(disagreeing(mutated((m) => { m.requirement.bytes_hex = enc({ desc: 'Fixed requirement for the encoding pin!' }).toString('hex'); })), ['rh_vs_kernel', 'rh_vs_asserted']);
  // LIMIT, stated as a test: a forger who re-derives all hashes makes a changed title AGREE; only the pin refuses it.
  const forged = rebind(mutated((m) => { m.requirement.bytes_hex = enc({ title: 'Something else' }).toString('hex'); }));
  eq(disagreeing(forged), [], 'hash comparisons cannot see a consistently re-hashed title');
  eq(ev(forged).view.requirement.decoded.title, 'Something else');
});

test('evaluate: altered CONTEXT id / OPERATION id / pool revision / policy hash - only the request commitment disagrees', () => {
  eq(disagreeing(mutated((m) => { m.context.context_id_hex = H(0x12); })), ['request_commitment'], 'context id');
  eq(disagreeing(mutated((m) => { m.operation.operation_id_hex = H(0x0a); })), ['request_commitment'], 'operation id');
  eq(disagreeing(mutated((m) => { m.operation.pool_revision_before = 1; m.operation.pool_revision_after = 2; })), ['request_commitment'], 'pool revision');
  eq(disagreeing(mutated((m) => { m.kernel.decoded_request.policy_hash_hex = H(0x73); })), ['request_commitment'], 'policy hash');
  // re-deriving the commitment from the altered ids makes them agree (the ids are only as good as the commitment)
  eq(disagreeing(mutated((m) => { m.context.context_id_hex = H(0x12); m.kernel.request_commitment_hex = commitOf(m); })), [], 'a consistent forger');
  // the kernel's own commitment altered
  eq(disagreeing(mutated((m) => { m.kernel.request_commitment_hex = H(0xaa); })), ['request_commitment']);
  // the effect commitment is shown only: altering it changes no comparison (and the page says so)
  eq(disagreeing(mutated((m) => { m.kernel.effect_commitment_hex = H(0xbb); })), [], 'effect commitment is not compared');
});

test('evaluate: asserted_rh vs recomputed, and the kernel request_params_hash vs recomputed, each alone', () => {
  eq(disagreeing(mutated((m) => { m.requirement.asserted_rh_hex = H(0xcc); })), ['rh_vs_asserted']);
  eq(disagreeing(mutated((m) => { m.kernel.request_params_hash_hex = H(0xdd); })), ['rh_vs_kernel', 'request_commitment'], 'the commitment covers the params hash');
  eq(disagreeing(mutated((m) => { m.kernel.request_params_hash_hex = H(0xdd); m.kernel.request_commitment_hex = commitOf(m); })), ['rh_vs_kernel'], 'commitment re-derived');
  // a single flipped hex digit is enough
  eq(disagreeing(mutated((m) => { m.requirement.asserted_rh_hex = PIN_RH.replace(/^3/, '4'); })), ['rh_vs_asserted']);
});

test('evaluate: the digests passed in are what is compared (a wrong digest is DISAGREE data, a malformed one a named refusal)', () => {
  const e = pristine();
  const r = mod().evaluate(e, H(0x01), PIN_REQUEST_COMMITMENT);
  eq(r.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id), ['rh_vs_kernel', 'rh_vs_asserted']);
  const r2 = mod().evaluate(e, PIN_RH, H(0x01));
  eq(r2.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id), ['request_commitment']);
  ['', 'ABC', PIN_RH.toUpperCase(), PIN_RH.slice(1), null, undefined, 7].forEach((bad) => {
    eq(codes(mod().evaluate(e, bad, PIN_REQUEST_COMMITMENT)), ['digest_failed'], 'bad rh ' + JSON.stringify(bad));
    eq(codes(mod().evaluate(e, PIN_RH, bad)), ['digest_failed'], 'bad commitment ' + JSON.stringify(bad));
  });
  eq(mod().evaluate(e).ok, false, 'no digests at all is a refusal, never AGREE');
});

test('evaluate: the view carries the file\'s own values verbatim and the decoded requirement from the bytes', () => {
  const e = pristine(), v = ev(e).view;
  eq(v.banner, BANNER);
  eq(v.limits, e.limits);
  eq(v.outcomes, e.outcomes);
  eq(v.context, e.context);
  eq(v.kernel, e.kernel);
  eq(v.provenance, e.provenance);
  eq([v.requirement.decoded.kind, v.requirement.decoded.quantityText, v.requirement.decoded.unit, v.requirement.decoded.poolIdHex, v.requirement.decoded.title], ['reserve-capacity', '4', 'units', H(0x71), 'Pinned vector']);
  // rendered values come from the BYTES, not from kernel.decoded_request: change only the kernel's copy
  const k = ev(mutated((m) => { m.kernel.decoded_request.quantity = 9; })).view;
  eq(k.requirement.decoded.quantityText, '4', 'decoded quantity is from the bytes');
});

// ---------------------------------------------------------------------------
// F. analyzeBytes: raw-byte gates, WebCrypto, the pin (async)
// ---------------------------------------------------------------------------
const analyze = (buf, subtle) => mod().analyzeBytes(new Uint8Array(buf), subtle === undefined ? realSubtle() : subtle);

test('analyze: the pinned bytes pass every gate; the file hash, RH and the commitment are computed over the exact preimages', async () => {
  const sub = recordingSubtle();
  const r = await analyze(BYTES(), sub);
  ok(r.ok && r.view.overall === 'AGREE', 'ok and AGREE: ' + JSON.stringify(r.refusals));
  eq(r.sha256, PIN);
  eq(sub.calls.length, 3, 'exactly three digests');
  eq(sub.calls.map((c) => c.alg), ['SHA-256', 'SHA-256', 'SHA-256']);
  eq(sub.calls[0].bytes.toString('hex'), BYTES().toString('hex'), 'digest 1 = the raw file bytes');
  eq(sub.calls[1].bytes.toString('hex'), Buffer.concat([u32(28), Buffer.from(REQ_DOMAIN), Buffer.from(PIN_BYTES, 'hex')]).toString('hex'), 'digest 2 = u32be(len(domain)) || domain || bytes');
  eq(sub.calls[2].bytes.toString('hex'), Buffer.concat([u32(38), Buffer.from(COMMIT_DOMAIN), u16(0), Buffer.alloc(32, 0x11), Buffer.alloc(32, 0x09), Buffer.alloc(32, 0x71), u64(0), u64(4), u32(5), Buffer.from('units'), Buffer.from(PIN_RH, 'hex'), Buffer.alloc(32, 0x72)]).toString('hex'), 'digest 3 = the request commitment preimage');
});

test('analyze: the raw-byte pin - a BOM-prefixed copy is refused by name (and would also fail the pin)', async () => {
  const bom = Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), BYTES()]);
  const r = await analyze(bom);
  eq([r.ok, r.code], [false, 'bom_present']);
  // the pin alone would also refuse it: the same bytes without the BOM check hash differently
  ok(sha(bom) !== PIN);
  // a BOM alone, and a BOM not at offset 0 (still non-ASCII)
  eq((await analyze(Buffer.from([0xef, 0xbb, 0xbf]))).code, 'bom_present');
  eq((await analyze(Buffer.concat([Buffer.from(' '), Buffer.from([0xef, 0xbb, 0xbf]), BYTES()]))).code, 'not_ascii');
});

test('analyze: non-UTF-8 and non-ASCII bytes are refused by name, with the offset in the detail', async () => {
  const t = BYTES();
  const bad = Buffer.concat([t.subarray(0, 10), Buffer.from([0xff]), t.subarray(10)]);
  const r = await analyze(bad);
  eq([r.ok, r.code, r.detail], [false, 'not_ascii', 'byte offset 10']);
  eq((await analyze(Buffer.from(t.toString('latin1').replace('synthetic-consumer-coop', 'synthetic-consumer-coöp'), 'utf8'))).code, 'not_ascii', 'valid UTF-8, not ASCII');
  eq((await analyze(Buffer.from([0x80]))).code, 'not_ascii', 'a lone continuation byte');
  eq((await analyze(Buffer.from(JSON.stringify(pristine()).replace('synthetic rehearsal', 'synthetic rehearsal—'), 'utf8'))).code, 'not_ascii', 'an em dash');
});

test('analyze: empty, not JSON, not an object', async () => {
  eq((await analyze(Buffer.alloc(0))).code, 'empty_file');
  eq((await mod().analyzeBytes(null, realSubtle())).code, 'empty_file');
  eq((await analyze(Buffer.from('this is not json'))).code, 'not_json');
  eq((await analyze(Buffer.from('{"a":'))).code, 'not_json');
  eq((await analyze(Buffer.from('[]'))).code, 'not_object');
  eq((await analyze(Buffer.from('null'))).code, 'not_object');
  eq((await analyze(Buffer.from('7'))).code, 'not_object');
});

test('analyze: a schema-valid file that is not the pinned BYTES is refused as not_pinned_file (whitespace, CRLF, indent, duplicate key, key order)', async () => {
  const t = TEXT();
  const variants = {
    'a second trailing newline': t + '\n',
    'no trailing newline': t.slice(0, -1),
    'CRLF line endings': t.replace(/\n/g, '\r\n'),
    '4-space indent': JSON.stringify(pristine(), null, 4) + '\n',
    'tab indent': JSON.stringify(pristine(), null, '\t') + '\n',
    'compact': JSON.stringify(pristine()) + '\n',
    'a duplicated key that JSON.parse hides': t.replace('"synthetic": true,', '"synthetic": false,\n  "synthetic": true,'),
    'reordered keys': JSON.stringify(Object.assign({ limits: pristine().limits }, pristine()), null, 2) + '\n',
    'leading space': ' ' + t
  };
  for (const name of Object.keys(variants)) {
    const buf = Buffer.from(variants[name], 'latin1');
    ok(sha(buf) !== PIN, name + ': really different bytes');
    const parsed = JSON.parse(variants[name]);
    eq(mod().check(parsed).refusals, [], name + ': structurally valid (so only the pin can refuse it)');
    const r = await analyze(buf);
    eq([r.ok, r.code], [false, 'not_pinned_file'], name);
    ok(/^sha256 [0-9a-f]{64}$/.test(r.detail), name + ': detail names the hash');
  }
  // a semantic edit that keeps everything consistent (a forger re-deriving every hash) is refused only by the pin
  const forged = rebind(mutated((m) => { m.requirement.bytes_hex = enc({ title: 'Something else' }).toString('hex'); }));
  const r = await analyze(Buffer.from(JSON.stringify(forged, null, 2) + '\n'));
  eq([r.ok, r.code], [false, 'not_pinned_file'], 'consistent forgery');
});

test('analyze: every structural refusal reaches the caller by name, before any digest is made', async () => {
  const sub = recordingSubtle();
  const cases = [
    [mutated((m) => { m.format = 'x'; }), 'unknown_format'], [mutated((m) => { m.synthetic = false; }), 'not_synthetic'], [mutated((m) => { m.extra = 1; }), 'unexpected_key'],
    [mutated((m) => { delete m.limits; }), 'missing_key'], [mutated((m) => { m.requirement.bytes_hex = m.requirement.bytes_hex.slice(0, -2); }), 'requirement_bytes'],
    [mutated((m) => { m.outcomes[0].state_changed = false; }), 'outcomes_inconsistent']
  ];
  for (const [e, code] of cases) {
    const r = await analyze(Buffer.from(JSON.stringify(e, null, 2) + '\n'), sub);
    eq([r.ok, r.code], [false, code], code);
  }
  eq(sub.calls.length, 0, 'no digest was made for a structurally refused file');
});

test('analyze: WebCrypto absent or failing is a named refusal, never AGREE; a wrong digest is DISAGREE; a wrong file digest is not_pinned_file', async () => {
  eq((await analyze(BYTES(), null)).code, 'digest_unavailable', 'null subtle');
  eq((await analyze(BYTES(), {})).code, 'digest_unavailable', 'no digest function');
  const failing = { digest() { return Promise.reject(new Error('boom')); } };
  const f = await analyze(BYTES(), failing);
  eq([f.ok, f.code], [false, 'digest_failed']);
  const throwing = { digest() { throw new Error('sync boom'); } };
  const t2 = await analyze(BYTES(), throwing);
  eq([t2.ok, t2.code, t2.detail], [false, 'digest_failed', 'sync boom'], 'a synchronously throwing digest is a failed digest');
  // corrupt digest 2 (RH): the pin passes, the RH comparisons DISAGREE
  const rh = await analyze(BYTES(), recordingSubtle({ 1: true }));
  ok(rh.ok && rh.view.overall === 'DISAGREE', 'RH corrupted');
  eq(rh.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id), ['rh_vs_kernel', 'rh_vs_asserted']);
  // corrupt digest 3 (commitment)
  const cm = await analyze(BYTES(), recordingSubtle({ 2: true }));
  eq(cm.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id), ['request_commitment']);
  // corrupt digest 1 (the file hash): not the pinned file
  const file = await analyze(BYTES(), recordingSubtle({ 0: true }));
  eq([file.ok, file.code], [false, 'not_pinned_file']);
});

// ---------------------------------------------------------------------------
// G. The rendered surface (node DOM harness)
// ---------------------------------------------------------------------------
async function open(opts) {
  const page = await loadShell(Object.assign({ msDir: MS, query: QUERY }, opts || {}));
  ok(page.errors.length === 0, 'script errors: ' + page.errors.join(' | '));
  // WebCrypto completes off the event loop's immediates: poll a state attribute, bounded.
  const body = page.byId('requirement-body');
  if (body) {
    for (let i = 0; i < 400 && body.getAttribute('data-state') === 'loading'; i++) { await new Promise((r) => setTimeout(r, 5)); }
    await page.settle(3);
  }
  return page;
}
const serve = (data) => ({ routes: (url) => (url.pathname.endsWith('/export.json') ? { status: 200, body: Buffer.isBuffer(data) ? data : Buffer.from(data, 'latin1') } : null) });
const root = (x) => (x.document ? x.document : x);
const q = (x, sel) => root(x).querySelector(sel);
const qa = (x, sel) => root(x).querySelectorAll(sel);
function walk(node, fn) { node.childNodes.forEach((c) => { if (c.nodeType === 1) { fn(c); walk(c, fn); } }); }
function allEls(page, within) { const out = []; walk(within || page.document, (e) => out.push(e)); return out; }
const state = (page) => page.byId('requirement-body').getAttribute('data-state');
const polite = (page) => page.byId('requirement-announce').textContent;
const assertive = (page) => page.byId('requirement-alert').textContent;
const refusalEl = (page) => q(page, '#requirement-refusal');
const secText = (page) => page.byId('requirement-section').textContent.replace(/\s+/g, ' ').trim();
// Text of a subtree minus DATA nodes: file-verbatim, decoded-canonical, hashes and ids. What remains is page chrome.
function chromeText(rootEl) {
  const out = [];
  (function go(n) {
    n.childNodes.forEach((c) => {
      if (c.nodeType === 3) { out.push(c.data); }
      else if (c.nodeType === 1) {
        const dataAttr = ['data-export', 'data-canonical', 'data-kernel', 'data-hash', 'data-side', 'data-bytes-hex', 'data-explanation', 'data-outcome-kind', 'data-detail'].some((a) => c.hasAttribute(a));
        if (dataAttr || c.localName === 'code') { out.push(' '); return; }
        go(c);
      }
    });
    out.push(' ');
  })(rootEl);
  return out.join('').replace(/\s+/g, ' ').trim();
}
const FORBIDDEN = /\b(approv\w*|consent\w*|understood|understand\w*|voted|votes?|voting|agreed|accept\w*|saw|seen|confirm\w*|verif\w*|endors\w*|ledger|token|payment|settled|paid|completed|fulfil\w*|deliver\w*)\b/i;
const LIVE_OK = /(not live|nothing on it is live|nothing here is live)/gi;

function refusalCases() {
  const t = TEXT();
  return {
    empty_file: Buffer.alloc(0),
    bom_present: Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), BYTES()]),
    not_ascii: Buffer.concat([BYTES().subarray(0, 10), Buffer.from([0xff]), BYTES().subarray(10)]),
    not_json: Buffer.from('this is not json'),
    not_object: Buffer.from('[]'),
    unknown_format: Buffer.from(JSON.stringify(mutated((m) => { m.format = 'icn.other.v9'; }))),
    not_synthetic: Buffer.from(JSON.stringify(mutated((m) => { m.synthetic = false; }))),
    bad_banner: Buffer.from(JSON.stringify(mutated((m) => { m.banner = 'a banner'; }))),
    unexpected_key: Buffer.from(JSON.stringify(mutated((m) => { m.kernel.extra = 1; }))),
    missing_key: Buffer.from(JSON.stringify(mutated((m) => { delete m.context.domain_label; }))),
    bad_field: Buffer.from(JSON.stringify(mutated((m) => { m.limits = []; }))),
    bad_hex: Buffer.from(JSON.stringify(mutated((m) => { m.context.context_id_hex = m.context.context_id_hex.toUpperCase(); m.context.context_id_hex = 'A' + m.context.context_id_hex.slice(1); }))),
    unknown_layout_version: Buffer.from(JSON.stringify(mutated((m) => { m.requirement.layout_version = 2; }))),
    unknown_domain: Buffer.from(JSON.stringify(mutated((m) => { m.requirement.domain = 'other.domain'; }))),
    bad_declared_base: Buffer.from(JSON.stringify(mutated((m) => { m.provenance.declared_base = 'x'; }))),
    requirement_bytes: Buffer.from(JSON.stringify(mutated((m) => { m.requirement.bytes_hex = m.requirement.bytes_hex + '00'; }))),
    operation_revision: Buffer.from(JSON.stringify(mutated((m) => { m.operation.pool_revision_after = 5; }))),
    outcomes_inconsistent: Buffer.from(JSON.stringify(mutated((m) => { m.outcomes[1].state_changed = true; }))),
    not_pinned_file: Buffer.from(t + '\n')
  };
}

const EXPECTED_CODES = ['empty_file', 'bom_present', 'not_ascii', 'not_json', 'not_object', 'unknown_format', 'not_synthetic', 'bad_banner', 'unexpected_key', 'missing_key', 'bad_field', 'bad_hex', 'unknown_layout_version', 'unknown_domain', 'bad_declared_base', 'requirement_bytes', 'operation_revision', 'outcomes_inconsistent', 'digest_unavailable', 'digest_failed', 'not_pinned_file', 'binding_mismatch', 'load_failed'];

test('surface: the pinned file is shown after exactly one same-origin GET of its own fixture', async () => {
  const page = await open();
  const sec = page.byId('requirement-section');
  ok(sec && !sec.hidden, 'requirement section visible');
  eq(page.requests.map((r) => [r.method, r.kind, r.path]), [['GET', 'fetch', '/member-shell/' + FIXTURE_REL]], 'the one request');
  eq(page.violations, [], 'no innerHTML / storage violations');
  eq(state(page), 'shown');
  ok(!refusalEl(page), 'not refused');
  const banner = page.byId('honesty-banner').textContent;
  eq(banner, S.banner);
  ok(page.byId('sync-section').hidden, 'the records-status panel is hidden');
  ['standing-section', 'cards-section', 'decision-section', 'effect-section'].forEach((id) => ok(page.byId(id).hidden, id + ' stays hidden'));
  eq(page.byId('requirement-h').textContent, S.heading);
  eq(page.byId('requirement-explain').textContent, S.explain);
  eq(polite(page), S.announceShown);
  eq(assertive(page), '');
});

test('surface: order is banner, canonical requirement + explanation, context/operation, recomputed hash, kernel values, comparisons, outcomes, limits', async () => {
  const page = await open();
  const ids = page.byId('requirement-body').children.filter((c) => c.localName === 'section').map((s) => s.id);
  eq(ids, ['req-banner', 'req-canonical', 'req-explanation', 'req-context', 'req-hash', 'req-kernel', 'req-checks', 'req-outcomes', 'req-limits']);
  const kids = page.byId('requirement-body').children;
  eq(kids[0].id, 'requirement-synthetic', 'the synthetic note comes first');
  eq(q(page, '#requirement-synthetic').textContent, S.syntheticNote);
});

test('surface: the canonical block is decoded from the bytes and labelled as such; the explanation is a separate block labelled "not part of what was committed"', async () => {
  const page = await open();
  const canon = page.byId('req-canonical'), expl = page.byId('req-explanation');
  eq(q(canon, 'h3').textContent, S.canonHeading);
  eq(canon.getAttribute('aria-labelledby'), 'req-canonical-h');
  eq(q(expl, 'h3').textContent, S.explHeading);
  eq(expl.getAttribute('aria-labelledby'), 'req-explanation-h');
  eq(canon.getAttribute('data-provenance'), 'canonical');
  eq(expl.getAttribute('data-provenance'), 'explanation');
  eq(['kind', 'quantity', 'unit', 'pool', 'title', 'description'].map((f) => q(canon, '[data-canonical="' + f + '"]').textContent),
    ['reserve-capacity', '4', 'units', H(0x71), 'Pinned vector', 'Fixed requirement for the encoding pin.']);
  eq(qa(canon, 'dt').map((d) => d.textContent), ['Kind', 'Quantity', 'Unit', 'Pool id', 'Title', 'Description']);
  eq(q(expl, 'p.muted').textContent, S.explLead);
  eq(q(expl, '[data-explanation]').textContent, S.explSentence);
  // no blending: the decoded free text is not repeated in the explanation, and the explanation text is not in the canonical block
  ok(canon.textContent.indexOf('In plain words') === -1 && canon.textContent.indexOf('not part of what was committed') === -1, 'no explanation text in the canonical block');
  ok(expl.textContent.indexOf('Pinned vector') === -1 && expl.textContent.indexOf('Fixed requirement') === -1, 'no committed free text in the explanation block');
  // the two are siblings, canonical first
  ok(canon.nextSibling === expl, 'explanation directly follows the canonical block');
  // exact bytes in a details block
  const det = qa(canon, 'details');
  eq(det.length, 1);
  eq(det[0].firstChild.localName, 'summary');
  eq(det[0].firstChild.textContent, 'Show the exact bytes (hex)');
  eq(q(det[0], '[data-bytes-hex]').textContent, PIN_BYTES);
  eq(q(det[0], 'p').textContent, '122 bytes, in hexadecimal:');
  ok(!det[0].hasAttribute('open'), 'closed by default');
});

test('surface: context, operation, recomputed hash, kernel values and the effect-commitment note', async () => {
  const page = await open();
  const f = pristine();
  eq(qa(page, '#req-context dd').map((d) => d.textContent), [f.context.context_id_hex, f.context.institution_label, f.context.domain_label, f.operation.operation_id_hex, '0', '1']);
  eq(qa(page, '#req-context dt').map((d) => d.textContent), ['Context id', 'Institution label (as written in the file)', 'Domain label (as written in the file)', 'Operation id', 'Pool revision before', 'Pool revision after']);
  eq(qa(page, '#req-context p').pop().textContent, 'The two labels are rehearsal strings inherited from an earlier rehearsal. They are not a claim about what kind of institution this is.');
  eq(q(page, '[data-hash="recomputed"]').textContent, PIN_RH);
  eq(q(page, '[data-hash="asserted"]').textContent, PIN_RH);
  eq(q(page, '#req-hash [data-export="domain"]').textContent, REQ_DOMAIN);
  eq(['hash-family', 'layout-status', 'text-limit'].map((k) => q(page, '#req-hash [data-export="' + k + '"]').textContent), [f.provenance.hash_family, f.provenance.layout_status, f.provenance.text_limit]);
  eq(['params-hash', 'commitment', 'effect', 'quantity', 'unit', 'pool', 'policy'].map((k) => q(page, '#req-kernel [data-kernel="' + k + '"]').textContent),
    [PIN_RH, PIN_REQUEST_COMMITMENT, PIN_EFFECT_COMMITMENT, '4', 'units', H(0x71), H(0x72)]);
  eq(q(page, '[data-note="effect-unchecked"]').textContent, S.effectNote);
});

test('surface: six comparisons, each AGREE with a glyph AND the word, the pinned meaning of AGREE, and the "no person" sentence', async () => {
  const page = await open();
  const rows = qa(page, '[data-check]');
  eq(rows.map((r) => r.getAttribute('data-check')), ['rh_vs_kernel', 'rh_vs_asserted', 'quantity', 'unit', 'pool', 'request_commitment']);
  rows.forEach((r) => {
    eq(r.getAttribute('data-result'), 'AGREE');
    eq(q(r, '[data-check-result]').textContent, '✓ AGREE', 'glyph + word, not colour alone');
    eq(qa(r, 'dd').length, 2, 'both values shown');
    eq(qa(r, 'dd').map((d) => d.textContent).filter((v, i, a) => v !== a[0]), [], 'AGREE rows show equal values');
  });
  eq(q(page, '[data-note="agree-meaning"]').textContent, S.agreeMeaning);
  ok(S.agreeMeaning.startsWith('AGREE means only that the displayed bytes hash to the value the kernel record carries.'));
  eq(q(page, '[data-note="no-person"]').textContent, S.noPerson);
  eq(q(page, '[data-overall]').getAttribute('data-overall'), 'AGREE');
  eq(q(page, '[data-overall]').textContent, '✓ All 6 comparisons AGREE.');
  eq(qa(page, '[data-check]').map((li) => li.children[0].textContent), [
    'Recomputed hash against the request parameters hash the kernel record carries',
    'Recomputed hash against the hash the file says its producer computed',
    'Quantity decoded from the bytes against the quantity the kernel record carries',
    'Unit decoded from the bytes against the unit the kernel record carries',
    'Pool id decoded from the bytes against the pool id the kernel record carries',
    'Request commitment recomputed by this page from the fields in this file, against the request commitment the kernel record carries']);
  // the AGREE meaning sits directly under its heading, above every row
  const kids = page.byId('req-checks').children;
  eq([kids[0].localName, kids[1].getAttribute('data-note'), kids[2].getAttribute('data-note'), kids[3].localName], ['h3', 'agree-meaning', 'no-person', 'ul']);
});

test('surface: outcomes are exactly as exported, with the result class by word AND code, and the state change', async () => {
  const page = await open();
  const f = pristine();
  const items = qa(page, '[data-outcome]');
  eq(items.length, f.outcomes.length);
  items.forEach((li, i) => {
    const o = f.outcomes[i];
    eq(li.getAttribute('data-kind'), o.kind);
    eq(q(li, '[data-export="outcome-name"]').textContent, o.name);
    eq(q(li, '[data-export="outcome-detail"]').textContent, o.detail_code);
    eq(q(li, '[data-export="outcome-message"]').textContent, o.message);
    eq(q(li, '[data-export="outcome-changed"]').textContent, o.state_changed ? 'Yes' : 'No, nothing changed');
    const word = { accepted: 'Went through at the kernel', refused_by_kernel: 'Refused by the kernel', refused_by_holder: 'Refused by the holder' }[o.kind];
    ok(q(li, '[data-outcome-kind]').textContent.indexOf(word) !== -1, 'result word: ' + word);
    eq(q(li, '[data-outcome-kind] code').textContent, o.kind, 'raw kind code');
    eq(qa(li, 'dt').map((d) => d.textContent), ['Scenario', 'Result', 'Detail code', 'Message (verbatim)', 'Recorded state changed']);
  });
  eq(q(page, '#req-outcomes p.muted').textContent, "Each entry is exactly as exported: the scenario name, its result class, its detail code and its message. A holder is the rehearsal's party that displays a requirement before signing.");
});

test('surface: limits are shown verbatim from the file, plus this page\'s own fixed dishonest-holder reminder (so dropping it from the file cannot remove it)', async () => {
  const page = await open();
  const f = pristine();
  eq(qa(page, '#req-limits [data-export="limit"]').map((l) => l.textContent), f.limits, 'verbatim, in order');
  eq(q(page, '[data-note="holder-limit"]').textContent, S.holder);
  eq(q(page, '[data-note="no-person-limits"]').textContent, S.noPerson);
  ok(f.limits.some((l) => /dishonest-holder limit/.test(l)), 'the fixture carries the dishonest-holder limit');
  // the reminder is page chrome (catalog), not file content: the file's limits list cannot remove it
  eq(page.window.ICNI18n.MESSAGES.en['requirement.limits.holder'], S.holder);
});

test('surface: the word scan - no approval / consent / acceptance / vote / understanding / settlement wording in page chrome, in any state', async () => {
  const states = await everyState();
  states.forEach(([name, page]) => {
    const text = chromeText(page.byId('requirement-section')) + ' ' + polite(page) + ' ' + assertive(page) + ' ' + page.byId('honesty-banner').textContent;
    const m = text.match(FORBIDDEN);
    ok(!m, name + ': forbidden word in chrome: ' + (m && m[0]));
    const live = text.replace(LIVE_OK, ' ');
    ok(!/\blive\b/i.test(live), name + ': an un-negated "live": ' + (live.match(/.{20}\blive\b.{10}/i) || [''])[0]);
  });
  // positive control: the scan fires on these
  ['approved', 'He consented', 'accepted', 'a vote', 'understood', 'Settled', 'a token', 'payment', 'ledger'].forEach((w) => ok(FORBIDDEN.test(w), 'scan fires on ' + w));
  // every requirement.* / banner string in the catalog
  const page = await open();
  const en = page.window.ICNI18n.MESSAGES.en;
  const keys = Object.keys(en).filter((k) => /^(requirement\.|banner\.requirement)/.test(k));
  ok(keys.length >= 90, 'catalog keys scanned: ' + keys.length);
  keys.forEach((k) => {
    ok(!FORBIDDEN.test(en[k]), k + ': forbidden word: ' + (en[k].match(FORBIDDEN) || [''])[0]);
    ok(!/\blive\b/i.test(en[k].replace(LIVE_OK, ' ')), k + ': un-negated live');
    eq((en[k].match(/\{(\w+)\}/g) || []).filter((p) => ['{n}', '{quantity}', '{unit}', '{pool}', '{reason}'].indexOf(p) === -1), [], k + ': only closed placeholders');
  });
});

test('surface: number scan - the only digits in page chrome are the comparison count (6), the byte length (122) and the algorithm name (256); the explanation carries 4 and the 8-hex prefix', async () => {
  const page = await open();
  const chrome = chromeText(page.byId('requirement-section'));
  const runs = chrome.match(/\d+/g) || [];
  eq(runs.filter((r, i, a) => a.indexOf(r) === i).sort(), ['122', '256', '6'], 'digit runs in chrome (256 is the name SHA-256): ' + JSON.stringify(runs));
  eq(q(page, '[data-explanation]').textContent.match(/\d+/g), ['4', '71717171'], 'the explanation: quantity and an 8-hex prefix only');
  // no hex run of 9+ in chrome (hashes live only in data nodes)
  ok(!/[0-9a-f]{9,}/i.test(chrome.replace(/\b[a-z]{9,}\b/gi, ' ')), 'no long hex run in chrome');
});

test('surface: file-verbatim nodes equal the file; the page never alters what the file wrote (banner, limits, labels, messages)', async () => {
  const page = await open();
  const f = pristine();
  eq(q(page, '[data-export="banner"]').textContent, f.banner);
  eq(qa(page, '[data-export="outcome-message"]').map((x) => x.textContent), f.outcomes.map((o) => o.message));
  eq(qa(page, '[data-export="outcome-name"]').map((x) => x.textContent), f.outcomes.map((o) => o.name));
  // every data-export node's text is a string that occurs in the file's own JSON values
  const strings = []; (function collect(v) { if (typeof v === 'string') { strings.push(v); } else if (v && typeof v === 'object') { Object.keys(v).forEach((k) => collect(v[k])); } })(f);
  qa(page, '[data-export]').forEach((n) => ok(strings.indexOf(n.textContent) !== -1 || /^\d+$/.test(n.textContent) || n.textContent === 'Yes' || n.textContent === 'No, nothing changed', 'data-export text not from the file: ' + n.textContent.slice(0, 40)));
});

test('surface: every state says it is a synthetic rehearsal; every refusal says nothing is shown and what was read', async () => {
  const states = await everyState();
  states.forEach(([name, page]) => {
    const text = page.byId('requirement-section').textContent;
    ok(/synthetic rehearsal/i.test(text), name + ': says synthetic rehearsal');
    ok(/synthetic rehearsal/i.test(page.byId('requirement-h').textContent), name + ': the heading says it');
    eq(page.byId('requirement-h').textContent, S.heading, name + ': the heading never promises what is shown');
    if (/^(refused|load)/.test(name)) {
      eq(q(page, '[data-note="refused-lead"]').textContent, S.refusedLead, name);
      eq(q(page, '[data-note="refused-read"]').textContent, S.refusedRead, name);
      eq(qa(page, '[data-canonical]').length + qa(page, '[data-export]').length + qa(page, '[data-check]').length, 0, name + ': nothing from the file is shown');
      ok(!/sent anywhere|nothing was sent\b/.test(text), name + ': the loose "nothing was sent" wording');
    }
  });
});

test('refusals: every code reachable through the page - exact code, exact reason, nothing from the file shown, one assertive message, a visible positive control', async () => {
  const cases = refusalCases();
  const en = (await open()).window.ICNI18n.MESSAGES.en;
  for (const c of Object.keys(cases)) {
    const page = await open(serve(cases[c]));
    eq(state(page), 'refused', c + ': state');
    const r = refusalEl(page);
    ok(r, c + ': refusal element');
    eq(r.getAttribute('data-refusal-code'), c, c + ': exact code');
    eq(r.textContent, '⚠ ' + en['requirement.refuse.' + c], c + ': exact reason');
    eq(assertive(page), 'Nothing is shown. ' + en['requirement.refuse.' + c], c + ': assertive announcement');
    eq(polite(page), '', c + ': nothing polite');
    eq(qa(page, '[data-canonical], [data-export], [data-check], [data-kernel], [data-hash], #req-canonical, #req-outcomes').length, 0, c + ': no content');
    eq(page.requests.length, 1, c + ': one request only');
    eq(q(page, 'details dl dd').textContent, c, c + ': technical detail names the code');
  }
  // positive control: the pristine file is not refused
  ok(!refusalEl(await open()));
  // closed code set and catalog coverage
  eq(mod().REFUSAL_CODES, EXPECTED_CODES, 'the closed list of refusal codes');
  EXPECTED_CODES.forEach((c) => ok(typeof en['requirement.refuse.' + c] === 'string' && en['requirement.refuse.' + c].length > 10, 'catalog has ' + c));
  eq(Object.keys(en).filter((k) => /^requirement\.refuse\./.test(k)).sort(), EXPECTED_CODES.map((c) => 'requirement.refuse.' + c).sort(), 'no unused or missing refusal key');
});

test('refusals: WebCrypto absent (a non-secure origin) refuses by name and never shows AGREE; a failing digest likewise', async () => {
  const none = await open({ crypto: null });
  eq(state(none), 'refused');
  eq(refusalEl(none).getAttribute('data-refusal-code'), 'digest_unavailable');
  eq(qa(none, '[data-check]').length, 0, 'no comparison rendered');
  ok(!/✓/.test(none.byId('requirement-section').textContent), 'no tick anywhere');
  eq(none.byId('requirement-alert').textContent.indexOf('Nothing is shown.'), 0);
  const nosubtle = await open({ crypto: {} });
  eq(refusalEl(nosubtle).getAttribute('data-refusal-code'), 'digest_unavailable', 'crypto without subtle');
  const failing = await open({ crypto: { subtle: { digest() { return Promise.reject(new Error('boom')); } } } });
  eq(refusalEl(failing).getAttribute('data-refusal-code'), 'digest_failed');
  eq(q(failing, '[data-detail]').textContent, 'boom');
  const throwing = await open({ crypto: { subtle: { digest() { throw new Error('sync boom'); } } } });
  eq(state(throwing), 'refused', 'a synchronously throwing digest does not leave the page loading');
  eq(refusalEl(throwing).getAttribute('data-refusal-code'), 'digest_failed');
});

test('refusals: the BOM-prefixed pinned file is refused on the page (raw bytes, not decoded text)', async () => {
  const bom = Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), BYTES()]);
  const page = await open(serve(bom));
  eq(refusalEl(page).getAttribute('data-refusal-code'), 'bom_present');
  // positive control through the same route: the unmodified bytes are shown
  eq(state(await open(serve(BYTES()))), 'shown');
  // text() would have stripped the BOM; the page must not have asked for text()
  const calls = [];
  const env = { document: (await open()).document, t: (k) => k, path: FIXTURE_REL, subtle: realSubtle(), body: (await open()).byId('requirement-body'), announce: { textContent: '' }, alert: { textContent: '' },
    fetch: () => Promise.resolve({ ok: true, status: 200, text() { calls.push('text'); return Promise.resolve(BYTES().toString('utf8')); } }) };
  const res = await mod().run(env);
  eq([res.state, res.code], ['refused', 'load_failed'], 'a response without arrayBuffer is a load failure, never a text() fallback');
  eq(calls, [], 'text() was never called');
});

test('refusals: load failures (404, network reject, non-ok) are refused visibly with no content and nothing else requested', async () => {
  const cases = {
    '404': { routes: (url) => (url.pathname.endsWith('/export.json') ? { status: 404, body: 'Not Found' } : null) },
    '500': { routes: (url) => (url.pathname.endsWith('/export.json') ? { status: 500, body: 'x' } : null) },
    reject: { routes: (url) => (url.pathname.endsWith('/export.json') ? 'reject' : null) }
  };
  for (const name of Object.keys(cases)) {
    const page = await open(cases[name]);
    eq(refusalEl(page).getAttribute('data-refusal-code'), 'load_failed', name);
    eq(qa(page, '[data-canonical], [data-check]').length, 0, name + ': no content');
    eq(page.requests.length, 1, name + ': one request');
    ok(assertive(page).indexOf('Nothing is shown.') === 0, name + ': assertive');
  }
  const page = await open(cases['404']);
  eq(q(page, '[data-detail]').textContent, 'HTTP 404');
});

test('disagree: a digest that does not match withholds the requirement, shows every comparison as data, and says why', async () => {
  const wrapper = (corrupt) => ({ crypto: { subtle: recordingSubtle(corrupt) } });
  const page = await open(wrapper({ 1: true }));
  eq(state(page), 'disagree');
  eq(q(page, '#requirement-withheld').textContent, '⚠ ' + S.withheld);
  eq(q(page, '#requirement-withheld').getAttribute('data-refusal-code'), 'binding_mismatch');
  eq(qa(page, '[data-check]').map((r) => [r.getAttribute('data-check'), r.getAttribute('data-result')]),
    [['rh_vs_kernel', 'DISAGREE'], ['rh_vs_asserted', 'DISAGREE'], ['quantity', 'AGREE'], ['unit', 'AGREE'], ['pool', 'AGREE'], ['request_commitment', 'AGREE']]);
  eq(qa(page, '[data-check-result]').map((r) => r.textContent).slice(0, 3), ['✗ DISAGREE', '✗ DISAGREE', '✓ AGREE'], 'glyph + word');
  const left = q(page, '[data-check="rh_vs_kernel"] [data-side="left"]').textContent, right = q(page, '[data-check="rh_vs_kernel"] [data-side="right"]').textContent;
  ok(left !== right && right === PIN_RH && /^[0-9a-f]{64}$/.test(left), 'both values shown');
  eq(q(page, '[data-overall]').getAttribute('data-overall'), 'DISAGREE');
  eq(q(page, '[data-overall]').textContent, '✗ At least one of the 6 comparisons DISAGREES.');
  // withheld: no decoded requirement, no explanation, no outcomes, no bytes
  eq(qa(page, '#req-canonical, #req-explanation, #req-outcomes, [data-canonical], [data-explanation], [data-bytes-hex], #requirement-section details').length, 0, 'nothing of the requirement is shown');
  ok(secText(page).indexOf('Pinned vector') === -1 && secText(page).indexOf('reserve-capacity') === -1, 'no committed text anywhere on the page');
  // limits, the AGREE meaning and the synthetic note stay
  eq(qa(page, '#req-limits [data-export="limit"]').length, 5);
  eq(q(page, '[data-note="holder-limit"]').textContent, S.holder);
  eq(q(page, '[data-note="agree-meaning"]').textContent, S.agreeMeaning);
  eq(q(page, '#requirement-synthetic').textContent, S.syntheticNote);
  eq(assertive(page), S.announceDisagree);
  eq(polite(page), '');
  // other single comparisons
  const cm = await open(wrapper({ 2: true }));
  eq(qa(cm, '[data-result="DISAGREE"]').map((r) => r.getAttribute('data-check')), ['request_commitment']);
  eq(state(cm), 'disagree');
  // not pinned wins over disagree
  const notPinned = await open(wrapper({ 0: true }));
  eq(refusalEl(notPinned).getAttribute('data-refusal-code'), 'not_pinned_file');
});

test('no control in ANY state: only a bare native details/summary; no handler attribute; no retry / refresh wording; click-everything changes nothing', async () => {
  const states = await everyState();
  const AFFORD = /\b(retry|refresh|try again|reload|resubmit|update|resend|submit|approve|accept|sign|confirm)\b/i;
  for (const [name, page] of states) {
    const sec = page.byId('requirement-section');
    const els = allEls(page, sec);
    const interactive = els.filter((e) => /^(a|button|input|select|textarea|form|label|option|iframe|object|embed)$/.test(e.localName) || e.hasAttribute('tabindex') || e.hasAttribute('contenteditable'));
    eq(interactive.map((e) => e.localName), [], name + ': no interactive element');
    els.forEach((e) => {
      ok(!Array.from(e.attrs.keys()).some((a) => /^on/.test(a)), name + ': no on* attribute on <' + e.localName + '>');
      ok(!/^(script|style|img|iframe|object|embed|link|video|audio|canvas|svg|form|button|input)$/.test(e.localName), name + ': <' + e.localName + '> in the surface');
    });
    const details = els.filter((e) => e.localName === 'details'), summaries = els.filter((e) => e.localName === 'summary');
    const expectDetails = { shown: 1, disagree: 0, refused: 1, load: 1 }[name.split(':')[0]];
    eq(details.length, expectDetails, name + ': details count');
    eq(summaries.length, expectDetails, name + ': summary count');
    details.forEach((d) => { eq(d.firstChild.localName, 'summary', name + ': summary is first child'); eq(Array.from(d.attrs.keys()).filter((a) => a !== 'data-bytes'), [], name + ': details has no attributes'); eq(Array.from(d.firstChild.attrs.keys()), [], name + ': summary has no attributes'); });
    const text = chromeText(sec).replace(/Show the exact bytes \(hex\)|Show technical detail/g, ' ');
    ok(!AFFORD.test(text), name + ': affordance wording: ' + (text.match(AFFORD) || [])[0]);
    const before = page.serialize(sec), n = page.requests.length;
    for (const e of els) { await page.click(e); }
    eq(page.requests.length, n, name + ': click-everything made no request');
    eq(page.serialize(sec), before, name + ': click-everything changed nothing');
    eq(page.violations, [], name + ': no violations');
  }
  ok(AFFORD.test('Try again') && AFFORD.test('please refresh') && AFFORD.test('Approve'), 'the wording scan fires');
  eq(states.filter(([n]) => n.startsWith('shown')).length, 1);
});

test('a11y basics: one h1, labelled region, heading order, live regions outside the re-rendered body, explicit state attribute', async () => {
  const page = await open();
  eq(qa(page, 'h1').length, 1);
  const sec = page.byId('requirement-section');
  ok(sec.matches('section') && sec.getAttribute('aria-labelledby') === 'requirement-h', 'labelled region');
  const levels = allEls(page, sec).filter((e) => /^h[1-6]$/.test(e.localName)).map((e) => Number(e.localName[1]));
  eq(levels[0], 2, 'h2 first');
  levels.forEach((l, i) => { if (i > 0) { ok(l - levels[i - 1] <= 1, 'no skipped heading level at ' + i); } });
  ['req-banner', 'req-canonical', 'req-explanation', 'req-context', 'req-hash', 'req-kernel', 'req-checks', 'req-outcomes', 'req-limits'].forEach((id) => {
    const s = page.byId(id);
    ok(s && s.matches('section') && s.getAttribute('aria-labelledby') === id + '-h' && page.byId(id + '-h').localName === 'h3', id + ' is a labelled section');
  });
  const ann = page.byId('requirement-announce'), alert = page.byId('requirement-alert');
  eq([ann.getAttribute('role'), ann.getAttribute('aria-live'), ann.getAttribute('aria-atomic')], ['status', 'polite', 'true']);
  eq([alert.getAttribute('role'), alert.getAttribute('aria-live'), alert.getAttribute('aria-atomic')], ['alert', 'assertive', 'true']);
  ok(ann.parentNode === sec && alert.parentNode === sec, 'regions live outside the re-rendered body');
  eq(page.byId('requirement-body').getAttribute('data-state'), 'shown');
});

test('announce: one message per state - polite when shown, assertive when refused or disagreeing, never both', async () => {
  const shown = await open();
  eq([polite(shown) !== '', assertive(shown)], [true, '']);
  const refused = await open(serve(refusalCases().not_json));
  eq([polite(refused), assertive(refused) !== ''], ['', true]);
  const dis = await open({ crypto: { subtle: recordingSubtle({ 1: true }) } });
  eq([polite(dis), assertive(dis) !== ''], ['', true]);
});

test('css: the committed block and the explanation block differ by more than colour (solid vs dashed rule), and the hash text wraps', () => {
  const css = fs.readFileSync(path.join(MS, 'shell.css'), 'utf8');
  ok(/\.req-canonical\s*\{[^}]*border-inline-start:\s*4px solid/.test(css), 'canonical: solid rule');
  ok(/\.req-explanation\s*\{[^}]*border-inline-start:\s*4px dashed/.test(css), 'explanation: dashed rule');
  ok(/\.req-hex\s*\{[^}]*overflow-wrap:\s*anywhere/.test(css), 'long hex wraps');
  ok(!/\.req-(canonical|explanation)[^}]*color:/.test(css), 'the distinction does not rest on colour');
});

test('guard in the page: run() refuses any other path BEFORE a request, and calls fetch exactly once for the pinned path', async () => {
  const page = await open();
  let calls = 0;
  const mkEnv = (p) => ({ document: page.document, t: (k) => k, path: p, subtle: realSubtle(), body: page.byId('requirement-body'), announce: page.byId('requirement-announce'), alert: page.byId('requirement-alert'), fetch: () => { calls++; return Promise.reject(new Error('x')); } });
  const bad = await mod().run(mkEnv('../pilot-ui/fixtures/icn-organizer-demo/standing.json'));
  eq([bad.state, bad.code, calls], ['refused', 'load_failed', 0], 'refused before any fetch');
  await mod().run(mkEnv(FIXTURE_REL));
  eq(calls, 1, 'exactly one fetch for the pinned path');
  const thrower = Object.assign(mkEnv(FIXTURE_REL), { fetch: () => { throw new Error('sync'); } });
  eq((await mod().run(thrower)).code, 'load_failed', 'a synchronous throw is a load failure');
});

test('reachability: the surface exists only for ?mode=demo&surface=requirement; no other URL shows it or requests its fixture; nothing links to it', async () => {
  const urls = ['?mode=live&surface=requirement', '?mode=demo', '?mode=demo&surface=effect', '?mode=demo&surface=decision', '?mode=demo&surface=requirement2', '?mode=demo&surface=Requirement', '?surface=requirement', '?mode=demo&surface=organizer', '?mode=live', ''];
  for (const qs of urls) {
    const page = await loadShell({ msDir: MS, query: qs, routes: (url) => (url.pathname.indexOf('/requirement-evidence/') !== -1 ? { status: 200, body: BYTES() } : null) });
    ok(page.errors.length === 0, qs + ': script errors ' + page.errors.join('|'));
    ok(page.byId('requirement-section').hidden, qs + ': requirement section hidden');
    eq(page.requests.filter((r) => /requirement-evidence/.test(r.path)).length, 0, qs + ': the fixture is not requested');
    eq(page.byId('requirement-body').children.length, 0, qs + ': nothing rendered');
  }
  const html = fs.readFileSync(path.join(MS, 'index.html'), 'utf8');
  ok(!/href="[^"]*surface=requirement/.test(html), 'no link to the surface in index.html');
  const shell = fs.readFileSync(path.join(MS, 'shell.js'), 'utf8');
  eq((shell.replace(/\/\/.*$/gm, '').match(/["'`][^"'`\n]*surface=requirement/g) || []).length, 0, 'no string literal in shell.js carries the surface URL (no link; only comments name it)');
  ok(/params\.get\("surface"\) === "requirement"/.test(shell) && /MODE === "demo" && params\.get\("surface"\) === "requirement"/.test(shell), 'honoured only in demo mode');
  // the other demo surfaces are unaffected
  const eff = await loadShell({ msDir: MS, query: '?mode=demo&surface=effect' });
  ok(!eff.byId('effect-section').hidden && eff.byId('requirement-section').hidden, 'effect surface shows itself only');
  const dec = await loadShell({ msDir: MS, query: '?mode=demo&surface=decision' });
  ok(!dec.byId('decision-section').hidden && dec.byId('requirement-section').hidden, 'decision walkthrough unaffected');
  const demo = await loadShell({ msDir: MS, query: '?mode=demo' });
  ok(!demo.byId('standing-section').hidden && !demo.byId('cards-section').hidden, 'default demo still renders standing + cards');
});

test('network: no network-ish call other than the one fixture GET (fetch, XHR, beacon, websocket, form, navigation), no storage, no timer, no innerHTML in the module', async () => {
  const page = await open();
  eq(page.requests.map((r) => r.kind), ['fetch']);
  eq(page.violations, []);
  const src = fs.readFileSync(path.join(MS, 'requirement-evidence.js'), 'utf8');
  const code = src.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/.*$/gm, '');
  ['innerHTML', 'outerHTML', 'insertAdjacentHTML', 'document.write', 'XMLHttpRequest', 'sendBeacon', 'WebSocket', 'EventSource', 'localStorage', 'sessionStorage', 'setTimeout', 'setInterval', 'eval(', 'new Function', 'addEventListener', 'location', 'import('].forEach((w) => ok(code.indexOf(w) === -1, 'module code does not use ' + w));
  ok(!/[^.\w]fetch\(/.test(code), 'no bare fetch( call in the module');
  ok(code.split('env.fetch(').length === 2, 'exactly one env.fetch call');
  ok(!/\.text\(\)/.test(src.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/.*$/gm, '')), 'the module never calls .text() on a response (code, comments excluded)');
  ok(/arrayBuffer\(\)/.test(src), 'it reads arrayBuffer()');
});

test('i18n: pseudo-locale flips every chrome string (no English left on screen); data stays as data', async () => {
  const page = await open({ query: QUERY + '&lang=qps-ploc' });
  ok(/^⟦.*⟧$/.test(page.byId('requirement-h').textContent), 'heading wrapped');
  const chrome = qa(page, '#requirement-section h2, #requirement-section h3, #requirement-section dt, #requirement-section summary, #requirement-section p')
    .filter((e) => !['data-export', 'data-canonical', 'data-explanation', 'data-check-result', 'data-overall'].some((a) => e.hasAttribute(a)) && !inside(e, (a) => a.hasAttribute('data-export')));
  ok(chrome.length > 60, 'chrome elements found: ' + chrome.length);
  const unflipped = chrome.filter((e) => e.textContent.trim() !== '' && e.textContent.indexOf('⟦') === -1).map((e) => e.textContent.slice(0, 50));
  eq(unflipped, [], 'unextracted strings');
  ok(/^⟦.*⟧$/.test(polite(page)), 'the announcement is flipped too');
  eq(q(page, '[data-hash="recomputed"]').textContent, PIN_RH, 'hash data untouched');
  eq(qa(page, '#req-limits [data-export="limit"]').map((l) => l.textContent), pristine().limits, 'file lines are data, not translated');
  eq(q(page, '[data-canonical="title"]').textContent, 'Pinned vector', 'decoded text is data');
  eq(q(page, '[data-check-result]').textContent, '✓ AGREE', 'the AGREE / DISAGREE words are protocol words, not translated chrome');
  const refused = await open(Object.assign({ query: QUERY + '&lang=qps-ploc' }, serve(refusalCases().not_json)));
  ok(/^⟦.*⟧$/.test(refusalEl(refused).textContent.replace(/^⚠ /, '')), 'the refusal reason is flipped');
});

function inside(el, pred) { for (let a = el; a && a.nodeType === 1; a = a.parentNode) { if (pred(a)) { return true; } } return false; }

test('i18n: every catalog key the module can ask for exists in English (placeholders filled in every state)', async () => {
  const page = await open();
  const en = page.window.ICNI18n.MESSAGES.en;
  const src = fs.readFileSync(path.join(MS, 'requirement-evidence.js'), 'utf8');
  const literal = []; src.replace(/\bt\(\s*"(requirement\.[A-Za-z_.\-]+)"/g, (m, k) => { literal.push(k); return m; });
  ok(literal.length > 60, 'keys referenced literally: ' + literal.length);
  const fixedKeys = literal.filter((k) => !/\.$/.test(k));
  literal.filter((k) => /\.$/.test(k)).forEach((k) => ok(['requirement.expl.', 'requirement.okind.', 'requirement.check.', 'requirement.refuse.'].indexOf(k) !== -1, 'unexpected key prefix ' + k));
  fixedKeys.forEach((k) => ok(typeof en[k] === 'string', 'missing key ' + k));
  ['reserve-capacity', 'release-capacity'].forEach((k) => ok(en['requirement.expl.' + k], 'expl ' + k));
  mod().OUTCOME_KINDS.forEach((k) => ok(en['requirement.okind.' + k], 'okind ' + k));
  mod().CHECK_IDS.forEach((k) => ok(en['requirement.check.' + k], 'check ' + k));
  ['banner.requirement', 'requirement.heading', 'requirement.explain'].forEach((k) => ok(en[k], k));
  eq(en['banner.requirement'], S.banner);
  eq(en['requirement.noPerson'], S.noPerson);
  eq(en['requirement.checks.meaning'], S.agreeMeaning);
  eq(en['requirement.limits.holder'], S.holder);
  eq(en['requirement.canon.heading'], S.canonHeading);
  eq(en['requirement.expl.heading'], S.explHeading);
  eq(en['requirement.syntheticNote'], S.syntheticNote);
  eq(en['requirement.kernel.effectNote'], S.effectNote);
  for (const s of [serve(BYTES()), serve(refusalCases().not_json)]) { const p = await open(s); ok(!/\{\w+\}/.test(p.byId('requirement-section').textContent), 'no placeholder left'); }
  const dis = await open({ crypto: { subtle: recordingSubtle({ 1: true }) } });
  ok(!/\{\w+\}/.test(dis.byId('requirement-section').textContent), 'no placeholder left (disagree)');
  // the static markup in index.html carries the same English as the catalog
  eq(en['requirement.heading'], S.heading);
  eq(en['requirement.explain'], S.explain);
});

test('static markup: the English in index.html (what shows if the catalog fails) is the catalog English for the heading and the lead-in', async () => {
  const html = fs.readFileSync(path.join(MS, 'index.html'), 'utf8');
  const grab = (id) => {
    const m = html.match(new RegExp('<(h2|p) id="' + id + '"[^>]*>([\\s\\S]*?)</\\1>'));
    ok(m, 'found #' + id + ' in index.html');
    return m[2].replace(/\s+/g, ' ').trim();
  };
  eq(grab('requirement-h'), S.heading);
  eq(grab('requirement-explain'), S.explain);
  ok(/synthetic rehearsal/i.test(grab('requirement-h')) && /synthetic rehearsal/i.test(grab('requirement-explain')), 'both static texts say it is a synthetic rehearsal');
  ok(/data-i18n="requirement\.heading"/.test(html) && /data-i18n="requirement\.explain"/.test(html), 'both carry their catalog keys');
});

test('regression: the effect walkthrough and decision walkthrough are untouched in structure (script order, shared live regions, section ids); only added code in the shared files', async () => {
  const page = await open({ query: '?mode=demo&surface=decision' });
  const i = page.scripts.indexOf('decision-walkthrough.js'), j = page.scripts.indexOf('effect-evidence.js'), r = page.scripts.indexOf('requirement-evidence.js'), k = page.scripts.indexOf('shell.js');
  ok(i !== -1 && j !== -1 && r !== -1 && k !== -1 && i < k && j < k && r < k, 'all pure modules load before shell.js: ' + page.scripts.join(','));
  ok(page.byId('decision-announce') && page.byId('decision-alert') && page.byId('decision-status'), 'decision regions intact');
  ok(page.byId('effect-announce') && page.byId('effect-alert'), 'effect regions intact');
  eq(qa(page, 'h1').length, 1);
  const sections = page.byId('requirement-section').parentNode.children.filter((c) => c.localName === 'section').map((s) => s.id);
  ok(sections.indexOf('effect-section') !== -1 && sections.indexOf('requirement-section') === sections.indexOf('effect-section') + 1, 'the new section sits right after the effect section');
  const html = fs.readFileSync(path.join(MS, 'index.html'), 'utf8');
  ok(html.indexOf('<script src="requirement-evidence.js"></script>') < html.indexOf('<script src="shell.js"></script>'), 'script order in the markup');
});

// ---------------------------------------------------------------------------
// States used by several tests
// ---------------------------------------------------------------------------
async function everyState() {
  const out = [['shown', await open()]];
  const cases = refusalCases();
  for (const c of Object.keys(cases)) { out.push(['refused:' + c, await open(serve(cases[c]))]); }
  out.push(['refused:digest_unavailable', await open({ crypto: null })]);
  out.push(['refused:digest_failed', await open({ crypto: { subtle: { digest() { return Promise.reject(new Error('boom')); } } } })]);
  out.push(['disagree', await open({ crypto: { subtle: recordingSubtle({ 1: true }) } })]);
  out.push(['load:404', await open({ routes: (url) => (url.pathname.endsWith('/export.json') ? { status: 404, body: 'x' } : null) })]);
  out.push(['load:reject', await open({ routes: (url) => (url.pathname.endsWith('/export.json') ? 'reject' : null) })]);
  return out;
}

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
