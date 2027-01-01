# Mobile examples and the path to member participation

Truth class — descriptive · Role — design · Last reviewed December 30, 2026

**Retired in place.** The [standalone app](../../examples/mobile-app/README.md)
and [CoopWallet](../../sdk/react-native/examples/CoopWallet/README.md)
remain available for source comparison. Their historical installation steps,
feature lists and test instructions are superseded. Do not use them for real
accounts, credentials, votes or transfers. The launcher exits before installation.

For a phone layout rehearsal, use the [Member Shell](../../web/member-shell/README.md).
From the repository root, serve the fixtures on this computer only.

```bash
python3 -m http.server 8000 --bind 127.0.0.1 --directory web
```

Open <http://127.0.0.1:8000/member-shell/?mode=demo> on the same computer.
Use the browser's phone emulation. If asked for credentials, stop and check
the address. Stay in Demo mode and use fictional records only. Find your
organization, a possible action and its evidence. Stop the server with Ctrl+C
when finished. The demo cannot sign, pay or enroll a person. The
[React Native SDK](../../sdk/react-native/src/index.ts)
and TypeScript client have their own maintenance and test obligations.

## What must survive

Keep the two app trees, native project files, manifests, lockfiles and SDK
exports intact. A contributor may still have local app state. Do not reset a
device, export a key or infer account continuity from the absence of a public
release. Check for external consumers before any later removal proposal.
Leaving the manifests in place leaves dependency maintenance in scope.
Track [#3066](https://github.com/InterCooperative-Network/icn/pull/3066)
separately from [#3061](https://github.com/InterCooperative-Network/icn/pull/3061).
No alerts are closed by this documentation change.

| Member task | Retained source or test | Replacement acceptance still needed |
|---|---|---|
| Approve sign-in on another device | [Historical scanner](../../examples/mobile-app/src/screens/QRScannerScreen.tsx), [session expiry](../../icn/crates/icn-gateway/src/session.rs) and [origin tests](../../icn/crates/icn-gateway/tests/qr_gateway_url_authority.rs) | Scan or enter a code manually. Review institution, destination, scope and expiry before an explicit choice. Decline, expiry and replay grant nothing. |
| Review a transfer request | [QR tests](../../sdk/react-native/src/qr.test.ts) and [CoopWallet source](../../sdk/react-native/examples/CoopWallet/App.tsx) | Camera and text input must show the same recipient, amount and unit. A payment request never approves a login. Parsing cannot perform either action. |
| Replace a device | [Client tests](../../sdk/react-native/src/client.test.ts), [queue tests](../../sdk/react-native/src/queue-manager.test.ts) and [identity contract](../architecture/IDENTITY_SEMANTICS.md) | Distinguish logout from reset. Restore access to one contextual account without a second vote. Retired authority cannot publish. Reset tests alone cannot establish replacement. |
| Review standing, stewardship and a vote | [Passport and keyring](../design/passport-keyring-position-receipt.md) and the retained enrollment and voting screens | Show acting role and mandate. Separate recognition from membership and eligibility. Use the frozen rule and choices. An unreadable tally stays unknown. No simulated verification counts as enrollment. |
| Resume interrupted work | [Member Shell](../../web/member-shell/README.md) and SDK queue tests above | Authorize 10 once. Interrupt after posting 6. Reload and reconcile before allowing the remaining 4 once. Reject changed payees. Verify scope, receipts and stable totals after restart. Reading a receipt grants no authority. |
| Continue after a handoff | [Participation gate](../design/ORGANIZER_MEMBER_ACCESSIBILITY_GATE.md) | Change provider, then organizer. Resume a pending correction from another device. A stale restore cannot revive a mandate, duplicate publication or disclose private follow-up. |

## Entry points and verification

The helper at `scripts/start-mobile-app.sh` remains for callers and returns
status 2 with a migration pointer. The two testing guides and current deployment
and SDIS references carry notices. Dated deployment snapshots and development
logs remain historical records. Direct npm scripts remain in the source for
reproducibility. The retirement does not disable those scripts or manage
software already installed on a device.

Run `python3 scripts/test-mobile-retirement.py` from a clean checkout.
Run the SDK, gateway and browser suites separately. Check the fixture usability
walkthrough [#2827](https://github.com/InterCooperative-Network/icn/issues/2827)
and the independent [human accessibility gate](https://github.com/InterCooperative-Network/icn/issues/2041).
For organizational alpha, test both governance and bounded economic action
with private help, refusal, interruption, resumption and independent verification.
Record the tested revision, device, input method and sanitized results.
