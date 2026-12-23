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
const PIN = '7f1e83f4261ab50875f6b50e862cbaa94085aa69362fae866e86a8e5a02b490c';
// The REAL producer export (icn/crates/icn-governance/tests/ia_binding_rehearsal.rs, producer commits
// 50a1d644d + f773ac680). These literals are re-derived below with node:crypto, never read from the module.
const REAL_BYTES = '010010726573657276652d636170616369747900000000000000040005756e6974737171717171717171717171717171717171717171717171717171717171717171001c436f6d6d756e6974792070616e747279207368656c662073706163650058486f6c64203420756e697473206f66207368656c6620737061636520666f72207468652070616e7472792070726f6a6563742e2053796e7468657469632072656865617273616c3b206e6f2068756d616e20766f7465642e';
const REAL_TITLE = 'Community pantry shelf space';
const REAL_DESC = 'Hold 4 units of shelf space for the pantry project. Synthetic rehearsal; no human voted.';
const REAL_RH = '5b768d31abcb7bb60051c68fad61a4cf025135904624ee0f017192a49a5d3f70';
const REAL_COMMIT = 'c59b7471b549b666c66bff57a27d62790d5d4cb26fbf96baf6e2ad148175526a';
const REAL_EFFECT = '02ab88368c759d2daf558c2d91f99b4395cbb9b10c2361cec4097f4bd67e0bb1';
const REAL_CTX = 'f96306ad480cbce9da9976b47de329f1a0f5456d9c0e3c4cdb94af6cc789ec9f';
const REAL_LEN = 186;
// The 19 outcomes of the real export: [name, kind, detail_code, message], verbatim, in order.
const REAL_OUTCOMES = [
  ["reservation-accepted", "accepted", "Committed", "reservation committed: quantity 4 units from pool revision 0 to 1"],
  ["kernel-stale-pool-revision-moved", "refused_by_kernel", "StalePool", "stale pool revision: expected 0, actual 1"],
  ["kernel-stale-pool-revision-future", "refused_by_kernel", "StalePool", "stale pool revision: expected 5, actual 1"],
  ["kernel-replayed-operation", "refused_by_kernel", "Authorization/Replayed", "authorization refused: operation already consumed by this authorization"],
  ["kernel-substituted-quantity", "refused_by_kernel", "InvalidInput", "invalid reservation input: authorization effect does not bind the reservation request"],
  ["kernel-substituted-requirement-hash", "refused_by_kernel", "InvalidInput", "invalid reservation input: authorization effect does not bind the reservation request"],
  ["kernel-substituted-operation-id", "refused_by_kernel", "InvalidInput", "invalid reservation input: authorization does not name the request context and operation"],
  ["kernel-substituted-request-context", "refused_by_kernel", "InvalidInput", "invalid reservation input: authorization does not name the request context and operation"],
  ["kernel-act-names-other-context", "refused_by_kernel", "Authorization/Log/RuleRefused/ActNotBound", "authorization refused: checkpointed verification refused: at 1: rule refused: act is bound to another context or subject matter"],
  ["kernel-vote-for-other-effect", "refused_by_kernel", "Authorization/Log/RuleRefused/ActNotBound", "authorization refused: checkpointed verification refused: at 1: rule refused: act is bound to another context or subject matter"],
  ["kernel-subject-matter-not-bound-to-effect", "refused_by_kernel", "Authorization/Log/SubjectMatterNotBoundToEffect", "authorization refused: checkpointed verification refused: subject matter is not bound to the effect"],
  ["kernel-unenrolled-key", "refused_by_kernel", "Authorization/Log/Vote/VoteRefused/Act/Refused/DeviceNotAuthorized", "authorization refused: checkpointed verification refused: at 1: vote refused: vote refused by the N4 verifier: device authority refused: device holds no grant from this subject at the evaluated position"],
  ["kernel-key-without-sign-grant", "refused_by_kernel", "Authorization/Log/Vote/VoteRefused/Act/Refused/CapabilityNotGranted/Sign", "authorization refused: checkpointed verification refused: at 1: vote refused: vote refused by the N4 verifier: device authority refused: device grant does not carry capability Sign"],
  ["holder-substituted-description", "refused_by_holder", "RequirementMismatch", "holder refused: the displayed requirement hashes to cf821891eeb6c81ded95d30a26b98182e41e190c37e40f69a9535a0303b65bec but the request commits to 5b768d31abcb7bb60051c68fad61a4cf025135904624ee0f017192a49a5d3f70"],
  ["holder-substituted-numbers-displayed", "refused_by_holder", "RequirementMismatch", "holder refused: the displayed requirement hashes to af34315f1bf22516f6f1bc2a5cadd5a4245edbaa11ed3cbfbab39002b93c5b7c but the request commits to 5b768d31abcb7bb60051c68fad61a4cf025135904624ee0f017192a49a5d3f70"],
  ["holder-substituted-numbers-in-request", "refused_by_holder", "QuantityMismatch", "holder refused: the requirement bytes say quantity 4 but the request says 19"],
  ["holder-wrong-context", "refused_by_holder", "ContextMismatch", "holder refused: the act names another context than the request"],
  ["holder-unknown-payload-domain", "refused_by_holder", "UnknownPayloadDomain", "holder refused: unknown payload domain icn.session.sign-in.v0"],
  ["holder-wrong-vote-choice", "refused_by_holder", "ShownChoiceMismatch", "holder refused: displayed vote choice For differs from the act's Against"]
];
// The page-authored reading of each detail code (the catalog sentences, as independent literals).
const OLABEL = {
  'Committed': 'The kernel recorded the reservation, and the pool revision moved forward by one.',
  'StalePool': "Refused: the revision the request named was not the pool's current revision.",
  'Authorization/Replayed': 'Refused: the authorization for this operation had already been used.',
  'InvalidInput': 'Refused: the request did not match the authorization supplied for it.',
  'Authorization/Log/RuleRefused/ActNotBound': 'Refused: the signed act is bound to another context or subject matter.',
  'Authorization/Log/SubjectMatterNotBoundToEffect': 'Refused: the subject matter is not bound to this effect.',
  'Authorization/Log/Vote/VoteRefused/Act/Refused/DeviceNotAuthorized': 'Refused: the signing device held no grant from its subject at the position evaluated.',
  'Authorization/Log/Vote/VoteRefused/Act/Refused/CapabilityNotGranted/Sign': "Refused: the signing device's grant does not carry the signing capability.",
  'RequirementMismatch': 'Refused by the holder: the displayed requirement does not hash to the value the request commits to.',
  'QuantityMismatch': 'Refused by the holder: the quantity in the requirement bytes differs from the quantity in the request.',
  'ContextMismatch': 'Refused by the holder: the signed act names another context than the request.',
  'UnknownPayloadDomain': 'Refused by the holder: the payload belongs to a domain this rehearsal does not know.',
  'ShownChoiceMismatch': 'Refused by the holder: the choice that was displayed differs from the choice in the act.'
};
// The page's own sentence for each validated limit id (catalog wording, independent literals). They are CHROME: the word,
// number and affordance scans cover them, and the pseudo-locale flips them.
const LIMIT_PAGE = [
  'No person is shown to have read this requirement or to have made any choice about it: no human took part and the deciders are synthetic keys.',
  'Not defended: a holder that does not apply the holder rule may show its user one thing and put its signature on another, and the kernel takes what was signed.',
  'A matching hash shows only that the commitment recomputed here agrees with the value the file says the kernel returned for the displayed bytes. It does not show that anyone grasped them.',
  'Not shown here: device custody, how enrollment reached a device, the evaluation position, application identity, or any receipt. The reservation record is unsigned and local to the custodian.',
  'Only plain printable characters are allowed, which avoids rendering tricks with normalisation, bidirectional text, look-alike characters and invisible characters. It does not solve them for real text.'
];
const REAL_LIMITS = [
  "no person saw, understood or approved anything: no human voted and the deciders are synthetic keys",
  "LIMIT-NOT-DEFENDED (t_ia_09): a holder that does not run the holder rule can sign what its user was not shown, and the kernel accepts what was signed",
  "hash agreement shows binding between the displayed bytes and the committed request, not comprehension",
  "no device custody, enrollment delivery, evaluation-position pin, application identity or acceptance receipt is shown; the reservation record is unsigned and custodian-local",
  "the printable-ASCII restriction avoids free-text rendering attacks (normalisation, bidirectional text, homoglyphs, invisible characters); it does not solve them"
];
// The IA-R0 pinned vector (t_ia_02_pinned_vector, tag s47-accepted-ia-r0): NOT the real requirement. Used only with
// the test-only spec-vector.json (a different, 122-byte requirement titled "Pinned vector").
const SPEC_PIN = '238045273d1d56e0f4215168580b27e18c2861751ab177ad64082502a4dbebc1';
const SPEC_REL = 'fixtures/requirement-evidence/spec-vector.json';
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
  heading: 'A requirement checked against the hash the file says a kernel record carries (synthetic rehearsal)',
  explain: 'This is a synthetic rehearsal. The page decodes one requirement from recorded bytes and compares those bytes with the hash the file says a kernel record carries. It is read-only: it has no control that sends anything, and nothing on it is live.',
  syntheticNote: 'Synthetic rehearsal: every name, id and number below was invented for the rehearsal. This is a derived, unsigned, custodian-local summary.',
  noPerson: 'This page says nothing about any person. Nothing here records that anyone read this requirement or made any choice about it.',
  canonHeading: 'Canonical requirement, decoded from the bytes the file says the kernel record commits to',
  explHeading: 'Explanation, not part of what was committed',
  explLead: 'The sentence below was written by this page from the decoded values above. It is not in the committed bytes, and no hash covers it.',
  explSentence: 'In plain words: a request to reserve 4 units from the pool whose id begins 71717171.',
  agreeMeaning: 'AGREE means only that the displayed bytes hash to the value the file says the kernel record carries. For a number or an id it means only that the two values match.',
  holder: "This page's own reminder, not from the file: if a holder shows one requirement and signs another, the kernel takes what was signed. This page cannot detect that.",
  effectNote: 'The effect commitment is not a field of the reservation record: it is the value the signed acts commit to. It is shown only. This page cannot recompute it, because one of its inputs (the custodian target) is not in the file, so it makes no comparison on it and can check only its shape.',
  kernelHeading: 'Values the file attributes to the kernel side, as written in the file',
  kernelLead: 'These values came from the export. This page did not read a kernel; it only compares them. The kernel keeps the request parameters hash as an opaque value: it does not itself know that the value is the hash of a readable requirement. That link is a convention of this rehearsal, upheld by the holder rule, not by the kernel.',
  withheld: 'The displayed bytes do not match what the file says the kernel record carries, so the requirement text is not shown. The comparisons below show which values differ.',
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
  o = Object.assign({ version: 1, kind: 'reserve-capacity', qty: 4n, unit: 'units', pool: Buffer.alloc(32, 0x71), title: REAL_TITLE, desc: REAL_DESC }, o || {});
  const b = (x) => (Buffer.isBuffer(x) ? x : Buffer.from(x, 'latin1'));
  return Buffer.concat([Buffer.from([o.version]), lp(b(o.kind)), u64(o.qty), lp(b(o.unit)), o.pool, lp(b(o.title)), lp(b(o.desc))]);
}
const encSpec = (o) => enc(Object.assign({ title: 'Pinned vector', desc: 'Fixed requirement for the encoding pin.' }, o || {}));
const dec = (buf) => mod().decodeRequirement(new Uint8Array(buf));
const SPEC_FILE = path.join(MS, SPEC_REL);
const specVector = () => JSON.parse(fs.readFileSync(SPEC_FILE, 'latin1'));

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
  eq(bytes.length, 8657, 'the producer file length (8657 bytes)');
  ok(sha(bytes) !== SPEC_PIN, 'the page fixture is not the old spec fixture');
});

test('pin: the real export\'s literals recompute here with node:crypto (bytes -> RH, fields -> request commitment); the encoder reproduces the bytes', () => {
  const f = pristine();
  eq(f.requirement.bytes_hex, REAL_BYTES);
  eq(f.requirement.asserted_rh_hex, REAL_RH);
  eq(f.kernel.request_params_hash_hex, REAL_RH);
  eq(f.kernel.request_commitment_hex, REAL_COMMIT);
  eq(f.kernel.effect_commitment_hex, REAL_EFFECT);
  eq(f.context.context_id_hex, REAL_CTX);
  eq(rhOfHex(REAL_BYTES), REAL_RH, 'RH recomputed with node:crypto equals the export\'s asserted RH');
  eq(commitOf(f), REAL_COMMIT, 'the request commitment recomputed from the export\'s own fields equals the kernel-carried one');
  eq(mod().commitmentPreimage(f).length, Buffer.from(mod().commitmentPreimage(f)).length);
  eq([f.operation.operation_id_hex, f.kernel.decoded_request.pool_id_hex, f.kernel.decoded_request.policy_hash_hex], [H(0x09), H(0x71), H(0x72)]);
  eq([f.operation.pool_revision_before, f.operation.pool_revision_after, f.kernel.decoded_request.quantity, f.kernel.decoded_request.unit], [0, 1, 4, 'units']);
  eq(REAL_BYTES.length / 2, REAL_LEN, 'the real requirement is 186 bytes (the IA-R0 pinned vector is 122)');
  eq(enc().toString('hex'), REAL_BYTES, 'the test-side encoder reproduces the real bytes');
  ok(REAL_RH !== PIN_RH && REAL_BYTES !== PIN_BYTES && REAL_COMMIT !== PIN_REQUEST_COMMITMENT, 'the real requirement is not the IA-R0 pinned vector');
  eq(new Set([REAL_RH, REAL_COMMIT, REAL_EFFECT]).size, 3, 'params hash, request commitment and effect commitment are three different values');
  eq(Buffer.from(mod().commitmentPreimage(f)).toString('hex'), Buffer.concat([u32(38), Buffer.from(COMMIT_DOMAIN), u16(0), Buffer.from(REAL_CTX, 'hex'), Buffer.alloc(32, 0x09), Buffer.alloc(32, 0x71), u64(0), u64(4), u32(5), Buffer.from('units'), Buffer.from(REAL_RH, 'hex'), Buffer.alloc(32, 0x72)]).toString('hex'), 'commitment preimage');
  eq(Buffer.from(mod().rhPreimage(REQ_DOMAIN, mod().hexToBytes(REAL_BYTES))).toString('hex'), Buffer.concat([u32(28), Buffer.from(REQ_DOMAIN), Buffer.from(REAL_BYTES, 'hex')]).toString('hex'), 'RH preimage = u32be(len(domain)) || domain || bytes');
});

test('pin (spec vector): spec-vector.json carries the IA-R0 pinned vector; RH / request commitment recompute here against the kernel\'s pinned literals', () => {
  const f = specVector();
  eq(sha(fs.readFileSync(SPEC_FILE)), SPEC_PIN, 'spec-vector.json is byte-for-byte the old spec fixture');
  eq(f.requirement.bytes_hex, PIN_BYTES);
  eq(f.requirement.asserted_rh_hex, PIN_RH);
  eq(f.kernel.request_params_hash_hex, PIN_RH);
  eq(f.kernel.request_commitment_hex, PIN_REQUEST_COMMITMENT);
  eq(f.kernel.effect_commitment_hex, PIN_EFFECT_COMMITMENT);
  eq(rhOfHex(PIN_BYTES), PIN_RH, 'RH recomputed with node:crypto equals PIN_RH');
  eq(commitOf(f), PIN_REQUEST_COMMITMENT, 'the request commitment recomputed from the vector fields equals the pin');
  eq(mod().commitmentPreimage(f).length, Buffer.from(mod().commitmentPreimage(f)).length);
  eq([f.context.context_id_hex, f.operation.operation_id_hex, f.kernel.decoded_request.pool_id_hex, f.kernel.decoded_request.policy_hash_hex], [H(0x11), H(0x09), H(0x71), H(0x72)]);
  eq(encSpec().toString('hex'), PIN_BYTES, 'the test-side encoder reproduces the pinned bytes');
  eq(Buffer.from(mod().commitmentPreimage(f)).toString('hex'), Buffer.concat([u32(38), Buffer.from(COMMIT_DOMAIN), u16(0), Buffer.alloc(32, 0x11), Buffer.alloc(32, 0x09), Buffer.alloc(32, 0x71), u64(0), u64(4), u32(5), Buffer.from('units'), Buffer.from(PIN_RH, 'hex'), Buffer.alloc(32, 0x72)]).toString('hex'), 'commitment preimage');
  eq(Buffer.from(mod().rhPreimage(REQ_DOMAIN, mod().hexToBytes(PIN_BYTES))).toString('hex'), Buffer.concat([u32(28), Buffer.from(REQ_DOMAIN), Buffer.from(PIN_BYTES, 'hex')]).toString('hex'), 'RH preimage = u32be(len(domain)) || domain || bytes');
  // the module's own evaluate over the vector: every comparison AGREES with the kernel's pinned values
  const d = [rhOfHex(f.requirement.bytes_hex), commitOf(f)];
  const r = mod().evaluate(f, d[0], d[1]);
  ok(r.ok && r.view.overall === 'AGREE', 'the vector passes the module: ' + JSON.stringify(r.refusals));
  eq([r.view.requirement.recomputed_rh_hex, r.view.requirement.byte_length, r.view.recomputed_commitment_hex], [PIN_RH, 122, PIN_REQUEST_COMMITMENT]);
});

