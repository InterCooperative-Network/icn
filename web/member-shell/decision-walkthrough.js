/* ICN Member Shell — decision walkthrough: pure rule / standing / evidence logic.
 *
 * Fixture-only demo surface `?mode=demo&surface=decision` (see README). This
 * file holds NO rendering and NO I/O: no DOM, no fetch, no storage, no timers,
 * no clock (time comes from the fixture's own `as_of`). It is loadable both by
 * the browser (exposes `window.ICNDecisionWalkthrough`) and by node
 * (`module.exports`) so the rule can be tested without a DOM. Loading it has no
 * side effects beyond defining that one name.
 *
 * Decision rule `simple_majority_of_votes_cast` (the only kind supported; any
 * other kind is refused, never guessed):
 *  - Who may vote: members of the institution (standing `status: "member"`).
 *  - Taking part = voting Yes, voting No, or withholding (abstaining).
 *  - Quorum: at least ceil(eligible * numerator / denominator) eligible
 *    members take part. Withheld votes COUNT toward quorum. Members who have
 *    not taken part count toward nothing.
 *  - Carried: quorum met AND Yes > No (strictly). Withheld votes do NOT count
 *    toward the majority. A tie is NOT carried (a decided outcome, not an
 *    unresolved one).
 *  - Voting closes at the deadline (`as_of >= deadline`), or earlier once
 *    every eligible member has taken part.
 *  - Closed without quorum, or closed with quorum but no Yes/No votes at all:
 *    UNRESOLVED — no decision was reached. Never reported as rejected.
 * These are properties of THIS fictional, fixture-defined rule (context.json),
 * not general governance rules; the page says so wherever it shows the rule.
 *
 * Closure (one rule, see closure()): "open" while as_of < deadline and not
 * every eligible member has taken part; "closed_deadline" once as_of >=
 * deadline (the closing date shown is the deadline, never after as_of);
 * "closed_early" once every eligible member has taken part before the
 * deadline (no closing date is shown: the deadline was not reached, and the
 * fixture does not record when the last member took part). A scenario
 * declares `voting_status: "open" | "closed"` for the OTHERS' tally; a
 * declaration that disagrees with the computed state is an invalid fixture
 * (e.g. declared closed while the deadline is after as_of and not everyone has
 * taken part -> "closed_before_deadline"), never silently trusted or ignored.
 * The pure rule (evaluate) treats an absent declaration as "not declared"; the
 * PAGE evaluates through evaluateScenario, which REQUIRES it: a scenario
 * without voting_status is "voting_status_missing" (status unknown, no action
 * offered), never rendered as open or closed.
 *
 * Evidence stages are four separate facts, each needing its own evidence; none
 * is ever inferred from another:
 *  (i)   decided    — the rule produced an outcome (computed here)
 *  (ii)  authorized — an action item exists for THIS proposal and the decision
 *                     carried (fixture evidence)
 *  (iii) attempted  — an execution attempt for that action item is recorded
 *                     (fixture evidence)
 *  (iv)  completed  — a completion receipt for that action item is shown
 *                     (fixture evidence)
 * A later stage whose prerequisite is missing is "inconsistent", never
 * "present". Given the fixture clock (the page always passes it), a stage's
 * evidence dated after that clock, or before the stage it follows, is also
 * "inconsistent" (created_at <= started_at <= completed_at <= as_of).
 */
