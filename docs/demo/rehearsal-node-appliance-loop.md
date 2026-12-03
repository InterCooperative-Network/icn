# Assembled Rehearsal Node — organizer → member loop (appliance)

**Status**: descriptive · non-canonical · **Last Reviewed**: 2026-07-12

This is the assembled-appliance wiring of the Rehearsal Node organizer
review→confirm loop (#2386). It connects, on a single isolated demo-profile VM,
the browser organizer surface (`web/member-shell/?surface=organizer`, PR #2407)
to the merged Rehearsal-mode runtime (PR #2406). Since the loopback-only dev
bootstrap rework (2026-12), every session is minted by a **local operator
action inside the VM** — the earlier no-terminal, no-paste browser launcher and
its session endpoint are gone:

```text
one command  →  tunnel to the VM's restricted proxy; browser opens the organizer surface
  →  in the VM: sudo icn-demo-session-link --role organizer [--fresh]
       (prints the link + a short-lived organizer credential; paste it)
  →  review one fictional item · confirm the bound preview
  →  one real action item + ADR-0026 process receipts are created on THIS VM
  →  in the VM: sudo icn-demo-session-link   (a FRESH least-privilege member credential)
  →  Continue as the assigned member · complete the action card  →  completion receipt
  →  steward verifies: sudo icn-demo-verify --rehearsal
```

**Known open limitation.** The in-VM proxy (the only browser path) forwards
only `GET|POST` on `/v1/gov/*`. The member's completion
(`PUT .../action-items/{id}/status`) and the organizer's pending-publish edit
(`PUT`) are refused through it (403), so the browser loop does **not**
currently complete end-to-end; it stops at the assigned action card. The
scripted smoke performs the completion inside the VM over loopback. Pending a
maintainer decision on the fixed allowlist.

Fictional data on an isolated node. **Not production, not a pilot, not live
federation.** Receipts record process facts and grant no authority.

## What changed to assemble it

- **Governance mode.** The demo-profile daemon runs
  `ICN_GOVERNANCE_BUILD_MODE=rehearsal` (`20-demo-profile.conf`). This is a
  labeled non-production stance, **strictly additive** over `test`: it mounts the
  `/v1/gov/domains/{d}/rehearsal/*` surface and adds rehearsal rows to the
  pending-publish summary. The dev gates key on "not production" (rehearsal
  passes); Production validation is unchanged; no runtime path keys on `== test`.
- **Three credential shapes**, all minted by trusted local issuance
  (`icnctl --local-mint`, this VM's own instance-local gateway secret — never the
  public self-asserted `/auth/verify` path, #2075, which the in-VM proxy exposes
  for key-based sign-in only):
  - **internal setup** — `governance:read` + `governance:rehearsal:setup`
    (initializes the workspace + binds the fictional label). **Never returned to
    the browser or logged.**
  - **organizer browser** — `governance:read` +
    `governance:pending-publish:review` + `governance:pending-publish:confirm`.
    No setup / write / meeting:write / action-item:complete / entity:write /
    coop:admin.
  - **member browser** — `governance:read` + `governance:action-item:complete`
    (completion-only, #2400). No organizer or setup authority.
- **Role sessions.** `sudo icn-demo-session-link [--role member|organizer]`,
  run inside the VM, checks the DEV/DEMO posture and runs one of two **fixed**
  `icn-demo-seed --session <role>` commands. It prints the member-shell link
  and, separately, **one** role's least-privilege session credential to paste
  (never in the URL). A role transition mints a **fresh** credential; it never
  upgrades one in the browser. No browser request can mint a session: the gateway
  binds `127.0.0.1:8080` and the in-VM proxy forwards no `/v1/dev/*` or
  `/v1/commons/*` path.
- **Deterministic setup.** The seed reuses the fictional NYCN package's
  `nycn-federation-gov` StaticList domain (whose sole member is the per-instance
  operator DID), initializes the rehearsal workspace once (idempotent — it never
  wipes an organizer-created item), and binds `Example member (fictional)` → the
  operator DID. In a single-operator appliance the organizer and the assigned
  member are the **same** operator DID wearing different least-privilege tokens.
  No pre-seeded action item — the organizer creates it by confirming.

## Run it

One-command (from your workstation, tunnels `localhost:18080` to the VM proxy
`:8088` and opens the organizer surface), then mint the sessions on the node:

```bash
ICN_DEMO_VM_IP=<node-ip> bash deploy/appliance/scripts/open-proxmox-demo.sh
# on the node (console or SSH):
sudo icn-demo-session-link --role organizer   # paste the printed credential
sudo icn-demo-session-link                    # member, after confirming
```

Steward verification (in-VM, after the organizer session has run):

```bash
sudo icn-demo-seed --session organizer     # if not already seeded
sudo icn-demo-verify --rehearsal            # least-privilege matrix + loop + evidence
```

`icn-demo-verify --rehearsal` asserts, against THIS VM's live gateway: the
rehearsal routes are mounted; the organizer token can review+confirm but **cannot**
bind, initialize, complete a member item, or broad-write; the member token can
complete but **cannot** review/bind; one action item is created by confirmation;
the member completion receipt binds (32-byte `record_hash`); the process-receipt
ladder (gate/activation/plan/applied) and the value-withheld evidence packet
validate with **no DID and no credential**.

## Verification status

- **Software loop — PROVEN end-to-end** against a real rehearsal-mode `icnd`
  built from this branch (the entire loop above ran green: setup, least-privilege
  matrix, organizer confirm → item created, member complete, completion receipt +
  process receipts + value-withheld evidence). This validates the build-mode
  flip, the seed setup, the role scopes, and the verifier matrix against the
  actual runtime.
- **Full assembled-image (KVM) witness — PERFORMED 2026-07-13** (it was
  honestly NOT performed in the authoring session; the gap closed the day
  after merge). A demo-profile `qcow2` built from clean, unedited main
  `8c0fe926` (image sha256 `f2aa7d24d062…`, fail-closed manifest verified)
  completed the #2409 `smoke-local.sh --real --demo` driver from a clean
  restrict=on boot — including the full organizer→member loop on the image
  (role sessions,
  member/organizer capability 403s, wrong-digest 409, digest-bound confirm
  201, member completion receipt binding, in-VM `icn-demo-verify --rehearsal`)
  and the no-outbound canary. A browser-observed pass additionally drove the
  real `?mode=live&surface=organizer&demo=launcher` path and a
  restart-durability check (completion receipt survives reboot; re-seed
  restores the workspace). Walkthrough driver: PR #2409, merged as
  `7437e412`; evidence summary posted on #2386/#1746/#2398.
  That witness predates the restricted-proxy rework: it used the since-removed
  browser launcher and session endpoint, and the gateway bound `0.0.0.0` then.
  Under the current posture the browser completion `PUT` is refused at the
  proxy (known limitation above).
  The witness binds to `8c0fe926` — re-run `icn-rehearsal-node.sh smoke-image`
  for claims about any later commit (recurring automation is tracked in
  #2398).

## Non-claims

Receipts do not create authority · rehearsal is not a pilot · fictional data is
not live-federation data · identity binding is a fictional-rehearsal convenience,
not production enrollment · one local node is not federation · a successful
software rehearsal is not organizer approval, nor the human assistive-technology
gate (#2041). The human gates #2041 / #1703 / #1746 remain open.
