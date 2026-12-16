# requirement-evidence fixture (readable-requirement presenter v0)

**`spec-fixture-pre-producer, to be replaced byte-for-byte by the producer export`**

`export.json` is NOT a producer export. It is a spec-conformant file built by
`build-spec-fixture.cjs` (in this directory) so the consumer page could be
written and tested before the producer's real export exists. Contract:
`EXPORT-SPEC-v0.md` in the S47 evidence directory
(`ia-presenter-20261216/`), rehearsal-local and non-normative. The page
`?mode=demo&surface=requirement` shows it read-only and refuses any file that
is not exactly this one.

What is real and what is not:

| Part | Status |
|---|---|
| `requirement.bytes_hex`, `asserted_rh_hex`, `kernel.request_params_hash_hex` | the IA-R0 pinned vector `PIN_BYTES` / `PIN_RH` (`t_ia_02_pinned_vector` in `icn/crates/icn-governance/tests/ia_binding_rehearsal.rs` at tag `s47-accepted-ia-r0`). RH is recomputed by the builder with `node:crypto` and checked equal to `PIN_RH`. |
| `kernel.request_commitment_hex`, `kernel.effect_commitment_hex` | `PIN_REQUEST_COMMITMENT` and `PIN_EFFECT_COMMITMENT` from the same test. The builder recomputes the request commitment (kernel framing, `icn-authz-store` `ReservationRequestV0::commitment`) and checks it equal. The effect commitment is copied, not recomputable here. |
| context id (`0x11` x32), operation id (`0x09` x32), pool (`0x71` x32), policy (`0x72` x32), revision 0 -> 1 | the constants of that test (`POOL_P`, `POLICY`, `OP_A`). |
| `outcomes` | **placeholders, not run results.** Variant names are the Rust ones (`StalePool`, `Insufficient`, `PoolNotFound`, `QuantityMismatch`, `PoolMismatch`, `ContextMismatch`); messages are the Rust `Display` / `Debug` templates with illustrative values. The producer export must generate its outcomes by running the scenarios. |
| `limits`, provenance strings | written by the builder following the spec's wording; **not** pinned by the page beyond the file SHA-256 (see below). |

## Pins (two independent literals)

| | |
|---|---|
| SHA-256 of the RAW BYTES of `export.json` | `238045273d1d56e0f4215168580b27e18c2861751ab177ad64082502a4dbebc1` |
| Consumer pin 1 | `PINNED_SHA256` in `../../requirement-evidence.js` |
| Consumer pin 2 | `PIN` in `../../requirement-evidence.test.cjs` |
| Producer pin | `EXPORT_SHA256` in the producer test (once it exists) |

The page hashes the **raw bytes** of the response (`arrayBuffer()`), never
decoded text: a byte-order mark, any non-ASCII byte, CRLF, different
indentation or a duplicated key all change the bytes or are refused by name.
The page also requires the file to be plain ASCII (stricter than the spec's
"UTF-8"); a producer string with a non-ASCII character would be refused.

## Replace procedure (manual, coordinator-run)

There is no automatic link between the producer tree and this one. When the
producer export exists:

1. Copy the producer's printed bytes (LF, one trailing newline, no other
   change) to `export.json`; check with `sha256sum`.
2. Update **both** consumer pins (`PINNED_SHA256` in `requirement-evidence.js`,
   `PIN` in `requirement-evidence.test.cjs`) and the SHA row above.
3. Run `node web/member-shell/requirement-evidence.test.cjs`. These consumer
   constants are literals that a real export may force to change; each is a
   named, tested refusal, so a mismatch fails loudly rather than rendering:
   - `FORMAT`, `BANNER`, `DECLARED_BASE`, `REQ_DOMAIN`, `COMMIT_DOMAIN` in
     `requirement-evidence.js` and their literals in the test;
   - field bounds (names <= 120, `detail_code` <= 96, `message` <= 600,
     `limits` <= 16 entries of <= 400, provenance strings <= 300);
   - the **request commitment recomputation** (an addition to the spec, the
     only check this page can make on context id, operation id and the
     revision): it assumes the export's `request_commitment_hex` is the
     commitment of the request built from `context.context_id_hex`,
     `operation.operation_id_hex`, `kernel.decoded_request.*`,
     `operation.pool_revision_before` (as the expected revision) and
     `kernel.request_params_hash_hex`. A producer that exports a different
     object's commitment will see a DISAGREE, which is then a finding;
   - the outcome expectations in the test (names, kinds, counts, the exact
     `limits` strings, which the page does **not** pin: add them to the test's
     literals once the producer's text is fixed);
   - the explicit list of provenance values the test pins.
4. Delete or keep `build-spec-fixture.cjs` (it is a historic builder; the test
   that re-runs it must then be dropped).
5. Record the producer head, command and both hashes in the evidence packet.
6. Run `node web/member-shell/effect-evidence.test.cjs` (55/0) and
   `node web/member-shell/decision-walkthrough.test.cjs` (72/0).

## What this does not cover

CI does **not** run `requirement-evidence.test.cjs`. No browser, axe, keyboard
or screen-reader run has been done on this surface, and Node 20 (the CI pin)
has not been run. WebCrypto exists only on a secure origin (https or
localhost); on a plain-http LAN address the page refuses by name
(`digest_unavailable`) and never shows an AGREE.
