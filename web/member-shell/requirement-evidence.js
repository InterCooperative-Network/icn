/* ICN Member Shell — readable-requirement presenter v0: decode, cross-check, render.
 *
 * Demo-only surface `?mode=demo&surface=requirement` (see README). It shows,
 * read only, ONE readable requirement from a synthetic local rehearsal (IA-R0)
 * and checks it independently of the producer: the requirement is decoded
 * from the exact canonical bytes in the file by a strict decoder equal to the
 * rehearsal's, the hash those bytes should have is RECOMPUTED here with
 * WebCrypto SHA-256, and that hash (and the decoded numbers) are compared with
 * what the kernel record is said to carry. "AGREE" means ONLY that the
 * displayed bytes hash to the value the kernel record carries. Nothing on this
 * page says or implies that a person saw, understood, chose or approved
 * anything; the file is a derived, unsigned, custodian-local summary.
 * Contract: ops evidence `ia-presenter-20261216/EXPORT-SPEC-v0.md`
 * (rehearsal-local, non-normative; owner decisions OD-C1 hash family and OD-C2
 * layout owner are PENDING).
 *
 * Hard boundaries of this module:
 *  - No gateway call, no credential, no key, no signature, no storage, no
 *    timers, no clock. The ONLY network use is one GET of the one pinned
 *    fixture path (`isRequirementFixturePath` accepts exactly that string).
 *  - The file is judged on its RAW BYTES (arrayBuffer): never on decoded text.
 *    A byte-order mark or any non-ASCII byte is refused by name; the SHA-256
 *    pin is over the raw bytes. There is no text() fallback.
 *  - No control of any kind is rendered: no button, input, form or link. The
 *    only interactive element is one native details/summary (the exact bytes).
 *  - Element construction + textContent only (no innerHTML). Every sentence
 *    comes from the i18n catalog (`requirement.*`); the only things
 *    interpolated are numbers, 8-hex hashes and closed words.
 *  - Fail closed: anything that is not the pinned, closed-schema, internally
 *    consistent export whose recomputed hashes AGREE is refused with a named
 *    reason, and the requirement text is NOT shown. WebCrypto absent (a
 *    non-secure origin) is a named refusal, never an AGREE.
 *
 * Layers (each pure and separately testable):
 *   decodeRequirement(bytes)        strict decoder (== Rust RehearsalReadableRequirementV0::decode)
 *   check(exp)                      closed schema + decode -> every refusal found (array)
 *   evaluate(exp, rhHex, commitHex) check + every comparison as data (AGREE/DISAGREE)
 *   analyzeBytes(bytes, subtle)     raw-byte gates, hashing, pin (async)
 *   present(env, bytes) / run(env)  render + announce / the one guarded GET
 *
 * Loadable by the browser (defines `window.ICNRequirementEvidence`) and by node
 * (`module.exports`). Loading it has no side effects beyond that one name.
 */
