/* ICN Member Shell — readable-requirement presenter v0: decode, cross-check, render.
 *
 * Demo-only surface `?mode=demo&surface=requirement` (see README). It shows,
 * read only, ONE readable requirement from a synthetic local rehearsal (IA-R0)
 * and checks it independently of the producer: the requirement is decoded
 * from the exact canonical bytes in the file by a strict decoder equal to the
 * rehearsal's, the hash those bytes should have is RECOMPUTED here with
 * WebCrypto SHA-256, and that hash (and the decoded numbers) are compared with
 * what the file says the kernel record carries. "AGREE" means ONLY that the
 * displayed bytes hash to the value the file says the kernel record carries.
 * Nothing on this page says or implies that a person saw, understood, chose or
 * approved anything; the file is a derived, unsigned, custodian-local summary.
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
 *  - Fail closed: anything that is not the pinned, closed-schema, semantically
 *    valid export whose recomputed hashes AGREE is refused with a named
 *    reason, and the requirement text is NOT shown. Outcome text is never
 *    rendered as free prose: each outcome's reading is page-authored, chosen by
 *    its validated detail code from a closed catalog; the file's own message is
 *    shown only after it matched that code's closed wording, labelled as recorded
 *    text that this page does not interpret. WebCrypto absent (a
 *    non-secure origin) is a named refusal, never an AGREE.
 *
 * Layers (each pure and separately testable):
 *   decodeRequirement(bytes)        strict decoder (== Rust RehearsalReadableRequirementV0::decode)
 *   scanJson(text)                  strict JSON scan over the raw bytes: duplicate keys, ambiguous numbers
 *   check(exp)                      closed schema + decode -> every refusal found (array)
 *   validateExport(bytes|parsed)    check + SEMANTIC validation (closed outcome / limit / provenance catalogs,
 *                                   message wording and values, effect-commitment shape) -> EVERY refusal.
 *                                   Independent of the SHA-256 pin: the pin is a consistency check in the same
 *                                   origin as this code, never the only defence against a malformed file.
 *   evaluate(exp, rhHex, commitHex) check + every comparison as data (AGREE/DISAGREE)
 *   analyzeBytes(bytes, subtle)     raw-byte gates, hashing, pin, validateExport (async)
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
  // Largest number a JSON number may carry here: 2^53 - 1. A larger quantity (the
  // requirement bytes hold a u64) cannot be written as a JSON number without loss,
  // so the file is refused BY NAME (`number_out_of_range`), deliberately: this
  // format would need the quantity as a decimal string before such a value is legal.
  var MAX_JSON_INT = "9007199254740991";

  // The closed provenance wording of the pinned export (a changed value is refused by name).
  var PROVENANCE_CLOSED = {
    generator: "icn/crates/icn-governance/tests/ia_binding_rehearsal.rs",
    run_mode: "local rehearsal; test-held synthetic keys",
    hash_family: "SHA-256 over u32be(len(domain)) || domain || bytes; NOT the BLAKE3 canonical-encoding family; owner decision OD-C1 pending",
    layout_status: "rehearsal-local, non-normative; owner decision OD-C2 pending",
    text_limit: "printable ASCII only (0x20 to 0x7E); unsolved for real text"
  };

  // The closed set of limitations. The file must carry exactly these, each once, in this order
  // (`fileText` is VALIDATION DATA: the exact wording the pinned export uses, never rendered). The
  // page renders its OWN sentence for each validated id, from the catalog key `requirement.limit.<id>`.
  // The dishonest-holder limit is `holder_not_defended`.
  var LIMITS = [
    { id: "no_person", fileText: "no person saw, understood or approved anything: no human voted and the deciders are synthetic keys" },
    { id: "holder_not_defended", fileText: "LIMIT-NOT-DEFENDED (t_ia_09): a holder that does not run the holder rule can sign what its user was not shown, and the kernel accepts what was signed" },
    { id: "hash_not_comprehension", fileText: "hash agreement shows binding between the displayed bytes and the committed request, not comprehension" },
    { id: "no_custody_receipt", fileText: "no device custody, enrollment delivery, evaluation-position pin, application identity or acceptance receipt is shown; the reservation record is unsigned and custodian-local" },
    { id: "ascii_not_solved", fileText: "the printable-ASCII restriction avoids free-text rendering attacks (normalisation, bidirectional text, homoglyphs, invisible characters); it does not solve them" }
  ];

  // The closed catalog of outcome detail codes: the result class each belongs to and the catalog key of
  // the reading this page shows for it (`requirement.olabel.<label>`).
  var OUTCOME_CODES = {
    "Committed": { kind: "accepted", label: "committed" },
    "StalePool": { kind: "refused_by_kernel", label: "stale_pool" },
    "Authorization/Replayed": { kind: "refused_by_kernel", label: "replayed" },
    "InvalidInput": { kind: "refused_by_kernel", label: "invalid_input" },
    "Authorization/Log/RuleRefused/ActNotBound": { kind: "refused_by_kernel", label: "act_not_bound" },
    "Authorization/Log/SubjectMatterNotBoundToEffect": { kind: "refused_by_kernel", label: "subject_matter" },
    "Authorization/Log/Vote/VoteRefused/Act/Refused/DeviceNotAuthorized": { kind: "refused_by_kernel", label: "device_not_authorized" },
    "Authorization/Log/Vote/VoteRefused/Act/Refused/CapabilityNotGranted/Sign": { kind: "refused_by_kernel", label: "capability_not_granted" },
    "RequirementMismatch": { kind: "refused_by_holder", label: "requirement_mismatch" },
    "QuantityMismatch": { kind: "refused_by_holder", label: "quantity_mismatch" },
    "ContextMismatch": { kind: "refused_by_holder", label: "context_mismatch" },
    "UnknownPayloadDomain": { kind: "refused_by_holder", label: "unknown_payload_domain" },
    "ShownChoiceMismatch": { kind: "refused_by_holder", label: "shown_choice_mismatch" }
  };

  // The closed scenario names: each belongs to exactly one detail code and one wording template (MSG below).
  var OUTCOME_NAMES = {
    "reservation-accepted": ["Committed", "committed"],
    "kernel-stale-pool-revision-moved": ["StalePool", "stale_moved"],
    "kernel-stale-pool-revision-future": ["StalePool", "stale_future"],
    "kernel-replayed-operation": ["Authorization/Replayed", "replayed"],
    "kernel-substituted-quantity": ["InvalidInput", "not_bound_effect"],
    "kernel-substituted-requirement-hash": ["InvalidInput", "not_bound_effect"],
    "kernel-substituted-operation-id": ["InvalidInput", "not_named_ctx_op"],
    "kernel-substituted-request-context": ["InvalidInput", "not_named_ctx_op"],
    "kernel-act-names-other-context": ["Authorization/Log/RuleRefused/ActNotBound", "act_not_bound"],
    "kernel-vote-for-other-effect": ["Authorization/Log/RuleRefused/ActNotBound", "act_not_bound"],
    "kernel-subject-matter-not-bound-to-effect": ["Authorization/Log/SubjectMatterNotBoundToEffect", "subject_matter"],
    "kernel-unenrolled-key": ["Authorization/Log/Vote/VoteRefused/Act/Refused/DeviceNotAuthorized", "device_not_authorized"],
    "kernel-key-without-sign-grant": ["Authorization/Log/Vote/VoteRefused/Act/Refused/CapabilityNotGranted/Sign", "capability_not_granted"],
    "holder-substituted-description": ["RequirementMismatch", "h_requirement"],
    "holder-substituted-numbers-displayed": ["RequirementMismatch", "h_requirement"],
    "holder-substituted-numbers-in-request": ["QuantityMismatch", "h_quantity"],
    "holder-wrong-context": ["ContextMismatch", "h_context"],
    "holder-unknown-payload-domain": ["UnknownPayloadDomain", "h_domain"],
    "holder-wrong-vote-choice": ["ShownChoiceMismatch", "h_choice"]
  };

  // The closed wording of each outcome message. A template is a list of fixed text and typed holes
  // ({ n: name, t: type }); a hole's value is checked against the export's own validated values
  // (`ok`). A message that does not fit the template is `outcome_message_unrecognised`; one that fits
  // but contradicts the export is `outcome_message_inconsistent`. Matching is one pass over the text
  // with indexOf, no backtracking.
  var COUNT_RE = /^(?:0|[1-9][0-9]{0,14})$/;
  var UNKNOWN_PAYLOAD_DOMAINS = ["icn.session.sign-in.v0"];
  var CHOICES = ["For", "Against", "Abstain"];
  var MSG = {
    committed: { parts: ["reservation committed: quantity ", { n: "q", t: "count" }, " ", { n: "unit", t: "unit" }, " from pool revision ", { n: "b", t: "count" }, " to ", { n: "a", t: "count" }],
      ok: function (h, c) { return h.q === c.q && h.unit === c.unit && Number(h.b) === c.before && Number(h.a) === c.after; } },
    stale_moved: { parts: ["stale pool revision: expected ", { n: "e", t: "count" }, ", actual ", { n: "a", t: "count" }],
      ok: function (h, c) { return Number(h.a) === c.after && Number(h.e) < Number(h.a); } },
    stale_future: { parts: ["stale pool revision: expected ", { n: "e", t: "count" }, ", actual ", { n: "a", t: "count" }],
      ok: function (h, c) { return Number(h.a) === c.after && Number(h.e) > Number(h.a); } },
    replayed: { parts: ["authorization refused: operation already consumed by this authorization"] },
    not_bound_effect: { parts: ["invalid reservation input: authorization effect does not bind the reservation request"] },
    not_named_ctx_op: { parts: ["invalid reservation input: authorization does not name the request context and operation"] },
    act_not_bound: { parts: ["authorization refused: checkpointed verification refused: at 1: rule refused: act is bound to another context or subject matter"] },
    subject_matter: { parts: ["authorization refused: checkpointed verification refused: subject matter is not bound to the effect"] },
    device_not_authorized: { parts: ["authorization refused: checkpointed verification refused: at 1: vote refused: vote refused by the N4 verifier: device authority refused: device holds no grant from this subject at the evaluated position"] },
    capability_not_granted: { parts: ["authorization refused: checkpointed verification refused: at 1: vote refused: vote refused by the N4 verifier: device authority refused: device grant does not carry capability Sign"] },
    h_requirement: { parts: ["holder refused: the displayed requirement hashes to ", { n: "shown", t: "hex64" }, " but the request commits to ", { n: "req", t: "hex64" }],
      ok: function (h, c) { return h.shown !== h.req && c.rhs.indexOf(h.req) !== -1; } },
    h_quantity: { parts: ["holder refused: the requirement bytes say quantity ", { n: "bytes", t: "count" }, " but the request says ", { n: "req", t: "count" }],
      ok: function (h, c) { return h.bytes === c.q && h.req !== h.bytes; } },
    h_context: { parts: ["holder refused: the act names another context than the request"] },
    h_domain: { parts: ["holder refused: unknown payload domain ", { n: "d", t: "domain" }],
      ok: function (h) { return h.d !== REQ_DOMAIN; } },
    h_choice: { parts: ["holder refused: displayed vote choice ", { n: "shown", t: "choice" }, " differs from the act's ", { n: "act", t: "choice" }],
      ok: function (h) { return h.shown !== h.act; } }
  };

  // Named refusals -> catalog key suffix `requirement.refuse.<code>`.
  var REFUSAL_CODES = [
    "empty_file", "bom_present", "not_ascii", "not_json", "not_object",
    "unknown_format", "not_synthetic", "bad_banner", "unexpected_key", "missing_key",
    "bad_field", "bad_hex", "unknown_layout_version", "unknown_domain", "bad_declared_base",
    "requirement_bytes", "operation_revision", "outcomes_inconsistent",
    "digest_unavailable", "digest_failed", "not_pinned_file", "binding_mismatch", "load_failed",
    // parse stage (strict scan over the raw bytes)
    "duplicate_key", "bad_number", "number_out_of_range",
    // semantic layer (validateExport; independent of the SHA-256 pin)
    "provenance_changed", "outcomes_no_accepted", "outcomes_multiple_accepted", "outcome_name_duplicate",
    "outcome_unknown_name", "outcome_unknown_code", "outcome_classification",
    "outcome_message_unrecognised", "outcome_message_inconsistent",
    "effect_commitment_invalid", "limits_missing", "limits_changed",
    "outcomes_incomplete", "context_label_changed"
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
  // Strict scan of the raw JSON text. JSON.parse keeps the LAST of two equal keys and
  // reads `4.0`, `4e0`, `-0` and `00004`-style numbers as plain numbers (and rounds
  // anything above 2^53), so none of those can be seen after parsing. This scan walks
  // the text once (no regular expression over it, no backtracking) and refuses, by name:
  //   duplicate_key       the same key twice in one object (compared AFTER escape decoding)
  //   bad_number          a negative number or `-0`, a fraction, an exponent, a leading zero
  //   number_out_of_range an integer above 2^53 - 1
  //   not_json            any other syntax error, or nesting deeper than 32
  // It decides nothing else; JSON.parse still builds the value.
  // ---------------------------------------------------------------------
  function scanJson(text) {
    var pos = 0, n = text.length;
    function bad(code, detail) { return { ok: false, code: code, detail: detail || "" }; }
    function ws() {
      while (pos < n) {
        var c = text.charCodeAt(pos);
        if (c === 0x20 || c === 0x09 || c === 0x0a || c === 0x0d) { pos++; } else { break; }
      }
    }
    function isDigit(c) { return c >= 48 && c <= 57; }
    // returns { value } or { err }
    function str() {
      pos++;                                       // the opening quote
      var parts = [], from = pos;
      while (pos < n) {
        var c = text.charCodeAt(pos);
        if (c === 0x22) { parts.push(text.slice(from, pos)); pos++; return { value: parts.join("") }; }
        if (c < 0x20) { return { err: bad("not_json", "control character in a string") }; }
        if (c === 0x5c) {
          parts.push(text.slice(from, pos));
          var e = text.charAt(pos + 1);
          var map = { '"': '"', "\\": "\\", "/": "/", b: "\b", f: "\f", n: "\n", r: "\r", t: "\t" };
          if (e === "u") {
            var h = text.slice(pos + 2, pos + 6), k;
            if (h.length !== 4) { return { err: bad("not_json", "bad unicode escape") }; }
            for (k = 0; k < 4; k++) {
              var hc = h.charCodeAt(k);
              if (!(isDigit(hc) || (hc >= 65 && hc <= 70) || (hc >= 97 && hc <= 102))) { return { err: bad("not_json", "bad unicode escape") }; }
            }
            parts.push(String.fromCharCode(parseInt(h, 16)));
            pos += 6;
          } else if (has(map, e)) { parts.push(map[e]); pos += 2; }
          else { return { err: bad("not_json", "bad escape") }; }
          from = pos;
          continue;
        }
        pos++;
      }
      return { err: bad("not_json", "unterminated string") };
    }
    function num() {
      var start = pos, neg = false, frac = false, exp = false;
      if (text.charAt(pos) === "-") { neg = true; pos++; }
      var dStart = pos;
      while (pos < n && isDigit(text.charCodeAt(pos))) { pos++; }
      var digits = text.slice(dStart, pos);
      if (digits.length === 0) { return bad("not_json", "bad number"); }
      var lead = digits.length > 1 && digits.charAt(0) === "0";
      if (text.charAt(pos) === ".") {
        frac = true; pos++;
        var f0 = pos;
        while (pos < n && isDigit(text.charCodeAt(pos))) { pos++; }
        if (pos === f0) { return bad("not_json", "bad number"); }
      }
      if (text.charAt(pos) === "e" || text.charAt(pos) === "E") {
        exp = true; pos++;
        if (text.charAt(pos) === "+" || text.charAt(pos) === "-") { pos++; }
        var e0 = pos;
        while (pos < n && isDigit(text.charCodeAt(pos))) { pos++; }
        if (pos === e0) { return bad("not_json", "bad number"); }
      }
      var lexeme = safe(text.slice(start, pos), 40);
      if (neg || frac || exp || lead) { return bad("bad_number", lexeme); }
      if (digits.length > MAX_JSON_INT.length || (digits.length === MAX_JSON_INT.length && digits > MAX_JSON_INT)) { return bad("number_out_of_range", lexeme); }
      return null;
    }
    function value(depth) {
      if (depth > 32) { return bad("not_json", "nested too deep"); }
      ws();
      if (pos >= n) { return bad("not_json", "unexpected end"); }
      var c = text.charAt(pos), r;
      if (c === "{") {
        pos++;
        var seen = Object.create(null);
        ws();
        if (text.charAt(pos) === "}") { pos++; return null; }
        for (;;) {
          ws();
          if (text.charAt(pos) !== '"') { return bad("not_json", "object key expected"); }
          var k = str();
          if (k.err) { return k.err; }
          if (seen[k.value] === true) { return bad("duplicate_key", safe(k.value, 60)); }
          seen[k.value] = true;
          ws();
          if (text.charAt(pos) !== ":") { return bad("not_json", "colon expected"); }
          pos++;
          r = value(depth + 1);
          if (r) { return r; }
          ws();
          if (text.charAt(pos) === ",") { pos++; continue; }
          if (text.charAt(pos) === "}") { pos++; return null; }
          return bad("not_json", "comma or closing brace expected");
        }
      }
      if (c === "[") {
        pos++;
        ws();
        if (text.charAt(pos) === "]") { pos++; return null; }
        for (;;) {
          r = value(depth + 1);
          if (r) { return r; }
          ws();
          if (text.charAt(pos) === ",") { pos++; continue; }
          if (text.charAt(pos) === "]") { pos++; return null; }
          return bad("not_json", "comma or closing bracket expected");
        }
      }
      if (c === '"') { r = str(); return r.err || null; }
      if (c === "-" || isDigit(text.charCodeAt(pos))) { return num(); }
      var lits = ["true", "false", "null"];
      for (var i = 0; i < lits.length; i++) {
        if (text.slice(pos, pos + lits[i].length) === lits[i]) { pos += lits[i].length; return null; }
      }
      return bad("not_json", "unexpected character");
    }
    var r0 = value(0);
    if (r0) { return r0; }
    ws();
    if (pos < n) { return bad("not_json", "trailing characters"); }
    return { ok: true, code: null, detail: "" };
  }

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
  // The SEMANTIC layer. Everything below runs on the PARSED export and does not
  // look at the SHA-256 pin: the pin proves only that a file equals the one a
  // person pinned, and its literal sits in the same origin as this code, so it is
  // a consistency check, never the only defence against a malformed export. Each
  // checker is pure, returns an ARRAY of refusals and assumes the structure
  // (`check`) already passed.
  // ---------------------------------------------------------------------
  function allSameByte(hex) {
    for (var i = 2; i < hex.length; i += 2) { if (hex.substr(i, 2) !== hex.substr(0, 2)) { return false; } }
    return true;
  }

  // Provenance: every free-text field must be the closed wording (declared_base is checked by check()).
  function checkProvenanceClosed(v) {
    var out = [];
    if (!isObj(v) || !isObj(v.provenance)) { return out; }
    Object.keys(PROVENANCE_CLOSED).forEach(function (k) {
      if (has(v.provenance, k) && v.provenance[k] !== PROVENANCE_CLOSED[k]) { out.push(ref("provenance_changed", "provenance." + k)); }
    });
    return out;
  }

  // The outcome table: closed names, closed codes, one result class per code, unique names, exactly one accepted.
  function checkOutcomeCatalog(v) {
    var out = [];
    if (!isObj(v) || !Array.isArray(v.outcomes)) { return out; }
    var seen = Object.create(null), accepted = 0;
    v.outcomes.forEach(function (o, i) {
      var where = "outcomes[" + i + "]";
      if (!isObj(o)) { return; }
      if (o.kind === "accepted") { accepted++; }
      if (typeof o.name === "string") {
        if (seen[o.name] === true) { out.push(ref("outcome_name_duplicate", where + ": repeats an earlier scenario name")); }
        seen[o.name] = true;
        if (!has(OUTCOME_NAMES, o.name)) { out.push(ref("outcome_unknown_name", where + ": " + safe(o.name))); }
      }
      var codeKnown = typeof o.detail_code === "string" && has(OUTCOME_CODES, o.detail_code);
      if (typeof o.detail_code === "string" && !codeKnown) { out.push(ref("outcome_unknown_code", where + ": " + safe(o.detail_code))); }
      if (codeKnown && OUTCOME_CODES[o.detail_code].kind !== o.kind) {
        out.push(ref("outcome_classification", where + ": code " + safe(o.detail_code) + " is not a " + safe(o.kind) + " result"));
      }
      if (codeKnown && typeof o.name === "string" && has(OUTCOME_NAMES, o.name) && OUTCOME_NAMES[o.name][0] !== o.detail_code) {
        out.push(ref("outcome_classification", where + ": the scenario name does not belong to detail code " + safe(o.detail_code)));
      }
    });
    if (accepted === 0) { out.push(ref("outcomes_no_accepted")); }
    if (accepted > 1) { out.push(ref("outcomes_multiple_accepted", accepted + " accepted outcomes")); }
    // The scenario set is a CLOSED v0 list: every one of the OUTCOME_NAMES, once each (duplicates and unknown names are
    // refused above). A file that omits some of them (for example only the accepted outcome, or no holder refusals)
    // would show a rosier picture than the rehearsal produced.
    var absent = Object.keys(OUTCOME_NAMES).filter(function (n) { return seen[n] !== true; });
    if (absent.length) { out.push(ref("outcomes_incomplete", absent.length + " of " + Object.keys(OUTCOME_NAMES).length + " closed scenarios absent")); }
    return out;
  }

  // One pass over `msg` against a template; returns the holes' values or null.
  function matchTemplate(msg, parts) {
    var pos = 0, vals = {}, i;
    for (i = 0; i < parts.length; i++) {
      var part = parts[i];
      if (typeof part === "string") {
        if (msg.substr(pos, part.length) !== part) { return null; }
        pos += part.length;
      } else {
        var next = parts[i + 1], end;
        if (typeof next === "string") { end = msg.indexOf(next, pos); if (end === -1) { return null; } }
        else { end = msg.length; }
        var val = msg.slice(pos, end);
        var okType = part.t === "count" ? COUNT_RE.test(val)
          : part.t === "hex64" ? HEX64.test(val)
          : part.t === "unit" ? UNITS.indexOf(val) !== -1
          : part.t === "domain" ? (UNKNOWN_PAYLOAD_DOMAINS.indexOf(val) !== -1 || val === REQ_DOMAIN)
          : part.t === "choice" ? CHOICES.indexOf(val) !== -1 : false;
        if (!okType) { return null; }
        vals[part.n] = val;
        pos = end;
      }
    }
    return pos === msg.length ? vals : null;
  }

  // Every outcome message must be the closed wording for its scenario, with its values agreeing with the export.
  function checkOutcomeMessages(v, decoded) {
    var out = [];
    if (!isObj(v) || !Array.isArray(v.outcomes) || !decoded || !isObj(v.operation) || !isObj(v.kernel) || !isObj(v.requirement)) { return out; }
    var ctx = {
      q: decoded.quantityText, unit: decoded.unit, before: v.operation.pool_revision_before, after: v.operation.pool_revision_after,
      rhs: [v.kernel.request_params_hash_hex, v.requirement.asserted_rh_hex]
    };
    v.outcomes.forEach(function (o, i) {
      var where = "outcomes[" + i + "]";
      if (!isObj(o) || typeof o.name !== "string" || !has(OUTCOME_NAMES, o.name) || typeof o.message !== "string") { return; }
      var tpl = MSG[OUTCOME_NAMES[o.name][1]];
      var h = matchTemplate(o.message, tpl.parts);
      if (!h) { out.push(ref("outcome_message_unrecognised", where + ": " + safe(o.message, 60))); return; }
      if (tpl.ok && !tpl.ok(h, ctx)) { out.push(ref("outcome_message_inconsistent", where + ": " + safe(o.message, 60))); }
    });
    return out;
  }

  // The effect commitment is what the signed acts commit to. It is SHA-256(lp(subject-matter domain) || context ||
  // custodian target || lp(action) || request commitment || operation id). The custodian target is NOT in the
  // export, so this page cannot recompute it, and a changed value that is well formed, non-trivial and distinct from
  // the other values in the file is UNDETECTABLE here (stated as a limit in the README and tested as one).
  // What can be checked is its shape: not all zero, not one repeated byte, and not equal to any other 32-byte value
  // the file shows (a producer that exported the wrong object would usually give itself away that way).
  function checkEffectCommitment(v) {
    var out = [];
    if (!isObj(v) || !isObj(v.kernel) || typeof v.kernel.effect_commitment_hex !== "string" || !HEX64.test(v.kernel.effect_commitment_hex)) { return out; }
    var e = v.kernel.effect_commitment_hex;
    if (/^0+$/.test(e)) { out.push(ref("effect_commitment_invalid", "all zero")); return out; }
    if (allSameByte(e)) { out.push(ref("effect_commitment_invalid", "one repeated byte")); return out; }
    var others = [
      ["request commitment", v.kernel.request_commitment_hex], ["request parameters hash", v.kernel.request_params_hash_hex],
      ["asserted requirement hash", isObj(v.requirement) ? v.requirement.asserted_rh_hex : null],
      ["context id", isObj(v.context) ? v.context.context_id_hex : null], ["operation id", isObj(v.operation) ? v.operation.operation_id_hex : null],
      ["pool id", isObj(v.kernel.decoded_request) ? v.kernel.decoded_request.pool_id_hex : null],
      ["policy hash", isObj(v.kernel.decoded_request) ? v.kernel.decoded_request.policy_hash_hex : null]
    ];
    var same = others.filter(function (x) { return x[1] === e; }).map(function (x) { return x[0]; });
    if (same.length) { out.push(ref("effect_commitment_invalid", "equal to the " + same.join(" and the "))); }
    return out;
  }

  // Context labels: free prose in the file is NOT shown. For this rehearsal export the pair of labels is closed to the
  // known strings (the page then renders its own catalog sentences for the validated entry).
  var CONTEXT_LABELS = [
    { id: "rehearsal_v0", institution: "synthetic-consumer-coop", domain: "synthetic-consumer-domain" }
  ];
  function contextLabelEntry(c) {
    if (!isObj(c)) { return null; }
    for (var i = 0; i < CONTEXT_LABELS.length; i++) {
      if (CONTEXT_LABELS[i].institution === c.institution_label && CONTEXT_LABELS[i].domain === c.domain_label) { return CONTEXT_LABELS[i]; }
    }
    return null;
  }
  function checkContextLabels(v) {
    var out = [];
    if (!isObj(v) || !isObj(v.context)) { return out; }
    if (contextLabelEntry(v.context) === null) { out.push(ref("context_label_changed", "the institution and domain labels are not the closed pair")); }
    return out;
  }

  // The closed limitation set: exactly these, once each, in this order.
  function limitIdFor(text) {
    for (var i = 0; i < LIMITS.length; i++) { if (LIMITS[i].fileText === text) { return LIMITS[i].id; } }
    return null;
  }
  function checkLimitsClosed(v) {
    var out = [];
    if (!isObj(v) || !Array.isArray(v.limits)) { return out; }
    var ids = [], seen = Object.create(null), clean = true;
    v.limits.forEach(function (s, i) {
      var id = typeof s === "string" ? limitIdFor(s) : null;
      if (id === null) { out.push(ref("limits_changed", "limits[" + i + "] is not one of the closed limitations")); clean = false; return; }
      if (seen[id] === true) { out.push(ref("limits_changed", "limits[" + i + "] repeats " + id)); clean = false; return; }
      seen[id] = true;
      ids.push(id);
    });
    LIMITS.forEach(function (l) { if (seen[l.id] !== true) { out.push(ref("limits_missing", l.id)); } });
    if (clean && out.length === 0) {
      for (var k = 0; k < LIMITS.length; k++) { if (ids[k] !== LIMITS[k].id) { out.push(ref("limits_changed", "the limitations are out of order")); break; } }
    }
    return out;
  }

  function isByteLike(x) {
    if (!x || typeof x !== "object") { return false; }
    var tag = Object.prototype.toString.call(x);
    return tag === "[object ArrayBuffer]" || (typeof ArrayBuffer !== "undefined" && ArrayBuffer.isView(x));
  }

  // The raw-byte gates and the strict scan, then the value. Returns { ok:true, exp } or { ok:false, refusals }.
  function parseBytes(bytes) {
    if (!bytes || typeof bytes.length !== "number" || bytes.length === 0) { return { ok: false, refusals: [ref("empty_file")] }; }
    if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) { return { ok: false, refusals: [ref("bom_present")] }; }
    for (var i = 0; i < bytes.length; i++) {
      if (bytes[i] >= 0x80) { return { ok: false, refusals: [ref("not_ascii", "byte offset " + i)] }; }
    }
    var text = bytesToAscii(bytes);
    var sc = scanJson(text);
    if (!sc.ok) { return { ok: false, refusals: [ref(sc.code, sc.detail)] }; }
    var exp;
    try { exp = JSON.parse(text); } catch (e) { return { ok: false, refusals: [ref("not_json")] }; }
    return { ok: true, exp: exp };
  }

  // validateExport(bytes | parsed): structure (`check`) and then the semantic layer, EVERY refusal found.
  // Given bytes, the raw-byte gates and the strict scan run first (their refusal is the only one possible).
  // It never hashes anything and never looks at the pin. Returns { ok, refusals, decoded }.
  function validateExport(input) {
    var exp = input;
    if (isByteLike(input)) {
      var u8 = Object.prototype.toString.call(input) === "[object ArrayBuffer]" ? new Uint8Array(input) : input;
      var p = parseBytes(u8);
      if (!p.ok) { return { ok: false, refusals: p.refusals, decoded: null }; }
      exp = p.exp;
    }
    var c = check(exp);
    var refusals = c.refusals.slice();
    if (refusals.length === 0) {
      refusals = refusals.concat(checkProvenanceClosed(exp), checkOutcomeCatalog(exp), checkOutcomeMessages(exp, c.decoded),
        checkEffectCommitment(exp), checkLimitsClosed(exp), checkContextLabels(exp));
    }
    return { ok: refusals.length === 0, refusals: refusals, decoded: c.decoded };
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
  // non-ASCII byte -> strict JSON scan (duplicate keys, ambiguous numbers) ->
  // JSON -> structure + strict decode -> WebCrypto present -> hashes -> the
  // SHA-256 pin over the raw bytes -> the semantic layer (validateExport) ->
  // the comparisons. A refusal by an earlier gate names the file by that gate.
  function analyzeBytes(bytes, subtle) {
    var parsed = parseBytes(bytes);
    if (!parsed.ok) { return Promise.resolve(fail(parsed.refusals)); }
    var exp = parsed.exp;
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
      // The pin only says "this is the file a person pinned". The semantic layer is judged on the parsed
      // export whatever the pin said (it runs here, after the pin, and directly in the tests).
      var sem = validateExport(exp);
      if (sem.refusals.length) { return fail(sem.refusals); }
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

    var prov = block(el, "req-provenance", "req-provenance", t("requirement.prov.heading"));
    prov.appendChild(el("p", { class: "muted", text: t("requirement.prov.lead") }));
    var pdl = el("dl", { class: "kv" });
    addRow(el, pdl, t("requirement.prov.runMode"), el("span", { text: view.provenance.run_mode }), { "data-export": "run-mode" });
    addRow(el, pdl, t("requirement.prov.generator"), el("code", { text: view.provenance.generator }), { "data-export": "generator" });
    addRow(el, pdl, t("requirement.prov.declaredBase"), el("span", { text: view.provenance.declared_base }), { "data-export": "declared-base" });
    prov.appendChild(pdl);
    body.appendChild(prov);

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
    var ctxEntry = contextLabelEntry(view.context);
    if (ctxEntry === null) { throw new Error("context label outside the closed set"); }
    addRow(el, xdl, t("requirement.ctx.institution"), el("span", { text: t("requirement.ctxlabel." + ctxEntry.id + ".institution") }), { "data-label-id": ctxEntry.id });
    addRow(el, xdl, t("requirement.ctx.domain"), el("span", { text: t("requirement.ctxlabel." + ctxEntry.id + ".domain") }), { "data-label-id": ctxEntry.id });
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
        // The code and the result class are checked against the closed catalog before anything is rendered; a
        // code outside it is a defect here, never a prose to show (run() ends it in a named refusal).
        if (!has(OUTCOME_CODES, o.detail_code)) { throw new Error("outcome code outside the closed catalog"); }
        var li = el("li", { class: "decision-block", "data-outcome": String(i + 1), "data-kind": o.kind, "data-state-changed": o.state_changed ? "yes" : "no" });
        var odl = el("dl", { class: "kv" });
        addRow(el, odl, t("requirement.outcomes.name"), el("span", { text: o.name }), { "data-export": "outcome-name" });
        var res = el("span");
        res.appendChild(el("span", { class: "outcome-word", text: (o.kind === "accepted" ? "● " : "⚠ ") + t("requirement.okind." + o.kind) + " " }));
        res.appendChild(el("code", { text: o.kind }));
        addRow(el, odl, t("requirement.outcomes.result"), res, { "data-outcome-kind": o.kind });
        addRow(el, odl, t("requirement.outcomes.detail"), el("code", { text: o.detail_code }), { "data-export": "outcome-detail" });
        addRow(el, odl, t("requirement.outcomes.reading"), el("span", { text: t("requirement.olabel." + OUTCOME_CODES[o.detail_code].label) }), { "data-derived": "outcome-reading" });
        addRow(el, odl, t("requirement.outcomes.recorded"), el("span", { text: o.message }), { "data-export": "outcome-message" });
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
    // Page-authored text keyed by the VALIDATED limit id (never the file's own string).
    view.limits.forEach(function (str) {
      var id = limitIdFor(str);
      if (id === null) { throw new Error("limitation outside the closed set"); }
      lul.appendChild(el("li", { "data-limit-id": id, text: t("requirement.limit." + id) }));
    });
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
    CONTEXT_LABEL_IDS: CONTEXT_LABELS.map(function (l) { return l.id; }),
    LIMIT_IDS: LIMITS.map(function (l) { return l.id; }),
    OUTCOME_CODE_NAMES: Object.keys(OUTCOME_CODES),
    OUTCOME_SCENARIO_NAMES: Object.keys(OUTCOME_NAMES),
    MAX_JSON_INT: MAX_JSON_INT,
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
    scanJson: scanJson,
    parseBytes: parseBytes,
    checkProvenanceClosed: checkProvenanceClosed,
    checkOutcomeCatalog: checkOutcomeCatalog,
    checkOutcomeMessages: checkOutcomeMessages,
    checkEffectCommitment: checkEffectCommitment,
    checkLimitsClosed: checkLimitsClosed,
    checkContextLabels: checkContextLabels,
    validateExport: validateExport,
    check: check,
    evaluate: evaluate,
    analyzeBytes: analyzeBytes,
    present: present,
    run: run
  };
});
