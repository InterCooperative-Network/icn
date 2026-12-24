# Governance evidence read routes: contract

Status: living reference for two read routes. Both are described in the generated OpenAPI document (`openapi.generated.yaml`, served at `/api-docs/openapi.json`); they are not described in the hand-written `openapi.yaml` files. This document states current behavior; it does not change it.

## Routes

| Route | Scope | Returns |
|---|---|---|
| `GET /gov/proposals/{proposal_id}/effects` | `governance:read` | the institutional effect records emitted for the proposal, each with its dispatch evidence and a derived `reconciliation_status` |
| `GET /gov/proposals/{proposal_id}/deliberation` | `governance:read` | the proposal's deliberation trail: meetings, notes, action items, the decision receipt when the proposal is closed, and the emitted effects as above |

## Success and the meaning of "empty"

- `200` with an empty `effects` list means the effect index was read and holds no record for the proposal. A proposal with no receipt store wired also returns an empty list.
- `reconciliation_status: "emitted_only"` means an effect record exists and its dispatch evidence was read and is empty. It is never produced because a read failed.
- On the deliberation route, the `deliberations` list holds every meeting found through the proposal's domain meeting index whose agenda links the proposal; every meeting indexed for the domain was read to build it. An empty list means none of the meetings found links the proposal, not that some could not be read; a meeting can still be invisible with a `200` and no refusal (a meeting id containing `:`, or an index entry that was never written — see the gaps below).
- On the deliberation route, an absent `governance_decision` field means the receipt index was read and holds no receipt for the proposal; the field is also omitted when the proposal has no recorded `decided_at`, so absence there is not evidence of a missing receipt either.

## Unavailable evidence

If any evidence required to answer the request cannot be read — on the deliberation route a meeting record in the proposal's domain (linked or not), the decision receipt, the effect index or dispatch evidence; on the effects route the effect index or dispatch evidence — the route returns no partial result:

```
HTTP 503
{"error": "<fixed message>", "reason": "evidence_read_failed"}
```

- Unreadable means any of: a storage read error, an undecodable stored row (including a meeting record), an index entry whose primary record is missing (a dangling reference, including a meeting domain-index entry whose meeting is gone), or a decision-receipt index value that is not a 32-byte hash. Damage is refused wherever it sits in index order.
- `reason` is the stable, machine-readable value `evidence_read_failed`. Clients may branch on it. The `error` text is fixed per route and may be shown to a person; it never contains backend error text, record identifiers or paths.
- Meetings are found by reading every meeting in the proposal's domain, because an unreadable meeting's agenda cannot be checked for a link to the proposal. So the deliberation route refuses on ANY unreadable meeting in the domain, linked to the proposal or not. One damaged meeting therefore refuses the deliberation trail of EVERY proposal in that domain until the record or its index entry is repaired. Clients and operators must not read this 503 as a fault of the one proposal they asked about.
- The first unreadable item refuses the whole request. The service does not say which record failed; the cause is in the server log only.
- `Retry-After` is not sent. Nothing in the service can give a defensible retry expectation for storage damage; a transient fault and a persistent corruption look the same to the caller.
- A client must treat this 503 as "evidence could not be established", never as "no evidence", and must not render it as an empty or `emitted_only` result.

Other statuses: `401`/`403` for missing authentication or scope, `404` when the proposal is unknown.

## Remaining gaps (not changed by this contract)

