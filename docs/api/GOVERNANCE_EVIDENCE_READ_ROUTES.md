# Governance evidence read routes: contract

Status: living reference for two read routes that are not described in `openapi.yaml` or `openapi.generated.yaml`. This document states current behavior; it does not change it.

## Routes

| Route | Scope | Returns |
|---|---|---|
| `GET /gov/proposals/{proposal_id}/effects` | `governance:read` | the institutional effect records emitted for the proposal, each with its dispatch evidence and a derived `reconciliation_status` |
| `GET /gov/proposals/{proposal_id}/deliberation` | `governance:read` | the proposal's deliberation trail: meetings, notes, action items, the decision receipt when the proposal is closed, and the emitted effects as above |

## Success and the meaning of "empty"

- `200` with an empty `effects` list means the effect index was read and holds no record for the proposal. A proposal with no receipt store wired also returns an empty list.
- `reconciliation_status: "emitted_only"` means an effect record exists and its dispatch evidence was read and is empty. It is never produced because a read failed.
- On the deliberation route, an absent `governance_decision` field means the receipt index was read and holds no receipt for the proposal; the field is also omitted when the proposal has no recorded `decided_at`, so absence there is not evidence of a missing receipt either.

## Unavailable evidence

If the decision receipt, the effect index or dispatch evidence required to answer the request cannot be read, the route returns no partial result (meeting records: see the known gap below):

```
HTTP 503
{"error": "<fixed message>", "reason": "evidence_read_failed"}
```

- Unreadable means any of: a storage read error, an undecodable stored row, an index entry whose primary record is missing (a dangling reference), or a decision-receipt index value that is not a 32-byte hash.
- `reason` is the stable, machine-readable value `evidence_read_failed`. Clients may branch on it. The `error` text is fixed per route and may be shown to a person; it never contains backend error text, record identifiers or paths.
- The first unreadable item refuses the whole request. The service does not say which record failed; the cause is in the server log only.
- `Retry-After` is not sent. Nothing in the service can give a defensible retry expectation for storage damage; a transient fault and a persistent corruption look the same to the caller.
- A client must treat this 503 as "evidence could not be established", never as "no evidence", and must not render it as an empty or `emitted_only` result.

Other statuses: `401`/`403` for missing authentication or scope, `404` when the proposal is unknown.

## Known gap: meeting records on the deliberation route (independent review, 2026-12-14)
The 503 above covers the decision receipt, the effect index and dispatch evidence. It does NOT yet cover the meeting records that make up the rest of the trail: the meeting store silently skips an index entry whose record is missing (the trail is then a 200 with fewer meetings), and other meeting read errors return a 500 whose body can carry backend text. A client therefore must not treat a 200 deliberation trail as proof that every meeting was read. Closing this is a separate change to the meeting store.

## Related, unchanged behavior

The write-path evidence refusal (`pending` or `failed` reasons for a terminal transition when the evidence path is not ready) is a separate contract and keeps its own reasons.

## Not covered here

These routes are not yet in the generated OpenAPI file, so no drift gate checks this document against the handlers. Adding them to the generated specification, and deciding whether `Retry-After` or a different status is wanted for storage damage, are API-owner decisions.
