/* ICN Member Shell — kernel-evidence presenter v0: validate + render.
 *
 * Demo-only surface `?mode=demo&surface=effect` (see README). It shows, read
 * only, ONE recorded output of a synthetic local rehearsal run: what the
 * custodian's library returned for a decision, an authorization, a reservation,
 * its read-back and reconciliation, a refusal because the pool changed, and a
 * new decision. The file it shows is a DERIVED, UNSIGNED, custodian-local
 * summary written by a test (producer: icn-governance
 * tests/m3c_presentation_export.rs). This page verifies none of the
 * rehearsal's claims; the five-way labels are "asserted by the rehearsal".
 *
 * Hard boundaries of this module:
 *  - No gateway call, no credential, no key, no signature, no storage, no
 *    timers, no clock. The ONLY network use is one GET of the one pinned
 *    fixture path (`isEffectFixturePath` accepts exactly that string).
 *  - No control of any kind is rendered: no button, input, form or link. There
 *    is no approve / accept / consent state and no refresh after a refusal.
 *  - Element construction + textContent only (no innerHTML). Every sentence
 *    comes from the i18n catalog (`effect.*`), parameterised only by numbers,
 *    8-hex hashes and closed words from the validated file.
 *  - Fail closed: any file that is not the pinned, closed-schema, internally
 *    consistent export is refused with a visible reason and NOTHING from it is
 *    rendered.
 *
 * The closed schema, the word list, the exact (kind, result) pairs and the
 * `not_established` lines mirror the producer's checker (same strings). The
 * checkers below are separate pure functions so each can be tested alone.
 *
 * Loadable by the browser (defines `window.ICNEffectEvidence`) and by node
 * (`module.exports`). Loading it has no side effects beyond that one name.
 */
