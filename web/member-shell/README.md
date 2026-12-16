# ICN Member Shell — v0 reference client

A thin, dependency-free reference client that proves the
[member-shell-v0 rendering contract](../../docs/spec/member-shell-v0.md)
is implementable against the real endpoint shapes. Static HTML + CSS +
vanilla JS. **No framework, no build step, no npm, no service worker.**

This is **not** a revival of `web/pilot-ui` and not the production member
shell. It exists so a member-facing surface — standing, action cards,
receipts — can be demonstrated honestly, with the maturity tier named on
screen at all times.

## What it renders

Per `docs/spec/member-shell-v0.md`, ADR-0020 (`/me/standing`), ADR-0027
(ActionCard), and the structs in `icn/apps/governance/src/http/models.rs`:

- **Who am I** — display label first; DID under a "Show technical
  identifier" disclosure.
- **My standing** — memberships per domain and roles with plain-language
  authority descriptions; raw scope strings and ids under "Show technical
  detail".
- **Action cards** — title, plain summary, mapped (never raw) action/source
  kinds, scope (`entity` / `structure` / `individual`) in plain words,
  authority basis, an authorization check against the member's own
  `authority_scopes` ("You are authorized for this." / "This requires
  authority you do not currently hold: …"), deadline as relative time with
  the absolute timestamp under a disclosure ("No time pressure." when
  absent), risk level as glyph + label (never color alone),
  `accessibility_hint` as a preamble before any controls, and a
  what-happens-if-I-act line driven by `receipt_expected`.
- **Receipts** — plain summary first (who acted, what obligation it
  satisfied, when), with the record class, ids, actor DID, and the raw
  `record_hash` (hex) behind a "Show evidence detail" disclosure.
- **Records status** — only the closed plain-language vocabulary from the
  spec (`Synced`, `Sync delayed`, `Some records are being verified`,
  `Action paused until records sync`, `Receipt available`,
  `Review required`, `Sync delayed / degraded`). No invented strings.

The shell-vs-cockpit boundary is observed: no divergence detail, no peer
DIDs, no digest forms ever reach this surface.

## Modes and maturity tiers

A banner naming the active tier is permanently visible.

| Mode | URL | Banner | Maturity |
|---|---|---|---|
| **Demo** | `?mode=demo` | "Fixture-backed demo — no live node, nothing signed." | Fixture rendering rehearsal only. Consumes the committed pilot-ui fixture pack (`web/pilot-ui/fixtures/icn-organizer-demo/standing.json` + `action-cards.json`) by relative fetch — those files are CI-drift-guarded and are **not** duplicated here. Deadlines are read relative to the fixture's own `generated_at` snapshot (and the UI says so), because frozen data must not pretend to be current. |
| **Live** | default (or `?mode=live`) | "Live-local node — dev rehearsal, not production." | Talks to a locally running gateway (default `http://localhost:8080`). Dev rehearsal against real endpoint shapes; no production, pilot, or live-federation claim. |
| **Organizer rehearsal** | `?mode=live&surface=organizer` | "Rehearsal mode — fictional data on an isolated node…" | Interactive organizer review→confirm (#2386) against a **Rehearsal-mode** gateway (`ICN_GOVERNANCE_BUILD_MODE=rehearsal`). Fictional data; confirming creates real ADR-0026 receipts + one action item on that isolated node. Live-only; not a pilot, not production, not live federation. See the organizer section below. |
| **Decision walkthrough** | `?mode=demo&surface=decision` | "Fixture-backed demo — nothing is live, nothing is signed. Votes here are practice only…" | Fixture-only rehearsal of following one fictional co-op decision from standing to outcome, with separately evidenced decided / authorized / attempted / completed stages. Practice votes stay in page memory; only GETs of its own fixtures. See the section below. |

### Demo-mode receipt fixture

The pilot-ui fixture pack carries no receipt packet, so this directory adds
one member-shell-local file, `fixtures/demo-completion-receipt.json`, shaped
verbatim like the wire form of `ActionItemCompletionReceipt`
(`icn/crates/icn-governance/src/proof.rs`: `item_id`, `domain_id`,
`actor_did`, `transition`, `completed_at`, `record_hash` as a 32-byte
array). It is fictional (`did:icn:example-*-not-live` convention) and its
`record_hash` is **illustrative bytes, not a real blake3 binding** — the
demo banner and the receipt's own caption both say nothing was signed.

## Live mode: endpoints used

Treat `icn/apps/governance/src/http/handlers.rs` +
`configure.rs` as truth (the static `web/api-docs/openapi.yaml` is stale —
see `docs/dev/openapi-member-surface-gaps.md`):

| Call | Endpoint | Required scope |
|---|---|---|
| Standing | `GET /v1/gov/me/standing` | `governance:read` |
| Action cards | `GET /v1/gov/me/action-cards` | `governance:read` |
| Mark task complete | `PUT /v1/gov/domains/{domain_id}/action-items/{item_id}/status` body `{"status":"completed"}` | `governance:action-item:complete` (completion-only, least-privilege — accepted only for the `completed` transition, and only for an item **assigned to the caller**) — or the broader `governance:meeting:write` / `governance:write` (creator **or** assignee). Caller must also be a member of the domain — all enforced server-side. |
| Completion receipt | `GET /v1/gov/domains/{domain_id}/action-items/{item_id}/completion-receipt` | `governance:read` |

**The one mutation shipped (dogfood loop):** marking an `action_item` /
`complete` card as completed, behind a pre-confirm summary (what changes,
authority basis, scope, receipt expected, permanence warning, distinct
Confirm/Cancel), then fetching and rendering the completion receipt. The
card moves through the closed lifecycle strings: `Open` →
`Sent — waiting for receipt` → `Confirmed` (+ `Receipt available`).
Rejections render the gateway's reason; nothing fails silently. All other
surfaces are read-only.

**Credential handling:** the paste-credential field is `type="password"`,
held in a closure variable for the life of the page only — never written to
localStorage/sessionStorage/cookies/URL, never hardcoded, sent only as an
`Authorization: Bearer` header to the gateway address you typed.

## Organizer rehearsal surface (`?surface=organizer`)

`?mode=live&surface=organizer` opens the interactive organizer review→confirm
workflow (#2386). It is **live-only** — it needs a locally running gateway
started in **Rehearsal mode** (`ICN_GOVERNANCE_BUILD_MODE=rehearsal`); demo mode
deliberately hosts no mutation surface (a fixture that appeared to confirm work
would be fake success). Design of record:
[`docs/design/ORGANIZER_REHEARSAL_WORKFLOW_WIREFRAME.md`](../../docs/design/ORGANIZER_REHEARSAL_WORKFLOW_WIREFRAME.md);
runtime contract:
[`docs/contracts/rehearsal-review-workflow.md`](../../docs/contracts/rehearsal-review-workflow.md).

The human loop: connect → select a domain (auto if one, explicit if several) →
inspect proposed work → review (approve / reject / request an edit / ask for more
information) → edit the one allowlisted summary field → assign by registered
label → **preview the exact mutation** → **confirm the bound preview** → see the
created action item + ADR-0026 process receipts → inspect the value-withheld
evidence summary → continue as the assigned member (member surface) to complete
the card.

**Authority boundary — the organizer credential is the narrow middle band:**

```text
setup / steward (internal credential, NOT in the browser): initialize a
    workspace; bind a label to a fictional identity (holds a DID)
organizer (the browser credential): read · review · bounded edit · assign an
    existing label · preview · confirm
member (a separate credential): read · complete their assigned action item
```

The organizer credential carries only `governance:read`,
`governance:pending-publish:review`, and `governance:pending-publish:confirm`.
It never holds setup/write/completion/admin authority, never initializes a
workspace, never binds a label, and **never handles or displays a DID** (the DID
identity section is not rendered on this surface). Confirm sends only the
node-computed `preview_digest`; any edit/review/assignment/reset makes a prior
preview stale (409) and no enabled Confirm survives a stale state.

Routes driven (all under the gateway `/v1/gov` mount, `{d}` = selected domain):

| Screen / action | Method + route | Scope |
|---|---|---|
| Eligible domains | `GET /me/standing` | `governance:read` |
| Proposed-work list / detail | `GET /domains/{d}/rehearsal/pending-publish[/{row}]` | `governance:read` |
| Registered labels | `GET /domains/{d}/rehearsal/bindings` | `governance:read` |
| Review / edit / assign | `POST …/review` · `PUT …/{row}` · `POST …/assign` | `governance:pending-publish:review` |
| Preview | `GET …/{row}/preview` | `governance:pending-publish:review` |
| Confirm (digest only) | `POST …/{row}/confirm` | `governance:pending-publish:confirm` |
| Receipts / evidence | `GET …/rehearsal/receipts` · `…/evidence-export` | `governance:read` |

The organizer surface never calls the setup routes (`POST …/rehearsal/bindings`,
`POST …/rehearsal/reset`); those are the internal credential's. Credential
handling is the same memory-only discipline as live mode. This is a rehearsal
surface: not organizer-ready, not accessibility-validated (the human assistive-
technology gate #2041 stays open), not a pilot, not production, not live
federation; receipts record process facts and grant no authority.

## Decision walkthrough (`?mode=demo&surface=decision`)

A **fixture-only** demo surface for following one fictional co-op decision
from standing to outcome. Banner: "Fixture-backed demo — nothing is live,
nothing is signed. Votes here are practice only…". `surface=decision` is
honoured only in demo mode; in live mode it is ignored.

What it shows, plain language first (ids, DIDs and fixture paths only under
"Show technical detail"):

- **Context** — a fictional institution (Juniper Row Tool Cooperative, kind:
  cooperative) from `fixtures/decision-walkthrough/context.json`.
- **Standing for three fictional personas**, each read from its own fixture
  file when you switch: a member (eligible), a member of a different co-op
  (not a member here → refused), and a person whose standing read fails
  (standing unavailable → refused). A failed or malformed read is always
  "standing unavailable" — never "not a member", never eligible. So is an
  answered but inconsistent standing fixture (an empty network identity, or
  this institution listed more than once — never resolved first-wins), which
  the page names as an inconsistent standing fixture.
- **Proposal and decision rule**, written out and applied by code
  (`decision-walkthrough.js`): carried when Yes > No among votes cast (a tie
  is not carried); quorum = at least half of eligible members take part;
  withheld votes count toward quorum but not the majority; not-yet-voted
  counts toward neither; voting closes at the deadline or once every eligible
  member has taken part; closing without quorum (or with no Yes/No votes) is
  **unresolved, not rejected**. Times follow the fixture's own clock (`as_of`).
  Every one of these (tie handling, withheld votes, the quorum fraction,
  early closure) is a property of THIS fictional, fixture-defined rule. Every
  catalog string that states a rule outcome or a closure (closing lines,
  refusals, tally quorum lines, outcomes, the "decided" stage) carries the
  label "this fictional rule" itself, so it holds where the text is read out
  alone (the live regions). A test enforces this over the whole `decision.*`
  catalog and over every rendered state and announcement; its short exemption
  list (with reasons) covers only non-rule text such as the invalid-fixture
  explanations. None of it is presented as a general governance rule.
- **One closure rule** (`closure()` in `decision-walkthrough.js`): open;
  closed at the deadline (the only case that shows a closing date, which is
  then never after `as_of`); or closed early because every eligible member
  took part (no closing date shown; the deadline is labelled "not reached").
  A scenario declares `voting_status: "open" | "closed"` for the others'
  tally; a declaration that disagrees with the computed state (e.g. "closed"
  while the deadline is after `as_of` and not everyone has taken part) makes
  the scenario an **invalid fixture** with an explicit explanation, no tally,
  no outcome and no vote. The page **requires** the declaration
  (`evaluateScenario`): a scenario without it is shown as "voting status
  unknown" — never open or closed — with no tally, no outcome and no action
  offered, announced assertively. All committed scenarios declare it. No
  sentence that says voting closed ever names a time after `as_of` (tested
  over every rendered state and both live regions).
- **Announcements** — two persistent live regions (`#decision-announce`,
  polite; `#decision-alert`, assertive) are empty on first render and are
  filled only after a user-initiated person or situation switch has
  rendered: standing and vote availability (or the refusal) in words. Failure
  states (standing could not be read or inconsistent, inconsistent fixture,
  voting status unknown) use the assertive region; expected rule-based states use the polite one. `#decision-status`
  stays reserved for practice-vote messages.
- **Eligibility or an explicit refusal** ("Action unavailable. …" with the
  reason). Refused personas get no vote control.
- **Practice vote** — Yes / No / Withhold, held in page memory only and
  cleared on any switch. Only aggregate totals plus your own practice vote are
  shown; the fixtures contain no individual ballots.
- **Four separate evidence stages** — decided (computed by the rule),
  authorized (an action item for this proposal exists), attempted (an
  execution attempt is recorded), completed (a completion receipt is shown).
  Stages ii–iv come only from fixture evidence and each needs the one before
  it; evidence out of order is shown as not evidenced. Evidence dates are
  checked against the fixture clock: an action item, attempt or receipt dated
  after `as_of` (or before the stage it follows, or with an unusable date) is
  shown as a visible inconsistency, not as evidence. A decision never
  renders as completion. The receipt is an illustrative, unsigned
  `ActionItemCompletionReceipt`-shaped fixture. The page states that the
  people, their standing, the other members' votes and the completion receipt
  are fixtures, not live institutional activity.

Five situations: open (your vote is the last one), closed without quorum
(unresolved), decided with nothing authorized, authorized + attempted without
completion, and fully evidenced.

What it does **not** do or show: no gateway call, no real vote, no recorded or
signed anything, no production identity, no institutional authority, no
treasury or other economic effect, no individual ballots. Its only network use
is `GET` of its own files under `fixtures/decision-walkthrough/` (a path guard
refuses anything else before a request is made). It has not been rendered in a
browser or checked with assistive technology yet (see "Node tests" below).

## Kernel-evidence presenter v0 (`?mode=demo&surface=effect`)

A separate, demo-only, **read-only** surface that shows one recorded output of
a synthetic local rehearsal run: what a custodian's library returned for a
decision, an authorization, a reservation, its read back and reconciliation, a
refusal because the pool changed (nothing written; a **new** decision is
required; no refresh or retry is offered), and a new decision. It is honoured
only in demo mode, nothing links to it, and it shares no view with the decision
walkthrough (whose practice vote and four-stage panel mean something different
by "authorized").

- **Source:** one committed, byte-identical copy of an export written by a Rust
  test on another branch lineage (not on `main`):
  `fixtures/effect-evidence/kernel-export.json`, pinned by SHA-256 in
  `effect-evidence.js` and, independently, in `effect-evidence.test.cjs`. The
  page computes the SHA-256 of the file's decoded text (`resp.text()`) itself and refuses any other decoded text. A leading byte-order mark is stripped by decoding, so a BOM-prefixed copy of the pinned bytes would also pass, and invalid UTF-8 becomes U+FFFD and changes the hash. See
  `fixtures/effect-evidence/README.md` for the producer, both hashes and the
  manual regenerate-and-copy step.
- **What it says about itself:** "You took no part in this decision. The votes
  shown were cast with synthetic keys held by the test that produced this
  file." It is a recorded, unsigned, custodian-local summary you cannot verify
  from here; the five-way labels on every step are shown as "asserted by the
  rehearsal", never as checked by the page.
- **What it refuses (visible reason, nothing from the file shown):** not marked
  synthetic, unknown format, any field outside the closed schema, a missing or
  incomplete five-way label, remote execution other than "never", a missing or
  altered "did not establish" list, any disclosure flag not false, a long
  hexadecimal value (only 8-hex hashes are allowed), any of the producer's
  forbidden words, an empty export, numbers or step order that disagree, or any
  file whose decoded text is not the pinned text.
- **No control of any kind:** no approve, accept or consent state, no button,
  input, form or link, no gateway call, no credential, no key, no storage. The
  only network use is one `GET` of the pinned fixture (a guard accepts exactly
  that path).
- **"What this does not show"** is a fixed catalog that names the excluded
  concepts (delivery, settlement, consent, provider acceptance, ...). It is the
  only place those ideas are named; it is exempt from the word scan and pinned
  verbatim by the tests.

```bash
node web/member-shell/effect-evidence.test.cjs   # validate, render, refusals, reachability (no browser)
```

Not claimed: browser rendering, axe, keyboard or screen-reader qualification
(Node 20 has also not been run); that the recorded run is true; any application
integration, provider acceptance, delivery, durability beyond a clean reopen, or
remote execution. CI does **not** run `effect-evidence.test.cjs`: no workflow
step runs it and `decision-walkthrough.test.cjs` does not require it.

## Readable-requirement presenter v0 (`?mode=demo&surface=requirement`)

A second, separate, demo-only, **read-only** surface (the kernel-evidence
presenter above is untouched). It shows one requirement from a synthetic
rehearsal (IA-R0), decoded by a strict decoder from the exact canonical bytes
in the file, and checks it independently of the file's producer: it recomputes
SHA-256 with WebCrypto over the domain-prefixed bytes and compares that, and
the decoded quantity, unit and pool, with what the kernel record is said to
carry (AGREE / DISAGREE as data), plus the request commitment recomputed from
the export's own fields.

- **Decoded vs explained:** the block "Canonical requirement, decoded from the
  bytes the file says the kernel record commits to" is set apart from the block
  "Explanation, not part of what was committed" (heading, solid vs dashed rule).
- **What AGREE means:** only that the displayed bytes hash to the value the
  file says the kernel record carries. The page never says or implies that a person saw,
  understood, chose or approved anything; it shows the closed set of limitations
  as the page's own catalog sentences (keyed by validated ids, never the file's
  strings) plus its own dishonest-holder reminder.
- **Fail closed:** a BOM, any non-ASCII byte, a duplicate JSON key, an ambiguous
  number (`4.0`, an exponent, `-0`, a leading zero, above 2^53-1), an unknown
  format / version / domain, any extra or missing key, a malformed requirement
  (strict decode), inconsistent outcomes, no WebCrypto, or a file whose **raw
  bytes** do not match the pinned SHA-256 is refused by name and nothing from the
  file is shown. If a comparison DISAGREES the requirement text is withheld.
- **The pin is not the only defence:** `validateExport(bytes | parsed)` checks
  the parsed export on its own, whatever the pin says: exactly one accepted
  outcome; every outcome's scenario name, detail code, result class and message
  wording in a closed catalog and agreeing with the file's own values (quantity,
  unit, pool revision step, request hash); the closed provenance wording; the
  closed set of limitations (the dishonest-holder limit must be present); the
  effect commitment's shape. Outcome text is **not** rendered as free prose: each
  outcome shows a page-authored reading chosen by its validated detail code, and
  the file's own message appears only after it matched the closed wording for its
  scenario, in a row labelled as recorded text that the page does not interpret.
  The pin remains as a second, independent consistency check; its literal is in
  the same origin as the page, so it is not a trust boundary.
- **Stated limits:** the effect commitment is SHA-256 over inputs that include
  the custodian target, which is not in the export, so this page cannot
  recompute it; a changed value of the right shape that differs from every other
  value in the file is undetectable here (only the pin refuses it). A fully
  self-consistent forgery (bytes, hashes, commitment and messages all rewritten)
  AGREEs, because the page cannot know the values are real kernel output.
  Quantities above 2^53-1 cannot be written as a JSON number and are refused by
  name (`number_out_of_range`); a future export would need a decimal string.
- **Source:** `fixtures/requirement-evidence/export.json`, the **real export of
  the IA-R0 producer test** (synthetic rehearsal; 19 outcomes generated by
  running the scenarios; hash agreement only, not evidence that anyone saw or
  approved anything). `fixtures/requirement-evidence/spec-vector.json` is a
  test-only cross-check against the IA-R0 pinned vector; the page never links or
  requests it and refuses it, but it sits in the served tree. It could live
  outside `web/` (the page does not need it); it was left in place because that
  would move it outside the `member_shell_relevant` CI path filter, which
  matters once its test suite is wired into CI (see the fixtures README, Location).
- **Closed v0 set:** the 19 scenarios, the detail codes, the message wording, the
  limitations and the one context-label pair are closed lists. A file with fewer
  scenarios (only the accepted outcome, or no holder family) is refused as
  `outcomes_incomplete`; labels are shown from the page's own catalog, never from
  file prose; a v1 producer change needs the reviewed extension described in the
  fixtures README.
  See `fixtures/requirement-evidence/README.md` for provenance, the two pins and
  the replace procedure.

```bash
node web/member-shell/requirement-evidence.test.cjs   # decode, cross-checks, refusals, semantic layer, render (no browser)
node web/member-shell/dom-harness-safety.test.cjs     # node DOM harness parser (linear time) + decision-walkthrough snapshot
```

Not claimed: browser rendering, axe, keyboard or screen-reader qualification
(Node 20 has not been run either); that the recorded run is true. CI does
**not** run `requirement-evidence.test.cjs`.

## How to run

Serve the **`web/` directory** as the root (the demo fixture fetch crosses
into `web/pilot-ui/`, so serving `web/member-shell/` alone breaks demo
mode):

```bash
cd web
python3 -m http.server 8000
```

Then open:

- Demo: <http://localhost:8000/member-shell/?mode=demo>
- Live: <http://localhost:8000/member-shell/> (gateway at
  `http://localhost:8080`)
- Organizer rehearsal: <http://localhost:8000/member-shell/?mode=live&surface=organizer>
  (needs a gateway started with `ICN_GOVERNANCE_BUILD_MODE=rehearsal`)
- Decision walkthrough (fixture-only): <http://localhost:8000/member-shell/?mode=demo&surface=decision>

Live-mode note: the browser enforces CORS, and the shell's requests carry
an `Authorization` header, which forces a CORS preflight. Start the node
with the shell's page origin allowed:

```bash
ICN_CORS_ORIGINS="http://localhost:8000" icnd --config ... --gateway-enable ...
```

(`ICN_DEV_MODE` also switches to the dev CORS config; see `configure_cors`
in `icn/crates/icn-gateway/src/security.rs`.) Without it the preflight is
rejected and the shell reports "Technical detail: Failed to fetch" — that
symptom means CORS, not a broken node. With the origin allowed, real
gateway answers come through and render in plain language (verified
end-to-end 2026-06-12: a rejected credential renders "The node answered
401: Authentication failed…" with the degraded-sync chip).

## Internationalization (i18n) seam

This client ships the **infrastructure** for language, not a set of
translations (icn#2042). Adding a language is a catalog entry, not a code
change.

### How it works

`i18n.js` (loaded before `shell.js`) exposes `window.ICNI18n`. Every
member-facing string in `shell.js` and `index.html` is externalized into a
catalog keyed by short semantic dotted keys (`sync.synced`, `lifecycle.sent`,
`card.timePressure.none`, `live.invalidUrl`, `receipt.whatThisProves`, …).
`shell.js` renders by calling `ICNI18n.t(key, params)`; `index.html` carries
`data-i18n="key"` on every static text node and
`data-i18n-attr="placeholder:key;aria-label:key"` for attributes, which
`shell.js` applies on boot. Rendering stays `textContent` /
element-construction only — catalog strings can never inject markup.

The closed member-facing vocabulary from `docs/spec/member-shell-v0.md`
(`Synced`, `Sent — waiting for receipt`, `Confirmed`, …) lives in the `en`
catalog **byte-identical** to the spec. Glyphs (`✓ ⚠ ● ○ ◐ ▲`), record-class
names (`ActionItemCompletionReceipt`), raw enum values, DIDs, ids, and hashes
are **not** translated — they stay in code / under "details".

### Adding a language (no code change)

1. Add one entry to `MESSAGES` in `i18n.js`:
   `MESSAGES.fr = { "sync.synced": "Synchronisé", … }`. A **partial** catalog
   is fine.
2. Add one row to `LOCALES`: `fr: { name: "Français", dir: "ltr" }`.

The language appears in the selector automatically. No `shell.js` change.

### Per-key fallback + translation-pending behavior

`t(key, params)` resolves: **active locale → `en` → the key itself** (never
throws, never blanks). A key missing from a non-English catalog falls back to
the English string per the spec's "translation pending" rule — the member sees
real text, never an empty slot. The shipped `ar` locale has **no**
translations on purpose: it demonstrates `dir="rtl"` mirroring plus the
per-key English fallback for an as-yet-untranslated language.

### Switching language

- **URL:** append `?lang=<locale>` (e.g. `?lang=ar`).
- **Selector:** a labelled `<select>` in the header (inside `<nav
  aria-label="Language">`); changing it sets `?lang=` and reloads.
- **Auto:** with no `?lang=`, the active locale is resolved from
  `navigator.language` by prefix match, else `en`.

`applyDocumentLocale()` sets `<html lang>` and `<html dir>` at runtime;
`<html lang="en">` stays the static default in the markup.

### RTL

Layout uses CSS logical properties (`margin-inline`, `padding-inline`,
`inset-inline`, `border-inline-start`, `text-align:start`) so `dir="rtl"`
mirrors the page correctly. Try `?lang=ar`.

### Pseudo-locale coverage test (`?lang=qps-ploc`)

`?lang=qps-ploc` renders every externalized string through a transform that
wraps it in `⟦…⟧` and accents vowels (`⟦Sýncéd⟧`). It derives from the `en`
catalog, so coverage is exact: **any plain-English text left on screen under
`?lang=qps-ploc` is a missed extraction.** Fixture/server data (display names,
card titles, domain names) and raw technical identifiers (ids, enum strings,
DIDs, hashes, class names) are intentionally *not* wrapped — they are data, not
UI chrome. The document `lang` becomes `en-x-ploc` (a valid BCP-47 private-use
tag) so the pseudo-locale keeps `html-lang-valid` passing.

Verified end-to-end with axe-core (`wcag2a/2aa/21aa/22aa`) at three locales:
`en` (0 violations, ltr), `qps-ploc` (0 violations, every chrome string
flipped), `ar` (0 violations, `dir=rtl`, English fallback).

### Non-goals

No real translations ship in this v0 client (the infrastructure is the
deliverable). No server-side locale negotiation. No per-locale number/date
libraries beyond the locale-aware `toLocaleString()` already used for dates.
See `docs/spec/member-shell-i18n-v0.md` for the seam's contract.

## ADR-0028 accessibility checklist (honest)

Implemented in this v0 client:

- [x] Semantic HTML (header/nav/main/sections/headings/lists/dl); ARIA used
      only to extend (`role="status"`, `aria-live`, `aria-current`,
      `aria-describedby`)
- [x] WCAG 2.2 AA contrast — palette chosen against AA and documented in
      `shell.css` (computed ratios noted per color; not yet verified by an
      external audit tool)
- [x] `:focus-visible` ring on every interactive element (links, buttons,
      inputs, disclosure summaries)
- [x] `prefers-reduced-motion` respected (no motion used; guard rule kills
      any future animation/transition)
- [x] No information by color alone — every status carries glyph + text
      label; grayscale-safe
- [x] Scalable type — rem units throughout, `html { font-size: 100% }`
      respects the user's setting
- [x] Plain language first, jargon explained inline (DID defined where
      shown; raw enums/ids/hashes only under "details" disclosures)
- [x] Stable layout — single column, fixed section order, no layout shift
      on status change
- [x] Visible what's-next affordances (mode links, connect button, per-card
      action or explanation of why none, "Check again", help section)
- [x] ≥ 44px (2.75rem) hit targets on buttons and inputs
- [x] Consequences explained pre-action; permanence stated; distinct
      Confirm/Cancel (cognitive-load floor)

NOT yet implemented (declared gaps, per ADR-0028's "partial floor
compliance with the gap declared"):

- [ ] Glossary endpoint integration (icn#1610 — endpoint does not exist yet)
- [x] Multi-language / translation tagging (icn#2042; icn#1740) —
      **infrastructure present** (externalized string catalog + locale switch
      via `?lang=` and a labelled selector + RTL via `dir` + per-key English
      fallback / "translation pending" path + `?lang=qps-ploc` pseudo-locale
      coverage test). **Translations pending:** no real non-English catalog
      ships yet; the `ar` locale demonstrates RTL + fallback only. See the
      "Internationalization (i18n) seam" section above.
- [ ] Offline tolerance — no caching, no draft-intent queue, no service
      worker; this client requires the network it names
- [ ] Screen-reader and switch-control testing — not performed; semantics
      are in place but untested with real AT
- [ ] 200% zoom and low-end-device verification — not performed by a human
- [ ] Privacy-preserving accommodation path (no accommodation profile
      exists in this client)
- [ ] Deadline-justice metadata rendering (cards do not carry it yet)
- [ ] Captions/transcripts — no media in this client (floor not exercised)

## Browser tests (dev tools — not shipped)

Playwright-based, borrowing Playwright + axe from `web/pilot-ui`'s
devDependencies (`#1735`); none are loaded by `index.html`. Serve the `web/`
root first:

```bash
cd web/pilot-ui && npm ci && npx playwright install chromium
( cd web && python3 -m http.server 8099 --bind 127.0.0.1 & )
export NODE_PATH=web/pilot-ui/node_modules
# member surface
node web/member-shell/pending-publish.test.cjs http://127.0.0.1:8099
node web/member-shell/a11y-walkthrough.cjs     http://127.0.0.1:8099 ./out
# organizer rehearsal surface (#2386), route-intercepted against the runtime shapes
node web/member-shell/organizer-workflow.test.cjs http://127.0.0.1:8099
node web/member-shell/organizer-a11y.cjs          http://127.0.0.1:8099 ./out
```

`organizer-workflow.test.cjs` drives the full review→confirm loop plus the
security/robustness boundaries (setup/bindings-write/reset unreachable, no DID in
the DOM, stale-409 clears Confirm, one-request-per-confirm, abandoned-response
guard, reconnect clears prior rows, memory-only credential); `organizer-a11y.cjs`
runs axe (`wcag2a/2aa/21a/21aa/22aa`) + keyboard + 200% zoom + 375px + pseudo-
locale + RTL across the surface's states; `organizer-mock.cjs` is the shared
stateful runtime mock both use. **An automated pass is not the human
assistive-technology gate (#2041).**

## Node tests for the decision walkthrough (no browser, no npm)

```bash
node web/member-shell/decision-walkthrough.test.cjs          # rule, standing, stages, guard, rendered surface
node web/member-shell/walkthrough-decision.cjs ./out-decision # step-by-step text + static HTML snapshots
```

Both use `dom-harness.cjs`, a small dependency-free in-process DOM that parses
`index.html`, runs the page's own scripts in a node `vm` context, and records
every fetch / XHR / beacon / WebSocket / form submit / navigation the page
attempts. It is **not a browser**: it proves rendering logic, text, and request
behaviour, but says nothing about layout, focus visibility, zoom, or
assistive-technology behaviour, and it does not show that a live region is
actually spoken. Its start-tag scanner is linear-time (no backtracking expression)
and differs from the earlier one on one malformed shape only: a quote glued to the
next character (`a="x"y`, `a=''b`) is one unquoted run, where the earlier two-pass
reading split it into an attribute and a stray one (a fuzz found no other
difference; `index.html` and the decision-walkthrough snapshots are identical).
These tests are not yet wired into the CI `member-shell` job
(a one-step addition is prepared but needs separate authorization for shared
CI); the browser/axe drivers above do not cover this surface.

## What this does NOT claim

- Not the production member shell; no platform decision (iOS/Android/PWA/
  native) is made or implied.
- The organizer rehearsal surface (`?surface=organizer`) is not organizer-ready
  or accessibility-validated; it is a Rehearsal-mode-only review→confirm rehearsal
  over fictional data, the browser never handles a DID or setup/write/completion
  authority, and the human assistive-technology gate (#2041) stays open.
- Not the full member-shell-v0 information architecture — the spec's ten
  surfaces include Decisions/Governance, Records/Artifacts, Privacy/Access,
  and a scope switcher that this client does not implement. (The
  `?surface=decision` walkthrough is a fixture-only rehearsal of one decision,
  not the Decisions/Governance surface.)
- No offline support, no local cache, no draft-intent queue.
- No private-record (ScopedVault) surface.
- Demo mode signs nothing and proves no runtime behavior; live mode is a
  local dev rehearsal, not a pilot, not production, not a live federation.