(function (root, factory) {
  "use strict";
  var api = factory();
  if (typeof module === "object" && module && module.exports) { module.exports = api; }
  else { root.ICNDecisionWalkthrough = api; }
})(this, function () {
  "use strict";

  var RULE_KIND = "simple_majority_of_votes_cast";
  var FIXTURE_PREFIX = "fixtures/decision-walkthrough/";
  var VOTES = ["yes", "no", "withhold"];

  function isCount(n) { return typeof n === "number" && isFinite(n) && n >= 0 && Math.floor(n) === n; }
  function isTime(n) { return typeof n === "number" && isFinite(n); }
  function isObj(o) { return !!o && typeof o === "object" && !Array.isArray(o); }

  // The fixture-only GET guard. The decision surface fetches ONLY paths this
  // accepts: same-directory-tree relative JSON files under the decision
  // fixture folder. No scheme, no leading slash, no parent segments, no
  // query/fragment, no empty segments.
  function isDecisionFixturePath(p) {
    if (typeof p !== "string") { return false; }
    if (p.indexOf(FIXTURE_PREFIX) !== 0) { return false; }
    if (!/^[A-Za-z0-9._\/-]+$/.test(p)) { return false; }
    if (p.indexOf("..") !== -1 || p.indexOf("//") !== -1) { return false; }
    return /\.json$/.test(p);
  }

  // Integer-exact ceil(eligible * numerator / denominator).
  function quorumRequired(eligible, quorum) {
    var num = quorum.numerator, den = quorum.denominator;
    return Math.floor((eligible * num + den - 1) / den);
  }

  function validRule(rule) {
    return isObj(rule) && rule.kind === RULE_KIND && isObj(rule.quorum) &&
      isCount(rule.quorum.numerator) && isCount(rule.quorum.denominator) &&
      rule.quorum.denominator > 0 && rule.quorum.numerator <= rule.quorum.denominator;
  }

  function invalid(reason) {
    return { valid: false, outcome: "invalid", reason: reason, voting: "closed", closedBy: null,
      counts: null, quorumRequired: null, quorumMet: false, personaVoteCounted: false };
  }

  // evaluate(rule, scenario, personaVote)
  //   scenario: { eligible_members, tally_from_others: {yes, no, withheld},
  //               deadline, as_of }  — aggregate counts only, never ballots.
  //   personaVote: null | "yes" | "no" | "withhold" — applied only while
  //               voting is still open on the others' tally.
  function evaluate(rule, scenario, personaVote) {
    if (!validRule(rule)) { return invalid("unknown_rule"); }
    if (!isObj(scenario) || !isObj(scenario.tally_from_others)) { return invalid("invalid_tally"); }
    var t = scenario.tally_from_others;
    var eligible = scenario.eligible_members;
    if (!isCount(eligible) || !isCount(t.yes) || !isCount(t.no) || !isCount(t.withheld)) { return invalid("invalid_tally"); }
    if (t.yes + t.no + t.withheld > eligible) { return invalid("invalid_tally"); }
    if (!isTime(scenario.deadline) || !isTime(scenario.as_of)) { return invalid("invalid_time"); }

    var yes = t.yes, no = t.no, withheld = t.withheld;
    var pastDeadline = scenario.as_of >= scenario.deadline;
    var openBefore = !pastDeadline && (yes + no + withheld) < eligible;
    if (scenario.voting_status !== undefined) {
      if (scenario.voting_status !== "open" && scenario.voting_status !== "closed") { return invalid("invalid_voting_status"); }
      if (scenario.voting_status === "closed" && openBefore) { return invalid("closed_before_deadline"); }
      if (scenario.voting_status === "open" && !openBefore) { return invalid("open_after_close"); }
    }

    var counted = false;
    if (openBefore && VOTES.indexOf(personaVote) !== -1) {
      if (personaVote === "yes") { yes += 1; }
      else if (personaVote === "no") { no += 1; }
      else { withheld += 1; }
      counted = true;
    }

    var participated = yes + no + withheld;
    var required = quorumRequired(eligible, rule.quorum);
    var quorumMet = participated >= required;
    var closedBy = pastDeadline ? "deadline" : (participated >= eligible ? "all_participated" : null);
    var result = {
      valid: true,
      counts: { eligible: eligible, yes: yes, no: no, withheld: withheld, participated: participated, notYet: eligible - participated },
      quorumRequired: required,
      quorumMet: quorumMet,
      voting: closedBy ? "closed" : "open",
      closedBy: closedBy,
      personaVoteCounted: counted,
      outcome: null,
      reason: null
    };
    if (!closedBy) { result.outcome = "open"; result.reason = "voting_open"; }
    else if (!quorumMet) { result.outcome = "unresolved"; result.reason = "quorum_not_met"; }
    else if (yes + no === 0) { result.outcome = "unresolved"; result.reason = "no_votes_for_or_against"; }
    else if (yes > no) { result.outcome = "carried"; result.reason = "majority_yes"; }
    else if (yes === no) { result.outcome = "not_carried"; result.reason = "tie"; }
    else { result.outcome = "not_carried"; result.reason = "majority_no"; }
    return result;
  }

  // evaluateScenario(rule, scenario, personaVote): what the PAGE uses. Same as
  // evaluate, except that a scenario which does not declare voting_status is
  // refused ("voting_status_missing": its status is unknown) instead of being
  // computed as open or closed from the tally alone. A present-but-invalid
  // declaration (null, "", any other value) stays "invalid_voting_status".
  function evaluateScenario(rule, scenario, personaVote) {
    if (!isObj(scenario)) { return invalid("invalid_tally"); }
    if (scenario.voting_status === undefined) { return invalid("voting_status_missing"); }
    return evaluate(rule, scenario, personaVote);
  }

  // closure(result, scenario) -> { state, deadline, asOf, closedAt, deadlinePassed }
  //   state: "open" | "closed_deadline" | "closed_early" | "invalid".
  //   closedAt is a timestamp ONLY for a deadline closure (and then equals the
  //   deadline, which evaluate() guarantees is <= as_of); an early closure has
  //   no closing date to show. Renderers take every open/closed/deadline
  //   wording from this one function.
  function closure(result, scenario) {
    var sc = isObj(scenario) ? scenario : {};
    var out = { state: "invalid", deadline: isTime(sc.deadline) ? sc.deadline : null,
      asOf: isTime(sc.as_of) ? sc.as_of : null, closedAt: null, deadlinePassed: false };
    if (!result || result.valid !== true) { return out; }
    out.deadlinePassed = sc.as_of >= sc.deadline;
    if (result.voting === "open") { out.state = "open"; }
    else if (result.closedBy === "deadline") { out.state = "closed_deadline"; out.closedAt = sc.deadline; }
    else { out.state = "closed_early"; }
    return out;
  }

  // classifyStanding(read, domainId)
  //   read: { ok: true, body } for a completed standing read, or
  //         { ok: false, error } when the read failed.
  // A failed or malformed read is UNAVAILABLE — never "not a member". Only a
  // well-formed standing response that lacks this institution is ineligible.
  function classifyStanding(read, domainId) {
    if (typeof domainId !== "string" || domainId === "") { return { state: "unavailable", reason: "no_context" }; }
    if (!isObj(read) || read.ok !== true) { return { state: "unavailable", reason: "read_failed" }; }
    var body = read.body;
    if (!isObj(body) || typeof body.did !== "string" || !Array.isArray(body.domains)) {
      return { state: "unavailable", reason: "not_a_standing_response" };
    }
    // A standing response that names no network identity is inconsistent.
    if (body.did.trim() === "") { return { state: "unavailable", reason: "missing_did" }; }
    for (var i = 0; i < body.domains.length; i++) {
      if (!isObj(body.domains[i]) || typeof body.domains[i].domain_id !== "string") {
        return { state: "unavailable", reason: "not_a_standing_response" };
      }
    }
    var entries = body.domains.filter(function (d) { return d.domain_id === domainId; });
    // More than one entry for this institution is ambiguous: never first-wins.
    if (entries.length > 1) { return { state: "unavailable", reason: "duplicate_entries" }; }
    var mine = entries[0];
    if (!mine) { return { state: "ineligible", reason: "not_member" }; }
    if (typeof mine.status !== "string" || mine.status === "") { return { state: "unavailable", reason: "not_a_standing_response" }; }
    if (mine.status === "member") { return { state: "eligible", reason: null, status: "member" }; }
    return { state: "ineligible", reason: "membership_status", status: String(mine.status) };
  }

  // canVote(standing, result): refusal precedence is standing unavailable,
  // then not a member, then an unusable fixture, then voting closed.
  function canVote(standing, result) {
    var state = standing && standing.state;
    if (state !== "eligible" && state !== "ineligible") { return { allowed: false, reason: "standing_unavailable" }; }
    if (state === "ineligible") { return { allowed: false, reason: "not_member" }; }
    if (!result || result.valid !== true) {
      return { allowed: false, reason: result && result.reason === "voting_status_missing" ? "voting_status_unknown" : "invalid_fixture" };
    }
    if (result.voting !== "open") { return { allowed: false, reason: "voting_closed" }; }
    return { allowed: true, reason: null };
  }

  // A stage's date check: an undated record (field absent) is judged on its
  // links only; a present date must be a number, not after the fixture clock,
  // and not before the date of the stage it follows.
  function dateProblem(obj, field, asOf, notBefore) {
    if (!isTime(asOf) || obj[field] === undefined) { return null; }
    var v = obj[field];
    if (!isTime(v)) { return "unusable_date"; }
    if (v > asOf) { return "dated_after_clock"; }
    if (isTime(notBefore) && v < notBefore) { return "dated_out_of_order"; }
    return null;
  }

  // evidenceStages(result, evidence, proposalId, asOf) -> four stage records.
  //   status: "present" | "absent" | "inconsistent" (with a reason:
  //   "prerequisite" | "mismatch" | "unusable_date" | "dated_after_clock" |
  //   "dated_out_of_order").
  //   asOf (the fixture clock) enables the date checks; the page always passes it.
  function evidenceStages(result, evidence, proposalId, asOf) {
    var ev = isObj(evidence) ? evidence : {};
    var outcome = result && result.valid ? result.outcome : "invalid";
    var decided = outcome === "carried" || outcome === "not_carried";

    var item = isObj(ev.action_item) ? ev.action_item : null;
    var attempt = isObj(ev.execution_attempt) ? ev.execution_attempt : null;
    var receipt = isObj(ev.completion_receipt) ? ev.completion_receipt : null;

    var authorized = "absent", authReason = null;
    if (item) {
      var forThis = typeof item.id === "string" && item.id !== "" &&
        typeof proposalId === "string" && item.proposal_id === proposalId;
      authReason = outcome !== "carried" ? "prerequisite" : (!forThis ? "mismatch" : dateProblem(item, "created_at", asOf, null));
      authorized = authReason ? "inconsistent" : "present";
    }
    var attempted = "absent", attReason = null;
    if (attempt) {
      attReason = authorized !== "present" ? "prerequisite"
        : (attempt.action_item_id !== item.id ? "mismatch" : dateProblem(attempt, "started_at", asOf, item.created_at));
      attempted = attReason ? "inconsistent" : "present";
    }
    var completed = "absent", compReason = null;
    if (receipt) {
      compReason = attempted !== "present" ? "prerequisite"
        : (receipt.item_id !== item.id || receipt.transition !== "completed" ? "mismatch"
          : dateProblem(receipt, "completed_at", asOf, isTime(attempt.started_at) ? attempt.started_at : item.created_at));
      completed = compReason ? "inconsistent" : "present";
    }
    return [
      { stage: "decided", status: decided ? "present" : "absent", outcome: outcome },
      { stage: "authorized", status: authorized, reason: authReason, evidence: item },
      { stage: "attempted", status: attempted, reason: attReason, evidence: attempt },
      { stage: "completed", status: completed, reason: compReason, evidence: receipt }
    ];
  }

  return {
    RULE_KIND: RULE_KIND,
    FIXTURE_PREFIX: FIXTURE_PREFIX,
    VOTES: VOTES.slice(),
    isDecisionFixturePath: isDecisionFixturePath,
    quorumRequired: quorumRequired,
    evaluate: evaluate,
    evaluateScenario: evaluateScenario,
    closure: closure,
    classifyStanding: classifyStanding,
    canVote: canVote,
    evidenceStages: evidenceStages
  };
});