- `GET /gov/proposals/{proposal_id}/chain` does not follow this contract yet. If the receipt or its allocations cannot be read, it still answers `200` without them and with `chain_complete: false`, which looks the same as "not recorded". Use `/deliberation` to tell the two apart.
- Writers do not follow it either, on purpose. When the service attaches dispatch evidence to an effect, it skips index entries whose record is missing, so that one damaged entry neither blocks evidence for the healthy effects nor makes the start-up backfill write the same evidence again each time. The two routes above still refuse the damaged list.
- Reading the proposal itself: if the proposal record cannot be read, both routes still return `500`, and the body can carry backend text. This is the general proposal-read error path, not an evidence read.
- A meeting record that decodes but does not match its index entry (a different meeting id or domain) is not refused; it is used as read. A meeting whose domain was changed keeps its old domain-index row, so it still appears in the old domain's listing. No HTTP path that changes a meeting's domain was found, but this was not checked exhaustively.
- A meeting id containing `:` hides the meeting from the domain listing, so the deliberation trail also omits it, with no refusal and a `200`, because the index key is split at its last `:`. This is an existing hazard of the key spelling and is not changed here.
- The meeting-list route keeps its lenient listing: it skips a dangling meeting index entry. Only the deliberation trail reads meetings strictly.
- Several decision receipts for one proposal: the trail shows one of them (the first in receipt-hash order) and does not report that there are several. Decision-commitment verification is what detects contradictory receipts.
- A receipt with no recorded `decided_at` on the proposal: `governance_decision` is omitted (see above). The receipt was read; the trail does not show it.
- The receipt-backend trait still has default bodies for effect storage: writing an effect record or dispatch evidence does nothing, and listing returns an empty list. A backend that keeps both defaults holds nothing, so its empty result is accurate. A backend that implemented the writes but kept the listing default would answer "empty" for records it holds; nothing in the trait prevents that. The production receipt store implements both.
- A record whose index entry was never written is invisible to these routes, which find records through their indexes. For example, the sled meeting store writes a meeting record and its domain-index entry as two separate writes; a save interrupted between them leaves a meeting the trail cannot see, and the route returns `200` without it. A missing index entry cannot be told apart from a record that never existed.

## Related, unchanged behavior

The write-path evidence refusal (`pending` or `failed` reasons for a terminal transition when the evidence path is not ready) is a separate contract and keeps its own reasons.

## OpenAPI

Both routes are annotated with `#[utoipa::path]` in the governance app crate and listed in the gateway's `ApiDoc` (`icn/crates/icn-gateway/src/openapi.rs`), so they appear in `openapi.generated.yaml` and in the generated TypeScript SDK types. The documented responses are exactly: `200` (the response model), `401`, `403`, `404`, `500` and `503`.

- The `503` body is the single schema `GovernanceEvidenceReadFailedResponse`: required `error` (string) and `reason`, where `reason` is the one-value enum `EvidenceReadFailedReason` = `evidence_read_failed`. It is a separate type from the close route's `EvidenceUnavailableReason` (`pending`, `failed`), which is the write-path contract and is unchanged.
- The `error` text is fixed per route and includes the `service unavailable: ` prefix that the shared error type adds. Effects: `service unavailable: dispatch evidence could not be read; the request was not carried out`. Deliberation: `service unavailable: deliberation evidence could not be read; the request was not carried out`. The effects route returns the dispatch-evidence text for an effect-index read failure too.
- The `500` is documented only as "the proposal record could not be read, or another unexpected failure"; its `error` text is stated to be unstable and is not part of the contract (see the first remaining gap above).
- A contract test (`evidence_read_routes_document_the_503_contract`, gateway) pins the paths, the six statuses, the 503 schema and the reason value; handler tests pin that the typed 503 body equals the wire body on both routes.
- Fields the handlers omit rather than send as null (`skip_serializing_if`) appear in the generated schema as optional and nullable; the handlers never send `null` for them.
- Not changed by this documentation: the hand-written `docs/api/openapi.yaml`, `docs/reference/api/openapi.yaml` and `web/api-docs/openapi.yaml`, and the descriptive checklist `docs/dev/openapi-member-surface-gaps.md`.

## Not covered here

Deciding whether `Retry-After` or a different status is wanted for storage damage, and whether the proposal-read `500` should join this contract, are API-owner decisions. The `evidence_read_failed` reason is not part of the close route's typed reason enum (`pending`, `failed`); it has its own one-value enum above.