(function (root, factory) {
  "use strict";
  var api = factory();
  if (typeof module === "object" && module && module.exports) { module.exports = api; }
  else { root.ICNEffectEvidence = api; }
})(this, function () {
  "use strict";

  // ---------------------------------------------------------------------
  // The pinned file and its closed vocabulary (mirrors the producer).
  // ---------------------------------------------------------------------
  var FIXTURE_PATH = "fixtures/effect-evidence/kernel-export.json";
  // SHA-256 of the exact bytes of FIXTURE_PATH (the page hashes the DECODED
  // text of the response, see analyzeText). A second, independent literal
  // of the same value is pinned in effect-evidence.test.cjs and in the
  // producer's test (see fixtures/effect-evidence/README.md).
  var PINNED_SHA256 = "bdcc295bd0881e34369c4af26f2a02693a195b6733f5076b4df33a1571e1ee7a";
  var FORMAT = "icn.m3c-presentation-export.v0-rehearsal";
  var PROVENANCE = {
    generator: "icn-governance tests/m3c_presentation_export.rs",
    declared_base: "s47-accepted-m3c (declared constant, not measured)",
    run_mode: "local rehearsal; test-held synthetic keys",
    label_basis: "asserted_labels are asserted by the rehearsal that produced this file; a viewer verifies none of them",
    hashes: "hashes are the first 8 hex characters of the full value"
  };
  var NOT_ESTABLISHED = [
    "provider acceptance: NOT REPRESENTED",
    "pin consistency is not institutional identity",
    "histories: SYNTHETIC only",
    "this is not application integration",
    "uniqueness: per custodian only",
    "settlement: not represented",
    "durability: clean close/reopen in one process; no crash or power-loss evidence",
    "remote execution: NEVER; no consumer-side verification"
  ];
  // Matched case-insensitively as SUBSTRINGS over every key and string value
  // (the producer's thirteen words, exactly).
  var FORBIDDEN = [
    "completed", "fulfilled", "settled", "paid", "ledger", "token", "payment",
    "accepted-by-provider", "consent",
    "accepted", "approved", "approval", "provider accepted"
  ];
  var MIN_STRINGS = 40;      // below this the word scan would be vacuous
  var HEX_RUN_MIN = 9;       // the export may carry only 8-hex hashes

  var LABEL_KEYS = ["fixture_only", "simulated", "locally_executed", "durably_verified", "remotely_executed"];
  var L_NARROW = "narrow (clean close/reopen, one process)";
  var LABEL_VALUES = {
    fixture_only: ["no"],
    simulated: ["YES", "no"],
    locally_executed: ["YES"],
    durably_verified: ["no", L_NARROW],
    remotely_executed: ["NEVER"]
  };
  var TOP_KEYS = ["format", "provenance", "steps", "not_established", "disclosure"];
  var PROV_KEYS = ["synthetic", "generator", "declared_base", "run_mode", "label_basis", "hashes"];
  var STEP_KEYS = ["n", "name", "kind", "result", "facts", "asserted_labels"];
  var DISCLOSURE_KEYS = ["contains_full_context_log", "contains_vote_bundles", "contains_device_or_founder_keys"];

  var H = "hash", N = "num", B = "bool";
  function C(set) { return { closed: set }; }
  var DECISION_FACTS = [["deciders_voted", N], ["deciders_eligible", N], ["verdict", C(["pass", "fail"])]];
  var AUTH_FACTS = [["request_commitment", H], ["authorized_pool_revision", N], ["not_after", N]];
  var RESERVED_FACTS = [["operation", H], ["custodian", H], ["authorization", H], ["unit", C(["units"])],
    ["quantity", N], ["pool_revision_before", N], ["pool_revision_after", N], ["available_before", N], ["available_after", N]];
  var READ_BACK_FACTS = [["operation", H], ["quantity", N], ["unit", C(["units"])], ["pool_available", N],
    ["pool_revision", N], ["record_equals_reserved", B]];
  var COMMITTED_FACTS = [["pool_available", N], ["record_available_after", N], ["consumed_authentic", B], ["record_equals_reserved", B]];
  var STALE_FACTS = [["expected_pool_revision", N], ["actual_pool_revision", N], ["operation", H],
    ["intervening_reservation_applied", B], ["operation_consumed", B], ["reconcile", C(["absent"])],
    ["store_unchanged", B], ["new_decision_required", B]];

  // The seven steps, in order. Presentation vocabulary (word / meaning) is
  // keyed by the (kind, result) PAIR: `reserved` appears under two kinds.
  var STEP_SPEC = [
    { kind: "decision", result: "verdict_rederived", facts: DECISION_FACTS, vocab: "decision", tone: "neutral" },
    { kind: "authorization", result: "authorization_bound", facts: AUTH_FACTS, vocab: "authorization", tone: "neutral" },
    { kind: "reservation", result: "reserved", facts: RESERVED_FACTS, vocab: "reservation", tone: "neutral" },
    { kind: "read_back", result: "record_found", facts: READ_BACK_FACTS, vocab: "readBack", tone: "neutral" },
    { kind: "reconciliation", result: "committed", facts: COMMITTED_FACTS, vocab: "reconciliation", tone: "neutral" },
    { kind: "refusal", result: "stale_pool", facts: STALE_FACTS, vocab: "stalePool", tone: "warn" },
    { kind: "new_decision", result: "reserved", facts: RESERVED_FACTS, vocab: "newDecision", tone: "neutral" }
  ];

  // Refusal codes -> catalog key suffix `effect.refuse.<code>`.
  var REFUSAL_CODES = [
    "not_json", "empty_export", "not_synthetic", "unknown_format", "long_hex", "forbidden_word",
    "unknown_key", "schema", "provenance_values", "labels_incomplete", "remote_not_never",
    "not_established", "disclosure", "inconsistent_export", "not_pinned_file", "load_failed"
  ];

  // ---------------------------------------------------------------------
  // Small pure helpers.
  // ---------------------------------------------------------------------
  function isObj(o) { return !!o && typeof o === "object" && !Array.isArray(o); }
  function isCount(n) { return typeof n === "number" && isFinite(n) && n >= 0 && Math.floor(n) === n && n <= 9007199254740991; }
  function fail(code, detail) { return { ok: false, code: code, detail: detail || "" }; }
  function has(o, k) { return Object.prototype.hasOwnProperty.call(o, k); }

  // Which keys of `o` are outside `allowed` / missing from it.
  function keyDiff(o, allowed) {
    var keys = Object.keys(o);
    return {
      extra: keys.filter(function (k) { return allowed.indexOf(k) === -1; }),
      missing: allowed.filter(function (k) { return !has(o, k); })
    };
  }

  // The fixture-only GET guard: exactly ONE path is allowed.
  function isEffectFixturePath(p) { return typeof p === "string" && p === FIXTURE_PATH; }

  // ---------------------------------------------------------------------
  // SHA-256 (pure JS; crypto.subtle is absent in the node harness and on a
  // non-secure LAN origin). Input: a JS string, hashed as UTF-8.
  // ---------------------------------------------------------------------
  var K256 = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2
  ];

  function utf8Bytes(str) {
    var out = [];
    for (var i = 0; i < str.length; i++) {
      var c = str.charCodeAt(i);
      if (c >= 0xd800 && c <= 0xdbff && i + 1 < str.length) {
        var d = str.charCodeAt(i + 1);
        if (d >= 0xdc00 && d <= 0xdfff) { c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00); i++; }
      }
      if (c < 0x80) { out.push(c); }
      else if (c < 0x800) { out.push(0xc0 | (c >> 6), 0x80 | (c & 63)); }
      else if (c < 0x10000) { out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63)); }
      else { out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63)); }
    }
    return out;
  }

  function rotr(x, n) { return ((x >>> n) | (x << (32 - n))) >>> 0; }

  function sha256Hex(str) {
    var bytes = utf8Bytes(String(str));
    var len = bytes.length;
    bytes.push(0x80);
    while (bytes.length % 64 !== 56) { bytes.push(0); }
    var hi = Math.floor(len / 0x20000000), lo = (len << 3) >>> 0;
    bytes.push((hi >>> 24) & 255, (hi >>> 16) & 255, (hi >>> 8) & 255, hi & 255,
      (lo >>> 24) & 255, (lo >>> 16) & 255, (lo >>> 8) & 255, lo & 255);
    var h = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    var w = new Array(64);
    for (var off = 0; off < bytes.length; off += 64) {
      var t;
      for (t = 0; t < 16; t++) {
        w[t] = ((bytes[off + 4 * t] << 24) | (bytes[off + 4 * t + 1] << 16) | (bytes[off + 4 * t + 2] << 8) | bytes[off + 4 * t + 3]) >>> 0;
      }
      for (t = 16; t < 64; t++) {
        var s0 = rotr(w[t - 15], 7) ^ rotr(w[t - 15], 18) ^ (w[t - 15] >>> 3);
        var s1 = rotr(w[t - 2], 17) ^ rotr(w[t - 2], 19) ^ (w[t - 2] >>> 10);
        w[t] = (w[t - 16] + s0 + w[t - 7] + s1) >>> 0;
      }
      var a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7];
      for (t = 0; t < 64; t++) {
        var S1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
        var ch = (e & f) ^ (~e & g);
        var t1 = (hh + S1 + ch + K256[t] + w[t]) >>> 0;
        var S0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
        var maj = (a & b) ^ (a & c) ^ (b & c);
        var t2 = (S0 + maj) >>> 0;
        hh = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = b; b = a; a = (t1 + t2) >>> 0;
      }
      h[0] = (h[0] + a) >>> 0; h[1] = (h[1] + b) >>> 0; h[2] = (h[2] + c) >>> 0; h[3] = (h[3] + d) >>> 0;
      h[4] = (h[4] + e) >>> 0; h[5] = (h[5] + f) >>> 0; h[6] = (h[6] + g) >>> 0; h[7] = (h[7] + hh) >>> 0;
    }
    return h.map(function (x) { return ("00000000" + x.toString(16)).slice(-8); }).join("");
  }

  // ---------------------------------------------------------------------
  // Checker 1: key-like long hex. A run of HEX_RUN_MIN or more hex digits in
  // any key or string value (the export may carry only 8-hex hashes).
  // ---------------------------------------------------------------------
  function hasLongHexRun(text, min) {
    var run = 0;
    for (var i = 0; i < text.length; i++) {
      var ch = text.charCodeAt(i);
      var hex = (ch >= 48 && ch <= 57) || (ch >= 65 && ch <= 70) || (ch >= 97 && ch <= 102);
      run = hex ? run + 1 : 0;
      if (run >= min) { return true; }
    }
    return false;
  }

  // Every key and every string value, with its path (a list of keys/indexes).
  function collectStrings(v, path, out) {
    if (typeof v === "string") { out.push({ path: path, text: v, isKey: false }); }
    else if (Array.isArray(v)) { v.forEach(function (x, i) { collectStrings(x, path.concat([i]), out); }); }
    else if (isObj(v)) {
      Object.keys(v).forEach(function (k) {
        out.push({ path: path.concat([k]), text: k, isKey: true });
        collectStrings(v[k], path.concat([k]), out);
      });
    }
    return out;
  }

  // Every JSON number in the value (digits are hex digits: a 9+ digit number is
  // as key-like as a 9+ hex string, and "anywhere in the export" includes numbers).
  function collectNumbers(v, out) {
    if (typeof v === "number") { out.push(v); }
    else if (Array.isArray(v)) { v.forEach(function (x) { collectNumbers(x, out); }); }
    else if (isObj(v)) { Object.keys(v).forEach(function (k) { collectNumbers(v[k], out); }); }
    return out;
  }

  function longHexInValue(v, min) {
    var m = min === undefined ? HEX_RUN_MIN : min;
    return collectStrings(v, [], []).some(function (s) { return hasLongHexRun(s.text, m); }) ||
      collectNumbers(v, []).some(function (n) { return hasLongHexRun(String(n), m); });
  }

  // ---------------------------------------------------------------------
  // Checker 2: forbidden words. Case-insensitive substring over every key and
  // string value. ONE scoped exemption: the string AT provenance.declared_base,
  // and only when exactly equal to the pinned declared base (its tag name
  // contains `accepted`). Anywhere else, or altered, it is scanned in full.
  // Returns { scanned, hits } — `scanned` lets the caller refuse a vacuous scan.
  // ---------------------------------------------------------------------
  function isDeclaredBaseSlot(s) {
    return !s.isKey && s.path.length === 2 && s.path[0] === "provenance" && s.path[1] === "declared_base" &&
      s.text === PROVENANCE.declared_base;
  }

  function forbiddenHits(v) {
    var strings = collectStrings(v, [], []);
    var hits = [];
    strings.forEach(function (s) {
      if (isDeclaredBaseSlot(s)) { return; }
      var lower = s.text.toLowerCase();
      FORBIDDEN.forEach(function (w) { if (lower.indexOf(w) !== -1) { hits.push(w); } });
    });
    return { scanned: strings.length, hits: hits };
  }

  // Plain-text scan used by the tests over rendered text and announcements
  // (no path exemption: callers remove the exempt nodes first).
  function forbiddenInText(text) {
    var lower = String(text).toLowerCase();
    return FORBIDDEN.filter(function (w) { return lower.indexOf(w) !== -1; });
  }

  // ---------------------------------------------------------------------
  // Checker 3: the closed schema (exact keys at every depth, closed forms,
  // five-way labels, not_established, disclosure). Returns null or {code,detail}.
  // ---------------------------------------------------------------------
  function factOk(form, val) {
    if (form === H) { return typeof val === "string" && /^[0-9a-f]{8}$/.test(val); }
    if (form === N) { return isCount(val); }
    if (form === B) { return typeof val === "boolean"; }
    return typeof val === "string" && form.closed.indexOf(val) !== -1;
  }

  function checkSchema(v) {
    if (!isObj(v)) { return fail("schema", "export is not an object"); }
    var d = keyDiff(v, TOP_KEYS);
    if (d.extra.length) { return fail("unknown_key", "top level"); }
    // A missing section is reported under the section's own refusal where one exists.
    if (d.missing.indexOf("not_established") !== -1) { return fail("not_established", "section missing"); }
    if (d.missing.indexOf("disclosure") !== -1) { return fail("disclosure", "section missing"); }
    if (d.missing.length) { return fail("schema", "missing top-level key"); }

    var prov = v.provenance;
    if (!isObj(prov)) { return fail("not_synthetic", "provenance missing"); }
    var pd = keyDiff(prov, PROV_KEYS);
    if (pd.extra.length) { return fail("unknown_key", "provenance"); }
    if (pd.missing.length) { return fail("schema", "provenance key missing"); }
    if (prov.generator !== PROVENANCE.generator || prov.declared_base !== PROVENANCE.declared_base ||
        prov.run_mode !== PROVENANCE.run_mode || prov.label_basis !== PROVENANCE.label_basis ||
        prov.hashes !== PROVENANCE.hashes) {
      return fail("provenance_values", "provenance statements");
    }

    if (!Array.isArray(v.steps)) { return fail("schema", "steps is not a list"); }
    if (v.steps.length !== STEP_SPEC.length) { return fail("inconsistent_export", "step count " + v.steps.length); }
    for (var i = 0; i < STEP_SPEC.length; i++) {
      var r = checkStep(v.steps[i], STEP_SPEC[i], i + 1);
      if (r) { return r; }
    }

    if (!Array.isArray(v.not_established) || v.not_established.length !== NOT_ESTABLISHED.length ||
        v.not_established.some(function (x, i) { return x !== NOT_ESTABLISHED[i]; })) {
      return fail("not_established", "not the closed set of lines");
    }

    if (!isObj(v.disclosure)) { return fail("disclosure", "not an object"); }
    var dd = keyDiff(v.disclosure, DISCLOSURE_KEYS);
    if (dd.extra.length) { return fail("unknown_key", "disclosure"); }
    if (DISCLOSURE_KEYS.some(function (k) { return v.disclosure[k] !== false; })) {
      return fail("disclosure", "a flag is not false");
    }
    return null;
  }

  function checkStep(s, spec, n) {
    var where = "step " + n;
    if (!isObj(s)) { return fail("schema", where + " is not an object"); }
    var sd = keyDiff(s, STEP_KEYS);
    if (sd.extra.length) { return fail("unknown_key", where); }
    if (sd.missing.length) { return fail("schema", where + " key missing"); }
    // The (n, kind, result) triple is fixed: a step whose pair is not the
    // expected one (a refusal shown as a reservation, an omitted read-back)
    // is an inconsistent export, never a result.
    if (s.n !== n || s.kind !== spec.kind || s.result !== spec.result) { return fail("inconsistent_export", where + " sequence"); }
    if (typeof s.name !== "string") { return fail("schema", where + " name"); }

    var l = s.asserted_labels;
    if (!isObj(l)) { return fail("labels_incomplete", where + " labels"); }
    var ld = keyDiff(l, LABEL_KEYS);
    if (ld.extra.length) { return fail("unknown_key", where + " labels"); }
    if (ld.missing.length) { return fail("labels_incomplete", where + " labels"); }
    if (l.remotely_executed !== "NEVER") { return fail("remote_not_never", where); }
    for (var k = 0; k < LABEL_KEYS.length; k++) {
      if (LABEL_VALUES[LABEL_KEYS[k]].indexOf(l[LABEL_KEYS[k]]) === -1) { return fail("schema", where + " label " + LABEL_KEYS[k]); }
    }

    if (!isObj(s.facts)) { return fail("schema", where + " facts"); }
    var names = spec.facts.map(function (f) { return f[0]; });
    var fd = keyDiff(s.facts, names);
    if (fd.extra.length) { return fail("unknown_key", where + " facts"); }
    if (fd.missing.length) { return fail("schema", where + " fact missing"); }
    for (var j = 0; j < spec.facts.length; j++) {
      if (!factOk(spec.facts[j][1], s.facts[spec.facts[j][0]])) { return fail("schema", where + " fact " + spec.facts[j][0]); }
    }
    return null;
  }

  // ---------------------------------------------------------------------
  // Checker 4: number and cross-step consistency. Only called on a schema-valid
  // export. Returns null or {code:"inconsistent_export", detail}.
  // ---------------------------------------------------------------------
  function checkNumbers(v) {
    var steps = v.steps;
    var f = function (i) { return steps[i].facts; };
    var decision = f(0), auth = f(1), reserve = f(2), readBack = f(3), reconcile = f(4), stale = f(5), again = f(6);
    var bad = function (d) { return fail("inconsistent_export", d); };

    if (decision.deciders_eligible < 1 || decision.deciders_voted > decision.deciders_eligible) { return bad("step 1: voters exceed eligible deciders"); }
    if (decision.verdict !== "pass") { return bad("step 1: the verdict is not pass but later steps follow"); }

    var pairs = [[reserve, "step 3"], [again, "step 7"]];
    for (var p = 0; p < pairs.length; p++) {
      var r = pairs[p][0], w = pairs[p][1];
      if (r.quantity < 1) { return bad(w + ": quantity is zero"); }
      if (r.available_after + r.quantity !== r.available_before) { return bad(w + ": available_after + quantity != available_before"); }
      if (r.pool_revision_after !== r.pool_revision_before + 1) { return bad(w + ": pool_revision_after != pool_revision_before + 1"); }
    }
    if (auth.authorized_pool_revision !== reserve.pool_revision_before) { return bad("step 2: authorized revision != the revision step 3 started at"); }
    if (readBack.operation !== reserve.operation || readBack.quantity !== reserve.quantity ||
        readBack.pool_available !== reserve.available_after || readBack.pool_revision !== reserve.pool_revision_after ||
        readBack.record_equals_reserved !== true) {
      return bad("step 4: the read back disagrees with the reserved record");
    }
    if (reconcile.record_available_after !== reserve.available_after || reconcile.pool_available !== readBack.pool_available ||
        reconcile.consumed_authentic !== true || reconcile.record_equals_reserved !== true) {
      return bad("step 5: the reconciliation disagrees with the read back");
    }
    if (stale.expected_pool_revision === stale.actual_pool_revision) { return bad("step 6: stale pool with expected == actual"); }
    if (stale.expected_pool_revision !== readBack.pool_revision || stale.actual_pool_revision !== stale.expected_pool_revision + 1) {
      return bad("step 6: stale numbers do not follow the read back");
    }
    if (stale.store_unchanged !== true || stale.operation_consumed !== false || stale.new_decision_required !== true) {
      return bad("step 6: the refusal is not described as changing nothing and needing a new decision");
    }
    if (again.pool_revision_before !== stale.actual_pool_revision || again.operation !== stale.operation || again.custodian !== reserve.custodian) {
      return bad("step 7: the new decision does not start where the refusal left off");
    }
    // The narrow-durability label belongs to exactly the read-back and reconciliation steps.
    for (var i = 0; i < steps.length; i++) {
      var narrow = steps[i].asserted_labels.durably_verified !== "no";
      if (narrow !== (i === 3 || i === 4)) { return bad("step " + (i + 1) + ": durability label does not match the step"); }
    }
    return null;
  }

  // ---------------------------------------------------------------------
  // validate(value): the full pipeline on a parsed export. Order is part of
  // the contract (each failure names the FIRST check that refuses it):
  //   empty -> synthetic -> format -> long hex -> forbidden words ->
  //   closed schema (unknown keys, labels, not_established, disclosure) ->
  //   number / sequence consistency.
  // ---------------------------------------------------------------------
  function validate(v) {
    if (!isObj(v)) { return fail("schema", "export is not an object"); }
    if (Object.keys(v).length === 0 || (Array.isArray(v.steps) && v.steps.length === 0)) { return fail("empty_export"); }
    if (!isObj(v.provenance) || v.provenance.synthetic !== true) { return fail("not_synthetic"); }
    if (v.format !== FORMAT) { return fail("unknown_format"); }
    if (longHexInValue(v, HEX_RUN_MIN)) { return fail("long_hex"); }
    var scan = forbiddenHits(v);
    if (scan.scanned < MIN_STRINGS) { return fail("empty_export", "too few strings to scan"); }
    if (scan.hits.length) { return fail("forbidden_word"); }
    var s = checkSchema(v);
    if (s) { return s; }
    var n = checkNumbers(v);
    if (n) { return n; }
    return { ok: true, code: null, detail: "" };
  }

  // analyzeText(text): parse -> validate -> the page-level pin. The pin is the
  // last gate: a schema-valid but different file is "not the pinned file".
  function analyzeText(text) {
    var data;
    try { data = JSON.parse(text); } catch (e) { return fail("not_json"); }
    var v = validate(data);
    if (!v.ok) { return v; }
    var sha = sha256Hex(text);
    if (sha !== PINNED_SHA256) { return fail("not_pinned_file", "sha256 " + sha); }
    return { ok: true, code: null, detail: "", data: data, sha256: sha };
  }

  // ---------------------------------------------------------------------
  // Rendering. All chrome comes from the catalog via `t`.
  // ---------------------------------------------------------------------
  var GLYPH = { neutral: "●", warn: "⚠" };

  function makeEl(doc) {
    return function el(tag, attrs, children) {
      var node = doc.createElement(tag);
      if (attrs) {
        Object.keys(attrs).forEach(function (k) {
          if (k === "text") { node.textContent = attrs[k]; }
          else if (k === "class") { node.className = attrs[k]; }
          else { node.setAttribute(k, attrs[k]); }
        });
      }
      (children || []).forEach(function (c) { node.appendChild(c); });
      return node;
    };
  }

  function clearNode(node) { while (node.firstChild) { node.removeChild(node.firstChild); } }

  // Value shown for one fact: numbers and hashes exactly as in the file;
  // booleans and the three closed words through the catalog.
  function factValue(t, name, form, val) {
    if (form === B) { return t(val ? "effect.bool.yes" : "effect.bool.no"); }
    if (form === H) { return val; }
    if (form === N) { return String(val); }
    if (name === "verdict") { return t(val === "pass" ? "effect.verdict.pass" : "effect.verdict.fail"); }
    if (name === "unit") { return t("effect.unit.units"); }
    return t("effect.reconcile." + val);
  }

  function labelValueKey(labelKey, val) {
    if (val === "YES") { return "effect.labelvalue.yes"; }
    if (val === "NEVER") { return "effect.labelvalue.never"; }
    if (val === L_NARROW) { return "effect.labelvalue.narrow"; }
    return "effect.labelvalue.no";
  }

  // The parameters the step's sentence interpolates (numbers, hashes, closed words).
  function meaningParams(t, spec, f) {
    switch (spec.vocab) {
      case "decision": return { voted: f.deciders_voted, eligible: f.deciders_eligible, verdict: factValue(t, "verdict", C(["pass", "fail"]), f.verdict) };
      case "authorization": return { notAfter: f.not_after, revision: f.authorized_pool_revision };
      case "reservation":
      case "newDecision": return { quantity: f.quantity, unit: t("effect.unit.units"), before: f.available_before, after: f.available_after, revBefore: f.pool_revision_before, revAfter: f.pool_revision_after };
      case "readBack": return { quantity: f.quantity, unit: t("effect.unit.units"), available: f.pool_available, revision: f.pool_revision };
      case "reconciliation": return { available: f.pool_available };
      default: return { expected: f.expected_pool_revision, actual: f.actual_pool_revision };
    }
  }

  function renderStep(el, t, step, spec) {
    var li = el("li", { class: "decision-block", "data-step": String(step.n), "data-kind": step.kind, "data-result": step.result });
    li.appendChild(el("h3", { text: t("effect.step.heading", { n: step.n, total: STEP_SPEC.length }) }));
    var word = t("effect.step." + spec.vocab + ".word");
    li.appendChild(el("p", { class: "decision-state " + spec.tone, "data-result-word": spec.vocab, text: GLYPH[spec.tone] + " " + word }));
    li.appendChild(el("p", { class: "explain", text: t("effect.step." + spec.vocab + ".meaning", meaningParams(t, spec, step.facts)) }));
    if (spec.vocab === "authorization") {
      // The request is bound only as an opaque commitment; say so beside it.
      li.appendChild(el("p", { class: "muted", "data-note": "opaque", text: t("effect.step.authorization.opaque") }));
    }

    var facts = el("dl", { class: "kv", "data-facts": "" });
    spec.facts.forEach(function (fs) {
      facts.appendChild(el("dt", { text: t("effect.fact." + fs[0]) }));
      var dd = el("dd");
      var shown = factValue(t, fs[0], fs[1], step.facts[fs[0]]);
      dd.appendChild(el(fs[1] === H ? "code" : "span", { text: shown }));
      facts.appendChild(dd);
    });
    li.appendChild(facts);

    li.appendChild(el("h4", { text: t("effect.labels.heading") }));
    li.appendChild(el("p", { class: "muted", "data-note": "label-no", text: t("effect.labels.noMeaning") }));
    var labels = el("dl", { class: "kv", "data-labels": "" });
    LABEL_KEYS.forEach(function (lk) {
      labels.appendChild(el("dt", { text: t("effect.label." + lk) }));
      labels.appendChild(el("dd", { "data-label": lk, text: t("effect.label.row", { value: t(labelValueKey(lk, step.asserted_labels[lk])) }) }));
    });
    li.appendChild(labels);
    return li;
  }

  var DNM_ROWS = ["decided", "authorized", "reserved", "readBack", "refused", "acceptedByMe", "labels"];

  function renderShown(env, analysis) {
    var el = makeEl(env.document), t = env.t, data = analysis.data;
    var body = env.body;
    clearNode(body);

    // Fixed statement, above the first step.
    body.appendChild(el("p", { id: "effect-no-part", class: "explain boundary", text: t("effect.noPart") }));

    var prov = el("div", { id: "effect-provenance", class: "decision-block" });
    prov.appendChild(el("h3", { text: t("effect.prov.heading") }));
    prov.appendChild(el("p", { "data-provenance": "synthetic", text: t("effect.prov.synthetic") }));
    prov.appendChild(el("p", { "data-provenance": "recorded", text: t("effect.prov.recorded") }));
    var base = el("p", { "data-provenance": "base" });
    base.appendChild(el("span", { text: t("effect.prov.baseLabel") + " " }));
    base.appendChild(el("code", { "data-exempt": "declared-base", text: data.provenance.declared_base }));
    prov.appendChild(base);
    prov.appendChild(el("p", { "data-provenance": "basenote", text: t("effect.prov.baseNote") }));
    var hash = el("p", { "data-provenance": "sha256" });
    hash.appendChild(el("span", { text: t("effect.prov.hashLabel") + " " }));
    hash.appendChild(el("code", { "data-sha256": "", text: analysis.sha256 }));
    prov.appendChild(hash);
    prov.appendChild(el("p", { "data-provenance": "hashmeaning", text: t("effect.prov.hashMeaning") }));
    prov.appendChild(el("p", { "data-provenance": "producer", text: t("effect.prov.producer") }));
    prov.appendChild(el("p", { "data-provenance": "disclosure", text: t("effect.prov.disclosure") }));
    body.appendChild(prov);

    body.appendChild(el("h3", { id: "effect-steps-h", text: t("effect.steps.heading") }));
    var ol = el("ol", { id: "effect-steps", "aria-labelledby": "effect-steps-h" });
    data.steps.forEach(function (s, i) { ol.appendChild(renderStep(el, t, s, STEP_SPEC[i])); });
    body.appendChild(ol);

    var ne = el("section", { id: "effect-not-established", "aria-labelledby": "effect-ne-h", class: "decision-block" });
    ne.appendChild(el("h3", { id: "effect-ne-h", text: t("effect.ne.heading") }));
    var ul = el("ul");
    data.not_established.forEach(function (line) { ul.appendChild(el("li", { text: line })); });
    ne.appendChild(ul);
    body.appendChild(ne);

    // The fixed "does not mean" catalog: the ONLY place the excluded concepts
    // are named. It is exempt from the word scan and pinned verbatim by tests.
    var dnm = el("section", { id: "effect-does-not-show", "aria-labelledby": "effect-dnm-h", class: "decision-block" });
    dnm.appendChild(el("h3", { id: "effect-dnm-h", text: t("effect.dnm.heading") }));
    dnm.appendChild(el("p", { class: "explain", text: t("effect.dnm.intro") }));
    var dl = el("dl", { class: "kv" });
    DNM_ROWS.forEach(function (row) {
      dl.appendChild(el("dt", { text: t("effect.dnm." + row + ".term") }));
      dl.appendChild(el("dd", { "data-dnm": row, text: t("effect.dnm." + row + ".text") }));
    });
    dnm.appendChild(dl);
    body.appendChild(dnm);
  }

  function renderRefused(env, result) {
    var el = makeEl(env.document), t = env.t;
    clearNode(env.body);
    var reason = t("effect.refuse." + result.code, { error: result.error || "" });
    // Nothing from the file is shown, so the page must not keep a heading or
    // lead-in that says it shows what the library returned.
    var heading = env.document.getElementById("effect-h"), lead = env.document.getElementById("effect-explain");
    if (heading) { heading.textContent = t("effect.heading.refused"); }
    if (lead) { lead.textContent = t("effect.explain.refused"); }
    env.body.appendChild(el("p", { id: "effect-refusal", class: "decision-state warn", "data-refusal-code": result.code, text: "⚠ " + reason }));
    env.body.appendChild(el("p", { class: "explain", text: t("effect.refuse.nothingShown") }));
    var det = el("details");
    det.appendChild(el("summary", { text: t("effect.showTechnical") }));
    var dl = el("dl", { class: "kv" });
    dl.appendChild(el("dt", { text: t("effect.kv.refusalCode") }));
    dl.appendChild(el("dd", { text: result.code }));
    dl.appendChild(el("dt", { text: t("effect.kv.fixtureFile") }));
    dl.appendChild(el("dd", { text: FIXTURE_PATH }));
    det.appendChild(dl);
    env.body.appendChild(det);
    return reason;
  }

  function announce(env, assertive, text) {
    env.announce.textContent = "";
    env.alert.textContent = "";
    (assertive ? env.alert : env.announce).textContent = text;
  }

  // present(env, text): validate + render a fetched file's text. One live-region
  // message per state: polite when shown, assertive when refused.
  function present(env, text) {
    var analysis = analyzeText(text);
    if (analysis.ok) {
      renderShown(env, analysis);
      announce(env, false, env.t("effect.announce.shown", { steps: STEP_SPEC.length }));
      return { state: "shown", code: null };
    }
    var reason = renderRefused(env, analysis);
    announce(env, true, env.t("effect.announce.refused", { reason: reason }));
    return { state: "refused", code: analysis.code };
  }

  // run(env): the one guarded GET, then present(). env = { document, t, fetch,
  // path, body, announce, alert }. `fetch` is called ONLY after the guard.
  function run(env) {
    clearNode(env.body);
    env.announce.textContent = "";
    env.alert.textContent = "";
    var el = makeEl(env.document);
    env.body.appendChild(el("p", { class: "muted", text: env.t("effect.loading") }));
    if (!isEffectFixturePath(env.path)) { return Promise.resolve(loadFailed(env, env.t("effect.read.refused"))); }
    var request;
    try { request = env.fetch(env.path); } catch (e) { return Promise.resolve(loadFailed(env, String(e && e.message ? e.message : e))); }
    return request.then(function (resp) {
      if (!resp || !resp.ok) { throw new Error("HTTP " + (resp && resp.status)); }
      return resp.text();
    }).then(function (text) {
      return present(env, text);
    }, function (err) {
      return loadFailed(env, err && err.message ? err.message : String(err));
    });
  }

  function loadFailed(env, message) {
    var reason = renderRefused(env, { ok: false, code: "load_failed", error: message });
    announce(env, true, env.t("effect.announce.refused", { reason: reason }));
    return { state: "refused", code: "load_failed" };
  }

  return {
    FIXTURE_PATH: FIXTURE_PATH,
    PINNED_SHA256: PINNED_SHA256,
    FORMAT: FORMAT,
    PROVENANCE: PROVENANCE,
    NOT_ESTABLISHED: NOT_ESTABLISHED.slice(),
    FORBIDDEN: FORBIDDEN.slice(),
    LABEL_KEYS: LABEL_KEYS.slice(),
    REFUSAL_CODES: REFUSAL_CODES.slice(),
    STEP_SPEC: STEP_SPEC.map(function (s) { return { kind: s.kind, result: s.result, vocab: s.vocab, facts: s.facts.map(function (f) { return f[0]; }) }; }),
    DNM_ROWS: DNM_ROWS.slice(),
    HEX_RUN_MIN: HEX_RUN_MIN,
    MIN_STRINGS: MIN_STRINGS,
    isEffectFixturePath: isEffectFixturePath,
    sha256Hex: sha256Hex,
    hasLongHexRun: hasLongHexRun,
    longHexInValue: longHexInValue,
    forbiddenHits: forbiddenHits,
    forbiddenInText: forbiddenInText,
    checkSchema: checkSchema,
    checkNumbers: checkNumbers,
    validate: validate,
    analyzeText: analyzeText,
    present: present,
    run: run
  };
});