test('pin (spec vector): the builder reproduces spec-vector.json byte-for-byte; the README labels it test-only and states the real export, both pins and the replace procedure', () => {
  const readme = fs.readFileSync(path.join(MS, 'fixtures', 'requirement-evidence', 'README.md'), 'utf8');
  ok(readme.indexOf('REAL export of the IA-R0 producer test') !== -1, 'README says export.json is the real producer export');
  ok(readme.indexOf('spec-fixture-pre-producer') === -1, 'the old pre-producer label is gone');
  ok(readme.split(PIN).length >= 2 && readme.split(SPEC_PIN).length >= 2, 'both pinned hashes are named');
  ok(/PINNED_SHA256/.test(readme) && /\bPIN\b/.test(readme) && /Producer pin/.test(readme), 'both consumer pins and the producer pin named');
  ok(/50a1d644d/.test(readme) && /f773ac680/.test(readme) && /ia_binding_rehearsal\.rs/.test(readme), 'producer file and commits named');
  ok(/placeholders, not run results/.test(readme) && /TEST-ONLY/.test(readme), 'spec-vector outcomes disclosed as placeholders; test-only');
  ok(/hash agreement only/i.test(readme) && /NOT evidence that any person saw, understood or\s+approved/.test(readme), 'what the page proves and does not');
  ok(/Replace procedure/.test(readme) && /RAW BYTES/.test(readme) && /not\s+decoded text|never\s+decoded text/.test(readme), 'replace procedure and raw-byte gate stated');
  ok(/does \*\*not\*\* run/.test(readme) && /Node 20/.test(readme) && /digest_unavailable/.test(readme), 'CI / Node 20 / WebCrypto limits stated');
  const out = cp.execFileSync(process.execPath, [path.join(MS, 'fixtures', 'requirement-evidence', 'build-spec-fixture.cjs')], { encoding: 'utf8' });
  ok(out.indexOf(SPEC_PIN) !== -1 && /dry run/.test(out), 'a dry run of the builder prints the spec vector sha: ' + out.trim());
  eq(sha(fs.readFileSync(FIXTURE)), PIN, 'the dry run did not touch the page fixture');
  const builder = fs.readFileSync(path.join(MS, 'fixtures', 'requirement-evidence', 'build-spec-fixture.cjs'), 'utf8');
  ok(/'spec-vector\.json'/.test(builder) && !/'export\.json'/.test(builder), 'the builder writes spec-vector.json only, never the page fixture');
});