(function (root, factory) {
  "use strict";
  var api = factory();
  if (typeof module === "object" && module && module.exports) { module.exports = api; }
  else { root.ICNRequirementEvidence = api; }
})(this, function () {
  "use strict";

  // ---------------------------------------------------------------------
  // The pinned file and its closed vocabulary.
  // ---------------------------------------------------------------------
  var FIXTURE_PATH = "fixtures/requirement-evidence/export.json";
  // SHA-256 of the exact RAW BYTES of FIXTURE_PATH. A second, independent
  // literal of the same value is pinned in requirement-evidence.test.cjs, and a
  // third in the producer's EXPORT_SHA256 (icn-governance/tests/ia_binding_rehearsal.rs,
  // a local worktree not on main); see fixtures/requirement-evidence/README.md.
  var PINNED_SHA256 = "7f1e83f4261ab50875f6b50e862cbaa94085aa69362fae866e86a8e5a02b490c";
  var FORMAT = "icn.ia-r0-requirement-export.v0-rehearsal";
  var BANNER = "synthetic rehearsal; no human voted";
  var DECLARED_BASE = "s47-accepted-ia-r0 (declared constant, not measured)";
  var REQ_DOMAIN = "icn.rehearsal.requirement.v0";
  var REQ_LAYOUT_VERSION = 1;
  var COMMIT_DOMAIN = "icn.authz-store.v0.reservation-request";

  // Rehearsal layout bounds (mirror ia_binding_rehearsal.rs).
  var MAX_TITLE = 64, MAX_DESCRIPTION = 512, MAX_LABEL = 32;
  var MAX_BYTES = 1 + 2 + MAX_LABEL + 8 + 2 + MAX_LABEL + 32 + 2 + MAX_TITLE + 2 + MAX_DESCRIPTION;
  var KINDS = ["reserve-capacity", "release-capacity"];
  var UNITS = ["units", "hours", "kilograms"];

  var TOP_KEYS = ["format", "synthetic", "banner", "provenance", "requirement", "context", "operation", "kernel", "outcomes", "limits"];
  var PROV_KEYS = ["generator", "run_mode", "declared_base", "hash_family", "layout_status", "text_limit"];
  var REQ_KEYS = ["layout_version", "domain", "bytes_hex", "asserted_rh_hex"];
  var CTX_KEYS = ["context_id_hex", "institution_label", "domain_label"];
  var OP_KEYS = ["operation_id_hex", "pool_revision_before", "pool_revision_after"];
  var KERNEL_KEYS = ["request_params_hash_hex", "request_commitment_hex", "effect_commitment_hex", "decoded_request"];
  var DECODED_KEYS = ["quantity", "unit", "pool_id_hex", "policy_hash_hex"];
  var OUTCOME_KEYS = ["name", "kind", "detail_code", "message", "state_changed"];
  var OUTCOME_KINDS = ["accepted", "refused_by_kernel", "refused_by_holder"];
  var CHECK_IDS = ["rh_vs_kernel", "rh_vs_asserted", "quantity", "unit", "pool", "request_commitment"];

  // Named refusals -> catalog key suffix `requirement.refuse.<code>`.
  var REFUSAL_CODES = [
    "empty_file", "bom_present", "not_ascii", "not_json", "not_object",
    "unknown_format", "not_synthetic", "bad_banner", "unexpected_key", "missing_key",
    "bad_field", "bad_hex", "unknown_layout_version", "unknown_domain", "bad_declared_base",
    "requirement_bytes", "operation_revision", "outcomes_inconsistent",
    "digest_unavailable", "digest_failed", "not_pinned_file", "binding_mismatch", "load_failed"
  ];

  // ---------------------------------------------------------------------
  // Small pure helpers.
  // ---------------------------------------------------------------------
  function isObj(o) { return !!o && typeof o === "object" && !Array.isArray(o); }
  function isCount(n) { return typeof n === "number" && isFinite(n) && n >= 0 && Math.floor(n) === n && n <= 9007199254740991; }
  function has(o, k) { return Object.prototype.hasOwnProperty.call(o, k); }
  function ref(code, detail) { return { code: code, detail: detail || "" }; }

  // A file-controlled string made safe to show in a technical-detail line.
  function safe(s, max) {
    var out = "", str = String(s);
    for (var i = 0; i < str.length && out.length < (max || 80); i++) {
      var c = str.charCodeAt(i);
      out += (c >= 0x20 && c <= 0x7e) ? str.charAt(i) : "?";
    }
    return out;
  }

  // The fixture-only GET guard: exactly ONE path is allowed.
  function isRequirementFixturePath(p) { return typeof p === "string" && p === FIXTURE_PATH; }

  function isPrintable(s) {
    if (typeof s !== "string") { return false; }
    for (var i = 0; i < s.length; i++) {
      var c = s.charCodeAt(i);
      if (c < 0x20 || c > 0x7e) { return false; }
    }
    return true;
  }

  var HEX64 = /^[0-9a-f]{64}$/;
  var HEXEVEN = /^(?:[0-9a-f]{2})*$/;

  // ---------------------------------------------------------------------
  // Bytes <-> hex, ASCII.
  // ---------------------------------------------------------------------
  function hexToBytes(hex) {
    var out = new Uint8Array(hex.length / 2);
    for (var i = 0; i < out.length; i++) { out[i] = parseInt(hex.substr(2 * i, 2), 16); }
    return out;
  }
  function bytesToHex(bytes) {
    var s = "";
    for (var i = 0; i < bytes.length; i++) { s += ("0" + bytes[i].toString(16)).slice(-2); }
    return s;
  }
  function asciiBytes(str) {
    var out = new Uint8Array(str.length);
    for (var i = 0; i < str.length; i++) { out[i] = str.charCodeAt(i); }
    return out;
  }
  function bytesToAscii(bytes) {
    var s = "";
    for (var i = 0; i < bytes.length; i++) { s += String.fromCharCode(bytes[i]); }
    return s;
  }
  function concat(parts) {
    var n = 0, i;
    for (i = 0; i < parts.length; i++) { n += parts[i].length; }
    var out = new Uint8Array(n), off = 0;
    for (i = 0; i < parts.length; i++) { out.set(parts[i], off); off += parts[i].length; }
    return out;
  }
  function u16be(n) { return new Uint8Array([(n >>> 8) & 255, n & 255]); }
  function u32be(n) { return new Uint8Array([(n >>> 24) & 255, (n >>> 16) & 255, (n >>> 8) & 255, n & 255]); }
  function u64be(n) {
    var big = BigInt(n), out = new Uint8Array(8);
    for (var i = 7; i >= 0; i--) { out[i] = Number(big & BigInt(255)); big = big >> BigInt(8); }
    return out;
  }

  // ---------------------------------------------------------------------
  // The strict decoder: equal to the Rust RehearsalReadableRequirementV0::decode.
  //   version(u8=0x01) || u16be len || kind label || u64be quantity ||
  //   u16be len || unit label || pool id (32) || u16be len || title ||
  //   u16be len || description
  // Closed kind/unit registries, bounded printable-ASCII text (0x20..0x7E),
  // quantity > 0, no trailing bytes. Returns { ok:true, value } or
  // { ok:false, error:<Rust variant name>, detail:<the Rust Debug text of the
  // variant, e.g. `ControlChar { field: "title", offset: 0 }`> }.
  // ---------------------------------------------------------------------
  function decodeRequirement(bytes) {
    var pos = 0;
    function err(error, detail) { return { ok: false, error: error, detail: detail || error }; }
    function take(n) {
      if (pos + n > bytes.length) { return null; }
      var s = bytes.subarray(pos, pos + n);
      pos += n;
      return s;
    }
    // length-prefixed field: the length bound is checked BEFORE the bytes are taken.
    function lp(max, field) {
      var b = take(2);
      if (!b) { return err("Truncated"); }
      var len = (b[0] << 8) | b[1];
      if (len > max) { return err("TextTooLong", 'TextTooLong { field: "' + field + '", max: ' + max + " }"); }
      var body = take(len);
      if (!body) { return err("Truncated"); }
      return { ok: true, bytes: body };
    }
    function checkText(field, b, max) {
      if (b.length === 0) { return err("TextEmpty", 'TextEmpty { field: "' + field + '" }'); }
      if (b.length > max) { return err("TextTooLong", 'TextTooLong { field: "' + field + '", max: ' + max + " }"); }
      for (var i = 0; i < b.length; i++) {
        if (b[i] >= 0x80) { return err("HighByte", 'HighByte { field: "' + field + '", offset: ' + i + " }"); }
        if (b[i] < 0x20 || b[i] > 0x7e) { return err("ControlChar", 'ControlChar { field: "' + field + '", offset: ' + i + " }"); }
      }
      return null;
    }
    var v = take(1);
    if (!v) { return err("Truncated"); }
    if (v[0] !== 1) { return err("BadVersion", "BadVersion(" + v[0] + ")"); }
    var kindB = lp(MAX_LABEL, "kind");
    if (!kindB.ok) { return kindB; }
    var kind = bytesToAscii(kindB.bytes);
    if (KINDS.indexOf(kind) === -1) { return err("UnknownKind"); }
    var q = take(8);
    if (!q) { return err("Truncated"); }
    var quantity = BigInt(0);
    for (var i = 0; i < 8; i++) { quantity = (quantity << BigInt(8)) | BigInt(q[i]); }
    if (quantity === BigInt(0)) { return err("ZeroQuantity"); }
    var unitB = lp(MAX_LABEL, "unit");
    if (!unitB.ok) { return unitB; }
    var unit = bytesToAscii(unitB.bytes);
    if (UNITS.indexOf(unit) === -1) { return err("UnknownUnit"); }
    var pool = take(32);
    if (!pool) { return err("Truncated"); }
    var titleB = lp(MAX_TITLE, "title");
    if (!titleB.ok) { return titleB; }
    var tErr = checkText("title", titleB.bytes, MAX_TITLE);
    if (tErr) { return tErr; }
    var descB = lp(MAX_DESCRIPTION, "description");
    if (!descB.ok) { return descB; }
    var dErr = checkText("description", descB.bytes, MAX_DESCRIPTION);
    if (dErr) { return dErr; }
    if (pos !== bytes.length) { return err("TrailingBytes", "TrailingBytes { extra: " + (bytes.length - pos) + " }"); }
    return {
      ok: true,
      value: {
        kind: kind, quantity: quantity, quantityText: quantity.toString(10), unit: unit,
        poolIdHex: bytesToHex(pool), title: bytesToAscii(titleB.bytes), description: bytesToAscii(descB.bytes)
      }
    };
  }

  // ---------------------------------------------------------------------
  // Hash preimages (pure). The hashing itself is async (WebCrypto).
  //   RH = SHA-256(u32be(len(domain)) || domain || bytes)
  //   request commitment = SHA-256(u32be(len(D)) || D || u16be(0) || context ||
  //     operation || pool || u64be(expected revision) || u64be(quantity) ||
  //     u32be(len(unit)) || unit || request params hash || policy hash)
  //   with D = "icn.authz-store.v0.reservation-request" (the kernel's own framing).
  // ---------------------------------------------------------------------
  function rhPreimage(domain, bytes) {
    var d = asciiBytes(domain);
    return concat([u32be(d.length), d, bytes]);
  }

  function commitmentPreimage(exp) {
    var d = asciiBytes(COMMIT_DOMAIN), unit = asciiBytes(exp.kernel.decoded_request.unit);
    return concat([
      u32be(d.length), d, u16be(0),
      hexToBytes(exp.context.context_id_hex), hexToBytes(exp.operation.operation_id_hex),
      hexToBytes(exp.kernel.decoded_request.pool_id_hex),
      u64be(exp.operation.pool_revision_before), u64be(exp.kernel.decoded_request.quantity),
      u32be(unit.length), unit,
      hexToBytes(exp.kernel.request_params_hash_hex), hexToBytes(exp.kernel.decoded_request.policy_hash_hex)
    ]);
  }

  // ---------------------------------------------------------------------
  // Checkers: each pure, each returns an ARRAY of refusals ({code, detail}),
  // so a file with one defect yields exactly one refusal and each checker can
  // be tested alone (a refusal by ANOTHER checker cannot mask a weakened one).
  // ---------------------------------------------------------------------
  function exactKeys(o, keys, where, out) {
    var present = Object.keys(o);
    present.forEach(function (k) { if (keys.indexOf(k) === -1) { out.push(ref("unexpected_key", where + ": " + safe(k))); } });
    keys.forEach(function (k) { if (!has(o, k)) { out.push(ref("missing_key", where + ": " + k)); } });
  }
  function objAt(o, key, where, out) {
    if (!has(o, key)) { return null; }          // reported as missing by exactKeys
    if (!isObj(o[key])) { out.push(ref("bad_field", where + " is not an object")); return null; }
    return o[key];
  }
  function hex64At(o, key, where, out) {
    if (!has(o, key)) { return; }
    if (typeof o[key] !== "string") { out.push(ref("bad_field", where + "." + key + " is not text")); }
    else if (!HEX64.test(o[key])) { out.push(ref("bad_hex", where + "." + key)); }
  }
  function textAt(o, key, where, min, max, out) {
    if (!has(o, key)) { return; }
    var s = o[key];
    if (typeof s !== "string" || !isPrintable(s) || s.length < min || s.length > max) { out.push(ref("bad_field", where + "." + key)); }
  }

  function checkTop(v) {
    var out = [];
    if (!isObj(v)) { return [ref("not_object")]; }
    exactKeys(v, TOP_KEYS, "top level", out);
    if (has(v, "format") && v.format !== FORMAT) { out.push(ref("unknown_format")); }
    if (has(v, "synthetic") && v.synthetic !== true) { out.push(ref("not_synthetic")); }
    if (has(v, "banner") && v.banner !== BANNER) { out.push(ref("bad_banner")); }
    return out;
  }

  function checkProvenance(v) {
    var out = [];
    if (!isObj(v) || !has(v, "provenance")) { return out; }
    var p = objAt(v, "provenance", "provenance", out);
    if (!p) { return out; }
    exactKeys(p, PROV_KEYS, "provenance", out);
    if (has(p, "declared_base") && p.declared_base !== DECLARED_BASE) { out.push(ref("bad_declared_base")); }
    ["generator", "run_mode", "hash_family", "layout_status", "text_limit"].forEach(function (k) { textAt(p, k, "provenance", 1, 300, out); });
    return out;
  }

  function checkRequirement(v) {
    var out = [];
    if (!isObj(v) || !has(v, "requirement")) { return out; }
    var r = objAt(v, "requirement", "requirement", out);
    if (!r) { return out; }
    exactKeys(r, REQ_KEYS, "requirement", out);
    if (has(r, "layout_version")) {
      if (typeof r.layout_version !== "number") { out.push(ref("bad_field", "requirement.layout_version")); }
      else if (r.layout_version !== REQ_LAYOUT_VERSION) { out.push(ref("unknown_layout_version", String(r.layout_version))); }
    }
    if (has(r, "domain")) {
      if (typeof r.domain !== "string") { out.push(ref("bad_field", "requirement.domain")); }
      else if (r.domain !== REQ_DOMAIN) { out.push(ref("unknown_domain", safe(r.domain))); }
    }
    if (has(r, "bytes_hex")) {
      if (typeof r.bytes_hex !== "string") { out.push(ref("bad_field", "requirement.bytes_hex is not text")); }
      else if (!HEXEVEN.test(r.bytes_hex)) { out.push(ref("bad_hex", "requirement.bytes_hex (uppercase, odd length or not hex)")); }
      else if (r.bytes_hex.length > 2 * MAX_BYTES) { out.push(ref("bad_hex", "requirement.bytes_hex is longer than any canonical requirement")); }
    }
    hex64At(r, "asserted_rh_hex", "requirement", out);
    return out;
  }

  // The canonical bytes themselves, decoded strictly. Returns { refusals, decoded }.
  function checkBytes(v) {
    var none = { refusals: [], decoded: null };
    if (!isObj(v) || !isObj(v.requirement) || typeof v.requirement.bytes_hex !== "string" ||
        !HEXEVEN.test(v.requirement.bytes_hex) || v.requirement.bytes_hex.length > 2 * MAX_BYTES) { return none; }
    var d = decodeRequirement(hexToBytes(v.requirement.bytes_hex));
    if (!d.ok) { return { refusals: [ref("requirement_bytes", d.detail)], decoded: null }; }
    return { refusals: [], decoded: d.value };
  }

  function checkContext(v) {
    var out = [];
    if (!isObj(v) || !has(v, "context")) { return out; }
    var c = objAt(v, "context", "context", out);
    if (!c) { return out; }
    exactKeys(c, CTX_KEYS, "context", out);
    hex64At(c, "context_id_hex", "context", out);
    textAt(c, "institution_label", "context", 1, 64, out);
    textAt(c, "domain_label", "context", 1, 64, out);
    return out;
  }

  function checkOperation(v) {
    var out = [];
    if (!isObj(v) || !has(v, "operation")) { return out; }
    var o = objAt(v, "operation", "operation", out);
    if (!o) { return out; }
    exactKeys(o, OP_KEYS, "operation", out);
    hex64At(o, "operation_id_hex", "operation", out);
    var ok = true;
    ["pool_revision_before", "pool_revision_after"].forEach(function (k) {
      if (has(o, k) && !isCount(o[k])) { out.push(ref("bad_field", "operation." + k)); ok = false; }
    });
    // The kernel's own reservation-record rule: the pool revision advances by exactly one.
    if (ok && has(o, "pool_revision_before") && has(o, "pool_revision_after") && o.pool_revision_after !== o.pool_revision_before + 1) {
      out.push(ref("operation_revision", o.pool_revision_before + " -> " + o.pool_revision_after));
    }
    return out;
  }

  function checkKernel(v) {
    var out = [];
    if (!isObj(v) || !has(v, "kernel")) { return out; }
    var k = objAt(v, "kernel", "kernel", out);
    if (!k) { return out; }
    exactKeys(k, KERNEL_KEYS, "kernel", out);
    ["request_params_hash_hex", "request_commitment_hex", "effect_commitment_hex"].forEach(function (key) { hex64At(k, key, "kernel", out); });
    var d = objAt(k, "decoded_request", "kernel.decoded_request", out);
    if (d) {
      exactKeys(d, DECODED_KEYS, "kernel.decoded_request", out);
      if (has(d, "quantity") && !(isCount(d.quantity) && d.quantity >= 1)) { out.push(ref("bad_field", "kernel.decoded_request.quantity")); }
      textAt(d, "unit", "kernel.decoded_request", 1, MAX_LABEL, out);
      hex64At(d, "pool_id_hex", "kernel.decoded_request", out);
      hex64At(d, "policy_hash_hex", "kernel.decoded_request", out);
    }
    return out;
  }

  function checkOutcomes(v) {
    var out = [];
    if (!isObj(v) || !has(v, "outcomes")) { return out; }
    if (!Array.isArray(v.outcomes) || v.outcomes.length < 1 || v.outcomes.length > 64) { return [ref("bad_field", "outcomes is not a list of 1 to 64")]; }
    v.outcomes.forEach(function (o, i) {
      var where = "outcomes[" + i + "]";
      if (!isObj(o)) { out.push(ref("bad_field", where + " is not an object")); return; }
      exactKeys(o, OUTCOME_KEYS, where, out);
      textAt(o, "name", where, 1, 120, out);
      textAt(o, "detail_code", where, 0, 96, out);
      textAt(o, "message", where, 0, 600, out);
      var kindOk = has(o, "kind") && typeof o.kind === "string" && OUTCOME_KINDS.indexOf(o.kind) !== -1;
      if (has(o, "kind") && !kindOk) { out.push(ref("bad_field", where + ".kind")); }
      var changedOk = has(o, "state_changed") && typeof o.state_changed === "boolean";
      if (has(o, "state_changed") && !changedOk) { out.push(ref("bad_field", where + ".state_changed")); }
      if (kindOk && changedOk) {
        if (o.kind === "accepted" && o.state_changed !== true) { out.push(ref("outcomes_inconsistent", where + ": accepted but state_changed is false")); }
        if (o.kind !== "accepted" && o.state_changed !== false) { out.push(ref("outcomes_inconsistent", where + ": a refusal with state_changed true")); }
        if (o.kind !== "accepted" && typeof o.detail_code === "string" && o.detail_code.length === 0) {
          out.push(ref("outcomes_inconsistent", where + ": a refusal without a detail code"));
        }
      }
    });
    return out;
  }

  function checkLimits(v) {
    if (!isObj(v) || !has(v, "limits")) { return []; }
    var l = v.limits;
    if (!Array.isArray(l) || l.length < 1 || l.length > 16) { return [ref("bad_field", "limits is not a list of 1 to 16")]; }
    var out = [];
    l.forEach(function (s, i) {
      if (typeof s !== "string" || !isPrintable(s) || s.length < 1 || s.length > 400) { out.push(ref("bad_field", "limits[" + i + "]")); }
    });
    return out;
  }

  // check(exp): the whole structural layer. Returns { refusals, decoded }.
  function check(v) {
    var top = checkTop(v);
    if (top.length === 1 && top[0].code === "not_object") { return { refusals: top, decoded: null }; }
    var b = checkBytes(v);
    var refusals = top.concat(checkProvenance(v), checkRequirement(v), b.refusals, checkContext(v),
      checkOperation(v), checkKernel(v), checkOutcomes(v), checkLimits(v));
    return { refusals: refusals, decoded: b.decoded };
  }

  // ---------------------------------------------------------------------
  // evaluate(exp, rhHex, commitHex): check, then EVERY comparison as data.
  //   rhHex     RH recomputed from exp.requirement.bytes_hex (see rhPreimage)
  //   commitHex request commitment recomputed from the export's own fields
  //             (see commitmentPreimage)
  // Returns { ok:false, refusals } or { ok:true, view }. A DISAGREE is NOT a
  // refusal of the file's shape: it is data in view.checks and sets
  // view.overall = "DISAGREE" (the page then withholds the requirement text).
  // ---------------------------------------------------------------------
  function evaluate(exp, rhHex, commitHex) {
    var c = check(exp);
    if (c.refusals.length) { return { ok: false, refusals: c.refusals }; }
    if (typeof rhHex !== "string" || !HEX64.test(rhHex) || typeof commitHex !== "string" || !HEX64.test(commitHex)) {
      return { ok: false, refusals: [ref("digest_failed", "a recomputed digest is not 64 lowercase hex")] };
    }
    var d = c.decoded, k = exp.kernel, kd = k.decoded_request;
    var rows = [
      ["rh_vs_kernel", rhHex, k.request_params_hash_hex],
      ["rh_vs_asserted", rhHex, exp.requirement.asserted_rh_hex],
      ["quantity", d.quantityText, String(kd.quantity)],
      ["unit", d.unit, kd.unit],
      ["pool", d.poolIdHex, kd.pool_id_hex],
      ["request_commitment", commitHex, k.request_commitment_hex]
    ];
    var checks = rows.map(function (r) { return { id: r[0], result: r[1] === r[2] ? "AGREE" : "DISAGREE", left: r[1], right: r[2] }; });
    var allAgree = checks.every(function (x) { return x.result === "AGREE"; });
    return {
      ok: true,
      view: {
        banner: exp.banner,
        provenance: exp.provenance,
        requirement: {
          layout_version: exp.requirement.layout_version, domain: exp.requirement.domain,
          bytes_hex: exp.requirement.bytes_hex, byte_length: exp.requirement.bytes_hex.length / 2,
          asserted_rh_hex: exp.requirement.asserted_rh_hex, recomputed_rh_hex: rhHex,
          decoded: d
        },
        context: exp.context,
        operation: exp.operation,
        kernel: exp.kernel,
        recomputed_commitment_hex: commitHex,
        checks: checks,
        overall: allAgree ? "AGREE" : "DISAGREE",
        outcomes: exp.outcomes,
        limits: exp.limits
      }
    };
  }

  // ---------------------------------------------------------------------
  // Async layer: the raw-byte gates, WebCrypto, and the SHA-256 pin.
  // ---------------------------------------------------------------------
  function digestHex(subtle, bytes) {
    return subtle.digest("SHA-256", bytes).then(function (buf) { return bytesToHex(new Uint8Array(buf)); });
  }

  function fail(refusals, extra) {
    var r = { ok: false, code: refusals[0].code, detail: refusals[0].detail, refusals: refusals };
    if (extra) { Object.keys(extra).forEach(function (k) { r[k] = extra[k]; }); }
    return r;
  }

  // Gates over the raw bytes, in this order: empty -> byte-order mark -> any
  // non-ASCII byte -> JSON -> structure + strict decode -> WebCrypto present ->
  // hashes -> the SHA-256 pin over the raw bytes -> the comparisons. A refusal
  // by an earlier gate names the file by that gate.
  function analyzeBytes(bytes, subtle) {
    if (!bytes || typeof bytes.length !== "number" || bytes.length === 0) { return Promise.resolve(fail([ref("empty_file")])); }
    if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) { return Promise.resolve(fail([ref("bom_present")])); }
    for (var i = 0; i < bytes.length; i++) {
      if (bytes[i] >= 0x80) { return Promise.resolve(fail([ref("not_ascii", "byte offset " + i)])); }
    }
    var exp;
    try { exp = JSON.parse(bytesToAscii(bytes)); } catch (e) { return Promise.resolve(fail([ref("not_json")])); }
    var c = check(exp);
    if (c.refusals.length) { return Promise.resolve(fail(c.refusals)); }
    if (!subtle || typeof subtle.digest !== "function") { return Promise.resolve(fail([ref("digest_unavailable")])); }
    var rhIn = rhPreimage(exp.requirement.domain, hexToBytes(exp.requirement.bytes_hex));
    var cmIn = commitmentPreimage(exp);
    var hashes;
    // A digest function that throws synchronously is a failed digest, not a crash.
    try { hashes = Promise.all([digestHex(subtle, bytes), digestHex(subtle, rhIn), digestHex(subtle, cmIn)]); }
    catch (e0) { return Promise.resolve(fail([ref("digest_failed", safe(e0 && e0.message ? e0.message : e0))])); }
    return hashes.then(function (h) {
      var sha = h[0];
      if (sha !== PINNED_SHA256) { return fail([ref("not_pinned_file", "sha256 " + sha)]); }
      var ev = evaluate(exp, h[1], h[2]);
      if (!ev.ok) { return fail(ev.refusals); }
      return { ok: true, code: null, detail: "", view: ev.view, sha256: sha };
    }, function (e) {
      return fail([ref("digest_failed", safe(e && e.message ? e.message : e))]);
    });
  }

  // ---------------------------------------------------------------------
  // Rendering. All chrome comes from the catalog via `t`.
  // ---------------------------------------------------------------------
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

  function setState(env, state) { env.body.setAttribute("data-state", state); }

  function announce(env, assertive, text) {
    env.announce.textContent = "";
    env.alert.textContent = "";
    (assertive ? env.alert : env.announce).textContent = text;
  }

  // A labelled block: a section named by its own heading.
  function block(el, id, cls, headingText) {
    var s = el("section", { id: id, class: "decision-block " + cls, "aria-labelledby": id + "-h" });
    s.appendChild(el("h3", { id: id + "-h", text: headingText }));
    return s;
  }
  function addRow(el, dl, label, valueNode, rowAttrs) {
    dl.appendChild(el("dt", { text: label }));
    var dd = el("dd", rowAttrs || null);
    dd.appendChild(valueNode);
    dl.appendChild(dd);
  }

  function renderCommon(env, view, withheld) {
    var el = makeEl(env.document), t = env.t, body = env.body;
    clearNode(body);
    setState(env, withheld ? "disagree" : "shown");
    body.appendChild(el("p", { id: "requirement-synthetic", class: "explain boundary", "data-note": "synthetic", text: t("requirement.syntheticNote") }));

    var ban = block(el, "req-banner", "req-banner", t("requirement.banner.heading"));
    ban.appendChild(el("p", { class: "muted", text: t("requirement.verbatim") }));
    ban.appendChild(el("p", { "data-export": "banner", text: view.banner }));
    body.appendChild(ban);

    var r = view.requirement, d = r.decoded;
    if (!withheld) {
      var canon = block(el, "req-canonical", "req-canonical", t("requirement.canon.heading"));
      canon.setAttribute("data-provenance", "canonical");
      canon.appendChild(el("p", { class: "explain", text: t("requirement.canon.lead") }));
      var cdl = el("dl", { class: "kv", "data-canonical-fields": "" });
      addRow(el, cdl, t("requirement.canon.kind"), el("code", { text: d.kind }), { "data-canonical": "kind" });
      addRow(el, cdl, t("requirement.canon.quantity"), el("span", { text: d.quantityText }), { "data-canonical": "quantity" });
      addRow(el, cdl, t("requirement.canon.unit"), el("code", { text: d.unit }), { "data-canonical": "unit" });
      addRow(el, cdl, t("requirement.canon.pool"), el("code", { text: d.poolIdHex }), { "data-canonical": "pool" });
      addRow(el, cdl, t("requirement.canon.title"), el("span", { text: d.title }), { "data-canonical": "title" });
      addRow(el, cdl, t("requirement.canon.description"), el("span", { text: d.description }), { "data-canonical": "description" });
      canon.appendChild(cdl);
      var det = el("details", { "data-bytes": "" });
      det.appendChild(el("summary", { text: t("requirement.canon.showBytes") }));
      det.appendChild(el("p", { class: "muted", text: t("requirement.canon.bytesLead", { n: r.byte_length }) }));
      det.appendChild(el("code", { class: "req-hex", "data-bytes-hex": "", text: r.bytes_hex }));
      canon.appendChild(det);
      body.appendChild(canon);

      var expl = block(el, "req-explanation", "req-explanation", t("requirement.expl.heading"));
      expl.setAttribute("data-provenance", "explanation");
      expl.appendChild(el("p", { class: "muted", text: t("requirement.expl.lead") }));
      expl.appendChild(el("p", { "data-explanation": "", text: t("requirement.expl." + d.kind, { quantity: d.quantityText, unit: d.unit, pool: d.poolIdHex.slice(0, 8) }) }));
      body.appendChild(expl);
    } else {
      body.appendChild(el("p", { id: "requirement-withheld", class: "decision-state warn", "data-refusal-code": "binding_mismatch", text: "⚠ " + t("requirement.disagree.withheld") }));
    }

    var ctx = block(el, "req-context", "req-context", t("requirement.ctx.heading"));
    ctx.appendChild(el("p", { class: "muted", text: t("requirement.ctx.lead") }));
    var xdl = el("dl", { class: "kv" });
    addRow(el, xdl, t("requirement.ctx.contextId"), el("code", { class: "req-hex", text: view.context.context_id_hex }), { "data-export": "context-id" });
    addRow(el, xdl, t("requirement.ctx.institution"), el("span", { text: view.context.institution_label }), { "data-export": "institution-label" });
    addRow(el, xdl, t("requirement.ctx.domain"), el("span", { text: view.context.domain_label }), { "data-export": "domain-label" });
    addRow(el, xdl, t("requirement.ctx.operationId"), el("code", { class: "req-hex", text: view.operation.operation_id_hex }), { "data-export": "operation-id" });
    addRow(el, xdl, t("requirement.ctx.revBefore"), el("span", { text: String(view.operation.pool_revision_before) }), { "data-export": "rev-before" });
    addRow(el, xdl, t("requirement.ctx.revAfter"), el("span", { text: String(view.operation.pool_revision_after) }), { "data-export": "rev-after" });
    ctx.appendChild(xdl);
    ctx.appendChild(el("p", { class: "muted", text: t("requirement.ctx.labelNote") }));
    body.appendChild(ctx);

    var rh = block(el, "req-hash", "req-hash", t("requirement.rh.heading"));
    rh.appendChild(el("p", { class: "explain", text: t("requirement.rh.how") }));
    var hdl = el("dl", { class: "kv" });
    addRow(el, hdl, t("requirement.rh.domain"), el("code", { text: r.domain }), { "data-export": "domain" });
    addRow(el, hdl, t("requirement.rh.recomputed"), el("code", { class: "req-hex", text: r.recomputed_rh_hex }), { "data-hash": "recomputed" });
    addRow(el, hdl, t("requirement.rh.asserted"), el("code", { class: "req-hex", text: r.asserted_rh_hex }), { "data-hash": "asserted" });
    addRow(el, hdl, t("requirement.rh.family"), el("span", { text: view.provenance.hash_family }), { "data-export": "hash-family" });
    addRow(el, hdl, t("requirement.rh.layout"), el("span", { text: view.provenance.layout_status }), { "data-export": "layout-status" });
    addRow(el, hdl, t("requirement.rh.textLimit"), el("span", { text: view.provenance.text_limit }), { "data-export": "text-limit" });
    rh.appendChild(hdl);
    body.appendChild(rh);

    var kn = block(el, "req-kernel", "req-kernel", t("requirement.kernel.heading"));
    kn.appendChild(el("p", { class: "muted", text: t("requirement.kernel.lead") }));
    var kdl = el("dl", { class: "kv" });
    var kk = view.kernel, kq = kk.decoded_request;
    addRow(el, kdl, t("requirement.kernel.paramsHash"), el("code", { class: "req-hex", text: kk.request_params_hash_hex }), { "data-kernel": "params-hash" });
    addRow(el, kdl, t("requirement.kernel.commitment"), el("code", { class: "req-hex", text: kk.request_commitment_hex }), { "data-kernel": "commitment" });
    addRow(el, kdl, t("requirement.kernel.effect"), el("code", { class: "req-hex", text: kk.effect_commitment_hex }), { "data-kernel": "effect" });
    addRow(el, kdl, t("requirement.kernel.quantity"), el("span", { text: String(kq.quantity) }), { "data-kernel": "quantity" });
    addRow(el, kdl, t("requirement.kernel.unit"), el("code", { text: kq.unit }), { "data-kernel": "unit" });
    addRow(el, kdl, t("requirement.kernel.pool"), el("code", { class: "req-hex", text: kq.pool_id_hex }), { "data-kernel": "pool" });
    addRow(el, kdl, t("requirement.kernel.policy"), el("code", { class: "req-hex", text: kq.policy_hash_hex }), { "data-kernel": "policy" });
    kn.appendChild(kdl);
    kn.appendChild(el("p", { class: "muted", "data-note": "effect-unchecked", text: t("requirement.kernel.effectNote") }));
    body.appendChild(kn);

    var ck = block(el, "req-checks", "req-checks", t("requirement.checks.heading"));
    ck.appendChild(el("p", { class: "explain", "data-note": "agree-meaning", text: t("requirement.checks.meaning") }));
    ck.appendChild(el("p", { class: "muted", "data-note": "no-person", text: t("requirement.noPerson") }));
    var ul = el("ul", { class: "req-checks", "data-checks": "" });
    view.checks.forEach(function (c) {
      var agree = c.result === "AGREE";
      var li = el("li", { class: "decision-block", "data-check": c.id, "data-result": c.result });
      li.appendChild(el("p", { text: t("requirement.check." + c.id) }));
      li.appendChild(el("p", { class: "decision-state " + (agree ? "ok" : "warn"), "data-check-result": "", text: (agree ? "✓ " : "✗ ") + c.result }));
      var ldl = el("dl", { class: "kv" });
      addRow(el, ldl, t("requirement.check.left"), el("code", { class: "req-hex", text: c.left }), { "data-side": "left" });
      addRow(el, ldl, t("requirement.check.right"), el("code", { class: "req-hex", text: c.right }), { "data-side": "right" });
      li.appendChild(ldl);
      ul.appendChild(li);
    });
    ck.appendChild(ul);
    ck.appendChild(el("p", { class: "decision-state " + (withheld ? "warn" : "ok"), "data-overall": view.overall,
      text: (withheld ? "✗ " : "✓ ") + t(withheld ? "requirement.checks.overallDisagree" : "requirement.checks.overallAgree", { n: view.checks.length }) }));
    body.appendChild(ck);

    if (!withheld) {
      var oc = block(el, "req-outcomes", "req-outcomes", t("requirement.outcomes.heading"));
      oc.appendChild(el("p", { class: "muted", text: t("requirement.outcomes.lead") }));
      var ol = el("ol", { class: "req-outcomes", "data-outcomes": "" });
      view.outcomes.forEach(function (o, i) {
        var li = el("li", { class: "decision-block", "data-outcome": String(i + 1), "data-kind": o.kind, "data-state-changed": o.state_changed ? "yes" : "no" });
        var odl = el("dl", { class: "kv" });
        addRow(el, odl, t("requirement.outcomes.name"), el("span", { text: o.name }), { "data-export": "outcome-name" });
        var res = el("span");
        res.appendChild(el("span", { class: "outcome-word", text: (o.kind === "accepted" ? "● " : "⚠ ") + t("requirement.okind." + o.kind) + " " }));
        res.appendChild(el("code", { text: o.kind }));
        addRow(el, odl, t("requirement.outcomes.result"), res, { "data-outcome-kind": o.kind });
        addRow(el, odl, t("requirement.outcomes.detail"), el("code", { text: o.detail_code }), { "data-export": "outcome-detail" });
        addRow(el, odl, t("requirement.outcomes.message"), el("span", { text: o.message }), { "data-export": "outcome-message" });
        addRow(el, odl, t("requirement.outcomes.changed"), el("span", { text: t(o.state_changed ? "requirement.statechanged.yes" : "requirement.statechanged.no") }), { "data-export": "outcome-changed" });
        li.appendChild(odl);
        ol.appendChild(li);
      });
      oc.appendChild(ol);
      body.appendChild(oc);
    }

    var lim = block(el, "req-limits", "req-limits", t("requirement.limits.heading"));
    lim.appendChild(el("p", { class: "muted", text: t("requirement.limits.lead") }));
    var lul = el("ul", { "data-limits": "" });
    view.limits.forEach(function (s) { lul.appendChild(el("li", { "data-export": "limit", text: s })); });
    lim.appendChild(lul);
    lim.appendChild(el("p", { class: "explain", "data-note": "holder-limit", text: t("requirement.limits.holder") }));
    lim.appendChild(el("p", { class: "explain", "data-note": "no-person-limits", text: t("requirement.noPerson") }));
    body.appendChild(lim);
  }

  function renderRefused(env, result) {
    var el = makeEl(env.document), t = env.t;
    clearNode(env.body);
    setState(env, "refused");
    var reason = t("requirement.refuse." + result.code);
    env.body.appendChild(el("p", { id: "requirement-refusal", class: "decision-state warn", "data-refusal-code": result.code, text: "⚠ " + reason }));
    env.body.appendChild(el("p", { class: "explain", "data-note": "refused-lead", text: t("requirement.refused.lead") }));
    env.body.appendChild(el("p", { class: "explain", "data-note": "refused-read", text: t("requirement.refused.read") }));
    var det = el("details");
    det.appendChild(el("summary", { text: t("requirement.showTechnical") }));
    var dl = el("dl", { class: "kv" });
    dl.appendChild(el("dt", { text: t("requirement.kv.refusalCode") }));
    dl.appendChild(el("dd", { text: result.code }));
    dl.appendChild(el("dt", { text: t("requirement.kv.detail") }));
    dl.appendChild(el("dd", { "data-detail": "", text: safe(result.detail || "") }));
    dl.appendChild(el("dt", { text: t("requirement.kv.fixtureFile") }));
    dl.appendChild(el("dd", { text: FIXTURE_PATH }));
    det.appendChild(dl);
    env.body.appendChild(det);
    return reason;
  }

  // present(env, bytes): analyze + render one fetched file's raw bytes. One
  // live-region message per state: polite when shown, assertive otherwise.
  function present(env, bytes) {
    return analyzeBytes(bytes, env.subtle).then(function (res) {
      if (res.ok && res.view.overall === "AGREE") {
        renderCommon(env, res.view, false);
        announce(env, false, env.t("requirement.announce.shown", { n: res.view.checks.length }));
        return { state: "shown", code: null };
      }
      if (res.ok) {
        renderCommon(env, res.view, true);
        announce(env, true, env.t("requirement.announce.disagree"));
        return { state: "disagree", code: "binding_mismatch" };
      }
      var reason = renderRefused(env, res);
      announce(env, true, env.t("requirement.announce.refused", { reason: reason }));
      return { state: "refused", code: res.code };
    });
  }

  function loadFailed(env, message) {
    var reason = renderRefused(env, { ok: false, code: "load_failed", detail: message });
    announce(env, true, env.t("requirement.announce.refused", { reason: reason }));
    return { state: "refused", code: "load_failed" };
  }

  // run(env): the one guarded GET, then present(). env = { document, t, fetch,
  // path, body, announce, alert, subtle }. `fetch` is called ONLY after the guard.
  function run(env) {
    clearNode(env.body);
    setState(env, "loading");
    env.announce.textContent = "";
    env.alert.textContent = "";
    var el = makeEl(env.document);
    env.body.appendChild(el("p", { class: "muted", text: env.t("requirement.loading") }));
    if (!isRequirementFixturePath(env.path)) { return Promise.resolve(loadFailed(env, "path is not the pinned fixture")); }
    var request;
    try { request = env.fetch(env.path); } catch (e) { return Promise.resolve(loadFailed(env, String(e && e.message ? e.message : e))); }
    return request.then(function (resp) {
      if (!resp || !resp.ok) { throw new Error("HTTP " + (resp && resp.status)); }
      // Raw bytes only. There is deliberately NO fallback to resp.text().
      if (typeof resp.arrayBuffer !== "function") { throw new Error("no arrayBuffer on the response"); }
      return resp.arrayBuffer();
    }).then(function (buf) {
      return present(env, new Uint8Array(buf));
    }).catch(function (err) {
      // Any failure (a load error, or a defect while rendering) ends in a named refusal,
      // never in a page stuck on "loading".
      return loadFailed(env, err && err.message ? err.message : String(err));
    });
  }

  return {
    FIXTURE_PATH: FIXTURE_PATH,
    PINNED_SHA256: PINNED_SHA256,
    FORMAT: FORMAT,
    BANNER: BANNER,
    DECLARED_BASE: DECLARED_BASE,
    REQ_DOMAIN: REQ_DOMAIN,
    COMMIT_DOMAIN: COMMIT_DOMAIN,
    KINDS: KINDS.slice(),
    UNITS: UNITS.slice(),
    OUTCOME_KINDS: OUTCOME_KINDS.slice(),
    CHECK_IDS: CHECK_IDS.slice(),
    REFUSAL_CODES: REFUSAL_CODES.slice(),
    MAX_BYTES: MAX_BYTES,
    isRequirementFixturePath: isRequirementFixturePath,
    hexToBytes: hexToBytes,
    bytesToHex: bytesToHex,
    decodeRequirement: decodeRequirement,
    rhPreimage: rhPreimage,
    commitmentPreimage: commitmentPreimage,
    checkTop: checkTop,
    checkProvenance: checkProvenance,
    checkRequirement: checkRequirement,
    checkBytes: checkBytes,
    checkContext: checkContext,
    checkOperation: checkOperation,
    checkKernel: checkKernel,
    checkOutcomes: checkOutcomes,
    checkLimits: checkLimits,
    check: check,
    evaluate: evaluate,
    analyzeBytes: analyzeBytes,
    present: present,
    run: run
  };
});
