# effect-evidence fixture (kernel-evidence presenter v0)

`kernel-export.json` is a **byte-identical copy** of a recorded export written by
a Rust test that lives on a different branch lineage (the CAL / `icn-authz-store`
stack, which is **not on `main`**). It is a derived, unsigned, custodian-local
summary of one synthetic local rehearsal run: hashes truncated to 8 hex, small
integers, closed words. It holds no full context log, no vote bundles and no
keys. The page `?mode=demo&surface=effect` shows it read-only and refuses any
file that is not exactly this one.

| | |
|---|---|
| Producer | `icn/crates/icn-governance/tests/m3c_presentation_export.rs` (test target `m3c_presentation_export`, feature `m3-action-rehearsal`) |
| Producer worktree / head when copied | `s47-m3c-presentation-export-20261215` @ `0ef6a0089d83d733c939502742f6665989dccc6c` |
| Producer pin | `EXPORT_SHA256` in that test |
| Consumer pins | `PINNED_SHA256` in `../../effect-evidence.js` and `PIN` in `../../effect-evidence.test.cjs` (two independent literals) |
| SHA-256 (both ends) | `bdcc295bd0881e34369c4af26f2a02693a195b6733f5076b4df33a1571e1ee7a` |

The page hashes the **decoded text** of the response (`resp.text()`), not the raw bytes: a leading BOM is stripped by decoding, so a BOM-prefixed copy would also pass, and invalid UTF-8 becomes U+FFFD and changes the hash. The hash proves **only** that this is the pinned text. It does not make the
export true, signed or verifiable from here.

## Regenerate and copy (manual, coordinator-run)

There is deliberately no automatic link between the two trees: neither
contains the other, so no single test checks both pins. If the producer changes
and only one side is updated, nothing fails until a human compares the
constants. Procedure:

1. In the producer worktree run the `m3c_presentation_export` target with
   `--nocapture`; a failing `t_pe_09` prints the new SHA-256, and the export is
   printed between the `BEGIN` / `END M3C-PRESENTATION-EXPORT-V0` markers.
2. Update `EXPORT_SHA256` in the producer test and commit it there.
3. Copy the exact printed bytes (LF, one trailing newline, no other change) to
   `kernel-export.json`; check with `sha256sum`.
4. Update **both** consumer pins (`PINNED_SHA256` in `effect-evidence.js` and
   `PIN` in `effect-evidence.test.cjs`) to the new value.
5. Record the command, the producer head, and both hashes in the evidence packet.
6. Run `node web/member-shell/effect-evidence.test.cjs` and
   `node web/member-shell/decision-walkthrough.test.cjs`.

## What the hash does not cover

The CI step that runs `decision-walkthrough.test.cjs` does **not** run
`effect-evidence.test.cjs` unless that file is required from it or a separate
step is authorized (neither is done here). The Rust producer target is feature
gated and is not run by default CI.