test('spec vector is test-only: its path is refused by the guard and by run() BEFORE any request; served at the pinned path it is refused as not_pinned_file; nothing in the page names it', async () => {
  eq(mod().isRequirementFixturePath(SPEC_REL), false, 'the guard refuses the spec vector path');
  const page = await open();
  let calls = 0;
  const env = { document: page.document, t: (k) => k, path: SPEC_REL, subtle: realSubtle(), body: page.byId('requirement-body'), announce: page.byId('requirement-announce'), alert: page.byId('requirement-alert'), fetch: () => { calls++; return Promise.reject(new Error('x')); } };
  const r = await mod().run(env);
  eq([r.state, r.code, calls], ['refused', 'load_failed', 0], 'refused before any fetch');
  // the vector is schema-valid, so only the pin can refuse it when it is served at the pinned path
  eq(mod().check(specVector()).refusals, [], 'structurally valid');
  const served = await open(serve(fs.readFileSync(SPEC_FILE)));
  eq(state(served), 'refused');
  eq(refusalEl(served).getAttribute('data-refusal-code'), 'not_pinned_file');
  eq(qa(served, '[data-canonical], [data-export], [data-check], #req-canonical, #req-outcomes').length, 0, 'nothing of the vector is shown');
  ok(secText(served).indexOf('Pinned vector') === -1, 'the vector title is not shown');
  eq(served.requests.map((x) => x.path), ['/member-shell/' + FIXTURE_REL], 'only the pinned path was requested');
  // nothing the page ships names the test-only file
  ['requirement-evidence.js', 'shell.js', 'index.html', 'i18n.js', 'shell.css'].forEach((f) => ok(fs.readFileSync(path.join(MS, f), 'utf8').indexOf('spec-vector') === -1, f + ' does not name spec-vector'));
  const binding = fs.readFileSync(path.join(__dirname, '..', '..', 'docs', 'scripts', 'check-member-shell-fixture-binding.py'), 'utf8');
  ok(binding.indexOf('spec-vector') === -1, 'the served-fixture binding list does not include the test-only file');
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
  const bad = ['', 'fixtures/requirement-evidence/', 'fixtures/requirement-evidence/other.json', 'fixtures/requirement-evidence/spec-vector.json', 'fixtures/requirement-evidence/export.json?x=1',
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
test('decoder: the real export\'s bytes decode to the real requirement; the IA-R0 pinned vector decodes to its own (u64 as BigInt, text exact)', () => {
  const r = dec(Buffer.from(REAL_BYTES, 'hex'));
  ok(r.ok, 'decodes');
  eq([r.value.kind, r.value.quantityText, r.value.unit, r.value.poolIdHex, r.value.title, r.value.description],
    ['reserve-capacity', '4', 'units', H(0x71), REAL_TITLE, REAL_DESC]);
  ok(typeof r.value.quantity === 'bigint', 'quantity is a BigInt');
  // independent hand parse of the same bytes (no use of the module): version, u16 kind, u64 qty, u16 unit, pool, u16 title, u16 desc
  const b = Buffer.from(REAL_BYTES, 'hex');
  eq([b[0], b.readUInt16BE(1), b.subarray(3, 19).toString('latin1'), String(b.readBigUInt64BE(19)), b.readUInt16BE(27), b.subarray(29, 34).toString('latin1')], [1, 16, 'reserve-capacity', '4', 5, 'units']);
  eq([b.readUInt16BE(66), b.subarray(68, 96).toString('latin1'), b.readUInt16BE(96), b.subarray(98).toString('latin1')], [28, REAL_TITLE, 88, REAL_DESC]);
  const v = dec(Buffer.from(PIN_BYTES, 'hex'));
  ok(v.ok, 'the pinned vector decodes');
  eq([v.value.kind, v.value.quantityText, v.value.unit, v.value.poolIdHex, v.value.title, v.value.description],
    ['reserve-capacity', '4', 'units', H(0x71), 'Pinned vector', 'Fixed requirement for the encoding pin.']);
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
  eq([r.view.requirement.recomputed_rh_hex, r.view.requirement.byte_length, r.view.recomputed_commitment_hex], [REAL_RH, REAL_LEN, REAL_COMMIT]);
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
  only('requirement', mutated((m) => { m.requirement.bytes_hex = REAL_BYTES.slice(0, -1); }), ['bad_hex']);
  only('requirement', mutated((m) => { m.requirement.bytes_hex = REAL_BYTES.toUpperCase(); }), ['bad_hex']);
  only('requirement', mutated((m) => { m.requirement.bytes_hex = REAL_BYTES.replace('7171', 'zz71'); }), ['bad_hex']);
  only('requirement', mutated((m) => { m.requirement.bytes_hex = 'ab'.repeat(mod().MAX_BYTES + 1); }), ['bad_hex']);
  // one uppercase digit is enough
  eq(REAL_BYTES[10], '7');
  only('requirement', mutated((m) => { m.requirement.bytes_hex = REAL_BYTES.slice(0, 10) + 'A' + REAL_BYTES.slice(11); }), ['bad_hex']);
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
  via(Buffer.from(REAL_BYTES, 'hex').subarray(0, 100), 'Truncated');
  via(Buffer.from(REAL_BYTES, 'hex').subarray(0, 121), 'Truncated');
  via(Buffer.from(REAL_BYTES, 'hex').subarray(0, REAL_LEN - 1), 'Truncated');
  via(Buffer.alloc(0), 'Truncated');
  via(Buffer.concat([Buffer.from(REAL_BYTES, 'hex'), Buffer.from([0])]), 'TrailingBytes { extra: 1 }');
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
  const forged = rebind(mutated((m) => { m.requirement.bytes_hex = Buffer.concat([Buffer.from(REAL_BYTES, 'hex'), Buffer.from([0])]).toString('hex'); }));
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
  // an accepted outcome MAY have an empty detail code (the real export's carries 'Committed'; the rule is a shape rule)
  eq(pristine().outcomes[0].detail_code, 'Committed');
  eq(CHECKERS.outcomes(pristine()), []);
  eq(CHECKERS.outcomes(mutated((m) => { m.outcomes[0].detail_code = ''; })), [], 'an accepted outcome with an empty detail code passes this checker');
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
  eq(disagreeing(mutated((m) => { m.requirement.bytes_hex = enc({ title: 'Community pantry shelf spacE' }).toString('hex'); })), ['rh_vs_kernel', 'rh_vs_asserted']);
  eq(disagreeing(mutated((m) => { m.requirement.bytes_hex = enc({ desc: REAL_DESC.replace(/\.$/, '!') }).toString('hex'); })), ['rh_vs_kernel', 'rh_vs_asserted']);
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
  eq(disagreeing(mutated((m) => { m.requirement.asserted_rh_hex = REAL_RH.replace(/^5/, '6'); })), ['rh_vs_asserted']);
});

test('evaluate: the digests passed in are what is compared (a wrong digest is DISAGREE data, a malformed one a named refusal)', () => {
  const e = pristine();
  const r = mod().evaluate(e, H(0x01), REAL_COMMIT);
  eq(r.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id), ['rh_vs_kernel', 'rh_vs_asserted']);
  const r2 = mod().evaluate(e, REAL_RH, H(0x01));
  eq(r2.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id), ['request_commitment']);
  ['', 'ABC', REAL_RH.toUpperCase(), REAL_RH.slice(1), null, undefined, 7].forEach((bad) => {
    eq(codes(mod().evaluate(e, bad, REAL_COMMIT)), ['digest_failed'], 'bad rh ' + JSON.stringify(bad));
    eq(codes(mod().evaluate(e, REAL_RH, bad)), ['digest_failed'], 'bad commitment ' + JSON.stringify(bad));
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
  eq([v.requirement.decoded.kind, v.requirement.decoded.quantityText, v.requirement.decoded.unit, v.requirement.decoded.poolIdHex, v.requirement.decoded.title], ['reserve-capacity', '4', 'units', H(0x71), REAL_TITLE]);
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
  eq(sub.calls[1].bytes.toString('hex'), Buffer.concat([u32(28), Buffer.from(REQ_DOMAIN), Buffer.from(REAL_BYTES, 'hex')]).toString('hex'), 'digest 2 = u32be(len(domain)) || domain || bytes');
  eq(sub.calls[2].bytes.toString('hex'), Buffer.concat([u32(38), Buffer.from(COMMIT_DOMAIN), u16(0), Buffer.from(REAL_CTX, 'hex'), Buffer.alloc(32, 0x09), Buffer.alloc(32, 0x71), u64(0), u64(4), u32(5), Buffer.from('units'), Buffer.from(REAL_RH, 'hex'), Buffer.alloc(32, 0x72)]).toString('hex'), 'digest 3 = the request commitment preimage');
  eq([r.view.requirement.recomputed_rh_hex, r.view.recomputed_commitment_hex], [REAL_RH, REAL_COMMIT], 'the digests of those preimages are the real values');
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

test('analyze: a schema-valid file that is not the pinned BYTES is refused as not_pinned_file (whitespace, CRLF, indent, key order; a duplicate key is refused by name before the pin, see the strict-scan tests)', async () => {
  const t = TEXT();
  const variants = {
    'a second trailing newline': t + '\n',
    'no trailing newline': t.slice(0, -1),
    'CRLF line endings': t.replace(/\n/g, '\r\n'),
    '4-space indent': JSON.stringify(pristine(), null, 4) + '\n',
    'tab indent': JSON.stringify(pristine(), null, '\t') + '\n',
    'compact': JSON.stringify(pristine()) + '\n',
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
    not_pinned_file: Buffer.from(t + '\n'),
    duplicate_key: Buffer.from(t.replace('"banner": "synthetic rehearsal; no human voted",', '"banner": "synthetic rehearsal; no human voted",\n  "banner": "x",'), 'latin1'),
    bad_number: Buffer.from(t.replace('"quantity": 4,', '"quantity": 4.0,'), 'latin1'),
    number_out_of_range: Buffer.from(t.replace('"quantity": 4,', '"quantity": 9007199254740992,'), 'latin1')
  };
}

const EXPECTED_CODES = ['empty_file', 'bom_present', 'not_ascii', 'not_json', 'not_object', 'unknown_format', 'not_synthetic', 'bad_banner', 'unexpected_key', 'missing_key', 'bad_field', 'bad_hex', 'unknown_layout_version', 'unknown_domain', 'bad_declared_base', 'requirement_bytes', 'operation_revision', 'outcomes_inconsistent', 'digest_unavailable', 'digest_failed', 'not_pinned_file', 'binding_mismatch', 'load_failed', 'duplicate_key', 'bad_number', 'number_out_of_range', 'provenance_changed', 'outcomes_no_accepted', 'outcomes_multiple_accepted', 'outcome_name_duplicate', 'outcome_unknown_name', 'outcome_unknown_code', 'outcome_classification', 'outcome_message_unrecognised', 'outcome_message_inconsistent', 'effect_commitment_invalid', 'limits_missing', 'limits_changed', 'outcomes_incomplete', 'context_label_changed'];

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

test('surface: order is banner, provenance, canonical requirement + explanation, context/operation, recomputed hash, kernel values, comparisons, outcomes, limits', async () => {
  const page = await open();
  const ids = page.byId('requirement-body').children.filter((c) => c.localName === 'section').map((s) => s.id);
  eq(ids, ['req-banner', 'req-provenance', 'req-canonical', 'req-explanation', 'req-context', 'req-hash', 'req-kernel', 'req-checks', 'req-outcomes', 'req-limits']);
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
    ['reserve-capacity', '4', 'units', H(0x71), REAL_TITLE, REAL_DESC]);
  eq(qa(canon, 'dt').map((d) => d.textContent), ['Kind', 'Quantity', 'Unit', 'Pool id', 'Title', 'Description']);
  eq(q(expl, 'p.muted').textContent, S.explLead);
  eq(q(expl, '[data-explanation]').textContent, S.explSentence);
  // no blending: the decoded free text is not repeated in the explanation, and the explanation text is not in the canonical block
  ok(canon.textContent.indexOf('In plain words') === -1 && canon.textContent.indexOf('not part of what was committed') === -1, 'no explanation text in the canonical block');
  ok(canon.textContent.indexOf(S.explLead) === -1 && canon.textContent.indexOf(S.explHeading) === -1 && canon.textContent.indexOf(S.explSentence) === -1, 'none of the explanation block\'s three texts (lead, heading, sentence) is in the canonical block');
  ok(expl.textContent.indexOf(S.canonHeading) === -1 && expl.textContent.indexOf('Show the exact bytes') === -1, 'none of the canonical block\'s texts is in the explanation block');
  ok(expl.textContent.indexOf(REAL_TITLE) === -1 && expl.textContent.indexOf('Hold 4 units') === -1 && expl.textContent.indexOf('pantry') === -1 && expl.textContent.indexOf('reserve-capacity') === -1, 'no committed free text or kind code in the explanation block');
  // the two are siblings, canonical first
  ok(canon.nextSibling === expl, 'explanation directly follows the canonical block');
  // exact bytes in a details block
  const det = qa(canon, 'details');
  eq(det.length, 1);
  eq(det[0].firstChild.localName, 'summary');
  eq(det[0].firstChild.textContent, 'Show the exact bytes (hex)');
  eq(q(det[0], '[data-bytes-hex]').textContent, REAL_BYTES);
  eq(q(det[0], 'p').textContent, '186 bytes, in hexadecimal:');
  ok(!det[0].hasAttribute('open'), 'closed by default');
});

test('surface: context, operation, recomputed hash, kernel values and the effect-commitment note', async () => {
  const page = await open();
  const f = pristine();
  eq(qa(page, '#req-context dd').map((d) => d.textContent), [REAL_CTX, 'synthetic-consumer-coop', 'synthetic-consumer-domain', H(0x09), '0', '1']);
  eq([f.context.context_id_hex, f.context.institution_label, f.context.domain_label, f.operation.operation_id_hex], [REAL_CTX, 'synthetic-consumer-coop', 'synthetic-consumer-domain', H(0x09)], 'independent literals equal the file');
  eq(qa(page, '#req-context dt').map((d) => d.textContent), ['Context id', 'Institution label (written by this page for the closed label pair)', 'Domain label (written by this page for the closed label pair)', 'Operation id', 'Pool revision before', 'Pool revision after']);
  eq(qa(page, '#req-context p').pop().textContent, 'This page knows exactly one pair of rehearsal labels and shows its own copy of them; a file that carries any other text there is refused. They are not a claim about what kind of institution this is.');
  eq(q(page, '[data-hash="recomputed"]').textContent, REAL_RH);
  eq(q(page, '[data-hash="asserted"]').textContent, REAL_RH);
  eq(q(page, '#req-hash [data-export="domain"]').textContent, REQ_DOMAIN);
  eq(['hash-family', 'layout-status', 'text-limit'].map((k) => q(page, '#req-hash [data-export="' + k + '"]').textContent), [f.provenance.hash_family, f.provenance.layout_status, f.provenance.text_limit]);
  eq(['params-hash', 'commitment', 'effect', 'quantity', 'unit', 'pool', 'policy'].map((k) => q(page, '#req-kernel [data-kernel="' + k + '"]').textContent),
    [REAL_RH, REAL_COMMIT, REAL_EFFECT, '4', 'units', H(0x71), H(0x72)]);
  eq(q(page, '[data-note="effect-unchecked"]').textContent, S.effectNote);
  eq(q(page, '#req-kernel h3').textContent, S.kernelHeading, 'F7: the heading no longer says the kernel RECORD carries the effect commitment');
  eq(q(page, '#req-kernel p.muted').textContent, S.kernelLead);
  ok(/opaque value/.test(S.kernelLead) && /not by the kernel/.test(S.kernelLead), 'F7: says the kernel does not know the hash is a requirement hash');
  // F8: run mode, generator and declared base are shown, as written in the file, in a block of their own
  eq(['run-mode', 'generator', 'declared-base'].map((k) => q(page, '#req-provenance [data-export="' + k + '"]').textContent), [f.provenance.run_mode, f.provenance.generator, f.provenance.declared_base], 'F8: provenance fields shown');
  eq(qa(page, '#req-provenance dt').map((d) => d.textContent), ['Run mode', 'Generator', 'Declared base']);
  eq(f.provenance.run_mode, 'local rehearsal; test-held synthetic keys', 'independent literal');
  eq(q(page, '#req-provenance').getAttribute('aria-labelledby'), 'req-provenance-h');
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
  ok(S.agreeMeaning.startsWith('AGREE means only that the displayed bytes hash to the value the file says the kernel record carries.'));
  eq(q(page, '[data-note="no-person"]').textContent, S.noPerson);
  eq(q(page, '[data-overall]').getAttribute('data-overall'), 'AGREE');
  eq(q(page, '[data-overall]').textContent, '✓ All 6 comparisons AGREE.');
  eq(qa(page, '[data-check]').map((li) => li.children[0].textContent), [
    'Recomputed hash against the request parameters hash the file says the kernel record carries',
    'Recomputed hash against the hash the file says its producer computed',
    'Quantity decoded from the bytes against the quantity the file says the kernel record carries',
    'Unit decoded from the bytes against the unit the file says the kernel record carries',
    'Pool id decoded from the bytes against the pool id the file says the kernel record carries',
    'Request commitment recomputed by this page from the fields in this file, against the request commitment the file says the kernel record carries']);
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
    eq(qa(li, 'dt').map((d) => d.textContent), ['Scenario', 'Result', 'Detail code', 'What the code means (written by this page)', 'Recorded text, shown as written, not interpreted by this page', 'Recorded state changed']);
    const reading = q(li, '[data-derived="outcome-reading"]');
    ok(reading && reading.textContent === OLABEL[o.detail_code], 'the reading of ' + o.detail_code + ' is the page-authored sentence, got ' + (reading && reading.textContent));
    ok(!reading.hasAttribute('data-export') && q(li, '[data-export="outcome-message"]') !== reading, 'the reading and the recorded text are different nodes');
  });
  eq(q(page, '#req-outcomes p.muted').textContent, "Each entry shows the scenario name, its result class and its detail code as recorded in the file, a reading of that code written by this page, and the message text the file recorded. Before an entry is shown, this page checks that its code, scenario and message fit a closed list and agree with the other values in the file. A holder is the rehearsal's party that displays a requirement before signing.");
});

test('surface: limits are PAGE-AUTHORED catalog sentences keyed by the validated limit ids (never the file\'s own strings), plus this page\'s own fixed dishonest-holder reminder', async () => {
  const page = await open();
  const f = pristine();
  eq(qa(page, '#req-limits [data-limit-id]').map((l) => l.textContent), LIMIT_PAGE, 'the page\'s own sentences (independent literals), in order');
  eq(f.limits, REAL_LIMITS, 'the file\'s strings are different literals');
  REAL_LIMITS.forEach((l, i) => { ok(LIMIT_PAGE[i] !== l && page.byId('req-limits').textContent.indexOf(l) === -1, 'the file\'s string ' + i + ' is not shown'); });
  eq(qa(page, '#req-limits [data-limit-id]').map((l) => l.getAttribute('data-limit-id')), ['no_person', 'holder_not_defended', 'hash_not_comprehension', 'no_custody_receipt', 'ascii_not_solved'], 'keyed by the closed ids');
  eq(mod().LIMIT_IDS, ['no_person', 'holder_not_defended', 'hash_not_comprehension', 'no_custody_receipt', 'ascii_not_solved']);
  eq(qa(page, '#req-limits [data-export]').length, 0, 'no limit node is marked as file-verbatim any more');
  eq(f.limits, REAL_LIMITS, 'the literals are the file\'s limits');
  eq(q(page, '[data-note="holder-limit"]').textContent, S.holder);
  eq(q(page, '[data-note="no-person-limits"]').textContent, S.noPerson);
  eq(f.limits[1], 'LIMIT-NOT-DEFENDED (t_ia_09): a holder that does not run the holder rule can sign what its user was not shown, and the kernel accepts what was signed', 'the export carries the dishonest-holder limit, shown verbatim');
  ok(/Not defended/.test(qa(page, '#req-limits [data-limit-id]')[1].textContent) && /kernel takes what was signed/.test(qa(page, '#req-limits [data-limit-id]')[1].textContent), 'the dishonest-holder limit is shown as the second limit');
  ok(/LIMIT-NOT-DEFENDED/.test(f.limits[1]) && /no person saw, understood or approved anything/.test(f.limits[0]), 'the file\'s own first two limits are the no-person and dishonest-holder limits');
  ok(S.holder !== f.limits[1] && !/^LIMIT/.test(S.holder), 'the page\'s own reminder is a different text from the file\'s limit');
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

test('surface: number scan - the only digits in page chrome are the comparison count (6), the byte length (186) and the algorithm name (256); the explanation carries 4 and the 8-hex prefix', async () => {
  const page = await open();
  const chrome = chromeText(page.byId('requirement-section'));
  const runs = chrome.match(/\d+/g) || [];
  eq(runs.filter((r, i, a) => a.indexOf(r) === i).sort(), [String(REAL_BYTES.length / 2), '256', '6'].sort(), 'digit runs in chrome (256 is the name SHA-256): ' + JSON.stringify(runs));
  eq(runs.filter((r) => r === '6').length >= 1 && runs.indexOf('122') === -1, true, 'the old vector length 122 is nowhere');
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
  ok(left !== right && right === REAL_RH && /^[0-9a-f]{64}$/.test(left), 'both values shown');
  eq(q(page, '[data-overall]').getAttribute('data-overall'), 'DISAGREE');
  eq(q(page, '[data-overall]').textContent, '✗ At least one of the 6 comparisons DISAGREES.');
  // withheld: no decoded requirement, no explanation, no outcomes, no bytes
  eq(qa(page, '#req-canonical, #req-explanation, #req-outcomes, [data-canonical], [data-explanation], [data-bytes-hex], #requirement-section details').length, 0, 'nothing of the requirement is shown');
  ok(secText(page).indexOf(REAL_TITLE) === -1 && secText(page).indexOf('Hold 4 units') === -1 && secText(page).indexOf('pantry') === -1 && secText(page).indexOf('reserve-capacity') === -1 && secText(page).indexOf('reservation-accepted') === -1, 'no committed text and no outcome anywhere on the page');
  // limits, the AGREE meaning and the synthetic note stay
  eq(qa(page, '#req-limits [data-limit-id]').length, 5);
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
  eq(q(page, '[data-hash="recomputed"]').textContent, REAL_RH, 'hash data untouched');
  const limitLines = qa(page, '#req-limits [data-limit-id]');
  eq(limitLines.length, 5);
  limitLines.forEach((l) => ok(/^⟦.*⟧$/.test(l.textContent), 'a limit sentence is chrome and is flipped: ' + l.textContent.slice(0, 30)));
  const labelRows = qa(page, '#req-context [data-label-id]');
  eq(labelRows.length, 2);
  labelRows.forEach((l) => ok(/^⟦.*⟧$/.test(l.textContent) && l.textContent.indexOf('synthetic-consumer') === -1, 'a context label is catalog chrome and is flipped, so it was not taken from the file: ' + l.textContent));
  eq(q(page, '[data-canonical="title"]').textContent, REAL_TITLE, 'decoded text is data');
  eq(q(page, '[data-canonical="description"]').textContent, REAL_DESC, 'decoded description is data');
  eq(qa(page, '[data-export="outcome-message"]').map((x) => x.textContent), REAL_OUTCOMES.map((o) => o[3]), 'outcome messages are data, not translated');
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
  literal.filter((k) => /\.$/.test(k)).forEach((k) => ok(['requirement.expl.', 'requirement.okind.', 'requirement.check.', 'requirement.refuse.', 'requirement.olabel.', 'requirement.limit.', 'requirement.ctxlabel.'].indexOf(k) !== -1, 'unexpected key prefix ' + k));
  fixedKeys.forEach((k) => ok(typeof en[k] === 'string', 'missing key ' + k));
  ['reserve-capacity', 'release-capacity'].forEach((k) => ok(en['requirement.expl.' + k], 'expl ' + k));
  mod().OUTCOME_KINDS.forEach((k) => ok(en['requirement.okind.' + k], 'okind ' + k));
  mod().CHECK_IDS.forEach((k) => ok(en['requirement.check.' + k], 'check ' + k));
  eq(Object.keys(en).filter((k) => /^requirement\.olabel\./.test(k)).length, Object.keys(OLABEL).length, 'one reading per detail code, none unused');
  eq(mod().LIMIT_IDS.map((id) => en['requirement.limit.' + id]), LIMIT_PAGE, 'one catalog sentence per limit id, in order');
  eq(Object.keys(en).filter((k) => /^requirement\.limit\./.test(k)).length, 5, 'no unused limit sentence');
  Object.keys(OLABEL).forEach((c) => ok(Object.keys(en).some((k) => /^requirement\.olabel\./.test(k) && en[k] === OLABEL[c]), 'catalog has the reading of ' + c));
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
// H. The REAL export: outcomes, the accepted state change, the decoded kind
// ---------------------------------------------------------------------------
const outcomeLi = (page, name) => qa(page, '[data-outcome]').filter((li) => q(li, '[data-export="outcome-name"]').textContent === name);
const KERNEL_WORD = 'Refused by the kernel', HOLDER_WORD = 'Refused by the holder', ACCEPT_WORD = 'Went through at the kernel';
const byKind = (k) => REAL_OUTCOMES.filter((o) => o[1] === k);

test('real export: 19 outcomes, 1 accepted / 12 refused by the kernel / 6 refused by the holder, exactly as the independent table; only the accepted one changed state', async () => {
  const f = pristine();
  eq(REAL_OUTCOMES.length, 19);
  eq([byKind('accepted').length, byKind('refused_by_kernel').length, byKind('refused_by_holder').length], [1, 12, 6], 'the table itself');
  eq(f.outcomes.map((o) => [o.name, o.kind, o.detail_code, o.message]), REAL_OUTCOMES, 'the file equals the independent table, in order');
  eq(f.outcomes.map((o) => o.state_changed), REAL_OUTCOMES.map((o, i) => i === 0), 'state_changed is true for the first (accepted) outcome only');
  eq(new Set(f.outcomes.map((o) => o.name)).size, 19, 'distinct scenario names');
  const page = await open();
  const li = qa(page, '[data-outcome]');
  eq(li.length, 19);
  eq(['accepted', 'refused_by_kernel', 'refused_by_holder'].map((k) => li.filter((x) => x.getAttribute('data-kind') === k).length), [1, 12, 6], 'counted on the page, by kind attribute');
  eq(li.map((x) => x.getAttribute('data-outcome')), REAL_OUTCOMES.map((o, i) => String(i + 1)), 'numbered in order');
  li.forEach((x, i) => eq([q(x, '[data-export="outcome-name"]').textContent, x.getAttribute('data-kind'), q(x, '[data-export="outcome-detail"]').textContent, q(x, '[data-export="outcome-message"]').textContent],
    REAL_OUTCOMES[i], 'outcome ' + (i + 1)));
  eq(li.map((x) => x.getAttribute('data-state-changed')), REAL_OUTCOMES.map((o, i) => (i === 0 ? 'yes' : 'no')));
  eq(qa(page, '[data-export="outcome-changed"]').map((x) => x.textContent), REAL_OUTCOMES.map((o, i) => (i === 0 ? 'Yes' : 'No, nothing changed')));
});

test('real export: the accepted outcome - its state change, and the pool revision step 0 -> 1 agree across the message, the operation block and the decoded bytes', async () => {
  const f = pristine(), a = f.outcomes[0];
  eq([a.name, a.kind, a.detail_code, a.state_changed], ['reservation-accepted', 'accepted', 'Committed', true]);
  eq(a.message, 'reservation committed: quantity 4 units from pool revision 0 to 1');
  const m = /^reservation committed: quantity (\d+) (\w+) from pool revision (\d+) to (\d+)$/.exec(a.message);
  ok(m, 'the message has the closed shape');
  const d = dec(Buffer.from(f.requirement.bytes_hex, 'hex')).value;
  eq([m[1], m[2], Number(m[3]), Number(m[4])], [d.quantityText, d.unit, f.operation.pool_revision_before, f.operation.pool_revision_after], 'message = decoded bytes + the operation block');
  eq([f.operation.pool_revision_before, f.operation.pool_revision_after], [0, 1]);
  // the refusals that follow the commit are against the moved pool revision: expected before/future, actual = the new revision
  const moved = /expected (\d+), actual (\d+)/.exec(f.outcomes[1].message), future = /expected (\d+), actual (\d+)/.exec(f.outcomes[2].message);
  eq([Number(moved[1]), Number(moved[2])], [f.operation.pool_revision_before, f.operation.pool_revision_after], 'stale (moved): expected the old revision, actual the new one');
  eq([Number(future[1]) > f.operation.pool_revision_after, Number(future[2])], [true, f.operation.pool_revision_after], 'stale (future): expected beyond the revision, actual the new one');
  const page = await open();
  const li = outcomeLi(page, 'reservation-accepted');
  eq(li.length, 1);
  eq(li[0].getAttribute('data-kind'), 'accepted');
  ok(q(li[0], '[data-outcome-kind]').textContent.indexOf(ACCEPT_WORD) !== -1, 'result by word');
  eq(q(li[0], '[data-outcome-kind] code').textContent, 'accepted', 'and by code');
  ok(/^\u25cf /.test(q(li[0], '[data-outcome-kind]').textContent), 'the accepted outcome carries its own glyph, different from the refusals\'');
  eq(q(li[0], '[data-export="outcome-changed"]').textContent, 'Yes');
  eq(q(li[0], '[data-export="outcome-message"]').textContent, a.message);
  eq(qa(page, '#req-context dd').slice(-2).map((x) => x.textContent), ['0', '1'], 'pool revision before / after on the page');
  // negative controls on the same facts: the rule that ties the revision step to the accepted record
  only('operation', mutated((x) => { x.operation.pool_revision_after = 2; }), ['operation_revision']);
  only('outcomes', mutated((x) => { x.outcomes[0].state_changed = false; }), ['outcomes_inconsistent'], /accepted but state_changed is false/);
  // the accepted outcome's message is verbatim data: the page does not recompute it from the operation block
  eq(codes(mod().evaluate(mutated((x) => { x.outcomes[0].message = 'reservation committed: quantity 9 units from pool revision 3 to 4'; }), REAL_RH, REAL_COMMIT)), [], 'a different message is shown as written (not judged by the page)');
});

test('real export: all 12 kernel refusals surface by name, with the result class by WORD and by CODE, the full detail path, the exact message and no state change', async () => {
  const page = await open();
  const rows = byKind('refused_by_kernel');
  eq(rows.map((o) => o[0]), ['kernel-stale-pool-revision-moved', 'kernel-stale-pool-revision-future', 'kernel-replayed-operation', 'kernel-substituted-quantity', 'kernel-substituted-requirement-hash', 'kernel-substituted-operation-id', 'kernel-substituted-request-context', 'kernel-act-names-other-context', 'kernel-vote-for-other-effect', 'kernel-subject-matter-not-bound-to-effect', 'kernel-unenrolled-key', 'kernel-key-without-sign-grant']);
  eq(rows.map((o) => o[2]), ['StalePool', 'StalePool', 'Authorization/Replayed', 'InvalidInput', 'InvalidInput', 'InvalidInput', 'InvalidInput', 'Authorization/Log/RuleRefused/ActNotBound', 'Authorization/Log/RuleRefused/ActNotBound', 'Authorization/Log/SubjectMatterNotBoundToEffect',
    'Authorization/Log/Vote/VoteRefused/Act/Refused/DeviceNotAuthorized', 'Authorization/Log/Vote/VoteRefused/Act/Refused/CapabilityNotGranted/Sign'], 'the detail codes (variant paths), independent of the file');
  rows.forEach(([name, kind, detail, message]) => {
    const li = outcomeLi(page, name);
    eq(li.length, 1, name + ': exactly one entry');
    eq(li[0].getAttribute('data-kind'), 'refused_by_kernel', name);
    const res = q(li[0], '[data-outcome-kind]');
    ok(res.textContent.indexOf(KERNEL_WORD) !== -1 && res.textContent.indexOf(HOLDER_WORD) === -1 && res.textContent.indexOf(ACCEPT_WORD) === -1, name + ': result by word: ' + res.textContent);
    eq(q(res, 'code').textContent, 'refused_by_kernel', name + ': result by code');
    ok(/^\u26a0 /.test(res.textContent), name + ': a refusal carries the warning glyph as well as the word (not colour alone)');
    eq(q(li[0], '[data-export="outcome-detail"]').textContent, detail, name + ': detail path shown unabridged');
    ok(/^[A-Z][A-Za-z]*(\/[A-Z][A-Za-z]*)*$/.test(detail), name + ': detail is a CamelCase variant path');
    eq(q(li[0], '[data-export="outcome-message"]').textContent, message, name + ': message verbatim');
    eq(q(li[0], '[data-export="outcome-changed"]').textContent, 'No, nothing changed', name + ': no state change');
  });
  eq(rows.map((o, i) => (o[2].indexOf('/') !== -1 ? i : -1)).filter((i) => i >= 0), [2, 7, 8, 9, 10, 11], 'six of the twelve kernel codes are multi-level paths');
});

test('real export: all 6 holder refusals surface by name, by WORD and by CODE; the hashes and numbers in their messages agree with the requirement', async () => {
  const page = await open();
  const rows = byKind('refused_by_holder');
  eq(rows.map((o) => [o[0], o[2]]), [['holder-substituted-description', 'RequirementMismatch'], ['holder-substituted-numbers-displayed', 'RequirementMismatch'], ['holder-substituted-numbers-in-request', 'QuantityMismatch'],
    ['holder-wrong-context', 'ContextMismatch'], ['holder-unknown-payload-domain', 'UnknownPayloadDomain'], ['holder-wrong-vote-choice', 'ShownChoiceMismatch']]);
  rows.forEach(([name, kind, detail, message]) => {
    const li = outcomeLi(page, name);
    eq(li.length, 1, name + ': exactly one entry');
    eq(li[0].getAttribute('data-kind'), 'refused_by_holder', name);
    const res = q(li[0], '[data-outcome-kind]');
    ok(res.textContent.indexOf(HOLDER_WORD) !== -1 && res.textContent.indexOf(KERNEL_WORD) === -1 && res.textContent.indexOf(ACCEPT_WORD) === -1, name + ': result by word: ' + res.textContent);
    eq(q(res, 'code').textContent, 'refused_by_holder', name + ': result by code');
    ok(/^\u26a0 /.test(res.textContent), name + ': a refusal carries the warning glyph as well as the word (not colour alone)');
    eq(q(li[0], '[data-export="outcome-detail"]').textContent, detail, name + ': detail');
    ok(detail.indexOf('/') === -1, name + ': a holder code is the outermost variant only');
    eq(q(li[0], '[data-export="outcome-message"]').textContent, message, name + ': message verbatim');
    ok(/^holder refused: /.test(message), name + ': message says who refused');
    eq(q(li[0], '[data-export="outcome-changed"]').textContent, 'No, nothing changed', name + ': no state change');
  });
  // derived facts in the messages: the substituted requirement hashes differ from the committed one; the committed one is the export's own
  [rows[0][3], rows[1][3]].forEach((msg) => {
    const m = /hashes to ([0-9a-f]{64}) but the request commits to ([0-9a-f]{64})$/.exec(msg);
    ok(m, 'message shape');
    eq(m[2], REAL_RH, 'the request commits to the real requirement hash');
    ok(m[1] !== REAL_RH, 'the substituted displayed requirement hashes to something else');
  });
  eq(/the requirement bytes say quantity (\d+) but the request says (\d+)/.exec(rows[2][3]).slice(1), ['4', '19'], 'the bytes say the real quantity; the request was altered');
  // kernel vs holder differ by word AND by code (never by colour or position alone)
  eq(new Set(qa(page, '[data-outcome-kind]').map((x) => x.textContent.replace(/^[^A-Za-z]*/, ''))).size, 3, 'three distinct result classes on the page');
});

test('real export: the page shows reserve-capacity decoded from the bytes; the explanation block is separately labelled and never carries the committed text', async () => {
  const b = Buffer.from(REAL_BYTES, 'hex');
  const kindByHand = b.subarray(3, 3 + b.readUInt16BE(1)).toString('latin1');
  eq(kindByHand, 'reserve-capacity', 'an independent hand parse of the bytes');
  const page = await open();
  const canon = page.byId('req-canonical'), expl = page.byId('req-explanation');
  eq(q(canon, '[data-canonical="kind"]').textContent, 'reserve-capacity');
  ok(qa(expl, '*').every((n) => n.textContent.indexOf('reserve-capacity') === -1), 'the kind code is not repeated in the explanation block');
  eq(q(expl, '[data-explanation]').textContent, 'In plain words: a request to reserve 4 units from the pool whose id begins 71717171.');
  ok(q(expl, 'h3').textContent !== q(canon, 'h3').textContent, 'different headings (also the accessible names)');
  eq([canon.getAttribute('data-provenance'), expl.getAttribute('data-provenance')], ['canonical', 'explanation']);
  ok(/not part of what was committed/.test(q(expl, 'h3').textContent) && /decoded from the bytes the file says/.test(q(canon, 'h3').textContent), 'labels say which is which');
  eq(qa(expl, '[data-canonical]').length + qa(canon, '[data-explanation]').length, 0, 'no node of one block inside the other');
  // decoded from the bytes, not copied from anywhere else: a consistently re-hashed file whose bytes say release-capacity is shown as release-capacity
  const rel = rebind(mutated((m) => { m.requirement.bytes_hex = enc({ kind: 'release-capacity' }).toString('hex'); }));
  eq(disagreeing(rel), [], 'all six comparisons agree for a consistent forger (the pin is what refuses it)');
  // The semantic layer ALSO refuses it: the holder messages still say "the request commits to <the old hash>". Only a forger who rewrites those
  // messages as well (every value the file carries) gets through to the comparisons, which is what this test needs:
  eq(mod().validateExport(rel).refusals.map((x) => x.code), ['outcome_message_inconsistent', 'outcome_message_inconsistent'], 'a consistent forger who forgot the messages is refused by the semantic layer');
  rel.outcomes.forEach((o) => { o.message = o.message.split(REAL_RH).join(rel.requirement.asserted_rh_hex); });
  eq(mod().validateExport(rel).refusals, [], 'with the messages rewritten too, the file is fully consistent');
  const spoofed = await open(Object.assign(serve(Buffer.from(JSON.stringify(rel, null, 2) + '\n')), { crypto: { subtle: pinSpoofSubtle() } }));
  eq(state(spoofed), 'shown', 'with the pin gate satisfied by a test double the page renders what the bytes say');
  eq(q(spoofed, '[data-canonical="kind"]').textContent, 'release-capacity');
  ok(/release 4 units back to the pool/.test(q(spoofed, '[data-explanation]').textContent) && !/reserve/.test(q(spoofed, '[data-explanation]').textContent), 'the explanation follows the decoded kind');
});

// ---------------------------------------------------------------------------
// I. Mutations of the REAL export: a named refusal, or DISAGREE, and the requirement text is withheld
// ---------------------------------------------------------------------------
const fileOf = (e) => Buffer.from(JSON.stringify(e, null, 2) + '\n', 'latin1');
// A test double that satisfies ONLY the file-hash (pin) gate; every other digest is the real one. It lets a mutated
// but well-formed file reach the comparisons, to prove they catch it even if the pin were somehow defeated.
function pinSpoofSubtle() {
  let i = 0;
  return { digest(alg, data) { const n = i++; return n === 0 ? Promise.resolve(new Uint8Array(Buffer.from(PIN, 'hex')).buffer) : realSubtle().digest(alg, data); } };
}
const flipNibble = (hex, at) => hex.slice(0, at) + ((parseInt(hex[at], 16) ^ 1).toString(16)) + hex.slice(at + 1);
function noRequirementText(page, label) {
  const t = secText(page);
  [REAL_TITLE, 'Hold 4 units', 'pantry', 'reserve-capacity', REAL_BYTES, 'reservation-accepted', 'kernel-stale-pool'].forEach((x) => ok(t.indexOf(x) === -1, label + ': the page shows "' + x.slice(0, 30) + '"'));
  eq(qa(page, '[data-canonical], [data-explanation], [data-bytes-hex], #req-canonical, #req-explanation, #req-outcomes').length, 0, label + ': no requirement, explanation, bytes or outcomes');
}
async function refusedOnPage(e, code, label) {
  const bytes = Buffer.isBuffer(e) ? e : fileOf(e);
  const r = await analyze(bytes);
  eq([r.ok, r.code, r.view], [false, code, undefined], label + ': analyzeBytes refuses by name and returns no view');
  const page = await open(serve(bytes));
  eq([state(page), refusalEl(page).getAttribute('data-refusal-code')], ['refused', code], label + ': page');
  noRequirementText(page, label);
  eq(assertive(page).indexOf('Nothing is shown.'), 0, label + ': assertive');
  return page;
}
async function disagreeOnPage(e, ids, label) {
  const bytes = fileOf(e);
  eq(mod().check(e).refusals, [], label + ': structurally valid, so the comparisons are what catch it');
  eq(disagreeing(e), ids, label + ': module comparisons');
  await refusedOnPage(bytes, 'not_pinned_file', label + ' (real crypto: the pin)');
  const page = await open(Object.assign(serve(bytes), { crypto: { subtle: pinSpoofSubtle() } }));
  eq(state(page), 'disagree', label + ': the comparisons alone withhold it even with the pin gate satisfied');
  eq(qa(page, '[data-result="DISAGREE"]').map((x) => x.getAttribute('data-check')), ids, label + ': page comparisons');
  eq(q(page, '#requirement-withheld').getAttribute('data-refusal-code'), 'binding_mismatch');
  noRequirementText(page, label + ' (disagree)');
  eq(assertive(page), S.announceDisagree);
  return page;
}

test('mutation (real export): one flipped nibble of request_commitment_hex - DISAGREE on the request commitment alone, requirement withheld', async () => {
  for (const at of [0, 31, 63]) {
    const e = mutated((m) => { m.kernel.request_commitment_hex = flipNibble(m.kernel.request_commitment_hex, at); });
    ok(e.kernel.request_commitment_hex !== REAL_COMMIT && e.kernel.request_commitment_hex.length === 64, 'really one nibble different');
    await disagreeOnPage(e, ['request_commitment'], 'commitment nibble ' + at);
  }
});

test('mutation (real export): decoded_request.quantity changed ALONE - DISAGREE on quantity (and the commitment that covers it), requirement withheld', async () => {
  for (const qv of [5, 3, 19]) {
    const e = mutated((m) => { m.kernel.decoded_request.quantity = qv; });
    eq(e.requirement.bytes_hex, REAL_BYTES, 'the bytes are untouched');
    await disagreeOnPage(e, ['quantity', 'request_commitment'], 'quantity ' + qv);
  }
  // a forger who also re-derives the commitment leaves the quantity row as the one that still disagrees
  const e2 = mutated((m) => { m.kernel.decoded_request.quantity = 5; m.kernel.request_commitment_hex = commitOf(m); });
  await disagreeOnPage(e2, ['quantity'], 'quantity, commitment re-derived');
});

test('mutation (real export): a changed length prefix in requirement.bytes_hex - a named requirement_bytes refusal with the exact Rust variant, even when every hash is re-derived', async () => {
  const B = REAL_BYTES;
  eq([B.slice(132, 136), B.slice(192, 196), B.slice(2, 6), B.slice(54, 58)], ['001c', '0058', '0010', '0005'], 'the four length prefixes (title, description, kind, unit) are where the test thinks they are');
  const cases = [
    ['title +1', B.slice(0, 132) + '001d' + B.slice(136), 'ControlChar { field: "title", offset: 28 }'],
    ['title -1', B.slice(0, 132) + '001b' + B.slice(136), 'TextTooLong { field: "description", max: 512 }'],
    ['description +1', B.slice(0, 192) + '0059' + B.slice(196), 'Truncated'],
    ['description -1', B.slice(0, 192) + '0057' + B.slice(196), 'TrailingBytes { extra: 1 }'],
    ['kind +1', B.slice(0, 2) + '0011' + B.slice(6), 'UnknownKind'],
    ['unit +1', B.slice(0, 54) + '0006' + B.slice(58), 'UnknownUnit']
  ];
  for (const [label, hex, detail] of cases) {
    ok(hex.length === B.length && hex !== B, label + ': really changed');
    const e = mutated((m) => { m.requirement.bytes_hex = hex; });
    only('bytes', e, ['requirement_bytes']);
    eq(mod().check(e).refusals[0].detail, detail, label);
    const forged = rebind(mutated((m) => { m.requirement.bytes_hex = hex; }));
    eq(mod().check(forged).refusals.map((x) => [x.code, x.detail]), [['requirement_bytes', detail]], label + ': re-hashing does not rescue it');
    const page = await refusedOnPage(e, 'requirement_bytes', label);
    eq(q(page, '[data-detail]').textContent, detail, label + ': the page names the exact variant');
  }
});

test('mutation (real export): two outcome codes swapped - structurally valid (the structural checks cannot see a swap), so with the real pin the SHA-256 pin refuses it by name (the semantic layer catches it too: see the classification cases); nothing is shown', async () => {
  const swap = (i, j, field) => mutated((m) => { const t = m.outcomes[i][field]; m.outcomes[i][field] = m.outcomes[j][field]; m.outcomes[j][field] = t; });
  const a = swap(1, 8, 'detail_code');
  eq([a.outcomes[1].detail_code, a.outcomes[8].detail_code], ['Authorization/Log/RuleRefused/ActNotBound', 'StalePool'], 'really swapped');
  const b = swap(4, 15, 'detail_code');
  const c = swap(1, 13, 'kind');
  const d = swap(2, 3, 'message');
  for (const [label, e] of [['kernel codes swapped', a], ['kernel/holder codes swapped', b], ['kinds swapped', c], ['messages swapped', d]]) {
    eq(mod().check(e).refusals, [], label + ': every checker passes (the structure rules cannot see a swap)');
    eq(disagreeing(e), [], label + ': and no comparison covers outcomes');
    await refusedOnPage(e, 'not_pinned_file', label);
    // the semantic layer, with the pin swapped, names it: the swap is no longer a pin-only limit
    const sw = await analyzeSwapped(fileOf(e));
    ok(!sw.ok && sw.code !== 'not_pinned_file' && /^outcome_(classification|message_unrecognised)$/.test(sw.code), label + ': swapped pin refuses by semantic name, got ' + sw.code);
  }
  // an outcome that contradicts its own flag is still caught by name, not by the pin
  only('outcomes', mutated((m) => { m.outcomes[1].kind = 'accepted'; }), ['outcomes_inconsistent'], /accepted but state_changed is false/);
});

test('mutation (real export): the accepted outcome set to state_changed=false - a named outcomes_inconsistent refusal; nothing is shown', async () => {
  const e = mutated((m) => { m.outcomes[0].state_changed = false; });
  only('outcomes', e, ['outcomes_inconsistent'], /^outcomes\[0\]: accepted but state_changed is false$/);
  const page = await refusedOnPage(e, 'outcomes_inconsistent', 'accepted unchanged');
  eq(q(page, '[data-detail]').textContent, 'outcomes[0]: accepted but state_changed is false');
  // the mirror image: one refusal claiming a state change
  const e2 = mutated((m) => { m.outcomes[12].state_changed = true; });
  only('outcomes', e2, ['outcomes_inconsistent'], /^outcomes\[12\]: a refusal with state_changed true$/);
  await refusedOnPage(e2, 'outcomes_inconsistent', 'refusal changed state');
});

test('mutation (real export): the limits block deleted - a named missing_key refusal, no limits and no requirement shown; one limit removed is structurally valid: the real pin refuses it and, with the pin satisfied, the semantic layer refuses it by name', async () => {
  const e = mutated((m) => { delete m.limits; });
  only('top', e, ['missing_key'], /^top level: limits$/);
  const page = await refusedOnPage(e, 'missing_key', 'limits deleted');
  eq(qa(page, '[data-limit-id]').length, 0, 'no limit text');
  eq(qa(page, '[data-note="holder-limit"]').length, 0, 'in a refusal there is nothing to read, including the page\'s own reminder');
  only('limits', mutated((m) => { m.limits = []; }), ['bad_field']);
  // removing only the dishonest-holder limit leaves a structurally valid file: the pin refuses it ...
  const d = mutated((m) => { m.limits.splice(1, 1); });
  eq(mod().check(d).refusals, [], 'structurally valid');
  await refusedOnPage(d, 'not_pinned_file', 'dishonest-holder limit removed');
  // ... and the SEMANTIC layer refuses it by name even when the pin gate is satisfied by a test double
  const shown = await open(Object.assign(serve(fileOf(d)), { crypto: { subtle: pinSpoofSubtle() } }));
  eq([state(shown), refusalEl(shown).getAttribute('data-refusal-code')], ['refused', 'limits_missing'], 'refused by name, not shown with four limits');
  eq(q(shown, '[data-detail]').textContent, 'holder_not_defended');
  eq(qa(shown, '[data-limit-id], [data-note="holder-limit"]').length, 0, 'nothing is shown, so no reminder is needed');
});

test('mutation (real export): one flipped nibble in the context id, the operation id, the params hash, the asserted RH, or the description bytes - each DISAGREES exactly where it should, requirement withheld', async () => {
  const cases = [
    ['context id', (m) => { m.context.context_id_hex = flipNibble(m.context.context_id_hex, 5); }, ['request_commitment']],
    ['operation id', (m) => { m.operation.operation_id_hex = flipNibble(m.operation.operation_id_hex, 40); }, ['request_commitment']],
    ['pool id (kernel copy)', (m) => { m.kernel.decoded_request.pool_id_hex = flipNibble(m.kernel.decoded_request.pool_id_hex, 0); }, ['pool', 'request_commitment']],
    ['policy hash', (m) => { m.kernel.decoded_request.policy_hash_hex = flipNibble(m.kernel.decoded_request.policy_hash_hex, 63); }, ['request_commitment']],
    ['params hash', (m) => { m.kernel.request_params_hash_hex = flipNibble(m.kernel.request_params_hash_hex, 7); }, ['rh_vs_kernel', 'request_commitment']],
    ['asserted RH', (m) => { m.requirement.asserted_rh_hex = flipNibble(m.requirement.asserted_rh_hex, 63); }, ['rh_vs_asserted']],
    ['one nibble inside the description bytes (a letter changes)', (m) => { const i = REAL_BYTES.indexOf('486f6c6420'); ok(i > 0, 'found the description'); m.requirement.bytes_hex = flipNibble(m.requirement.bytes_hex, i + 1); }, ['rh_vs_kernel', 'rh_vs_asserted']]
  ];
  for (const [label, fn, ids] of cases) {
    const e = mutated(fn);
    ok(JSON.stringify(e) !== JSON.stringify(pristine()), label + ': really changed');
    await disagreeOnPage(e, ids, label);
  }
  // the changed description byte stays printable ASCII, so the decoder accepts it: the hashes are what catch it
  const d = dec(Buffer.from(mutated((m) => { m.requirement.bytes_hex = flipNibble(m.requirement.bytes_hex, REAL_BYTES.indexOf('486f6c6420') + 1); }).requirement.bytes_hex, 'hex'));
  ok(d.ok && d.value.description !== REAL_DESC, 'a different but well-formed description');
});

test('mutation (real export): the spec vector\'s requirement dropped into the real file, and the real requirement dropped into the vector - both DISAGREE against the other\'s hashes', () => {
  const swapped = mutated((m) => { m.requirement.bytes_hex = PIN_BYTES; });
  eq(disagreeing(swapped), ['rh_vs_kernel', 'rh_vs_asserted'], 'the vector bytes do not hash to the real record');
  const v = specVector(); v.requirement.bytes_hex = REAL_BYTES;
  const r = mod().evaluate(v, rhOfHex(REAL_BYTES), commitOf(v));
  eq(r.view.checks.filter((c) => c.result === 'DISAGREE').map((c) => c.id), ['rh_vs_kernel', 'rh_vs_asserted'], 'the real bytes do not hash to the vector record');
});

// ---------------------------------------------------------------------------
// J. The strict scan and the SEMANTIC layer (validateExport), judged independently of the pin
//   Three levels for every refusal class, none of which needs the real pin to be satisfied:
//   (1) the pure validator on the parsed export, (2) the pure validator on the bytes,
//   (3) analyzeBytes in a SCRATCH COPY of the module whose pin literal is the SHA-256 of the mutated bytes
//       (a test-only seam: the served module has no such parameter, see the reachability test),
//   and (4) the rendered page, with only the file-hash gate satisfied by a test double.
// ---------------------------------------------------------------------------
const MODULE_SRC = () => fs.readFileSync(path.join(MS, 'requirement-evidence.js'), 'utf8');
const PIN_LITERAL = 'var PINNED_SHA256 = "' + PIN + '";';
// A scratch copy of the module whose ONLY difference is the pin literal (asserted below).
function swappedModule(bytes) {
  const src = MODULE_SRC();
  ok(src.split(PIN_LITERAL).length === 2, 'the pin literal occurs exactly once in the module');
  const patched = src.replace(PIN_LITERAL, () => 'var PINNED_SHA256 = "' + sha(bytes) + '";');
  ok((patched !== src || sha(bytes) === PIN) && patched.length === src.length, 'same length: only the 64 hex digits changed');
  const m = { exports: {} };
  new Function('module', patched)(m);
  return m.exports;
}
const analyzeSwapped = (buf, subtle) => swappedModule(buf).analyzeBytes(new Uint8Array(buf), subtle === undefined ? realSubtle() : subtle);
const codesOf = (refusals) => refusals.map((x) => x.code).sort();
const ACCEPTED_MSG = 'reservation committed: quantity 4 units from pool revision 0 to 1';
const HOLDER_RH_MSG = (shown, req) => 'holder refused: the displayed requirement hashes to ' + shown + ' but the request commits to ' + req;
const OTHER_HASH = 'cf821891eeb6c81ded95d30a26b98182e41e190c37e40f69a9535a0303b65bec';
const idx = (name) => pristine().outcomes.findIndex((o) => o.name === name);

// [label, mutator, expected refusal codes (sorted), detail pattern or null]
const SEMANTIC = [
  // ---- outcome set -------------------------------------------------------
  ['no accepted outcome', (m) => { m.outcomes.splice(0, 1); }, ['outcomes_incomplete', 'outcomes_no_accepted'], /1 of 19/],
  ['only the accepted outcome is present (18 of 19 scenarios absent)', (m) => { m.outcomes = [m.outcomes[0]]; }, ['outcomes_incomplete'], /18 of 19/],
  ['the whole holder family is removed (6 of 19 absent)', (m) => { m.outcomes = m.outcomes.filter((o) => !/^holder-/.test(o.name)); }, ['outcomes_incomplete'], /6 of 19/],
  ['a single kernel scenario is removed', (m) => { m.outcomes.splice(idx('kernel-unenrolled-key'), 1); }, ['outcomes_incomplete'], /1 of 19/],
  ['the whole kernel family is removed (12 of 19 absent)', (m) => { m.outcomes = m.outcomes.filter((o) => !/^kernel-/.test(o.name)); }, ['outcomes_incomplete'], /12 of 19/],
  // ---- context labels (free prose in the file is never shown) -------------
  ['institution label is other printable text: "Board APPROVED unanimously"', (m) => { m.context.institution_label = 'Board APPROVED unanimously'; }, ['context_label_changed'], /closed pair/],
  ['institution label carries markup text', (m) => { m.context.institution_label = '<img onerror=x> <script>'; }, ['context_label_changed'], null],
  ['domain label is other printable text', (m) => { m.context.domain_label = 'treasury-vote-passed'; }, ['context_label_changed'], null],
  ['only the case of a label differs', (m) => { m.context.institution_label = 'Synthetic-Consumer-Coop'; }, ['context_label_changed'], null],
  ['the labels are swapped with each other', (m) => { const a = m.context.institution_label; m.context.institution_label = m.context.domain_label; m.context.domain_label = a; }, ['context_label_changed'], null],
  ['two accepted outcomes (a copy)', (m) => { m.outcomes.push(JSON.parse(JSON.stringify(m.outcomes[0]))); }, ['outcome_name_duplicate', 'outcomes_multiple_accepted'], /2 accepted outcomes/],
  ['two accepted outcomes (a second scenario claims it)', (m) => { Object.assign(m.outcomes[1], { kind: 'accepted', detail_code: 'Committed', message: ACCEPTED_MSG, state_changed: true }); }, ['outcome_classification', 'outcome_message_unrecognised', 'outcomes_multiple_accepted'], null],
  ['kind says holder, code says kernel', (m) => { m.outcomes[1].kind = 'refused_by_holder'; }, ['outcome_classification'], /is not a refused_by_holder result/],
  ['kind says kernel, code says holder', (m) => { m.outcomes[idx('holder-wrong-context')].kind = 'refused_by_kernel'; }, ['outcome_classification'], null],
  ['the code does not belong to the scenario', (m) => { m.outcomes[1].detail_code = 'InvalidInput'; }, ['outcome_classification'], /does not belong to detail code InvalidInput/],
  ['a refusal carries the accepted code', (m) => { m.outcomes[2].detail_code = 'Committed'; }, ['outcome_classification', 'outcome_classification'], null],
  ['an unknown detail code', (m) => { m.outcomes[1].detail_code = 'Authorization/Approved'; }, ['outcome_unknown_code'], null],
  ['an unknown scenario name', (m) => { m.outcomes[1].name = 'kernel-approved-by-alice'; }, ['outcome_unknown_name', 'outcomes_incomplete'], null],
  ['a duplicated scenario name', (m) => { m.outcomes[2].name = m.outcomes[1].name; }, ['outcome_message_inconsistent', 'outcome_name_duplicate', 'outcomes_incomplete'], null],
  // ---- messages ----------------------------------------------------------
  ['accepted message: "approved by member Alice"', (m) => { m.outcomes[0].message = 'reservation approved by member Alice'; }, ['outcome_message_unrecognised'], /approved by member/],
  ['accepted message empty', (m) => { m.outcomes[0].message = ''; }, ['outcome_message_unrecognised'], null],
  ['accepted message contradicts the record (quantity 400, revision 7 to 9)', (m) => { m.outcomes[0].message = 'reservation committed: quantity 400 units from pool revision 7 to 9'; }, ['outcome_message_inconsistent'], null],
  ['accepted message: only the quantity differs', (m) => { m.outcomes[0].message = 'reservation committed: quantity 5 units from pool revision 0 to 1'; }, ['outcome_message_inconsistent'], null],
  ['accepted message: the unit is not one of the closed units', (m) => { m.outcomes[0].message = 'reservation committed: quantity 4 bananas from pool revision 0 to 1'; }, ['outcome_message_unrecognised'], null],
  ['accepted message: only the unit differs', (m) => { m.outcomes[0].message = 'reservation committed: quantity 4 hours from pool revision 0 to 1'; }, ['outcome_message_inconsistent'], null],
  ['accepted message: revision step 0 to 2', (m) => { m.outcomes[0].message = 'reservation committed: quantity 4 units from pool revision 0 to 2'; }, ['outcome_message_inconsistent'], null],
  ['accepted message: leading zero in a number', (m) => { m.outcomes[0].message = 'reservation committed: quantity 04 units from pool revision 0 to 1'; }, ['outcome_message_unrecognised'], null],
  ['accepted message: trailing text', (m) => { m.outcomes[0].message = ACCEPTED_MSG + ' (approved)'; }, ['outcome_message_unrecognised'], null],
  ['accepted message: leading space', (m) => { m.outcomes[0].message = ' ' + ACCEPTED_MSG; }, ['outcome_message_unrecognised'], null],
  ['accepted message: only the starting revision differs', (m) => { m.outcomes[0].message = 'reservation committed: quantity 4 units from pool revision 3 to 1'; }, ['outcome_message_inconsistent'], null],
  ['stale-moved message: expected equals actual', (m) => { m.outcomes[1].message = 'stale pool revision: expected 1, actual 1'; }, ['outcome_message_inconsistent'], null],
  ['stale-future message: expected equals actual', (m) => { m.outcomes[2].message = 'stale pool revision: expected 1, actual 1'; }, ['outcome_message_inconsistent'], null],
  ['a fixed-wording kernel message with trailing text', (m) => { m.outcomes[3].message += ' (approved)'; }, ['outcome_message_unrecognised'], null],
  ['a fixed-wording kernel message with a prefix', (m) => { m.outcomes[8].message = 'note: ' + m.outcomes[8].message; }, ['outcome_message_unrecognised'], null],
  ['a fixed-wording holder message with a trailing space', (m) => { m.outcomes[idx('holder-wrong-context')].message += ' '; }, ['outcome_message_unrecognised'], null],
  ['stale message: the pool revision it saw is not the one the export gives', (m) => { m.outcomes[1].message = 'stale pool revision: expected 0, actual 3'; }, ['outcome_message_inconsistent'], null],
  ['stale-moved message: expected is not below actual', (m) => { m.outcomes[1].message = 'stale pool revision: expected 5, actual 1'; }, ['outcome_message_inconsistent'], null],
  ['stale-future message: expected is not above actual', (m) => { m.outcomes[2].message = 'stale pool revision: expected 0, actual 1'; }, ['outcome_message_inconsistent'], null],
  ['a refusal message says "approved"', (m) => { m.outcomes[3].message = 'authorization approved: operation consumed'; }, ['outcome_message_unrecognised'], null],
  ['two refusal messages swapped between scenarios', (m) => { const a = m.outcomes[3].message; m.outcomes[3].message = m.outcomes[8].message; m.outcomes[8].message = a; }, ['outcome_message_unrecognised', 'outcome_message_unrecognised'], null],
  ['holder message: the request hash it names is not the record\'s', (m) => { m.outcomes[idx('holder-substituted-description')].message = HOLDER_RH_MSG(OTHER_HASH, OTHER_HASH.replace(/^c/, 'd')); }, ['outcome_message_inconsistent'], null],
  ['holder message: the shown hash equals the request hash (no mismatch)', (m) => { m.outcomes[idx('holder-substituted-description')].message = HOLDER_RH_MSG(REAL_RH, REAL_RH); }, ['outcome_message_inconsistent'], null],
  ['holder message: an upper-case hash', (m) => { m.outcomes[idx('holder-substituted-description')].message = HOLDER_RH_MSG(OTHER_HASH.toUpperCase(), REAL_RH); }, ['outcome_message_unrecognised'], null],
  ['holder quantity message: the bytes quantity is not the decoded one', (m) => { m.outcomes[idx('holder-substituted-numbers-in-request')].message = 'holder refused: the requirement bytes say quantity 5 but the request says 19'; }, ['outcome_message_inconsistent'], null],
  ['holder quantity message: both numbers equal (no mismatch)', (m) => { m.outcomes[idx('holder-substituted-numbers-in-request')].message = 'holder refused: the requirement bytes say quantity 4 but the request says 4'; }, ['outcome_message_inconsistent'], null],
  ['holder domain message: names the known requirement domain', (m) => { m.outcomes[idx('holder-unknown-payload-domain')].message = 'holder refused: unknown payload domain ' + REQ_DOMAIN; }, ['outcome_message_inconsistent'], null],
  ['holder domain message: a domain outside the closed list', (m) => { m.outcomes[idx('holder-unknown-payload-domain')].message = 'holder refused: unknown payload domain approved.by.all'; }, ['outcome_message_unrecognised'], null],
  ['holder choice message: both choices equal', (m) => { m.outcomes[idx('holder-wrong-vote-choice')].message = "holder refused: displayed vote choice For differs from the act's For"; }, ['outcome_message_inconsistent'], null],
  ['holder choice message: a choice outside the closed list', (m) => { m.outcomes[idx('holder-wrong-vote-choice')].message = "holder refused: displayed vote choice Maybe differs from the act's For"; }, ['outcome_message_unrecognised'], null],
  ['a kernel scenario carries the other InvalidInput wording', (m) => { m.outcomes[idx('kernel-substituted-quantity')].message = m.outcomes[idx('kernel-substituted-operation-id')].message; }, ['outcome_message_unrecognised'], null],
  // ---- effect commitment (shape only: see the LIMIT test) ----------------
  ['effect commitment all zero', (m) => { m.kernel.effect_commitment_hex = '0'.repeat(64); }, ['effect_commitment_invalid'], /all zero/],
  ['effect commitment one repeated byte', (m) => { m.kernel.effect_commitment_hex = 'ab'.repeat(32); }, ['effect_commitment_invalid'], /one repeated byte/],
  ['effect commitment equals the request commitment', (m) => { m.kernel.effect_commitment_hex = m.kernel.request_commitment_hex; }, ['effect_commitment_invalid'], /request commitment/],
  ['effect commitment equals the requirement hash', (m) => { m.kernel.effect_commitment_hex = m.requirement.asserted_rh_hex; }, ['effect_commitment_invalid'], /asserted requirement hash|request parameters hash/],
  ['effect commitment equals the context id', (m) => { m.kernel.effect_commitment_hex = m.context.context_id_hex; }, ['effect_commitment_invalid'], /context id/],
  ['effect commitment equals the pool id', (m) => { m.kernel.effect_commitment_hex = m.kernel.decoded_request.pool_id_hex; }, ['effect_commitment_invalid'], null],
  // ---- provenance --------------------------------------------------------
  ['provenance: a different run mode', (m) => { m.provenance.run_mode = 'live run on the real kernel; approved'; }, ['provenance_changed'], /provenance\.run_mode/],
  ['provenance: a different generator', (m) => { m.provenance.generator = 'somewhere/else.rs'; }, ['provenance_changed'], /provenance\.generator/],
  ['provenance: a different hash family text', (m) => { m.provenance.hash_family = 'BLAKE3'; }, ['provenance_changed'], null],
  ['provenance: a different layout status', (m) => { m.provenance.layout_status = 'normative'; }, ['provenance_changed'], null],
  ['provenance: a different text limit', (m) => { m.provenance.text_limit = 'solved'; }, ['provenance_changed'], null],
  // ---- limits ------------------------------------------------------------
  ['limits: the dishonest-holder limit removed', (m) => { m.limits.splice(1, 1); }, ['limits_missing'], /^holder_not_defended$/],
  ['limits: the no-person limit removed', (m) => { m.limits.splice(0, 1); }, ['limits_missing'], /^no_person$/],
  ['limits: replaced by an approval claim', (m) => { m.limits = ['all members approved this requirement']; }, ['limits_changed', 'limits_missing', 'limits_missing', 'limits_missing', 'limits_missing', 'limits_missing'], null],
  ['limits: one limit reworded', (m) => { m.limits[0] = 'a person approved this'; }, ['limits_changed', 'limits_missing'], null],
  ['limits: one limit with a trailing space', (m) => { m.limits[2] += ' '; }, ['limits_changed', 'limits_missing'], null],
  ['limits: one limit repeated, another missing', (m) => { m.limits[4] = m.limits[0]; }, ['limits_changed', 'limits_missing'], /^ascii_not_solved$|repeats/],
  ['limits: an extra, sixth limitation', (m) => { m.limits.push('this export is complete'); }, ['limits_changed'], null],
  ['limits: out of order', (m) => { const t = m.limits[0]; m.limits[0] = m.limits[1]; m.limits[1] = t; }, ['limits_changed'], /out of order/]
];

function bytesOf(e) { return fileOf(e); }

test('semantic layer: every refusal class is refused by NAME by the pure validator, on the parsed export AND on the bytes, whatever the pin', () => {
  eq(mod().validateExport(pristine()).refusals, [], 'control: the pristine export passes');
  eq(mod().validateExport(BYTES()).refusals, [], 'control: the pristine bytes pass');
  ok(SEMANTIC.length >= 50, 'cases: ' + SEMANTIC.length);
  SEMANTIC.forEach(([label, fn, want, detailRe]) => {
    const e = mutated(fn);
    ok(JSON.stringify(e) !== JSON.stringify(pristine()), label + ': really changed');
    eq(mod().check(e).refusals, [], label + ': structurally valid (so only the semantic layer can refuse it)');
    const r = mod().validateExport(e);
    eq(codesOf(r.refusals), want, label + ': parsed export');
    ok(r.ok === false, label + ': ok is false');
    if (detailRe) { ok(r.refusals.some((x) => detailRe.test(x.detail)), label + ': detail ' + JSON.stringify(r.refusals.map((x) => x.detail)) + ' !~ ' + detailRe); }
    const b = mod().validateExport(new Uint8Array(bytesOf(e)));
    eq(codesOf(b.refusals), want, label + ': the same refusals from the bytes');
    eq(codesOf(mod().validateExport(Buffer.from(bytesOf(e)).buffer.slice(0)).refusals).length > 0, true, label + ': an ArrayBuffer is accepted too');
  });
});

test('semantic layer: with the pin SWAPPED (a scratch copy whose pin is the mutated bytes\' hash) every class is still refused by its semantic name, not as a hash mismatch', async () => {
  // control 1: the swapped module accepts the pristine bytes (its pin = their hash) and the real module accepts them
  const c = await analyzeSwapped(BYTES());
  ok(c.ok && c.view.overall === 'AGREE', 'control: pristine bytes AGREE in the swapped module');
  for (const [label, fn, want] of SEMANTIC) {
    const buf = bytesOf(mutated(fn));
    // the real module: refused by the pin, exactly because the bytes differ
    const real = await analyze(buf);
    eq([real.ok, real.code], [false, 'not_pinned_file'], label + ': real pin');
    // the swapped module: the pin gate PASSES (proved by the next assertion), the semantic layer refuses
    const r = await analyzeSwapped(buf);
    eq(r.ok, false, label + ': swapped pin refuses');
    ok(r.code !== 'not_pinned_file', label + ': NOT refused for the hash (code ' + r.code + ')');
    eq(codesOf(r.refusals), want, label + ': swapped-pin refusals');
    eq(r.view, undefined, label + ': no view, so nothing renders');
  }
});

test('semantic layer: the same classes on the PAGE (file-hash gate satisfied by a test double): refused by name, nothing from the file shown', async () => {
  for (const [label, fn, want] of SEMANTIC) {
    const bytes = bytesOf(mutated(fn));
    const page = await open(Object.assign(serve(bytes), { crypto: { subtle: pinSpoofSubtle() } }));
    eq(state(page), 'refused', label + ': state');
    const code = refusalEl(page).getAttribute('data-refusal-code');
    ok(want.indexOf(code) !== -1, label + ': code ' + code + ' in ' + JSON.stringify(want));
    eq(code, codesOf(mod().validateExport(JSON.parse(bytes.toString('latin1'))).refusals).length ? mod().validateExport(JSON.parse(bytes.toString('latin1'))).refusals[0].code : '?', label + ': the first refusal is the one shown');
    noRequirementText(page, label);
    eq(qa(page, '[data-limit-id], [data-derived], [data-export="outcome-message"]').length, 0, label + ': no outcome reading, recorded text or limit shown');
    eq(assertive(page).indexOf('Nothing is shown.'), 0, label + ': assertive');
    eq(refusalEl(page).textContent, '\u26a0 ' + page.window.ICNI18n.MESSAGES.en['requirement.refuse.' + code], label + ': the exact catalog reason');
  }
  const covered = new Set(); SEMANTIC.forEach((c) => c[2].forEach((x) => covered.add(x)));
  ['provenance_changed', 'outcomes_no_accepted', 'outcomes_multiple_accepted', 'outcome_name_duplicate', 'outcome_unknown_name', 'outcome_unknown_code', 'outcome_classification', 'outcome_message_unrecognised', 'outcome_message_inconsistent', 'effect_commitment_invalid', 'limits_missing', 'limits_changed', 'outcomes_incomplete', 'context_label_changed']
    .forEach((c) => ok(covered.has(c), 'a semantic case reaches ' + c));
});

test('semantic layer: a structural defect is reported as such and hides the semantic refusals (one report, not a cascade); a clean structure then reports EVERY semantic one', () => {
  const both = mutated((m) => { m.extra = 1; m.outcomes.splice(0, 1); });
  eq(codesOf(mod().validateExport(both).refusals), ['unexpected_key'], 'structure first');
  const many = mutated((m) => { m.outcomes.splice(0, 1); m.kernel.effect_commitment_hex = '0'.repeat(64); m.limits.splice(1, 1); m.provenance.run_mode = 'x'; });
  eq(codesOf(mod().validateExport(many).refusals), ['effect_commitment_invalid', 'limits_missing', 'outcomes_incomplete', 'outcomes_no_accepted', 'provenance_changed'], 'every semantic refusal at once');
});

test('semantic layer: validateExport is pure and independent of the pin and of hashing (no crypto, no state, same answer twice)', () => {
  const src = MODULE_SRC();
  const body = src.slice(src.indexOf('function validateExport'), src.indexOf('// evaluate(exp, rhHex, commitHex)'));
  ok(body.length > 200 && !/PINNED_SHA256|subtle|digest|crypto|Promise|fetch|document|window/.test(body), 'validateExport names no pin, digest, crypto, promise, network or DOM');
  const sem = src.slice(src.indexOf('// The SEMANTIC layer'), src.indexOf('// evaluate(exp, rhHex, commitHex)'));
  ok(sem.length > 3000 && !/PINNED_SHA256|subtle|digest|crypto|Promise|fetch|document|window/.test(sem), 'nor does any semantic checker');
  const e = mutated((m) => { m.limits.splice(1, 1); });
  eq(mod().validateExport(e).refusals, mod().validateExport(e).refusals, 'deterministic');
  const frozen = JSON.parse(JSON.stringify(e)); mod().validateExport(e); eq(e, frozen, 'does not modify its input');
  eq(mod().validateExport.length, 1, 'one parameter: nothing else can be passed in');
  // the spec vector (placeholder outcomes) is refused by the semantic layer too, not only by the pin and the guard
  const spec = mod().validateExport(specVector());
  ok(!spec.ok && spec.refusals.some((x) => x.code === 'outcome_unknown_name'), 'spec-vector.json: ' + JSON.stringify(codesOf(spec.refusals)));
});

test('semantic layer: every semantic checker is separately exposed and each refusal class is produced by exactly ONE checker', () => {
  const owner = {
    provenance_changed: 'checkProvenanceClosed', outcomes_no_accepted: 'checkOutcomeCatalog', outcomes_multiple_accepted: 'checkOutcomeCatalog', outcomes_incomplete: 'checkOutcomeCatalog', context_label_changed: 'checkContextLabels',
    outcome_name_duplicate: 'checkOutcomeCatalog', outcome_unknown_name: 'checkOutcomeCatalog', outcome_unknown_code: 'checkOutcomeCatalog', outcome_classification: 'checkOutcomeCatalog',
    outcome_message_unrecognised: 'checkOutcomeMessages', outcome_message_inconsistent: 'checkOutcomeMessages', effect_commitment_invalid: 'checkEffectCommitment',
    limits_missing: 'checkLimitsClosed', limits_changed: 'checkLimitsClosed'
  };
  const run = (name, e) => name === 'checkOutcomeMessages' ? mod()[name](e, mod().check(e).decoded) : mod()[name](e);
  SEMANTIC.forEach(([label, fn, want]) => {
    const e = mutated(fn);
    Object.keys(owner).forEach((code) => {
      const got = run(owner[code], e).map((x) => x.code);
      ok(got.filter((c) => c !== code).every((c) => owner[c] === owner[code]), label + ': ' + owner[code] + ' reports foreign codes ' + JSON.stringify(got));
    });
    const union = []; Object.keys(owner).filter((c, i, a) => a.indexOf(c) === i).forEach(() => {});
    ['checkProvenanceClosed', 'checkOutcomeCatalog', 'checkOutcomeMessages', 'checkEffectCommitment', 'checkLimitsClosed', 'checkContextLabels'].forEach((n) => run(n, e).forEach((x) => union.push(x.code)));
    eq(union.sort(), want, label + ': the six checkers together report the same set as validateExport');
  });
  eq(Object.keys(owner).sort(), mod().REFUSAL_CODES.filter((c) => /^(provenance_changed|outcomes_|outcome_|effect_commitment_invalid|limits_|context_label_changed)/.test(c) && c !== 'outcomes_inconsistent').sort(), 'every semantic code has an owner in this table');
});

// The fixture's context, operation, pool and policy ids are single repeated bytes, so "one repeated byte" pre-empts the
// equality entries there. These tests give every id a DISTINCT non-repeating value (through the pure entry) so each
// "effect commitment equals X" entry is exercised on its own, with the exact name in the detail.
test('semantic layer: the effect commitment may equal NONE of the other 32-byte values in the file - each one separately, with non-repeating ids', () => {
  const dh = (tag) => crypto.createHash('sha256').update('s47-distinct-' + tag).digest('hex');
  const distinct = (m) => {
    m.context.context_id_hex = dh('context'); m.operation.operation_id_hex = dh('operation');
    m.kernel.decoded_request.pool_id_hex = dh('pool'); m.kernel.decoded_request.policy_hash_hex = dh('policy');
    m.kernel.effect_commitment_hex = dh('effect');
    m.requirement.asserted_rh_hex = dh('asserted-rh');          // differs from the params hash, so the two are separate entries
  };
  const base = mutated(distinct);
  eq(codesOf(mod().validateExport(base).refusals), [], 'distinct non-repeating ids are accepted by the semantic layer (the same export refuses nothing)');
  const cases = [
    ['request commitment', (m) => m.kernel.request_commitment_hex],
    ['request parameters hash', (m) => m.kernel.request_params_hash_hex],
    ['asserted requirement hash', (m) => m.requirement.asserted_rh_hex],
    ['context id', (m) => m.context.context_id_hex],
    ['operation id', (m) => m.operation.operation_id_hex],
    ['pool id', (m) => m.kernel.decoded_request.pool_id_hex],
    ['policy hash', (m) => m.kernel.decoded_request.policy_hash_hex]
  ];
  cases.forEach(([name, get]) => {
    const m = mutated((x) => { distinct(x); x.kernel.effect_commitment_hex = get(x); });
    ok(!/^(..)\1{31}$/.test(m.kernel.effect_commitment_hex), name + ': the value under test is not a repeated byte');
    const r = mod().validateExport(m);
    eq(codesOf(r.refusals), ['effect_commitment_invalid'], name);
    eq(r.refusals[0].detail, 'equal to the ' + name, name + ': named exactly (and only this one)');
    eq(codesOf(mod().validateExport(new Uint8Array(Buffer.from(JSON.stringify(m)))).refusals), ['effect_commitment_invalid'], name + ': from bytes');
  });
  // the params hash and the asserted RH are the same value in the real export: both names are reported
  const both = mutated((x) => { distinct(x); x.requirement.asserted_rh_hex = x.kernel.request_params_hash_hex; x.kernel.effect_commitment_hex = x.kernel.request_params_hash_hex; });
  eq(mod().validateExport(both).refusals.map((x) => x.detail), ['equal to the request parameters hash and the asserted requirement hash'], 'both names when the two values coincide');
});

// W1 (attribution): the page read no kernel, so a sentence that says what a kernel record CARRIES / HOLDS / STORES /
// COMMITS TO / CONTAINS is a claim about file content and must say, in the same sentence, that the file says it.
// A sentence naming "the record that carries its hash" (the earlier heading wording) is covered the same way.
// Rule (sentence level, so "The file says so, and the kernel record carries ..." and "the file says that the kernel record
// carries ..." are both fine): a sentence containing the word "kernel" AND one of carries|carry|holds|hold|stores|stored|
// commits to|contains|contain MUST also contain "the file says" or "the file attributes". Deliberately NOT covered (stated,
// not hidden): sentences without one of those verbs, e.g. "The kernel keeps the request parameters hash as an opaque
// value" (a page-authored contract statement), "The kernel recorded the reservation" (a reading of a recorded code), and
// HTML comments (not shown). A rephrasing outside the verb list is not caught.
const KERNEL_FACT_VERBS = /\b(?:carr(?:y|ies)|holds?|stor(?:es|ed)|commits? to|contains?)\b/i;
function unattributedKernelFacts(text) {
  return String(text).split(/(?<=[.!?:;])\s+/).filter((sent) => (/\bkernel\b/i.test(sent) || /\brecord that carries\b/i.test(sent)) && KERNEL_FACT_VERBS.test(sent) && !/\bthe file (?:says|attributes)\b/i.test(sent));
}
const visibleHtml = (html) => html.replace(/<!--[\s\S]*?-->/g, ' ').replace(/<script[\s\S]*?<\/script>/gi, ' ').replace(/<style[\s\S]*?<\/style>/gi, ' ').replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ');

test('wording: the attribution rule itself - POSITIVE corpus (each must be flagged) and NEGATIVE corpus (each must pass)', () => {
  const MUST_FLAG = [
    'AGREE means only that the displayed bytes hash to the value the kernel record carries.',
    'Compared with the hash a kernel record carries.',
    'This kernel record carries the hash.',
    'Kernel records carry the hash.',
    'The kernel record holds the hash.',
    'The kernel has stored this requirement hash.',
    "The kernel's record carries the hash.",
    'A kernel record commits to these bytes.',
    'The kernel contains the requirement hash.',
    'A requirement checked against the record that carries its hash (synthetic rehearsal)',
    'Something else is true. The kernel record carries the hash.'
  ];
  const MUST_PASS = [
    'AGREE means only that the displayed bytes hash to the value the file says the kernel record carries.',
    'The file says so, and the kernel record carries the hash.',
    'The file says that the kernel record carries the hash.',
    'Values the file attributes to the kernel side, as written in the file',
    'The file attributes to the kernel record a hash that it holds.',
    'The kernel keeps the request parameters hash as an opaque value: it does not itself know that the value is the hash of a readable requirement.',
    'The kernel recorded the reservation, and the pool revision moved forward by one.',
    'Went through at the kernel',
    'This page did not read a kernel; it only compares them.',
    'The comparisons below show which values differ.',
    'The reservation record is unsigned and local to the custodian.',
    'The file carries exactly the closed set of five.'
  ];
  MUST_FLAG.forEach((t) => ok(unattributedKernelFacts(t).length > 0, 'flagged: ' + t));
  MUST_PASS.forEach((t) => eq(unattributedKernelFacts(t), [], 'passes: ' + t));
  ok(unattributedKernelFacts('<!-- The kernel record carries the hash. -->' ).length === 1 && visibleHtml('<p>ok</p><!-- The kernel record carries the hash. -->').indexOf('kernel') === -1, 'comments are stripped before the page scan (not user-visible)');
});

test('wording: no user-visible string states what a kernel record carries/holds/stores/commits to without "the file says" - every requirement.* catalog key, the other catalog keys that name the requirement surface, and ALL visible text of index.html', async () => {
  const en = (await open()).window.ICNI18n.MESSAGES.en;
  const html = fs.readFileSync(path.join(MS, 'index.html'), 'utf8');
  const keys = Object.keys(en).filter((k) => /requirement/i.test(k));
  ok(keys.length > 100, 'the scan covers the whole requirement vocabulary: ' + keys.length);
  keys.forEach((k) => eq(unattributedKernelFacts(en[k]), [], k));
  eq(unattributedKernelFacts(visibleHtml(html)), [], 'index.html visible text (the whole page, not only the requirement section)');
  // not vacuous: the attributed sentences exist
  const attributed = keys.filter((k) => /\bthe file says\b/i.test(en[k]) && /\bkernel\b/i.test(en[k]) && KERNEL_FACT_VERBS.test(en[k]));
  ok(attributed.length >= 8, 'attributed kernel sentences found in the catalog: ' + attributed.length);
});

// C1: the two context labels are the page's own catalog text for a closed pair; file prose is never rendered there.
test('context labels: rendered from the page catalog for the validated closed pair (data-label-id, not data-export); any other text is refused by name and never shown', async () => {
  const page = await open();
  const rows = qa(page, '#req-context [data-label-id]');
  eq(rows.map((r) => r.getAttribute('data-label-id')), ['rehearsal_v0', 'rehearsal_v0'], 'both label rows are keyed by the validated catalog id');
  eq(rows.map((r) => r.textContent), ['synthetic-consumer-coop', 'synthetic-consumer-domain']);
  eq(qa(page, '#req-context [data-export="institution-label"], #req-context [data-export="domain-label"]').length, 0, 'the labels are no longer presented as file data');
  const en = page.window.ICNI18n.MESSAGES.en;
  eq(mod().CONTEXT_LABEL_IDS, ['rehearsal_v0']);
  eq([en['requirement.ctxlabel.rehearsal_v0.institution'], en['requirement.ctxlabel.rehearsal_v0.domain']], ['synthetic-consumer-coop', 'synthetic-consumer-domain'], 'catalog values (independent literals)');
  const PROSE = 'Board APPROVED unanimously';
  const e = mutated((m) => { m.context.institution_label = PROSE; });
  const sw = await analyzeSwapped(fileOf(e));
  eq([sw.ok, sw.code], [false, 'context_label_changed'], 'swapped pin: refused by name');
  const shown = await open(Object.assign(serve(fileOf(e)), { crypto: { subtle: pinSpoofSubtle() } }));
  eq(state(shown), 'refused');
  eq(refusalEl(shown).getAttribute('data-refusal-code'), 'context_label_changed');
  ok(shown.document.documentElement.textContent.indexOf(PROSE) === -1, 'the file\'s label prose appears nowhere on the page');
  // with the real pin the same file is just not the pinned file
  await refusedOnPage(e, 'not_pinned_file', 'real pin');
});

// Classification rules that the STRUCTURAL layer already owns (state_changed vs kind, the revision step) are part of
// validateExport too: refused by name, whatever the pin.
test('semantic layer: accepted must carry the state change and revision +1, a refusal must carry neither - refused by name on bytes, swapped pin and page', async () => {
  const cases = [
    ['accepted outcome with state_changed false', (m) => { m.outcomes[0].state_changed = false; }, 'outcomes_inconsistent', /accepted but state_changed is false/],
    ['a refusal with state_changed true', (m) => { m.outcomes[5].state_changed = true; }, 'outcomes_inconsistent', /a refusal with state_changed true/],
    ['a refusal without a detail code', (m) => { m.outcomes[5].detail_code = ''; }, 'outcomes_inconsistent', /without a detail code/],
    ['the revision advances by two', (m) => { m.operation.pool_revision_after = 2; }, 'operation_revision', /0 -> 2/],
    ['the revision does not advance', (m) => { m.operation.pool_revision_after = 0; }, 'operation_revision', /0 -> 0/],
    ['the revision goes backwards', (m) => { m.operation.pool_revision_before = 3; m.operation.pool_revision_after = 2; }, 'operation_revision', /3 -> 2/]
  ];
  for (const [label, fn, code, re] of cases) {
    const e = mutated(fn);
    const r = mod().validateExport(e);
    eq(codesOf(r.refusals), [code], label + ': pure validator');
    ok(re.test(r.refusals[0].detail), label + ': detail ' + r.refusals[0].detail);
    eq(codesOf(mod().validateExport(new Uint8Array(fileOf(e))).refusals), [code], label + ': from bytes');
    const sw = await analyzeSwapped(fileOf(e));
    eq([sw.ok, sw.code], [false, code], label + ': swapped pin');
    const page = await open(Object.assign(serve(fileOf(e)), { crypto: { subtle: pinSpoofSubtle() } }));
    eq([state(page), refusalEl(page).getAttribute('data-refusal-code')], ['refused', code], label + ': page');
    noRequirementText(page, label);
  }
});

// ---- parse stage: duplicate keys and ambiguous numbers (raw bytes) ---------
const PARSE_CASES = [
  ['a duplicated top-level key', (t) => t.replace('"banner": "synthetic rehearsal; no human voted",', '"banner": "synthetic rehearsal; no human voted",\n  "banner": "x",'), 'duplicate_key', /banner/],
  ['a duplicated nested key (the true one last)', (t) => t.replace('"synthetic": true,', '"synthetic": false,\n  "synthetic": true,'), 'duplicate_key', /synthetic/],
  ['a duplicated key spelled with an escape', (t) => t.replace('"banner": "synthetic rehearsal; no human voted",', '"banner": "synthetic rehearsal; no human voted",\n  "b\\u0061nner": "x",'), 'duplicate_key', /banner/],
  ['a duplicated key inside the kernel block', (t) => t.replace('"unit": "units",\n      "pool_id_hex"', '"unit": "units",\n      "unit": "hours",\n      "pool_id_hex"'), 'duplicate_key', /unit/],
  ['quantity written 4.0', (t) => t.replace('"quantity": 4,', '"quantity": 4.0,'), 'bad_number', /4\.0/],
  ['quantity written 4e0', (t) => t.replace('"quantity": 4,', '"quantity": 4e0,'), 'bad_number', /4e0/],
  ['quantity written 0.4E1', (t) => t.replace('"quantity": 4,', '"quantity": 0.4E1,'), 'bad_number', null],
  ['quantity written 40e-1', (t) => t.replace('"quantity": 4,', '"quantity": 40e-1,'), 'bad_number', null],
  ['quantity written -4', (t) => t.replace('"quantity": 4,', '"quantity": -4,'), 'bad_number', /-4/],
  ['revision written -0', (t) => t.replace('"pool_revision_before": 0,', '"pool_revision_before": -0,'), 'bad_number', /-0/],
  ['revision written 0.0', (t) => t.replace('"pool_revision_before": 0,', '"pool_revision_before": 0.0,'), 'bad_number', null],
  ['revision written 00', (t) => t.replace('"pool_revision_before": 0,', '"pool_revision_before": 00,'), 'bad_number', /00/],
  ['revision written 01', (t) => t.replace('"pool_revision_after": 1', '"pool_revision_after": 01'), 'bad_number', /01/],
  ['layout version written 1.0', (t) => t.replace('"layout_version": 1,', '"layout_version": 1.0,'), 'bad_number', null],
  ['layout version written 1e0', (t) => t.replace('"layout_version": 1,', '"layout_version": 1e0,'), 'bad_number', null],
  ['quantity 2^53 (above 2^53-1)', (t) => t.replace('"quantity": 4,', '"quantity": 9007199254740992,'), 'number_out_of_range', /9007199254740992/],
  ['quantity u64 max', (t) => t.replace('"quantity": 4,', '"quantity": 18446744073709551615,'), 'number_out_of_range', null],
  ['a revision with 20 digits', (t) => t.replace('"pool_revision_after": 1', '"pool_revision_after": 10000000000000000000'), 'number_out_of_range', null]
];

test('strict scan: duplicate keys and ambiguous number spellings are refused BY NAME on the raw bytes, before the pin and before any digest', async () => {
  const t = TEXT();
  for (const [label, fn, code, detailRe] of PARSE_CASES) {
    const text = fn(t);
    ok(text !== t, label + ': really changed');
    const buf = Buffer.from(text, 'latin1');
    // the thing JSON.parse alone would have missed: it parses (or silently rounds), so the scan is what catches it
    let parsedOk = true; try { JSON.parse(text); } catch (e) { parsedOk = false; }
    if (code !== 'bad_number' || !/0[01]|00/.test(label)) { ok(parsedOk, label + ': JSON.parse accepts this text (so only the scan can refuse it)'); }
    const scan = mod().scanJson(text);
    eq([scan.ok, scan.code], [false, code], label + ': scanJson');
    if (detailRe) { ok(detailRe.test(scan.detail), label + ': detail ' + scan.detail); }
    eq(codesOf(mod().validateExport(new Uint8Array(buf)).refusals), [code], label + ': validateExport(bytes)');
    const sub = recordingSubtle();
    const r = await analyze(buf, sub);
    eq([r.ok, r.code], [false, code], label + ': analyzeBytes, real pin');
    eq(sub.calls.length, 0, label + ': before any digest');
    const sw = await analyzeSwapped(buf);
    eq([sw.ok, sw.code], [false, code], label + ': analyzeBytes, swapped pin');
    const page = await open(serve(buf));
    eq([state(page), refusalEl(page).getAttribute('data-refusal-code')], ['refused', code], label + ': page');
    noRequirementText(page, label);
  }
});

test('strict scan: numbers JSON.parse would silently normalise are the only thing it adds; the pristine file, the largest safe integer and every other valid spelling pass', () => {
  eq(mod().scanJson(TEXT()).ok, true, 'pristine');
  eq(mod().MAX_JSON_INT, '9007199254740991');
  eq(mod().scanJson('{"a": 9007199254740991}').ok, true, '2^53-1 is accepted');
  eq(mod().scanJson('{"a": 9007199254740992}').code, 'number_out_of_range', '2^53 is not');
  eq(mod().scanJson('[0, 10, 100, 12345678901234567]').code, 'number_out_of_range', '17 digits above the limit');
  eq(mod().scanJson('[0, 10, 100, 1234567890123456]').ok, true, '16 digits below it');
  eq(mod().scanJson('{"a":0}').ok, true, 'a plain zero');
  eq(mod().scanJson('{"a":[],"b":{},"c":"x\\n\\u00e9\\"","d":true,"e":false,"f":null}').ok, true, 'every other JSON value');
  eq(mod().scanJson('{"a":1,"b":{"a":2},"c":[{"a":3},{"a":4}]}').ok, true, 'the same key in different objects is not a duplicate');
  eq(mod().scanJson('{"__proto__":1,"constructor":2,"toString":3}').ok, true, 'inherited names are not duplicates');
  eq(mod().scanJson('{"__proto__":1,"__proto__":2}').code, 'duplicate_key', '__proto__ twice is');
  ['{"a":1,}', '{"a" 1}', '[1,]', '{"a":1', '"x', '{"a":"\\q"}', '{"a":tru}', '{a:1}', '', '   ', '{"a":1} x', '{"a":\u0001}', '[1 2]', '{"a":"\\u12"}'].forEach((bad) => {
    eq(mod().scanJson(bad).code, 'not_json', JSON.stringify(bad));
  });
  eq(mod().scanJson('{"a":"x' + '\u0001' + '"}').code, 'not_json', 'a raw control character in a string');
  // nesting: 32 deep passes, 40 is refused by name (and never overflows the stack)
  eq(mod().scanJson('['.repeat(32) + ']'.repeat(32)).ok, true, 'depth 32');
  eq(mod().scanJson('['.repeat(40) + ']'.repeat(40)).code, 'not_json', 'depth 40');
  eq(mod().scanJson('['.repeat(100000)).code, 'not_json', 'a huge unclosed nest is refused without a stack overflow');
});

test('strict scan: accepts everything JSON.parse accepts among integer-only documents without duplicate keys (generated corpus), and is linear on large input', () => {
  let seed = 7; const rnd = (n) => { seed = (seed * 1103515245 + 12345) & 0x7fffffff; return seed % n; };
  function gen(d) {
    const k = rnd(d > 3 ? 4 : 7);
    if (k === 0) { return rnd(100000); } if (k === 1) { return 'k' + rnd(50) + 'é\n"\\'.slice(0, rnd(5)); } if (k === 2) { return rnd(2) === 0; } if (k === 3) { return null; }
    if (k === 4 || k === 5) { const o = {}; const n = rnd(5); for (let i = 0; i < n; i++) { o['key' + rnd(8)] = gen(d + 1); } return o; }
    const a = []; const n = rnd(5); for (let i = 0; i < n; i++) { a.push(gen(d + 1)); } return a;
  }
  for (let i = 0; i < 3000; i++) {
    const text = JSON.stringify(gen(0), null, rnd(2) ? 2 : undefined);
    const s = mod().scanJson(text);
    ok(s.ok, 'valid document refused: ' + text.slice(0, 80) + ' -> ' + JSON.stringify(s));
  }
  const big = '[' + Array.from({ length: 200000 }, (_, i) => String(i)).join(',') + ']';
  const t0 = Date.now(); eq(mod().scanJson(big).ok, true, 'large array'); ok(Date.now() - t0 < 1500, 'large array scan took ' + (Date.now() - t0) + ' ms');
  const bigObj = '{' + Array.from({ length: 100000 }, (_, i) => '"k' + i + '":' + i).join(',') + '}';
  const t1 = Date.now(); eq(mod().scanJson(bigObj).ok, true, 'large object (100000 distinct keys)'); ok(Date.now() - t1 < 1500, 'large object scan took ' + (Date.now() - t1) + ' ms');
  const longStr = '"' + 'a\\n'.repeat(300000) + '"';
  const t2 = Date.now(); eq(mod().scanJson(longStr).ok, true, 'long string with escapes'); ok(Date.now() - t2 < 1500, 'string scan took ' + (Date.now() - t2) + ' ms');
});

test('strict scan: the closed-schema checks still see unknown extra fields at every depth (named unexpected_key), alongside the scan', async () => {
  const t = TEXT();
  const extra = t.replace('"synthetic": true,', '"synthetic": true,\n  "approved": true,');
  eq(codesOf(mod().validateExport(new Uint8Array(Buffer.from(extra, 'latin1'))).refusals), ['unexpected_key']);
  const nested = t.replace('"unit": "units",', '"unit": "units",\n      "note": "ok",');
  eq(codesOf(mod().validateExport(new Uint8Array(Buffer.from(nested, 'latin1'))).refusals), ['unexpected_key']);
  const proto = t.replace('"synthetic": true,', '"synthetic": true,\n  "__proto__": {},');
  eq(codesOf(mod().validateExport(new Uint8Array(Buffer.from(proto, 'latin1'))).refusals), ['unexpected_key'], '__proto__ is an unexpected key, not a prototype');
});

// ---- F14: the 2^53 ceiling is deliberate -----------------------------------
test('F14: a quantity above 2^53-1 cannot be a JSON number here; the refusal is deliberate, named and documented, and a legitimate u64 in the BYTES still decodes', async () => {
  const big = enc({ qty: 9007199254740993n });
  const d = dec(big);
  ok(d.ok && d.value.quantityText === '9007199254740993', 'the decoder reads a u64 above 2^53 exactly (BigInt)');
  // ... but no JSON number can carry it for the kernel copy: the file is refused by name instead of rounding
  const text = TEXT().replace('"quantity": 4,', '"quantity": 9007199254740993,');
  eq(mod().scanJson(text).code, 'number_out_of_range');
  eq(JSON.parse(text).kernel.decoded_request.quantity, 9007199254740992, 'JSON.parse would have silently ROUNDED it (the failure the named refusal prevents)');
  const readme = fs.readFileSync(path.join(MS, 'README.md'), 'utf8') + fs.readFileSync(path.join(MS, 'fixtures', 'requirement-evidence', 'README.md'), 'utf8');
  ok(/number_out_of_range/.test(readme) && /2\^53/.test(readme) && /decimal string/.test(readme), 'the READMEs document the ceiling and what a larger value would need');
  const src = MODULE_SRC();
  ok(/number_out_of_range[\s\S]{0,400}decimal string|decimal string[\s\S]{0,400}number_out_of_range/.test(src.slice(0, 20000)) , 'the module comment says why');
});

// ---- stated limits: what the page CANNOT see -------------------------------
test('LIMIT (stated, tested): an altered effect commitment that is well formed, non-trivial and distinct is NOT detectable; a fully self-consistent forgery passes the page', async () => {
  // the effect commitment is SHA-256(lp(domain) || context || custodian target || lp(action) || request commitment || operation id); the custodian target is not in the file
  const e = mutated((m) => { m.kernel.effect_commitment_hex = flipNibble(m.kernel.effect_commitment_hex, 10); });
  eq(e.kernel.effect_commitment_hex.length, 64);
  ok(e.kernel.effect_commitment_hex !== REAL_EFFECT, 'really different');
  eq(mod().validateExport(e).refusals, [], 'the semantic layer cannot see it');
  eq(disagreeing(e), [], 'no comparison covers it');
  const r = await analyzeSwapped(fileOf(e));
  ok(r.ok && r.view.overall === 'AGREE', 'a swapped pin shows it AGREE: only the pin (a consistency check in the same origin) refuses it');
  eq((await analyze(fileOf(e))).code, 'not_pinned_file', 'with the real pin it is refused as not_pinned_file');
  // a forger who rewrites every value the file carries (bytes, hashes, commitment AND the messages) is invisible
  const f = rebind(mutated((m) => { m.requirement.bytes_hex = enc({ title: 'Something else' }).toString('hex'); }));
  f.outcomes.forEach((o) => { o.message = o.message.split(REAL_RH).join(f.requirement.asserted_rh_hex); });
  eq(mod().validateExport(f).refusals, [], 'a self-consistent forgery passes the semantic layer');
  const g = await analyzeSwapped(fileOf(f));
  ok(g.ok && g.view.overall === 'AGREE', 'and AGREEs under a swapped pin (F6: the page cannot know the values are real kernel output)');
  eq((await analyze(fileOf(f))).code, 'not_pinned_file');
  // the limits are stated on the page and in the READMEs
  const readme = fs.readFileSync(path.join(MS, 'fixtures', 'requirement-evidence', 'README.md'), 'utf8');
  ok(/effect commitment/i.test(readme) && /custodian target/.test(readme) && /undetectable|cannot detect|not detectable/.test(readme), 'the fixture README states the limit');
  const page = await open();
  ok(/custodian target/.test(q(page, '[data-note="effect-unchecked"]').textContent), 'the page says why it cannot recompute the effect commitment');
});

// ---- the swapped-pin seam is NOT reachable from the served page -------------
test('seam: the served module has no pin override, no parameter for one, and the page passes only WebCrypto - the swapped-pin tests use a scratch copy', async () => {
  const src = MODULE_SRC();
  eq(src.split('PINNED_SHA256 =').length - 1, 1, 'one assignment of the pin');
  eq((src.match(/PINNED_SHA256/g) || []).length, 4, 'the pin name appears in: the declaration, the comparison, the export and one comment');
  ok(/sha !== PINNED_SHA256/.test(src), 'compared with a closure constant');
  eq(mod().analyzeBytes.length, 2, 'analyzeBytes(bytes, subtle): no third parameter');
  eq(mod().run.length, 1, 'run(env)');
  eq(mod().present.length, 2, 'present(env, bytes)');
  ok(!/location|\.search|URLSearchParams|localStorage|sessionStorage|process\.env|globalThis|window\.(?!ICNRequirementEvidence)/.test(src), 'the module reads no URL, storage, environment or other global');
  // the exported pin is a string COPY: assigning to it changes nothing inside the module
  const m = swappedModule(Buffer.from('x'));
  m.PINNED_SHA256 = sha(BYTES());
  const r = await m.analyzeBytes(new Uint8Array(BYTES()), realSubtle());
  eq(r.code, 'not_pinned_file', 'overwriting the exported value does not move the closure pin');
  // the page passes exactly {document, t, fetch, path, subtle, body, announce, alert}
  const shell = fs.readFileSync(path.join(MS, 'shell.js'), 'utf8');
  const fn = shell.slice(shell.indexOf('function loadRequirementEvidence()'), shell.indexOf('function failDecision'));
  ok(fn.length > 400 && !/pin|sha|PINNED/i.test(fn.replace(/\bpath\b/g, '')), 'loadRequirementEvidence mentions no pin or hash');
  ok(/subtle: \(window\.crypto && window\.crypto\.subtle\) \|\| null/.test(fn), 'the only crypto passed is the browser WebCrypto');
  ok(!/RELIB\.(analyzeBytes|present)/.test(shell), 'shell.js calls run() only');
  // and the scratch copy differs from the served module in nothing but the 64 hex digits
  const sw = MODULE_SRC().replace(PIN, 'f'.repeat(64));
  eq(sw.length, MODULE_SRC().length);
});

test('seam: the served page cannot be made to accept another file - any other path is refused before a request, any other bytes are not_pinned_file', async () => {
  const sub = recordingSubtle();
  const env = { document: (await open()).document, t: (k) => k, fetch: () => { throw new Error('must not fetch'); }, path: 'fixtures/requirement-evidence/spec-vector.json', body: null, announce: null, alert: null, subtle: sub };
  eq(mod().isRequirementFixturePath(env.path), false, 'the spec vector path is refused by the guard');
  const r = await analyze(bytesOf(mutated((m) => { m.limits.splice(1, 1); })));
  eq(r.code, 'not_pinned_file', 'a semantically malformed file is refused by the real page as not_pinned_file (and by the semantic layer when the pin is swapped)');
});

// ---- F13: spec-vector.json stays where it is, and why ----------------------
test('F13: spec-vector.json stays in the fixtures tree (moving it outside web/ would leave the member_shell_relevant CI path filter; the earlier "no unserved location" claim is corrected); the guard still refuses it; the README says so', async () => {
  const readme = fs.readFileSync(path.join(MS, 'fixtures', 'requirement-evidence', 'README.md'), 'utf8');
  ok(/spec-vector\.json/.test(readme) && /member_shell_relevant/.test(readme) && /outside `web\/`/.test(readme) && /Correction/.test(readme) && !/no unserved location below it/.test(readme), 'README states the (corrected) reason it stays');
  eq(mod().isRequirementFixturePath('fixtures/requirement-evidence/spec-vector.json'), false, 'the guard refuses it');
  const page = await open(serve(fs.readFileSync(SPEC_FILE)));
  eq(refusalEl(page).getAttribute('data-refusal-code'), 'not_pinned_file', 'served at the pinned path it is refused');
  const sem = await analyzeSwapped(fs.readFileSync(SPEC_FILE));
  eq(sem.ok, false, 'and even with its own hash as the pin the semantic layer refuses it');
  ok(codesOf(sem.refusals).indexOf('outcome_unknown_name') !== -1, 'its placeholder outcomes are not in the closed catalog: ' + JSON.stringify(codesOf(sem.refusals)));
});

// ---- rendering of the validated outcome set --------------------------------
test('surface: each outcome is shown by a page-authored reading chosen from its VALIDATED code; the file\'s message is a separately labelled recorded text; no outcome prose comes from the file unlabelled', async () => {
  const page = await open();
  const f = pristine();
  qa(page, '[data-outcome]').forEach((li, i) => {
    const o = f.outcomes[i];
    const rows = qa(li, 'dt').map((d) => d.textContent);
    eq(rows[3], 'What the code means (written by this page)');
    eq(rows[4], 'Recorded text, shown as written, not interpreted by this page');
    eq(q(li, '[data-derived="outcome-reading"]').textContent, OLABEL[o.detail_code]);
    ok(['The kernel recorded', 'Refused: ', 'Refused by the holder: '].some((p) => q(li, '[data-derived="outcome-reading"]').textContent.indexOf(p) === 0), 'a closed shape of sentence');
    eq(q(li, '[data-export="outcome-message"]').textContent, o.message, 'recorded text verbatim');
  });
  // the reading follows the code, not the file's prose: two outcomes with the same code show the same reading, whatever their messages
  const readings = qa(page, '[data-derived="outcome-reading"]').map((n) => n.textContent);
  eq(readings.filter((r) => r === OLABEL['InvalidInput']).length, 4);
  eq(new Set(f.outcomes.map((o) => o.message)).size < f.outcomes.length, true, 'messages repeat in the export too');
  eq(f.outcomes.filter((o) => o.kind === 'accepted').length, 1, 'exactly one accepted outcome');
});

test('F8: the provenance fields (run mode, generator, declared base) are shown on the page with the synthetic banner, as data; in every refusal state none of them is shown', async () => {
  const page = await open();
  const f = pristine();
  eq(q(page, '#req-provenance [data-export="run-mode"]').textContent, 'local rehearsal; test-held synthetic keys');
  eq(q(page, '#req-provenance [data-export="generator"]').textContent, 'icn/crates/icn-governance/tests/ia_binding_rehearsal.rs');
  eq(q(page, '#req-provenance [data-export="declared-base"]').textContent, DECLARED_BASE);
  eq(page.byId('requirement-body').children.map((c) => c.id).slice(0, 3), ['requirement-synthetic', 'req-banner', 'req-provenance'], 'right after the synthetic note and the banner');
  const dis = await open({ crypto: { subtle: recordingSubtle({ 1: true }) } });
  eq(q(dis, '#req-provenance [data-export="run-mode"]').textContent, f.provenance.run_mode, 'also in the DISAGREE state');
  const ref = await open(serve(refusalCases().not_json));
  eq(qa(ref, '#req-provenance, [data-export="run-mode"]').length, 0, 'not in a refusal');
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
