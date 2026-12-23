/* ICN Member Shell — i18n seam (icn#2042).
 *
 * Dependency-free. No framework, no build step, no storage, no network.
 * A single IIFE exposing `window.ICNI18n`. Loaded BEFORE shell.js.
 *
 * This is the INFRASTRUCTURE for language, not a set of translations. Adding a
 * language is a catalog entry (`MESSAGES[locale]` + a `LOCALES` row), never a
 * code change. The English catalog is the source of truth and the per-key
 * fallback target.
 *
 * Contract: docs/spec/member-shell-i18n-v0.md. Consistent with the closed
 * member-facing vocabulary in docs/spec/member-shell-v0.md — the SYNC and
 * LIFECYCLE values below are byte-identical to that spec's closed set.
 *
 * Hard rules honored here:
 *  - Glyphs (✓ ⚠ ● ○ ◐ ▲) are NOT strings in this catalog; they stay in code.
 *  - Class/record names (ActionItemCompletionReceipt), raw enum values, DIDs,
 *    ids, and hashes are NOT translated.
 *  - No payment/wallet/balance/currency/token/blockchain/timebank vocabulary.
 */
(function () {
  "use strict";

  // -------------------------------------------------------------------------
  // The catalog. EVERY member-facing string in shell.js + index.html lives
  // here, keyed by short semantic dotted keys. Parametrized strings use
  // {name} placeholders interpolated by t().
  // -------------------------------------------------------------------------
  var MESSAGES = {
    en: {
      // --- Document chrome / index.html static text ---------------------
      "doc.title": "ICN Member Shell — v0 reference client",
      "skip.toMain": "Skip to main content",
      "header.title": "ICN Member Shell",
      "header.subtitle": "v0 reference client",
      "header.lede": "Your view of your own participation: who you are here, what you are authorized to do, what needs your attention, and the receipts that prove what happened.",

      // Mode nav
      "nav.mode.label": "Mode",
      "nav.mode.demo": "Demo mode (fixture data)",
      "nav.mode.live": "Live mode (local node)",

      // Language selector
      "nav.language.label": "Language",
      "nav.language.choose": "Choose language",

      // Demo launcher section

      // Connect section
      "connect.heading": "Connect to a local node",
      "connect.body": "Enter the address of a locally running ICN gateway and paste an access credential (the signed authorization string issued by the gateway's sign-in flow). Your credential is kept only on this page while it is open. It is never saved, never written to storage, and never sent anywhere except the gateway address you enter.",
      "connect.gatewayLabel": "Gateway address",
      "connect.credentialLabel": "Access credential",
      "connect.credentialPlaceholder": "Paste credential",
      "connect.credentialHelp.before": "Needs the ",
      "connect.credentialHelp.middle": " scope to read your standing and action cards. Marking a task complete additionally needs ",
      "connect.credentialHelp.or": " or ",
      "connect.credentialHelp.after": ". If connecting fails immediately with \"Failed to fetch\", the node was not started with this page's address in ",
      "connect.credentialHelp.end": " — see this directory's README.",
      "connect.submit": "Connect and load my standing",

      // Sync / records section
      "sync.heading": "Records status",

      // Identity section
      "identity.heading": "Who am I here",
      "identity.showTechnical": "Show technical identifier",
      "identity.didIntro": "Your network identity (a ",
      "identity.didDfn": "DID",
      "identity.didIntroAfter": " — decentralized identifier, the address your participation records are tied to):",

      // Standing section
      "standing.heading": "My standing",
      "standing.explain": "Standing is what this institution currently recognizes about you: where you are a member, which roles you hold, and what those roles authorize you to do.",
      "standing.memberships": "Memberships",
      "standing.rolesAndAuthority": "Roles and authority",

      // Cards section
      "cards.heading": "Things you can act on",
      "cards.explain": "Each card below is something open to you right now, with what it is, why you are allowed to act, and what will happen if you do.",

      // Pending-publish review preview (#1726). Read-only rows proposed for
      // review before anything is recorded or published.
      "pendingPublish.heading": "Review preview",
      "pendingPublish.explain": "These are items proposed for review before anything is recorded or published. Each shows what it is, where it applies, its review status, and what evidence is expected later. Nothing here authorizes, publishes, or completes anything.",
      "pendingPublish.boundary": "Preview rows are evidence presented for review. They are not authorization, publication, custody writes, or completed actions.",

      // Receipts section
      "receipts.heading": "Receipts",
      "receipts.explain": "A receipt is the record that proves something happened: who acted, what obligation it satisfied, and when. The plain-language summary comes first; the formal evidence is available under “Show evidence detail.”",

      // Help section
      "help.heading": "Need help?",
      "help.body": "If something here looks wrong — a missing membership, a card you cannot act on, a record you want reviewed — contact your steward. In this reference client the steward contact path is not wired; a real deployment fills this in from its institution package.",

      // Footer
      "footer.intro": "This is a ",
      "footer.referenceClient": "reference client",
      "footer.middle": " proving the ",
      "footer.linkText": "member-shell-v0 rendering contract",
      "footer.after": " is implementable. It is not the production member shell, makes no platform decision, has no offline support, and claims no live-federation or production posture. See the README in this directory for the honest maturity and accessibility checklist.",

      // --- Honesty banner ----------------------------------------------
      "banner.loading": "Loading…",
      "banner.demo": "Fixture-backed demo — no live node, nothing signed.",
      "banner.live": "Live-local node — dev rehearsal, not production.",

      // --- Sync state (closed vocabulary, member-shell-v0 §"Sync state") -
      // VERBATIM. Byte-identical to the spec's closed set.
      "sync.synced": "Synced",
      "sync.delayed": "Sync delayed",
      "sync.verifying": "Some records are being verified",
      "sync.paused": "Action paused until records sync",
      "sync.receipt": "Receipt available",
      "sync.review": "Review required",
      "sync.degraded": "Sync delayed / degraded",

      // --- Action lifecycle (closed vocabulary, §"Action lifecycle") ----
      // VERBATIM. Byte-identical to the spec's closed set.
      "lifecycle.open": "Open",
      "lifecycle.openPaused": "Open but paused",
      "lifecycle.sent": "Sent — waiting for receipt",
      "lifecycle.confirmed": "Confirmed",
      "lifecycle.declined": "Declined",
      "lifecycle.closedDeadline": "Closed — deadline passed",
      "lifecycle.closedSuperseded": "Closed — superseded",
      "lifecycle.closedAuthority": "Closed — insufficient authority",

      // --- ActionCard plain-language enum maps (ADR-0027) ---------------
      "action.vote": "Cast a vote",
      "action.attend": "Confirm attendance",
      "action.complete": "Mark a task complete",
      "source.proposal": "A proposal in your domain",
      "source.meeting": "A scheduled meeting",
      "source.actionItem": "A task assigned to you",
      "source.availableSoon": "Available soon (not yet enabled)",
      "scope.entity": "Affects your whole organization",
      "scope.structure": "Affects one body within your organization (a committee or working group)",
      "scope.individual": "Affects only you",
      "risk.low": "Low impact",
      "risk.normal": "Normal impact",
      "risk.elevated": "Take extra care",

      // --- Formatting / time -------------------------------------------
      "time.noTimestamp": "(no timestamp)",
      "time.day": "day",
      "time.days": "days",
      "time.hour": "hour",
      "time.hours": "hours",
      "time.minute": "minute",
      "time.minutes": "minutes",
      "time.closesIn": "closes in about {n} {unit}",
      "time.deadlinePassed": "deadline passed about {n} {unit} ago",
      "hash.unavailable": "(unavailable)",

      // --- Identity / standing render ----------------------------------
      "identity.noDisplayName": "(no display name configured)",
      "identity.unknownDid": "(unknown)",
      "membership.member": "You are a member of this domain (you are on its member list).",
      "membership.unverified": "Your membership here comes from a participation-trust source and is shown as unverified in this view. That does not mean you are not a member — it means this view does not evaluate it.",
      "membership.other": "Membership status: {status}",
      "standing.noMemberships": "No memberships are recorded for you yet. If you expect to see one, please contact your steward.",
      "standing.noRoles": "You hold no recorded roles right now.",
      "standing.showTechnical": "Show technical detail",
      "standing.kv.domainId": "Domain id",
      "standing.kv.membershipSource": "Membership source",
      "standing.kv.status": "Status",
      "standing.structureNameUnavailable": "structure {id} (its name is currently unavailable — something may be off; you can ask your steward)",
      "standing.roleHeading": "{role} — {structure}",
      "standing.roleAuthorizes": "This role authorizes you to act in these areas: {scopes}.",
      "standing.roleNoScopes": "(none recorded)",
      "standing.heldSince": "Held since {start}",
      "standing.heldSinceEnds": "Held since {start}; ends {end}",
      "standing.kv.roleAssignmentId": "Role assignment id",
      "standing.kv.structureId": "Structure id",
      "standing.kv.parentEntity": "Parent entity",
      "standing.kv.parentEntityNone": "(none)",
      "standing.kv.authorityScopeStrings": "Authority scope strings",

      // --- Action cards render -----------------------------------------
      "cards.none": "Nothing needs your attention right now.",
      "cards.checkAgain": "Check again",
      "card.untitled": "(untitled card)",
      "card.beforeYouDecide": "Before you decide: {hint}",
      "card.kv.askedToDo": "What you are being asked to do",
      "card.action.fallback": "Act ({action})",
      "card.kv.whereFrom": "Where this comes from",
      "card.kv.whereApplies": "Where this applies",
      "card.kv.scope": "Scope",
      "card.kv.whyYouCanAct": "Why you can act here",
      "card.noAuthorityBasis": "(no authority basis given)",
      "card.kv.authorization": "Authorization",
      "card.auth.authorized": "You are authorized for this.",
      "card.auth.assignedCompletion": "The node checks your authorization when you confirm. Assigned tasks are authorized by your assignment, which this view cannot evaluate from your standing alone.",
      "card.auth.insufficient": "This requires authority you do not currently hold: {missing}.",
      "card.kv.timePressure": "Time pressure",
      "card.timePressure.none": "No time pressure.",
      "card.exactTime": "Exact time",
      "card.localTime": "{time} (your local time)",
      "card.kv.careLevel": "Care level",
      "card.kv.whatHappens": "What happens if you act",
      "card.whatHappens.receipt": "Acting will produce a receipt — a permanent record you can review in your Receipts.",
      "card.whatHappens.noReceipt": "Acting is not expected to produce a receipt.",
      "card.showTechnical": "Show technical detail",
      "card.kv.cardId": "Card id",
      "card.kv.underlyingRecordId": "Underlying record id",
      "card.kv.domainId": "Domain id",
      "card.domainIdNotCarried": "(not carried on this card)",
      "card.kv.rawKind": "Raw kind / action / scope / risk",

      // --- Pending-publish review preview (#1726) -----------------------
      "pp.origin.committedFixture": "Fictional rehearsal data (committed fixture)",
      "pp.origin.liveRuntime": "Live node data",
      "pp.origin.rehearsalRuntime": "Rehearsal node data (fictional)",
      "pp.empty.fixture": "No rehearsal rows in this fixture.",
      "pp.empty.live": "This node has no items awaiting review right now.",
      "pp.kind.actionItem": "Action item",
      "pp.kind.decision": "Decision",
      "pp.kind.attendance": "Attendance",
      "pp.kind.obligation": "Obligation",
      "pp.kind.allocation": "Allocation",
      "pp.kind.settlement": "Settlement",
      "pp.kind.evidenceNote": "Evidence note",
      "pp.kind.riskNote": "Risk note",
      "pp.status.pendingReview": "Awaiting review",
      "pp.status.approvedForPublish": "Approved to stage the next step",
      "pp.status.rejected": "Set aside — not recorded",
      "pp.status.needsEdit": "Needs an edit before review",
      "pp.status.needsMoreInfo": "Needs more information",
      "pp.beforeYouRead": "Before you read this: {hint}",
      "pp.kv.whereApplies": "Where this applies",
      "pp.kv.governingBody": "Governing body",
      "pp.kv.assignee": "Suggested assignee",
      "pp.assignee.whatIsThis": "What is this?",
      "pp.assignee.note": "This is an organizer-readable label, not a DID. Identity binding is a separate private step.",
      "pp.kv.whyProposed": "Why it is proposed here",
      "pp.noAuthorityBasis": "(no basis given)",
      "pp.kv.careLevel": "Care level",
      "pp.kv.expectedEvidence": "Expected evidence",
      "pp.receipt.expected": "A {category} is expected later. It has not been issued; this row does not create it.",
      "pp.receipt.notExpected": "No receipt is expected for this row.",
      "pp.receipt.governance": "governance receipt",
      "pp.receipt.attendance": "attendance receipt",
      "pp.receipt.actionItemCompletion": "action-item completion receipt",
      "pp.receipt.settlement": "settlement receipt",
      "pp.receipt.none": "none",
      "pp.showTechnical": "Show technical detail",
      "pp.kv.rowId": "Row id",
      "pp.kv.provenance": "Where this came from",
      "pp.prov.committedFixture": "Committed fixture (fictional)",
      "pp.prov.meetingRecord": "Meeting record",
      "pp.prov.governanceRecord": "Governance record",
      "pp.prov.exampleSnippet": "Example snippet",
      "pp.prov.repoSafePaste": "Repo-safe paste",
      "pp.prov.priorEvidencePacket": "Prior evidence packet",
      "pp.kv.rawKind": "Raw kind / status / risk",

      // --- Complete flow (the one mutation) -----------------------------
      "complete.noDomainRef": "This card does not carry a domain reference, so this client cannot address the completion endpoint for it.",
      "complete.openButton": "Mark complete…",
      "complete.beforeConfirm": "Before you confirm",
      "complete.kv.whatChanges": "What will change",
      "complete.whatChanges.body": "This task will be recorded as completed, in your name.",
      "complete.kv.whyYouMay": "Why you may do this",
      "complete.kv.scope": "Scope",
      "complete.kv.receipt": "Receipt",
      "complete.receipt.expected": "A completion receipt will be produced and shown in your Receipts.",
      "complete.receipt.notExpected": "No receipt is expected for this action.",
      "complete.kv.canUndo": "Can this be undone?",
      "complete.canUndo.body": "The completion record is permanent once accepted. This client offers no undo; if you complete it in error, contact your steward.",
      "complete.confirmButton": "Confirm — mark complete",
      "complete.cancelButton": "Cancel",
      "complete.closeButton": "Close",
      "complete.sentFetching": "{sent} — completion accepted, fetching the receipt.",
      "complete.confirmedSeeReceipts": "{confirmed}. {receipt} — see your Receipts below.",
      "complete.syncDetail": "Your latest action produced a receipt. Records were last refreshed at {time}.",
      "complete.receiptReadFailed": "Your completion was accepted and recorded. The receipt could not be retrieved right now ({error}). Do not redo the task — refresh your Receipts later or ask your steward.",
      "complete.rejected": "Rejected with reason: {error} Nothing was recorded. You can try again or contact your steward.",
      "complete.receiptContext": "You marked a task complete.",

      // --- Receipts render ---------------------------------------------
      "receipts.none": "No receipts to show yet. When you complete an action that produces a receipt, it appears here.",
      "receipt.who.self": "You",
      "receipt.who.other": "Another member (identifier under evidence detail)",
      "receipt.actionCompleted": "Action completed",
      "receipt.markedComplete": "{who} marked a task as complete on {when}.",
      "receipt.whatThisProves": "What this proves: who acted (the actor recorded below), which obligation it satisfied (the task identified below), and when. {context}",
      "receipt.showEvidence": "Show evidence detail",
      "receipt.kv.recordClass": "Record class",
      "receipt.kv.taskId": "Task (action item) id",
      "receipt.kv.domainId": "Domain id",
      "receipt.kv.actor": "Actor",
      "receipt.kv.transition": "Transition",
      "receipt.kv.completedAt": "Completed at (unix seconds)",
      "receipt.kv.recordHashDemo": "Record hash (illustrative fixture value — not a real blake3 binding)",
      "receipt.kv.recordHashLive": "Record hash (blake3, canonical binding of the fields above)",

      // --- Demo mode flow ----------------------------------------------
      "demo.loadingFixture": "Loading the committed fixture snapshot…",
      "demo.receiptContext": "This is a fictional demonstration receipt for a previously completed task; it is not tied to any card above.",
      "demo.syncedDetail": "Fixture snapshot generated at {when}. Deadlines above are read relative to that snapshot moment, because fixture data does not move with the clock.",
      "demo.loadFailed": "The fixture files could not be loaded ({error}). Make sure the page is served from the web/ directory — see the README.",

      // --- Live mode flow ----------------------------------------------
      "live.nodeAnswered": "The node answered {status}: {reason}",
      "live.askingStanding": "Asking the node for your standing…",
      "live.syncedDetail": "Records last refreshed at {time}. This view is a snapshot; refresh to re-check.",
      "live.connected": "Connected. Your standing and open actions are shown below.",
      "live.standingUnavailable": "Your standing is currently unavailable. We'll keep trying. If this persists, please contact your steward.",
      "live.couldNotLoad": "Could not load your records. Technical detail: {error}",
      "live.invalidUrl": "That gateway address is not a valid URL.",
      "live.urlScheme": "The gateway address must start with http:// or https://.",
      "live.pasteCredential": "Paste an access credential first.",

      // --- Demo launcher flow ------------------------------------------
      "launcher.notConnected": "Not connected yet. Enter your local gateway address above.",
      "launcher.pasteHint": "Opened from an operator session link. Paste the session credential printed by `sudo icn-demo-session-link` on the demo VM, then connect.",

      // --- #2289 organizer-steward evidence surface (fixture-only) -------
      // Renders the ten already-landed process/evidence receipts (the eight
      // ADR-0026 Layer 2 process-transition classes plus the export-boundary
      // EvidencePacketExportPreparedReceipt and the availability-boundary
      // EvidencePacketMadeAvailableReceipt) as a plain-language evidence story,
      // plus a repo-safe evidence summary. Fixture/dev only; nothing signed;
      // read-only. No readiness is claimed. Fixture-only render: no new receipt
      // class. Export-prepared landed at runtime in icn#2326; made-available
      // landed at runtime in icn#2333 and is rendered here.
      "evidence.process_session_opened.heading": "Process session opened",
      "evidence.deliberation_entry_recorded.heading": "Deliberation input recorded",
      "evidence.decision_recorded.heading": "Decision recorded",
      "evidence.process_gate_result.heading": "Gate result recorded",
      "evidence.activation_crossed.heading": "Activation crossed",
      "evidence.mutation_plan_recorded.heading": "Mutation plan recorded",
      "evidence.mutation_applied.heading": "Mutation applied",
      "evidence.evidence_packet_produced.heading": "Evidence packet produced",
      "evidence.evidence_packet_export_prepared.heading": "Evidence packet export prepared",
      "evidence.evidence_packet_made_available.heading": "Evidence packet made available",

      // Deliberation redaction demo (steward-visible vs member/export-redacted).
      "evidence.redaction.stewardHeading": "What the steward body sees",
      "evidence.redaction.memberHeading": "What members and the export see",
      "evidence.redaction.notice": "Redacted here — the input text is not shown. {reason}",

      // Activation-boundary explainer (icn#2297): names the three states plainly
      // so the boundary is legible. Activation is not the change itself.
      "evidence.activation.boundaryHeading": "What crossing the activation boundary means here",
      "evidence.activation.boundary.decision": "A decision was recorded (the decision receipt above) — who recorded it, when, and a content fingerprint.",
      "evidence.activation.boundary.crossing": "That recorded decision then crossed from decision toward later action planning, with the required gate observed as passed. This receipt records only that the crossing happened.",
      "evidence.activation.boundary.deferred": "The later action planning itself — planning or applying any change — is not done here and remains deferred. Activation is the boundary, not the change; the receipt records a process fact and grants zero authority.",

      // Mutation-plan-recorded explainer (icn#2304): names the states plainly so
      // recording a plan is never read as applying it. Two later steps stay deferred.
      "evidence.mutationPlan.boundaryHeading": "What recording a mutation plan means here",
      "evidence.mutationPlan.boundary.decision": "A decision was recorded (the decision receipt above) — who recorded it, when, and a content fingerprint.",
      "evidence.mutationPlan.boundary.activation": "That recorded decision then crossed the activation boundary (the activation receipt above), with the required gate observed as passed.",
      "evidence.mutationPlan.boundary.planRecorded": "A mutation plan was then recorded — after activation, before any mutation was applied. This receipt references the activation it follows and fingerprints the plan body as a content hash. It records only that the plan record exists; it does not apply the plan, expose the private plan body, or grant authority.",
      "evidence.mutationPlan.boundary.applicationDeferred": "Applying the plan — making any change — is not done here and remains deferred. Recording the plan is the boundary, not the change.",
      "evidence.mutationPlan.boundary.evidencePacketDeferred": "Producing an evidence packet from the plan is also not done here and remains deferred.",

      // Mutation-applied explainer (icn#2311): names the states plainly so an
      // application-recorded fact is never read as executing/authorizing the
      // mutation. Evidence-packet production stays deferred.
      "evidence.mutationApplied.boundaryHeading": "What recording a mutation applied means here",
      "evidence.mutationApplied.boundary.decision": "A decision was recorded (the decision receipt above) — who recorded it, when, and a content fingerprint.",
      "evidence.mutationApplied.boundary.activation": "That recorded decision then crossed the activation boundary (the activation receipt above), with the required gate observed as passed.",
      "evidence.mutationApplied.boundary.planRecorded": "A mutation plan was then recorded (the mutation-plan receipt above) — after activation, before any mutation was applied.",
      "evidence.mutationApplied.boundary.applied": "The plan's application was then recorded here — an application fact. This receipt references the plan it applies and fingerprints the applied result as a content hash. It does not execute, authorize, validate, enforce, roll back, or prove the mutation correct; it does not expose the applied-result body; and it grants zero authority.",
      "evidence.mutationApplied.boundary.evidencePacketDeferred": "Producing an evidence packet from the application is not done here and remains deferred.",

      // Evidence-packet-produced explainer (icn#2319): names the states plainly
      // so a production-recorded fact is never read as delivery, acceptance,
      // audit certification, or verification. The receipt records a process
      // fact and grants zero authority.
      "evidence.evidencePacket.boundaryHeading": "What recording an evidence packet produced means here",
      "evidence.evidencePacket.boundary.decision": "A decision was recorded (the decision receipt above) — who recorded it, when, and a content fingerprint.",
      "evidence.evidencePacket.boundary.activation": "That recorded decision then crossed the activation boundary (the activation receipt above), with the required gate observed as passed.",
      "evidence.evidencePacket.boundary.planRecorded": "A mutation plan was then recorded (the mutation-plan receipt above) — after activation, before any mutation was applied.",
      "evidence.evidencePacket.boundary.applied": "The plan's application was then recorded (the mutation-applied receipt above) — an application fact, not the execution or authorization of the mutation.",
      "evidence.evidencePacket.boundary.producedHere": "An evidence packet was produced and recorded here. This receipt references the applied step it draws from, commits to the set of source receipts as a single fingerprint, and fingerprints the public/redacted packet artifact and the redaction profile that shaped it. No packet body, source receipt body, or private data is stored — fingerprints only.",
      "evidence.evidencePacket.boundary.notDelivered": "Producing the packet is not delivering it. This receipt does not assert delivery, acceptance, audit certification, human or assistive-technology verification, correctness, completeness, or legal sufficiency — those remain separate, later concerns. The receipt records a process fact and grants zero authority.",

      // Evidence-packet-export-prepared explainer (icn#2327): names the states
      // plainly so a preparation-recorded fact is never read as delivery, being
      // made available, receipt, acceptance, audit, or certification. This is
      // the ninth receipt class — the first beyond the eight process-transition
      // classes — and completes no #1748 acceptance gate.
      "evidence.exportPrepared.boundaryHeading": "What preparing an evidence packet export means here",
      "evidence.exportPrepared.boundary.produced": "An evidence packet was produced and recorded (the evidence-packet-produced receipt above) — a public/redacted artifact fingerprinted there, with no packet body stored.",
      "evidence.exportPrepared.boundary.preparedHere": "An export of that produced packet was then prepared here for a named recipient scope, under a declared export policy. This receipt references the produced packet (by id and record hash), echoes its public/redacted fingerprint as a proof link, and fingerprints the export policy — the policy body, packet body, recipient list, and any contact data are never stored; the recipient scope is a caller-opaque handle.",
      "evidence.exportPrepared.boundary.notDelivered": "Preparing an export is not sending it. This receipt does not assert that anything was made available, delivered, received, accepted, audited, or certified — those remain separate, later concerns. No export artifact was assembled by this surface.",
      "evidence.exportPrepared.boundary.noAuthority": "It carries no access, vault, custody, location, or retrieval meaning, records a process fact, and grants zero authority. Delivery and everything after it remain deferred.",
      "evidence.madeAvailable.boundaryHeading": "What making an evidence packet export available means here",
      "evidence.madeAvailable.boundary.exportPrepared": "An export of the produced packet was prepared for a named recipient scope (the evidence-packet-export-prepared receipt above) — a sender-side preparation fact, with no packet or policy body stored.",
      "evidence.madeAvailable.boundary.availableHere": "That prepared export was then made available to the same recipient scope here, under a recorded disclosure policy. This receipt references the export-prepared receipt (by id and record hash), echoes its public/redacted fingerprint and recipient scope as verified proof links, and fingerprints the disclosure policy and the availability method — the policy body, method descriptor, packet body, recipient list, and any contact data are never stored; no URL, endpoint, retrieval token, vault path, or location appears; the recipient scope is a caller-opaque handle.",
      "evidence.madeAvailable.boundary.notAccessed": "Making an export available is not sending or opening it. This receipt does not assert that the recipient retrieved, accessed, received, accepted, audited, or certified it, or agreed with it — those remain separate, later concerns. No artifact is assembled, fetched, or delivered by this surface.",
      "evidence.madeAvailable.boundary.noAuthority": "It carries no access, retrieval, custody, or vault meaning, records a process fact, and grants zero authority. Who may access the object is a separate authority decision, not asserted here. Access and everything after it remain deferred.",

      // Evidence-detail key/value labels for the ten receipt classes.
      "evidence.kv.domainId": "Domain id",
      "evidence.kv.sessionId": "Session id",
      "evidence.kv.openedBy": "Opened by (who recorded this fact)",
      "evidence.kv.recordedAt": "Recorded at (unix seconds)",
      "evidence.kv.entryId": "Entry id",
      "evidence.kv.author": "Author (who recorded this input)",
      "evidence.kv.entryKind": "Entry kind",
      "evidence.kv.bodyHash": "Content fingerprint (body hash — proof of content; the input itself is never stored)",
      "evidence.kv.decisionId": "Decision id",
      "evidence.kv.recordedBy": "Recorded by (who recorded this fact, not who decided)",
      "evidence.kv.gateKind": "Gate kind",
      "evidence.kv.gateResult": "Gate result",
      "evidence.kv.activationId": "Activation id",
      "evidence.kv.decisionRef": "Activated decision id (the decision this crossing names)",
      "evidence.kv.decisionRecordHash": "Activated decision record hash (proof pointer to the recorded decision — not its text)",
      "evidence.kv.gateBasis": "Gate basis (fingerprint over the passed gate-result record hashes)",
      "evidence.kv.declaredGate": "Passed gate in basis — {kind} ({result}) — record hash",
      "evidence.kv.crossedBy": "Crossed by (who recorded the crossing, not an authority to act)",
      "evidence.kv.planId": "Plan id",
      "evidence.kv.activationRef": "Referenced activation id (the activation this plan was recorded against)",
      "evidence.kv.activationRecordHash": "Referenced activation record hash (proof pointer to the activation crossing — not its text)",
      "evidence.kv.planBodyHash": "Plan content fingerprint (body hash — proof of content; the plan body is never stored)",
      "evidence.kv.planRecordedBy": "Recorded by (who recorded the plan, not the planner, approver, applier, or authority holder)",
      "evidence.kv.applicationId": "Application id",
      "evidence.kv.planRef": "Referenced plan id (the plan this application applies)",
      "evidence.kv.planRecordHash": "Referenced plan record hash (proof pointer to the mutation-plan-recorded receipt — not its body)",
      "evidence.kv.resultHash": "Applied-result fingerprint (result hash — proof of content; the applied-result body is never stored)",
      "evidence.kv.appliedBy": "Applied by (who recorded the application — recorder / apply-witness, not the applier, approver, or authority holder)",
      "evidence.kv.appliedAt": "Applied at (unix seconds)",
      "evidence.kv.packetId": "Packet id",
      "evidence.kv.applicationRef": "Referenced application id (the applied step this packet draws from)",
      "evidence.kv.mutationAppliedRecordHash": "Referenced applied record hash (proof pointer to the mutation-applied receipt above — not its body)",
      "evidence.kv.receiptSetHash": "Source receipt set commitment (a fingerprint over the source receipts' record hashes — references only; no receipt body is stored)",
      "evidence.kv.packetHash": "Packet fingerprint (packet hash — proof of content of the public/redacted packet artifact only; the packet body is never stored)",
      "evidence.kv.redactionProfileHash": "Redaction profile fingerprint (which redaction profile shaped the public packet; the profile body is never stored — not a claim the redaction is complete or legally sufficient)",
      "evidence.kv.producedBy": "Produced by (who recorded this production fact — recorder / producer-witness, not an authority to produce, deliver, certify, or audit)",
      "evidence.kv.producedAt": "Produced at (unix seconds)",
      "evidence.kv.exportId": "Export id",
      "evidence.kv.exportPacketRef": "Referenced produced packet id (the produced packet this export prepares)",
      "evidence.kv.packetProducedRecordHash": "Referenced produced record hash (proof pointer to the evidence-packet-produced receipt above — not its body)",
      "evidence.kv.exportPacketHashEcho": "Echoed packet fingerprint (the produced receipt's public/redacted packet hash, echoed here as a proof link — the packet body is never stored; not a claim it was delivered or made available)",
      "evidence.kv.exportPolicyHash": "Export policy fingerprint (which export policy shaped this preparation; the policy body is never stored — not a claim the export is authorized, complete, satisfied, or legally sufficient)",
      "evidence.kv.recipientScopeId": "Recipient scope (a caller-opaque governance handle naming which scope this export was prepared for — never a name, email, address, or any contact data)",
      "evidence.kv.preparedBy": "Prepared by (who recorded this preparation fact — recorder / export-witness, not an authority to export, release, deliver, certify, or audit)",
      "evidence.kv.preparedAt": "Prepared at (unix seconds)",
      "evidence.kv.availabilityId": "Availability id",
      "evidence.kv.madeAvailableExportRef": "Referenced export id (the export-prepared receipt this availability follows)",
      "evidence.kv.exportPreparedRecordHash": "Referenced export-prepared record hash (proof pointer to the evidence-packet-export-prepared receipt above — not its body)",
      "evidence.kv.madeAvailablePacketHashEcho": "Echoed packet fingerprint (the export-prepared receipt's public/redacted packet hash, echoed here as a verified proof link — the packet body is never stored; not a claim it was retrieved, accessed, or delivered)",
      "evidence.kv.madeAvailableRecipientScope": "Recipient scope (a caller-opaque governance handle naming which scope this was made available to — echoed from and verified against the export-prepared receipt; never a name, email, address, or any contact data)",
      "evidence.kv.disclosurePolicyHash": "Disclosure policy fingerprint (which disclosure policy governs this availability; the policy body is never stored — not a claim access was granted, or that anything is complete, satisfied, or legally sufficient)",
      "evidence.kv.availabilityMethodHash": "Availability method fingerprint (which method made this available; the method descriptor is never stored — never a URL, endpoint, retrieval token, vault path, location, or contact detail)",
      "evidence.kv.madeAvailableBy": "Made available by (who recorded this availability fact — recorder / availability-witness, not an authority to make available, deliver, certify, or audit)",
      "evidence.kv.madeAvailableAt": "Made available at (unix seconds)",

      // Evidence summary / export (read-only render of the committed fixture).
      "evidence.export.heading": "Evidence summary",
      "evidence.export.explain": "This is a repo-safe evidence summary of the process story above, rendered read-only from a committed fixture. It is not generated, downloaded, copied, or sent from this page.",
      "evidence.export.summary": "This evidence summary describes a {mode} rehearsal and is classified {safety}.",
      "evidence.export.readonly": "Read-only view of a committed fixture — the summary is not generated, downloaded, copied, or sent from this page.",
      "evidence.export.outcomesHeading": "What the rehearsal recorded (plain language)",
      "evidence.export.privacy": "Privacy review: {status}. {notes}",
      "evidence.export.showDetail": "Show export detail",
      "evidence.export.kv.contract": "Contract",
      "evidence.export.kv.mode": "Rehearsal mode",
      "evidence.export.kv.steps": "Workflow steps completed",
      "evidence.export.kv.audiences": "Audience categories",
      "evidence.export.kv.mutation": "Mutation",
      "evidence.export.mutationNone": "None (read-only; nothing was changed)",
      "evidence.export.kv.accessibility": "Accessibility review status",
      "evidence.export.kv.safety": "Export safety classification",
      "evidence.export.nonClaimsHeading": "What this is not",

      // --- Organizer rehearsal review→confirm surface (#2386, ?surface=organizer,
      // live-only). Drives the Rehearsal-mode runtime routes. Every string here is
      // organizer-facing; the raw enum value never appears in copy. -----------
      "banner.organizer": "Rehearsal mode — fictional data on an isolated node. Not a pilot, not live federation. Confirming creates real records on this node.",
      "organizer.connect.heading": "Connect to a local Rehearsal-mode node",
      "organizer.connect.body": "Enter a locally running ICN gateway started in Rehearsal mode and paste an organizer review credential. It is kept only on this page while it is open, is never saved, and is sent only to the gateway address you enter.",
      "organizer.connect.credentialHelp": "Needs governance:read, governance:pending-publish:review, and governance:pending-publish:confirm. It must not carry setup, write, completion, or admin authority, and it never contains a DID.",
      "organizer.connect.submit": "Connect and load the rehearsal workspace",
      "organizer.launch.pasteHint": "Opened from an operator session link. Paste the organizer session credential printed by `sudo icn-demo-session-link --role organizer` on the demo VM, then connect.",

      "organizer.domain.heading": "Which domain are you rehearsing in?",
      "organizer.domain.explain": "You are a member of more than one domain. Choose the one whose proposed work you are reviewing.",
      "organizer.domain.legend": "Domain",
      "organizer.domain.member": "member",
      "organizer.domain.open": "Open workspace",
      "organizer.domain.chooseFirst": "Choose a domain to open its workspace.",
      "organizer.domain.none": "You are not a member of a domain with a rehearsal workspace. Ask a steward to set one up.",

      "organizer.workspace.heading": "Proposed work",
      "organizer.workspace.context": "Rehearsal workspace for {domain} — generation {generation}. Fictional data; confirming creates real records on this isolated node.",
      "organizer.workspace.loading": "Loading the rehearsal workspace…",
      "organizer.workspace.uninitialized": "This domain's rehearsal workspace has not been set up yet. A steward initializes the fictional workspace using an internal setup credential; this organizer view cannot create it.",
      "organizer.workspace.checkAgain": "Check again",
      "organizer.workspace.empty": "This rehearsal workspace has no proposed work right now.",
      "organizer.workspace.selectRow": "Select an item to review it.",

      "organizer.row.reviewButton": "Review this item",
      "organizer.row.selected": "Selected",

      "organizer.detail.heading": "Review: {kind}",
      "organizer.detail.version": "Version {version}",
      "organizer.detail.executed": "This item was already confirmed and created on the node. It cannot be changed.",
      "organizer.detail.backToList": "Back to the list",

      "organizer.review.heading": "Your review",
      "organizer.review.approve": "Approve for the next step",
      "organizer.review.reject": "Reject",
      "organizer.review.needsEdit": "Request an edit",
      "organizer.review.needsMoreInfo": "Ask for more information",
      "organizer.review.noteLabel": "Note (optional)",
      "organizer.review.notePlaceholder": "Add a short note for the record",
      "organizer.review.approveNote": "Approving does not by itself publish or create anything.",
      "organizer.review.submitting": "Recording your review…",
      "organizer.review.recorded": "Review recorded: {status}.",

      "organizer.edit.heading": "Edit the summary",
      "organizer.edit.label": "Summary (the only field you can change, up to 256 characters)",
      "organizer.edit.save": "Save summary",
      "organizer.edit.note": "Editing returns this item to “awaiting review” and clears any prior approval and preview.",
      "organizer.edit.saving": "Saving the summary…",
      "organizer.edit.saved": "Summary updated; this item is awaiting review again.",
      "organizer.edit.empty": "Enter a summary before saving.",
      "organizer.edit.tooLong": "The summary is too long (over 256 bytes). Shorten it and try again.",

      "organizer.assign.heading": "Assign to a registered label",
      "organizer.assign.label": "Assignee label",
      "organizer.assign.none": "— unassigned —",
      "organizer.assign.bound": "bound",
      "organizer.assign.unbound": "needs steward setup",
      "organizer.assign.save": "Update assignment",
      "organizer.assign.clear": "Clear assignment",
      "organizer.assign.note": "Labels are registered by a steward. You can select or clear a label; you never create one or see a DID. An unbound label needs steward setup before you can confirm.",
      "organizer.assign.saving": "Updating the assignment…",
      "organizer.assign.saved": "Assignment updated.",
      "organizer.assign.noLabels": "No labels are registered in this workspace yet. A steward registers them.",

      "organizer.preview.button": "Preview what confirming will create",
      "organizer.preview.notExecutable": "This kind of proposed work can be reviewed but is not something this rehearsal slice can create.",
      "organizer.preview.needsApproval": "Approve this item on its current version before previewing.",
      "organizer.preview.loading": "Building the preview…",
      "organizer.preview.heading": "Preview: what confirming will create",
      "organizer.preview.action": "Create one action item on this Rehearsal Node",
      "organizer.preview.privacy": "Privacy: value-withheld — identities appear only as labels.",
      "organizer.preview.kv.action": "Action",
      "organizer.preview.kv.title": "Title",
      "organizer.preview.kv.description": "Description",
      "organizer.preview.kv.domain": "Domain",
      "organizer.preview.kv.assignee": "Assignee",
      "organizer.preview.kv.authority": "Authority basis",
      "organizer.preview.kv.risk": "Care level",
      "organizer.preview.kv.receipts": "Expected receipts",
      "organizer.preview.kv.reversible": "Reversible",
      "organizer.preview.kv.createsItem": "Creates a real action item",
      "organizer.preview.reversibleNo": "No — it creates a real item and permanent receipts",
      "organizer.preview.createsYes": "Yes",
      "organizer.preview.assigneeBound": "{label} (label, bound)",
      "organizer.preview.assigneeUnbound": "{label} (label, needs steward setup)",
      "organizer.preview.assigneeNone": "Unassigned",
      "organizer.preview.notConfirmable": "This preview cannot be confirmed yet: its assignee label needs steward setup.",
      "organizer.preview.continue": "Continue to confirm",
      "organizer.preview.cancel": "Cancel preview",
      "organizer.preview.showTechnical": "Show technical details (digest, ids)",
      "organizer.preview.kv.digest": "Preview digest (computed by the node)",
      "organizer.preview.kv.planId": "Plan id",

      "organizer.confirm.heading": "Confirm this rehearsal mutation",
      "organizer.confirm.warning": "You are about to create one real action item and permanent process receipts on this isolated Rehearsal Node. Fictional data; not a pilot; receipts record process facts and grant no authority.",
      "organizer.confirm.button": "Confirm and create the action item",
      "organizer.confirm.back": "Go back",
      "organizer.confirm.submitting": "Confirming…",
      "organizer.confirm.stale": "The proposed work changed since this preview was made. Review the current version and preview again.",

      "organizer.result.heading": "Created one action item on this Rehearsal Node",
      "organizer.result.body": "It is now assigned to “{label}” and appears as an action card. The receipts below record what happened; they grant no authority.",
      "organizer.result.bodyUnassigned": "It was created unassigned and appears as an action card. The receipts below record what happened; they grant no authority.",
      "organizer.result.idempotent": "This preview was already confirmed; nothing new was created.",
      "organizer.result.showTechnical": "Show technical details (ids and hashes)",
      "organizer.result.kv.actionItemId": "Action item id",
      "organizer.result.kv.sessionId": "Process session id",
      "organizer.result.kv.decisionId": "Decision id",
      "organizer.result.kv.activationId": "Activation id",
      "organizer.result.kv.planId": "Plan id",
      "organizer.result.kv.applicationId": "Application id",
      "organizer.result.kv.resultHash": "Result hash",
      "organizer.result.viewReceipts": "View process receipts",
      "organizer.result.viewEvidence": "View evidence summary",

      "organizer.receipts.heading": "Process receipts",
      "organizer.receipts.explain": "These record what happened on the node — ids and hashes only, no identities. They record process facts and grant no authority.",
      "organizer.receipts.none": "No process receipts yet.",
      "organizer.receipts.class.processSessionOpened": "Process session opened",
      "organizer.receipts.class.decisionRecorded": "Decision recorded",
      "organizer.receipts.class.processGateResult": "Gate result",
      "organizer.receipts.class.activationCrossed": "Activation crossed",
      "organizer.receipts.class.mutationPlanRecorded": "Mutation plan recorded",
      "organizer.receipts.class.mutationApplied": "Mutation applied",
      "organizer.receipts.kv.id": "Record id",
      "organizer.receipts.kv.recordHash": "Record hash",
      "organizer.receipts.kv.rowId": "Item id",
      "organizer.receipts.kv.decision": "Decision",
      "organizer.receipts.kv.bodyHash": "Body hash",
      "organizer.receipts.kv.actionItemId": "Action item id",
      "organizer.receipts.kv.references": "References",

      "organizer.evidence.heading": "Evidence summary",
      "organizer.evidence.explain": "A value-withheld summary of this rehearsal — outcomes, decisions, and receipt hashes, no identities. Both packet hashes are computed by the node and can be independently verified by a steward; this page does not claim to have verified them.",
      "organizer.evidence.none": "No evidence to summarize yet.",
      "organizer.evidence.kv.contract": "Contract",
      "organizer.evidence.kv.domain": "Domain",
      "organizer.evidence.kv.generation": "Generation",
      "organizer.evidence.kv.run": "Run id",
      "organizer.evidence.outcomesHeading": "What the rehearsal recorded",
      "organizer.evidence.rowLine": "{kind}: {outcome}",
      "organizer.evidence.privacyReview": "Privacy review: {result}",
      "organizer.evidence.showTechnical": "Show packet hashes",
      "organizer.evidence.kv.packetHash": "Packet hash (BLAKE3, node-computed)",
      "organizer.evidence.kv.packetHashSha256": "Packet hash (SHA-256 mirror, node-computed)",
      "organizer.evidence.nonClaimsHeading": "What this is not",
      "organizer.outcome.executed": "Confirmed and created",
      "organizer.outcome.interruptedExecution": "Interrupted — retry to resume",
      "organizer.outcome.rejected": "Rejected",
      "organizer.outcome.editAndResubmit": "Edited — awaiting review",
      "organizer.outcome.approvedNotExecuted": "Approved, not yet created",
      "organizer.outcome.deferred": "Deferred",

      "organizer.member.heading": "Continue as the assigned member",
      "organizer.member.explain": "To complete the action card, open the member surface and connect with a member credential (governance:read and governance:action-item:complete). This organizer credential cannot complete items.",
      "organizer.member.link": "Open the member surface",

      "organizer.error.401": "Your session is unavailable or expired. Connect again.",
      "organizer.error.403": "This credential lacks the authority for that step.",
      "organizer.error.404": "That item or workspace is no longer available.",
      "organizer.error.409": "The item changed — review the refreshed state and try again.",
      "organizer.error.422": "That label is not bound, or this item cannot be confirmed here.",
      "organizer.error.500": "The node could not complete the request. Nothing was assumed done.",
      "organizer.error.generic": "The request did not complete.",

      // --- Decision walkthrough (?mode=demo&surface=decision) --------------
      // Fixture-only. Practice votes never leave the page. Labels for the four
      // evidence stages are distinct on purpose: a decision is not an
      // authorization, an authorization is not an attempt, an attempt is not
      // completion. No economic vocabulary.
      "banner.decision": "Fixture-backed demo — nothing is live, nothing is signed. Votes here are practice only: they stay on this page and are never sent.",
      "decision.heading": "Follow a decision",
      "decision.explain": "Follow one fictional co-op decision from who may vote, through the vote, to what was decided — and then, separately, whether the resulting work was authorized, attempted, and completed. Everything here comes from committed fixture files.",
      "decision.loading": "Loading the decision fixture…",
      "decision.loadFailed": "The decision fixture could not be loaded, so no proposal, vote, or outcome is shown. Technical detail: {error}",
      "decision.syncedDetail": "Fixture loaded. Nothing here is live; dates follow the fixture's own clock.",
      "decision.showTechnical": "Show technical detail",
      "decision.selected": "(selected)",

      "decision.context.heading": "Where this decision is made",
      "decision.context.line": "{name} — {kind}",
      "decision.kind.cooperative": "a cooperative",
      "decision.context.fictional": "A fictional institution from a committed fixture. It is not a real organization, and this page holds no authority on its behalf.",
      "decision.context.fixturesNotLive": "The people, their network identities (DIDs), their standing, the other members' votes, the action item, the attempt and the completion receipt on this page are all fixtures, not live institutional activity.",
      "decision.kv.domainId": "Institution id",
      "decision.kv.contextKind": "Context kind",
      "decision.kv.fixtureFiles": "Fixture files",

      "decision.persona.heading": "Whose view?",
      "decision.persona.explain": "Switch between three fictional people. Each switch reads that person's standing from its own fixture file; the name does not decide anything.",
      "decision.persona.groupLabel": "Choose a fictional person",

      "decision.standing.heading": "Your standing here",
      "decision.standing.loading": "Reading standing…",
      "decision.standing.eligible": "You are a member of {institution}. Members may vote on its proposals.",
      "decision.standing.notMember": "You are not a member of {institution}. Only its members may vote on its proposals.",
      "decision.standing.membershipStatus": "You are not a member of {institution}: your membership here is recorded as “{status}”, not as member. Only members may vote.",
      "decision.standing.unavailable": "Your standing could not be read. This page cannot tell whether you may vote here, so voting is not offered. This does not mean you are not a member.",
      "decision.standing.inconsistent": "Your standing fixture is inconsistent: it names no network identity, or lists this institution more than once. This page cannot tell whether you may vote here, so voting is not offered. This does not mean you are not a member.",
      "decision.standing.provenance": "Read from this person's fixture file — fictional data, not a live standing read.",
      "decision.kv.fixtureFile": "Fixture file",
      "decision.kv.did": "Network identity (DID)",
      "decision.kv.readOutcome": "Standing read",
      "decision.kv.classification": "Classification",
      "decision.read.ok": "completed",
      "decision.read.failed": "failed: {error}",
      "decision.read.notStanding": "answered, but not with a standing response — treated as a failed read",
      "decision.read.refused": "refused: the path is not a decision fixture file, so it was not requested",

      "decision.scenario.heading": "Which situation?",
      "decision.scenario.explain": "Each situation is a separate fictional proposal in the same co-op. The first is still open, so you can practise voting on it; the others have closed under this fictional rule.",
      "decision.scenario.groupLabel": "Choose a situation",

      "decision.proposal.heading": "The proposal",
      "decision.rule.heading": "The decision rule",
      "decision.rule.who": "Who may vote: members of {institution}.",
      "decision.rule.scope": "This is the fictional co-op's own rule, defined in its fixture file. How a tie is handled, how withheld votes count, the quorum fraction and early closure are properties of this fictional rule only, not general governance rules; other institutions set their own.",
      "decision.rule.quorum": "Quorum (set by this fictional rule): at least {num} in {den} eligible members must take part — here {required} of {eligible}. Taking part means voting Yes, voting No, or withholding.",
      "decision.rule.majority": "Under this fictional rule, the proposal is carried when there are more Yes than No votes. A tie is not carried.",
      "decision.rule.withheld": "Withheld votes count toward quorum but not toward the majority under this fictional rule. Members who have not taken part count toward neither.",
      "decision.rule.closing": "Voting closes at the deadline, or earlier once every eligible member has taken part (early closure under this fictional rule).",
      "decision.rule.unresolved": "Under this fictional rule, if voting closes without quorum, or with no Yes or No votes at all, no decision is reached: the proposal is unresolved, not rejected.",
      "decision.rule.quorumGeneric": "Quorum (set by this fictional rule): at least {num} in {den} eligible members must take part. Taking part means voting Yes, voting No, or withholding.",
      "decision.rule.computed": "This page applies the rule itself: outcomes are computed from the tally, not read from the fixture.",
      "decision.rule.unknown": "This proposal's rule is not one this page knows how to apply, so no outcome is computed.",
      "decision.time.deadline": "Voting deadline: {when}.",
      "decision.time.closedAtDeadline": "Voting closed at its deadline under this fictional rule: {when}.",
      "decision.time.closedEarly": "Voting deadline: {when} — not reached. Under this fictional rule, voting closed early, before its deadline, because every eligible member has taken part.",
      "decision.invalid.closedBeforeDeadline": "The fixture for this proposal is inconsistent: it says voting has closed, but the deadline ({deadline}) is after the fixture clock ({asOf}) and not every eligible member has taken part. No tally, outcome or vote is shown.",
      "decision.invalid.openAfterClose": "The fixture for this proposal is inconsistent: it says voting is open, but the deadline ({deadline}) is not after the fixture clock ({asOf}) or every eligible member has already taken part. No tally, outcome or vote is shown.",
      "decision.invalid.votingStatus": "The fixture for this proposal is inconsistent: its voting state is neither open nor closed. No tally, outcome or vote is shown.",
      "decision.invalid.votingStatusMissing": "This proposal's voting status is unknown: its fixture does not declare whether voting is open or closed. No tally, outcome or vote is shown.",
      "decision.invalid.generic": "The fixture for this proposal is inconsistent, so no tally, outcome or vote is shown.",
      "decision.time.asOf": "Fixture clock: {when}. Times here follow the fixture, not today's date.",
      "decision.voting.open": "Voting is open.",
      "decision.voting.closedDeadline": "Voting closed at the deadline under this fictional rule.",
      "decision.voting.closedAll": "Voting closed early under this fictional rule: every eligible member has taken part.",

      "decision.tally.headingOpen": "Tally so far",
      "decision.tally.headingFinal": "Final tally",
      "decision.tally.privacy": "Only totals are shown. Individual ballots are not shown here. These are fixture totals, not live votes.",
      "decision.tally.yes": "Yes: {n}",
      "decision.tally.no": "No: {n}",
      "decision.tally.withheld": "Withheld: {n} — under this fictional rule, counts toward quorum, not toward the majority",
      "decision.tally.notYet": "Not yet taken part: {n} — counts toward neither",
      "decision.tally.quorumMet": "Quorum (set by this fictional rule): {participated} taken part, {required} needed — met.",
      "decision.tally.quorumNotMet": "Quorum (set by this fictional rule): {participated} taken part, {required} needed — not met.",
      "decision.tally.includesYou": "These totals include your practice vote.",
      "decision.tally.unavailable": "No tally is shown: the fixture for this proposal is inconsistent.",

      "decision.you.notVoted": "You have not voted.",
      "decision.you.voted": "Your practice vote: {choice}. It stays on this page and was not sent or recorded.",
      "decision.you.withheld": "You withheld your vote (practice). Under this fictional rule, a withheld vote counts toward quorum but not toward the majority. It stays on this page and was not sent or recorded.",
      "decision.you.noVoteOffered": "No vote is offered to you here.",
      "decision.choice.yes": "Yes",
      "decision.choice.no": "No",

      "decision.vote.heading": "Your vote",
      "decision.vote.practice": "Practice only: your choice stays on this page. Nothing is sent, recorded, or signed, and it is cleared when you switch person or situation.",
      "decision.vote.groupLabel": "Cast a practice vote",
      "decision.vote.yes": "Vote yes",
      "decision.vote.no": "Vote no",
      "decision.vote.withhold": "Withhold my vote",
      "decision.vote.reset": "Clear my practice vote",
      "decision.vote.statusCast": "Practice vote counted on this page: {choice}. Nothing was sent.",
      "decision.vote.statusWithheld": "Practice vote withheld on this page. Nothing was sent.",
      "decision.vote.statusCleared": "Practice vote cleared.",
      "decision.refusal.notMember": "Action unavailable. Only members of {institution} may vote, and your standing shows you are not a member.",
      "decision.refusal.standingUnavailable": "Action unavailable. Your standing could not be read, so this page cannot confirm you may vote. Nothing was recorded. Try again later or contact your steward.",
      "decision.refusal.votingClosedDeadline": "Action unavailable. Under this fictional rule, voting on this proposal closed at its deadline ({when}). No more votes are accepted.",
      "decision.refusal.votingClosedEarly": "Action unavailable. Under this fictional rule, voting on this proposal closed early, before its deadline, because every eligible member had already taken part. No more votes are accepted.",
      "decision.announce.persona": "Now showing {persona} in the situation “{scenario}”. {standing} {vote}",
      "decision.announce.scenario": "Now showing the situation “{scenario}” for {persona}. {standing} {vote}",
      "decision.announce.voteOffered": "You may cast a practice vote here: Yes, No, or withhold.",
      "decision.refusal.invalidFixture": "Action unavailable. The fixture for this proposal is inconsistent, so no vote can be counted.",
      "decision.refusal.votingStatusUnknown": "Action unavailable. This proposal's voting status is unknown (its fixture does not declare it), so no vote is offered.",

      "decision.outcome.heading": "Outcome",
      "decision.outcome.open": "Not decided yet — voting is open.",
      "decision.outcome.carried": "Decided: carried under this fictional rule. Quorum was met and there were more Yes than No votes.",
      "decision.outcome.notCarriedTie": "Decided: not carried. Yes and No were tied, and under this fictional rule a tie is not carried.",
      "decision.outcome.notCarriedNo": "Decided: not carried under this fictional rule. There were more No than Yes votes.",
      "decision.outcome.unresolvedQuorum": "Unresolved under this fictional rule — no decision was reached. Quorum was not met: {participated} took part, {required} were needed. This is not a rejection.",
      "decision.outcome.unresolvedNoVotes": "Unresolved under this fictional rule — no decision was reached. Quorum was met, but no one voted Yes or No. This is not a rejection.",
      "decision.outcome.invalid": "No outcome is shown: the fixture for this proposal is inconsistent.",
      "decision.outcome.ruleNote": "This outcome applies this fictional co-op's fixture-defined rule, not a general governance rule.",
      "decision.outcome.notWorkDone": "A decision is not work done: on its own it does not authorize, start, or complete anything.",

      "decision.stages.heading": "From decision to completed work",
      "decision.stages.explain": "Four separate things each need their own evidence. One never implies the next: a decision is not an authorization, an authorization is not an attempt, and an attempt is not completion.",
      "decision.stage.decided.present": "Decided — this fictional rule produced an outcome ({outcome}).",
      "decision.stage.decided.open": "Not decided yet — voting is open.",
      "decision.stage.decided.unresolved": "Not decided — the proposal is unresolved under this fictional rule.",
      "decision.stage.decided.invalid": "Not decided — the fixture is inconsistent.",
      "decision.outcomeWord.carried": "carried",
      "decision.outcomeWord.notCarried": "not carried",
      "decision.stage.authorized.present": "Authorized — an action item exists for this decision.",
      "decision.stage.authorized.absent": "Not authorized — no action item exists for this decision.",
      "decision.stage.attempted.present": "Attempted — an execution attempt is recorded in the fixture.",
      "decision.stage.attempted.absent": "Not attempted — no execution attempt is recorded.",
      "decision.stage.completed.present": "Completed (receipt shown).",
      "decision.stage.completed.absent": "Not completed — no completion receipt.",
      "decision.stage.inconsistent": "Not shown as {stage}: the fixture lists evidence for this stage, but the stage before it is not evidenced or the evidence does not match. It is treated as not evidenced.",
      "decision.stage.inconsistentDate": "Not shown as {stage}: the fixture's date for this evidence is not a usable date, is after the fixture clock ({asOf}), or is before the stage it follows. It is treated as not evidenced.",
      "decision.stageName.authorized": "authorized",
      "decision.stageName.attempted": "attempted",
      "decision.stageName.completed": "completed",
      "decision.stage.decided.means": "A decision is a rule outcome. It does not by itself authorize any work.",
      "decision.stage.authorized.means": "An action item is the work a carried decision authorizes. Authorization is not execution.",
      "decision.stage.attempted.means": "An attempt shows someone started the work. An attempt is not completion.",
      "decision.stage.completed.means": "Only a completion receipt demonstrates that the work was completed.",
      "decision.stage.provenance.computed": "Source: computed on this page by the decision rule from the fixture tally. Not recorded anywhere.",
      "decision.stage.provenance.computedWithVote": "Source: computed on this page by the decision rule from the fixture tally plus your practice vote. Not recorded anywhere.",
      "decision.stage.provenance.fixture": "Source: fictional fixture evidence ({file}). Illustrative only; nothing was recorded or signed.",
      "decision.stage.provenance.none": "Source: none — the fixture holds no evidence for this stage.",
      "decision.item.summary": "Action item: {summary}",
      "decision.item.assignee": "Assigned to: {label}",
      "decision.attempt.summary": "Attempt: {summary} (started {when})",
      "decision.kv.proposalId": "Proposal id",
      "decision.kv.ruleKind": "Rule kind",
      "decision.kv.outcomeCode": "Outcome code",
      "decision.kv.actionItemId": "Action item id",
      "decision.kv.attemptId": "Attempt id",
      "decision.kv.stageStatus": "Stage status",

      "decision.receipt.heading": "Action completed (fixture)",
      "decision.receipt.summary": "In this fixture, {who} completed this action item on {when}.",
      "decision.receipt.someone": "Someone",
      "decision.receipt.illustrative": "Illustrative fixture receipt, not a record of live institutional activity: it is not signed, and its record hash is example bytes, not a real binding.",
      "decision.receipt.showDetail": "Show evidence detail",
      "decision.kv.recordClass": "Record class",
      "decision.kv.itemId": "Action item id",
      "decision.kv.receiptDomain": "Institution id",
      "decision.kv.actorDid": "Actor network identity (DID)",
      "decision.kv.completedAt": "Completed at",
      "decision.kv.recordHash": "Record hash (illustrative bytes)",

      // --- Readable-requirement presenter v0 (?mode=demo&surface=requirement) ----
      // Read-only; one synthetic rehearsal requirement decoded from recorded bytes and
      // compared with the hash a kernel record carries. Every sentence is closed
      // vocabulary: numbers, 8-hex hashes and closed words are the only things
      // interpolated. None of these strings says or implies that a person read,
      // chose or endorsed anything; requirement-evidence.test.cjs scans for that.
      "banner.requirement": "Demo — a checked reading of one requirement from a synthetic rehearsal. Not live, unsigned, and nothing on this page can be sent.",
      "requirement.heading": "A requirement checked against the hash the file says a kernel record carries (synthetic rehearsal)",
      "requirement.explain": "This is a synthetic rehearsal. The page decodes one requirement from recorded bytes and compares those bytes with the hash the file says a kernel record carries. It is read-only: it has no control that sends anything, and nothing on it is live.",
      "requirement.loading": "Loading and checking the recorded export…",
      "requirement.syntheticNote": "Synthetic rehearsal: every name, id and number below was invented for the rehearsal. This is a derived, unsigned, custodian-local summary.",
      "requirement.noPerson": "This page says nothing about any person. Nothing here records that anyone read this requirement or made any choice about it.",
      "requirement.verbatim": "Written in the file, shown verbatim:",
      "requirement.banner.heading": "Banner written in the file",
      "requirement.prov.heading": "Provenance, as written in the file",
      "requirement.prov.lead": "Written in the file, shown verbatim. This page checks that each value is the wording it expects and nothing more; it cannot tell whether the run it describes took place.",
      "requirement.prov.runMode": "Run mode",
      "requirement.prov.generator": "Generator",
      "requirement.prov.declaredBase": "Declared base",
      "requirement.canon.heading": "Canonical requirement, decoded from the bytes the file says the kernel record commits to",
      "requirement.canon.lead": "Every value in this block was decoded by this page, with a strict decoder, from the bytes in the file. These are the bytes the hash below is computed over.",
      "requirement.canon.kind": "Kind",
      "requirement.canon.quantity": "Quantity",
      "requirement.canon.unit": "Unit",
      "requirement.canon.pool": "Pool id",
      "requirement.canon.title": "Title",
      "requirement.canon.description": "Description",
      "requirement.canon.showBytes": "Show the exact bytes (hex)",
      "requirement.canon.bytesLead": "{n} bytes, in hexadecimal:",
      "requirement.expl.heading": "Explanation, not part of what was committed",
      "requirement.expl.lead": "The sentence below was written by this page from the decoded values above. It is not in the committed bytes, and no hash covers it.",
      "requirement.expl.reserve-capacity": "In plain words: a request to reserve {quantity} {unit} from the pool whose id begins {pool}.",
      "requirement.expl.release-capacity": "In plain words: a request to release {quantity} {unit} back to the pool whose id begins {pool}.",
      "requirement.ctx.heading": "Context and operation, written in the file",
      "requirement.ctx.lead": "These values are in the export but not in the committed bytes. The request commitment comparison below is the only check this page makes on them.",
      "requirement.ctx.contextId": "Context id",
      "requirement.ctx.institution": "Institution label (written by this page for the closed label pair)",
      "requirement.ctx.domain": "Domain label (written by this page for the closed label pair)",
      "requirement.ctxlabel.rehearsal_v0.institution": "synthetic-consumer-coop",
      "requirement.ctxlabel.rehearsal_v0.domain": "synthetic-consumer-domain",
      "requirement.ctx.operationId": "Operation id",
      "requirement.ctx.revBefore": "Pool revision before",
      "requirement.ctx.revAfter": "Pool revision after",
      "requirement.ctx.labelNote": "This page knows exactly one pair of rehearsal labels and shows its own copy of them; a file that carries any other text there is refused. They are not a claim about what kind of institution this is.",
      "requirement.rh.heading": "Hash recomputed by this page",
      "requirement.rh.how": "This page computed it with SHA-256 over four bytes holding the length of the domain text, then the domain text, then the exact bytes above. The hash family is a rehearsal choice; the owner decision on it is pending.",
      "requirement.rh.domain": "Domain text",
      "requirement.rh.recomputed": "Recomputed hash",
      "requirement.rh.asserted": "Hash the file says its producer computed",
      "requirement.rh.family": "Hash family (as written in the file)",
      "requirement.rh.layout": "Layout status (as written in the file)",
      "requirement.rh.textLimit": "Text limit (as written in the file)",
      "requirement.kernel.heading": "Values the file attributes to the kernel side, as written in the file",
      "requirement.kernel.lead": "These values came from the export. This page did not read a kernel; it only compares them. The kernel keeps the request parameters hash as an opaque value: it does not itself know that the value is the hash of a readable requirement. That link is a convention of this rehearsal, upheld by the holder rule, not by the kernel.",
      "requirement.kernel.paramsHash": "Request parameters hash",
      "requirement.kernel.commitment": "Request commitment",
      "requirement.kernel.effect": "Effect commitment",
      "requirement.kernel.quantity": "Quantity",
      "requirement.kernel.unit": "Unit",
      "requirement.kernel.pool": "Pool id",
      "requirement.kernel.policy": "Policy hash",
      "requirement.kernel.effectNote": "The effect commitment is not a field of the reservation record: it is the value the signed acts commit to. It is shown only. This page cannot recompute it, because one of its inputs (the custodian target) is not in the file, so it makes no comparison on it and can check only its shape.",
      "requirement.checks.heading": "Comparisons made by this page",
      "requirement.checks.meaning": "AGREE means only that the displayed bytes hash to the value the file says the kernel record carries. For a number or an id it means only that the two values match.",
      "requirement.check.rh_vs_kernel": "Recomputed hash against the request parameters hash the file says the kernel record carries",
      "requirement.check.rh_vs_asserted": "Recomputed hash against the hash the file says its producer computed",
      "requirement.check.quantity": "Quantity decoded from the bytes against the quantity the file says the kernel record carries",
      "requirement.check.unit": "Unit decoded from the bytes against the unit the file says the kernel record carries",
      "requirement.check.pool": "Pool id decoded from the bytes against the pool id the file says the kernel record carries",
      "requirement.check.request_commitment": "Request commitment recomputed by this page from the fields in this file, against the request commitment the file says the kernel record carries",
      "requirement.check.left": "This page computed or decoded",
      "requirement.check.right": "The file says the kernel record carries",
      "requirement.checks.overallAgree": "All {n} comparisons AGREE.",
      "requirement.checks.overallDisagree": "At least one of the {n} comparisons DISAGREES.",
      "requirement.disagree.withheld": "The displayed bytes do not match what the file says the kernel record carries, so the requirement text is not shown. The comparisons below show which values differ.",
      "requirement.outcomes.heading": "Outcomes recorded in the file",
      "requirement.outcomes.lead": "Each entry shows the scenario name, its result class and its detail code as recorded in the file, a reading of that code written by this page, and the message text the file recorded. Before an entry is shown, this page checks that its code, scenario and message fit a closed list and agree with the other values in the file. A holder is the rehearsal's party that displays a requirement before signing.",
      "requirement.outcomes.name": "Scenario",
      "requirement.outcomes.result": "Result",
      "requirement.outcomes.detail": "Detail code",
      "requirement.outcomes.reading": "What the code means (written by this page)",
      "requirement.outcomes.recorded": "Recorded text, shown as written, not interpreted by this page",
      "requirement.outcomes.changed": "Recorded state changed",
      "requirement.olabel.committed": "The kernel recorded the reservation, and the pool revision moved forward by one.",
      "requirement.olabel.stale_pool": "Refused: the revision the request named was not the pool's current revision.",
      "requirement.olabel.replayed": "Refused: the authorization for this operation had already been used.",
      "requirement.olabel.invalid_input": "Refused: the request did not match the authorization supplied for it.",
      "requirement.olabel.act_not_bound": "Refused: the signed act is bound to another context or subject matter.",
      "requirement.olabel.subject_matter": "Refused: the subject matter is not bound to this effect.",
      "requirement.olabel.device_not_authorized": "Refused: the signing device held no grant from its subject at the position evaluated.",
      "requirement.olabel.capability_not_granted": "Refused: the signing device's grant does not carry the signing capability.",
      "requirement.olabel.requirement_mismatch": "Refused by the holder: the displayed requirement does not hash to the value the request commits to.",
      "requirement.olabel.quantity_mismatch": "Refused by the holder: the quantity in the requirement bytes differs from the quantity in the request.",
      "requirement.olabel.context_mismatch": "Refused by the holder: the signed act names another context than the request.",
      "requirement.olabel.unknown_payload_domain": "Refused by the holder: the payload belongs to a domain this rehearsal does not know.",
      "requirement.olabel.shown_choice_mismatch": "Refused by the holder: the choice that was displayed differs from the choice in the act.",
      "requirement.okind.accepted": "Went through at the kernel",
      "requirement.okind.refused_by_kernel": "Refused by the kernel",
      "requirement.okind.refused_by_holder": "Refused by the holder",
      "requirement.statechanged.yes": "Yes",
      "requirement.statechanged.no": "No, nothing changed",
      "requirement.limits.heading": "What this does not establish",
      "requirement.limits.lead": "Written by this page for each limitation the file carries. This page checks that the file carries exactly the closed set of five and nothing else:",
      "requirement.limit.no_person": "No person is shown to have read this requirement or to have made any choice about it: no human took part and the deciders are synthetic keys.",
      "requirement.limit.holder_not_defended": "Not defended: a holder that does not apply the holder rule may show its user one thing and put its signature on another, and the kernel takes what was signed.",
      "requirement.limit.hash_not_comprehension": "A matching hash shows only that the commitment recomputed here agrees with the value the file says the kernel returned for the displayed bytes. It does not show that anyone grasped them.",
      "requirement.limit.no_custody_receipt": "Not shown here: device custody, how enrollment reached a device, the evaluation position, application identity, or any receipt. The reservation record is unsigned and local to the custodian.",
      "requirement.limit.ascii_not_solved": "Only plain printable characters are allowed, which avoids rendering tricks with normalisation, bidirectional text, look-alike characters and invisible characters. It does not solve them for real text.",
      "requirement.limits.holder": "This page's own reminder, not from the file: if a holder shows one requirement and signs another, the kernel takes what was signed. This page cannot detect that.",
      "requirement.showTechnical": "Show technical detail",
      "requirement.kv.refusalCode": "Refusal code",
      "requirement.kv.detail": "Detail",
      "requirement.kv.fixtureFile": "Fixture file",
      "requirement.refused.lead": "This is a synthetic rehearsal viewer and it is read-only. No part of the file is shown, and nothing here is live.",
      "requirement.refused.read": "One read of the pinned file was made. No data from you was sent.",
      "requirement.announce.shown": "Checked: all {n} comparisons AGREE. Synthetic rehearsal; this says nothing about any person.",
      "requirement.announce.disagree": "A comparison DISAGREES. The requirement text is not shown. Synthetic rehearsal.",
      "requirement.announce.refused": "Nothing is shown. {reason}",
      "requirement.refuse.empty_file": "The file is empty, so there is nothing to show.",
      "requirement.refuse.bom_present": "The file starts with a byte-order mark. The pinned file has none, so it is not shown.",
      "requirement.refuse.not_ascii": "The file has a byte outside plain ASCII, so it is not shown.",
      "requirement.refuse.not_json": "The file could not be read as JSON, so it is not shown.",
      "requirement.refuse.not_object": "The file is not a JSON object, so it is not shown.",
      "requirement.refuse.unknown_format": "The file names a format this page does not know, so it is not shown.",
      "requirement.refuse.not_synthetic": "This viewer only shows files that say they are synthetic rehearsals.",
      "requirement.refuse.bad_banner": "The banner in the file is not the expected synthetic-rehearsal banner, so it is not shown.",
      "requirement.refuse.unexpected_key": "The file has a field outside the closed schema, so it is not shown.",
      "requirement.refuse.missing_key": "The file lacks a required field, so it is not shown.",
      "requirement.refuse.bad_field": "A field in the file has the wrong type, shape or length, so it is not shown.",
      "requirement.refuse.bad_hex": "A hexadecimal value in the file is not in the required form (lowercase, whole bytes, the right length), so it is not shown.",
      "requirement.refuse.unknown_layout_version": "The requirement layout version is not one this page knows, so it is not shown.",
      "requirement.refuse.unknown_domain": "The requirement hash domain is not one this page knows, so it is not shown.",
      "requirement.refuse.bad_declared_base": "The declared base in the file is not the expected one, so it is not shown.",
      "requirement.refuse.requirement_bytes": "The requirement bytes are not canonical, so no requirement is shown.",
      "requirement.refuse.operation_revision": "The pool revision does not advance by exactly one, so it is not shown.",
      "requirement.refuse.outcomes_inconsistent": "The outcomes in the file contradict each other, so it is not shown.",
      "requirement.refuse.digest_unavailable": "This page cannot compute hashes here (the browser offers no WebCrypto on this kind of address), so nothing can be checked and nothing is shown.",
      "requirement.refuse.digest_failed": "A hash could not be computed, so nothing is shown.",
      "requirement.refuse.not_pinned_file": "This is not the pinned file, so it is not shown.",
      "requirement.refuse.binding_mismatch": "The displayed bytes do not match what the file says the kernel record carries.",
      "requirement.refuse.load_failed": "The pinned file could not be read, so nothing is shown.",
      "requirement.refuse.duplicate_key": "A key appears twice in the same object in the file, so it is not shown.",
      "requirement.refuse.bad_number": "A number in the file is written in an ambiguous form (negative, minus zero, a fraction, an exponent or a leading zero), so it is not shown.",
      "requirement.refuse.number_out_of_range": "A number in the file is larger than this page can read exactly, so it is not shown.",
      "requirement.refuse.provenance_changed": "The provenance wording in the file is not the wording this page expects, so it is not shown.",
      "requirement.refuse.outcomes_no_accepted": "None of the outcomes in the file went through at the kernel, so it is not shown.",
      "requirement.refuse.outcomes_multiple_accepted": "More than one outcome in the file went through at the kernel, so it is not shown.",
      "requirement.refuse.outcome_name_duplicate": "Two outcomes in the file carry the same scenario name, so it is not shown.",
      "requirement.refuse.outcome_unknown_name": "An outcome in the file names a scenario this page does not know, so it is not shown.",
      "requirement.refuse.outcome_unknown_code": "An outcome in the file carries a detail code this page does not know, so it is not shown.",
      "requirement.refuse.outcome_classification": "An outcome's result class, detail code and scenario name contradict each other, so it is not shown.",
      "requirement.refuse.outcome_message_unrecognised": "An outcome message in the file is not in the closed wording for its scenario, so it is not shown.",
      "requirement.refuse.outcome_message_inconsistent": "An outcome message in the file contradicts values elsewhere in the file, so it is not shown.",
      "requirement.refuse.effect_commitment_invalid": "The effect commitment in the file has an impossible shape or equals another value in the file, so it is not shown.",
      "requirement.refuse.limits_missing": "A required limitation is missing from the file, so it is not shown.",
      "requirement.refuse.outcomes_incomplete": "The file does not carry every scenario of the closed list, so it is not shown.",
      "requirement.refuse.context_label_changed": "The context labels in the file are not the closed pair this page expects, so it is not shown.",
      "requirement.refuse.limits_changed": "The limitations in the file are not the closed set this page expects, so it is not shown.",

      // --- Kernel-evidence presenter v0 (?mode=demo&surface=effect) --------
      // Read-only; recorded output of one synthetic local rehearsal run. Every
      // sentence is closed vocabulary: numbers, 8-hex hashes and the closed
      // words below are the only things interpolated. The `effect.dnm.*` keys
      // are the ONE fixed catalog that names the excluded concepts (consent,
      // delivery, settlement, ...); they are exempt from the forbidden-word
      // scan, pinned verbatim by effect-evidence.test.cjs, and used nowhere
      // else. Never reuse them in a result, status or announcement string.
      "banner.effect": "Demo — a recorded output of a synthetic rehearsal. Not live, unsigned, and nothing on this page can be sent.",
      "effect.heading": "What the custodian's library returned in one rehearsal run",
      "effect.explain": "This page shows the recorded output of one local run with synthetic keys. It is read-only: it has no control that sends anything, and nothing on it is live.",
      "effect.loading": "Loading the recorded output…",
      "effect.noPart": "You took no part in this decision. The votes shown were cast with synthetic keys held by the test that produced this file.",
      "effect.showTechnical": "Show technical detail",
      "effect.kv.refusalCode": "Refusal code",
      "effect.kv.fixtureFile": "Fixture file",
      "effect.read.refused": "that path is not the pinned fixture",
      "effect.announce.shown": "Recorded rehearsal output shown: {steps} steps from a synthetic run. Not live, unsigned. You took no part in this decision.",
      "effect.announce.refused": "Nothing is shown. {reason}",

      "effect.prov.heading": "Where this came from",
      "effect.prov.synthetic": "Synthetic: yes. Every person, key and vote in this file is synthetic.",
      "effect.prov.recorded": "Recorded output of a local library run. Not live. Unsigned. Custodian-local; you cannot verify it from here.",
      "effect.prov.baseNote": "That is the name of a code tag written into the file. It is not a status of anything shown on this page.",
      "effect.prov.baseLabel": "Declared base (a name written into the file, not measured):",
      "effect.prov.hashLabel": "File SHA-256 (computed by this page from the decoded text of the file):",
      "effect.prov.hashMeaning": "This hash proves only that this is the pinned file. It says nothing about whether what the file describes happened.",
      "effect.prov.producer": "This file was written by a test on a separate branch that is not on main. That test is feature-gated and is not run by default CI; nothing on this page re-checks the file against it.",
      "effect.prov.disclosure": "The file states that it holds no full context log, no vote bundles and no keys. That is the producer's statement; this page cannot check it, and refuses any file with a long hexadecimal value or a field outside the closed schema.",

      "effect.steps.heading": "The seven steps, in order",
      "effect.step.heading": "Step {n} of {total}",
      "effect.labels.heading": "Five-way label for this step",
      "effect.labels.noMeaning": "A \"No\" on a label row is only the rehearsal's own assertion about how this step was produced. It is not evidence that anything is real, live or independently checked.",
      "effect.label.row": "Asserted by the rehearsal: {value}",
      "effect.label.fixture_only": "Fixture only",
      "effect.label.simulated": "Simulated (synthetic test keys)",
      "effect.label.locally_executed": "Run locally",
      "effect.label.durably_verified": "Durable after a clean reopen",
      "effect.label.remotely_executed": "Run remotely",
      "effect.labelvalue.yes": "Yes",
      "effect.labelvalue.no": "No",
      "effect.labelvalue.never": "Never",
      "effect.labelvalue.narrow": "Narrow (after a clean close and reopen in one process)",
      "effect.bool.yes": "Yes",
      "effect.bool.no": "No",
      "effect.verdict.pass": "Pass",
      "effect.verdict.fail": "Fail",
      "effect.unit.units": "units",
      "effect.reconcile.absent": "Absent",

      "effect.step.decision.word": "Decided",
      "effect.step.decision.meaning": "In this synthetic run, {voted} of {eligible} synthetic deciders voted, and the custodian's library re-derived the verdict from the recorded votes: {verdict}.",
      "effect.step.authorization.word": "Authorized",
      "effect.step.authorization.opaque": "The request commitment is opaque: nothing readable about this request is bound by this record.",
      "effect.step.authorization.meaning": "As recorded by the run, the authorization the custodian's library checked permitted ONE specific reservation attempt, once, before time {notAfter} on the run's own clock, at pool revision {revision}.",
      "effect.step.reservation.word": "Reserved",
      "effect.step.reservation.meaning": "The custodian's local store recorded the reservation: {quantity} {unit}. Available went from {before} to {after}, and the pool revision from {revBefore} to {revAfter}. Capacity was reduced and the operation was used up, in one local transaction.",
      "effect.step.readBack.word": "Read back",
      "effect.step.readBack.meaning": "The same store, read again after a clean close and reopen in one process, shows that record: {quantity} {unit}, pool available {available}, pool revision {revision}.",
      "effect.step.reconciliation.word": "Reconciled",
      "effect.step.reconciliation.meaning": "On the reopened store, the reconcile step reports the record as committed and consistent with the pool (pool available {available}).",
      "effect.step.stalePool.word": "Refused (pool changed)",
      "effect.step.stalePool.meaning": "The pool changed after the authorization was made: it expected revision {expected} and the pool was at revision {actual}, so the custodian refused. Nothing was written and the operation was not used up. A new decision is required; this page offers no retry and no refresh.",
      "effect.step.newDecision.word": "Reserved after a new decision",
      "effect.step.newDecision.meaning": "After the refusal, a new decision and authorization were made in the same synthetic run, and the custodian's local store recorded a reservation: {quantity} {unit}. Available went from {before} to {after}, and the pool revision from {revBefore} to {revAfter}.",

      "effect.fact.deciders_voted": "Deciders who voted",
      "effect.fact.deciders_eligible": "Deciders eligible",
      "effect.fact.verdict": "Verdict re-derived",
      "effect.fact.request_commitment": "Request commitment (first 8 hex)",
      "effect.fact.authorized_pool_revision": "Authorized at pool revision",
      "effect.fact.not_after": "Not after (the run's own clock)",
      "effect.fact.operation": "Operation (first 8 hex)",
      "effect.fact.custodian": "Custodian (first 8 hex)",
      "effect.fact.authorization": "Authorization (first 8 hex)",
      "effect.fact.unit": "Unit",
      "effect.fact.quantity": "Quantity",
      "effect.fact.pool_revision_before": "Pool revision before",
      "effect.fact.pool_revision_after": "Pool revision after",
      "effect.fact.available_before": "Available before",
      "effect.fact.available_after": "Available after",
      "effect.fact.pool_available": "Pool available",
      "effect.fact.pool_revision": "Pool revision",
      "effect.fact.record_equals_reserved": "Record equals the reserved record",
      "effect.fact.record_available_after": "Record: available after",
      "effect.fact.consumed_authentic": "Used-up marker is authentic",
      "effect.fact.expected_pool_revision": "Expected pool revision",
      "effect.fact.actual_pool_revision": "Actual pool revision",
      "effect.fact.intervening_reservation_applied": "An in-between reservation had changed the pool",
      "effect.fact.operation_consumed": "Operation used up",
      "effect.fact.reconcile": "Reconcile result",
      "effect.fact.store_unchanged": "Store unchanged",
      "effect.fact.new_decision_required": "New decision required",

      "effect.ne.heading": "What this run did not establish",

      "effect.refuse.nothingShown": "No part of the file is shown. One read of the pinned file was made; nothing was sent.",
      "effect.heading.refused": "The recorded rehearsal output could not be shown",
      "effect.explain.refused": "This page is read-only and has no control that sends anything. Nothing on it is live.",
      "effect.refuse.not_json": "This file could not be read as JSON, so it is not shown.",
      "effect.refuse.empty_export": "This file is empty, so there is nothing to show.",
      "effect.refuse.not_synthetic": "This viewer only shows synthetic rehearsals.",
      "effect.refuse.unknown_format": "This file's format or version is not one this viewer knows, so it is not shown.",
      "effect.refuse.long_hex": "This file contains a long hexadecimal value that could be a key, so it is not shown.",
      "effect.refuse.forbidden_word": "This file's text uses a word this viewer refuses to show, so it is not shown.",
      "effect.refuse.unknown_key": "This file contains a field outside the closed schema, so it is not shown.",
      "effect.refuse.schema": "This file does not match the closed schema, so it is not shown.",
      "effect.refuse.provenance_values": "This file's provenance statements are not the ones this viewer expects, so it is not shown.",
      "effect.refuse.labels_incomplete": "A step in this file is missing part of its five-way label, so it is not shown.",
      "effect.refuse.remote_not_never": "A step in this file does not say that remote execution never happened, so it is not shown.",
      "effect.refuse.not_established": "The list of what this run did not establish is missing or altered, so the file is not shown.",
      "effect.refuse.disclosure": "The file's disclosure flags are missing or not all false, so it is not shown.",
      "effect.refuse.inconsistent_export": "Inconsistent export: its numbers or the order of its steps do not agree with each other, so no result is shown.",
      "effect.refuse.not_pinned_file": "This file is not the pinned file, so it is not shown.",
      "effect.refuse.load_failed": "The recorded output could not be loaded, so nothing is shown. Technical detail: {error}",

      "effect.dnm.heading": "What this does not show",
      "effect.dnm.intro": "Each word on this page has one meaning here. This is what each word does not mean, and it is the only place these ideas are named.",
      "effect.dnm.decided.term": "Decided",
      "effect.dnm.decided.text": "Does not mean that you voted, that a real institution decided, or a vote by any real person.",
      "effect.dnm.authorized.term": "Authorized",
      "effect.dnm.authorized.text": "Does not mean an obligation on anyone, that a provider agreed, or a guarantee that the attempt succeeds.",
      "effect.dnm.reserved.term": "Reserved",
      "effect.dnm.reserved.text": "Does not mean delivery, fulfilment, settlement, that anyone was notified, or that a provider consented.",
      "effect.dnm.readBack.term": "Read back and reconciled",
      "effect.dnm.readBack.text": "Does not mean verification by you, durability beyond a clean reopen, or remote execution.",
      "effect.dnm.refused.term": "Refused (pool changed)",
      "effect.dnm.refused.text": "Does not mean a bug to retry around, or a refresh. There is none.",
      "effect.dnm.acceptedByMe.term": "Accepted by me",
      "effect.dnm.acceptedByMe.text": "There is no such state on this page. No control or text offers it, and provider acceptance is not represented anywhere in this run.",
      "effect.dnm.labels.term": "Five-way label",
      "effect.dnm.labels.text": "Does not mean a property this page checked. Each label is asserted by the rehearsal that produced the file."
    }
    // Additional languages are added here as a single entry — no code change.
    // Example: MESSAGES.fr = { "sync.synced": "Synchronisé", ... }
    // A partial catalog is fine: missing keys fall back to `en` per t().
  };

  // -------------------------------------------------------------------------
  // Locale metadata. `ar` ships with NO translations on purpose: it
  // demonstrates dir=rtl mirroring plus the per-key translation-pending
  // fallback to English. `qps-ploc` is the pseudo-locale coverage test.
  // -------------------------------------------------------------------------
  var LOCALES = {
    en: { name: "English", dir: "ltr" },
    // `qps-ploc` is the conventional pseudo-locale KEY (used in ?lang= and the
    // selector). It is not a valid BCP-47 language tag, so the document `lang`
    // attribute emits the valid private-use form `en-x-ploc` (via htmlLang) to
    // keep the HTML lang valid for assistive tech and axe `html-lang-valid`.
    "qps-ploc": { name: "Pseudo-locale (i18n coverage test)", dir: "ltr", pseudo: true, htmlLang: "en-x-ploc" },
    // `ar` demonstrates the dir=rtl switch + the translation-pending fallback.
    // Its catalog is intentionally empty, so member text falls back to English.
    // The document `lang` therefore stays `en` (htmlLang override) so screen
    // readers and browser translation handle the actually-displayed English as
    // English, not as Arabic — RTL layout is shown via `dir` without
    // mislabeling the fallback prose. When real `ar` strings are added to
    // MESSAGES.ar, drop the htmlLang override so `lang` becomes `ar`.
    ar: { name: "العربية (translations pending — RTL demo)", dir: "rtl", htmlLang: "en" }
  };

  // Empty (no translations) catalogs for locales declared in LOCALES but not
  // present in MESSAGES, so every active locale resolves cleanly through the
  // en fallback. qps-ploc derives from en at render time (see pseudo()).
  if (!MESSAGES["qps-ploc"]) { MESSAGES["qps-ploc"] = {}; }
  if (!MESSAGES.ar) { MESSAGES.ar = {}; }

  // -------------------------------------------------------------------------
  // Active locale resolution:
  //   1. ?lang= query param (exact locale key)
  //   2. navigator.language, matched by prefix against available locales
  //   3. "en"
  // -------------------------------------------------------------------------
  function availableLocales() {
    return Object.keys(LOCALES);
  }

  function resolveLocale() {
    var avail = availableLocales();
    var params = new URLSearchParams(window.location.search);
    var q = params.get("lang");
    if (q && avail.indexOf(q) !== -1) { return q; }

    var nav = (navigator.language || "").toLowerCase();
    if (nav) {
      // Exact match first, then language-prefix match (e.g. "ar-EG" → "ar").
      for (var i = 0; i < avail.length; i++) {
        if (avail[i].toLowerCase() === nav) { return avail[i]; }
      }
      var prefix = nav.split("-")[0];
      for (var j = 0; j < avail.length; j++) {
        if (avail[j].toLowerCase().split("-")[0] === prefix) { return avail[j]; }
      }
    }
    return "en";
  }

  var ACTIVE = resolveLocale();

  // -------------------------------------------------------------------------
  // Pseudo-locale transform. Wraps the resolved English string in ⟦…⟧ and
  // accents vowels so any externalized string is visibly flipped. Plain
  // English left on screen under ?lang=qps-ploc is a missed extraction.
  // Placeholders ({name}) are preserved untouched so interpolation still works.
  // -------------------------------------------------------------------------
  var ACCENT = { a: "á", e: "é", i: "í", o: "ó", u: "ú", A: "Á", E: "É", I: "Í", O: "Ó", U: "Ú" };
  function pseudo(str) {
    var out = "";
    var inPlaceholder = false;
    for (var i = 0; i < str.length; i++) {
      var ch = str[i];
      if (ch === "{") { inPlaceholder = true; out += ch; continue; }
      if (ch === "}") { inPlaceholder = false; out += ch; continue; }
      out += (!inPlaceholder && ACCENT[ch]) ? ACCENT[ch] : ch;
    }
    return "⟦" + out + "⟧";
  }

  // -------------------------------------------------------------------------
  // Interpolate {param} placeholders from params. Missing params are left as
  // the literal placeholder so the gap is visible rather than silently blank.
  // -------------------------------------------------------------------------
  function interpolate(str, params) {
    if (!params) { return str; }
    return str.replace(/\{(\w+)\}/g, function (match, key) {
      return Object.prototype.hasOwnProperty.call(params, key)
        ? String(params[key]) : match;
    });
  }

  // -------------------------------------------------------------------------
  // t(key, params): active locale → en fallback → key itself. Never throws,
  // never returns blank. For qps-ploc, transform the resolved English string.
  // -------------------------------------------------------------------------
  function lookup(locale, key) {
    var cat = MESSAGES[locale];
    if (cat && Object.prototype.hasOwnProperty.call(cat, key)) { return cat[key]; }
    return null;
  }

  function t(key, params) {
    var locale = ACTIVE;

    if (LOCALES[locale] && LOCALES[locale].pseudo) {
      // Pseudo-locale derives from the English catalog so coverage is exact:
      // any key present in `en` is flipped; a missing key falls through to the
      // key itself (still visibly bracketed so the gap is obvious).
      var enVal = lookup("en", key);
      if (enVal !== null) { return interpolate(pseudo(enVal), params); }
      return pseudo(key);
    }

    var val = lookup(locale, key);
    if (val === null && locale !== "en") { val = lookup("en", key); }  // translation-pending fallback
    if (val === null) { return key; }  // never throw, never blank
    return interpolate(val, params);
  }

  // -------------------------------------------------------------------------
  // applyDocumentLocale: set <html lang> and <html dir> from LOCALES metadata.
  // -------------------------------------------------------------------------
  function applyDocumentLocale(locale) {
    var meta = LOCALES[locale] || LOCALES.en;
    // Emit a valid BCP-47 tag for the document lang. Most locale keys are
    // already valid tags; the pseudo-locale carries an explicit htmlLang
    // override (its key `qps-ploc` is not a valid BCP-47 tag).
    document.documentElement.lang = meta.htmlLang || locale;
    document.documentElement.dir = meta.dir || "ltr";
  }

  window.ICNI18n = {
    t: t,
    locale: ACTIVE,
    resolveLocale: resolveLocale,
    applyDocumentLocale: applyDocumentLocale,
    availableLocales: availableLocales,
    localeMeta: function (locale) { return LOCALES[locale] || null; },
    MESSAGES: MESSAGES,
    LOCALES: LOCALES
  };
})();
