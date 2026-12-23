/* ICN member-shell — decision walkthrough tests (`?mode=demo&surface=decision`).
 *
 * DEV/TEST TOOL — NOT part of the member shell, NOT loaded by index.html, NOT
 * shipped. Dependency-free: plain node, no npm, no browser. The pure rule /
 * standing / evidence-stage module is required directly; the rendered surface
 * is driven through dom-harness.cjs (a minimal in-process DOM that runs the
 * page's real scripts and spies on every network-ish call).
 *
 *   node web/member-shell/decision-walkthrough.test.cjs
 *   MS_DIR=/path/to/copy node web/member-shell/decision-walkthrough.test.cjs   # mutation runs
 *
 * Exits 0 and prints ALL_TESTS_PASSED only if every assertion holds; otherwise
 * prints the failures and exits non-zero (fails closed).
 *
 * The node DOM harness is NOT a browser: it proves rendering logic, text and
 * request behaviour, not layout, focus visibility, or assistive-technology
 * behaviour.
 */
'use strict';

const fs = require('node:fs');
const path = require('node:path');

const MS = path.resolve(process.env.MS_DIR || __dirname);
const { loadShell } = require(path.join(__dirname, 'dom-harness.cjs'));
const FIX = path.join(MS, 'fixtures', 'decision-walkthrough');
const QUERY = '?mode=demo&surface=decision';

let DW = null;
let dwLoadError = null;
try { DW = require(path.join(MS, 'decision-walkthrough.js')); } catch (e) { dwLoadError = e; }
function mod() { if (!DW) { throw new Error('decision-walkthrough.js did not load: ' + (dwLoadError && dwLoadError.message)); } return DW; }

const tests = [];
function test(name, fn) { tests.push({ name, fn }); }
function ok(cond, msg) { if (!cond) { throw new Error(msg || 'assertion failed'); } }
function eq(a, b, msg) {
  const sa = JSON.stringify(a), sb = JSON.stringify(b);
  if (sa !== sb) { throw new Error((msg || 'not equal') + ': got ' + sa + ', want ' + sb); }
}

// Forbidden in this surface's text and fixtures (ICN vocabulary rule + "never
// render settled/paid"). Word-boundary, case-insensitive.
const FORBIDDEN = /\b(ledgers?|tokens?|payments?|settled|paid)\b/i;

// ---------------------------------------------------------------------------
// Pure module: the decision rule
// ---------------------------------------------------------------------------
const RULE = { kind: 'simple_majority_of_votes_cast', quorum: { numerator: 1, denominator: 2 } };
const DEADLINE = 1767225600;
function sc(eligible, yes, no, withheld, open) {
  return { eligible_members: eligible, tally_from_others: { yes, no, withheld }, deadline: DEADLINE, as_of: open ? DEADLINE - 86400 : DEADLINE + 86400 };
}
const ev = (r, s, v) => mod().evaluate(r || RULE, s, v === undefined ? null : v);

test('rule: quorum required is ceil(eligible * fraction), integer-exact', () => {
  const q = mod().quorumRequired;
  eq([q(5, RULE.quorum), q(6, RULE.quorum), q(7, RULE.quorum), q(1, RULE.quorum), q(0, RULE.quorum)], [3, 3, 4, 1, 0]);
  eq([q(4, { numerator: 2, denominator: 3 }), q(3, { numerator: 2, denominator: 3 }), q(10, { numerator: 1, denominator: 1 })], [3, 2, 10]);
});

test('rule: open scenario without the persona vote is open, not decided', () => {
  const r = ev(null, sc(5, 2, 1, 1, true));
  eq([r.outcome, r.voting, r.counts.participated, r.counts.notYet, r.quorumRequired, r.quorumMet], ['open', 'open', 4, 1, 3, true]);
});

test('rule: last eligible member votes yes -> closes early and carries (3 yes vs 1 no)', () => {
  const r = ev(null, sc(5, 2, 1, 1, true), 'yes');
  eq([r.outcome, r.reason, r.voting, r.closedBy, r.counts.yes, r.counts.participated, r.personaVoteCounted], ['carried', 'majority_yes', 'closed', 'all_participated', 3, 5, true]);
});

test('rule: tie with quorum met is NOT carried (decided), never unresolved', () => {
  const r = ev(null, sc(5, 2, 1, 1, true), 'no');
  eq([r.outcome, r.reason, r.counts.yes, r.counts.no], ['not_carried', 'tie', 2, 2]);
  const r2 = ev(null, sc(6, 2, 2, 0, false));
  eq([r2.outcome, r2.reason], ['not_carried', 'tie']);
});

test('rule: withheld vote counts toward quorum, not toward the majority', () => {
  const w = ev(null, sc(5, 2, 1, 1, true), 'withhold');
  eq([w.outcome, w.counts.withheld, w.counts.yes, w.counts.participated], ['carried', 2, 2, 5]);
  // quorum met ONLY because withheld counts: 1 yes + 2 withheld = 3 of 6.
  eq(ev(null, sc(6, 1, 0, 2, false)).outcome, 'carried');
  // majority NOT helped by withheld: 1 yes vs 2 no, 2 withheld.
  const n = ev(null, sc(5, 1, 2, 2, false));
  eq([n.outcome, n.reason], ['not_carried', 'majority_no']);
});

test('rule: quorum boundary (exactly met vs one short)', () => {
  eq(ev(null, sc(6, 2, 1, 0, false)).outcome, 'carried');
  const short = ev(null, sc(6, 2, 0, 0, false));
  eq([short.outcome, short.reason, short.quorumMet], ['unresolved', 'quorum_not_met', false]);
  const seven = ev(null, sc(7, 2, 0, 1, false));
  eq([seven.outcome, seven.reason, seven.quorumRequired], ['unresolved', 'quorum_not_met', 4]);
});

test('rule: zero votes is unresolved (quorum not met), never rejected', () => {
  const r = ev(null, sc(5, 0, 0, 0, false));
  eq([r.outcome, r.reason], ['unresolved', 'quorum_not_met']);
  const e0 = ev(null, sc(0, 0, 0, 0, false));
  eq(e0.outcome, 'unresolved');
});

test('rule: quorum met only by withheld votes is unresolved (no yes/no votes)', () => {
  const r = ev(null, sc(4, 0, 0, 2, false));
  eq([r.outcome, r.reason, r.quorumMet], ['unresolved', 'no_votes_for_or_against', true]);
});

test('rule: strict majority (3-2 carries, 2-3 does not)', () => {
  eq(ev(null, sc(5, 3, 2, 0, false)).outcome, 'carried');
  eq(ev(null, sc(5, 2, 3, 0, false)).outcome, 'not_carried');
  eq(ev(null, sc(9, 1, 0, 0, false)).outcome, 'unresolved');
});

test('rule: deadline boundary (as_of == deadline is closed; one second before is open)', () => {
  const s = sc(5, 2, 1, 0, true);
  s.as_of = DEADLINE; eq(ev(null, s).voting, 'closed'); eq(ev(null, s).closedBy, 'deadline');
  s.as_of = DEADLINE - 1; eq(ev(null, s).voting, 'open');
});

test('rule: persona vote is not applied after voting closed', () => {
  const r = ev(null, sc(5, 2, 2, 0, false), 'yes');
  eq([r.personaVoteCounted, r.counts.yes, r.outcome], [false, 2, 'not_carried']);
  const full = ev(null, sc(4, 2, 1, 1, true), 'yes');   // everyone already took part
  eq([full.voting, full.closedBy, full.personaVoteCounted, full.counts.yes], ['closed', 'all_participated', false, 2]);
});

test('rule: inconsistent fixture tally or unknown rule never yields an outcome', () => {
  eq(ev(null, sc(3, 2, 1, 1, false)).outcome, 'invalid');
  eq(ev(null, sc(5, -1, 1, 1, false)).outcome, 'invalid');
  eq(ev(null, sc(5, 1.5, 1, 1, false)).outcome, 'invalid');
  eq(ev({ kind: 'two_thirds', quorum: RULE.quorum }, sc(5, 4, 0, 0, false)).outcome, 'invalid');
  eq(ev({ kind: RULE.kind, quorum: { numerator: 1, denominator: 0 } }, sc(5, 4, 0, 0, false)).outcome, 'invalid');
  const noTime = sc(5, 4, 0, 0, false); delete noTime.as_of;
  eq(ev(null, noTime).outcome, 'invalid');
  eq(ev(null, sc(5, 2, 1, 1, true), 'maybe').personaVoteCounted, false);
});

// ---------------------------------------------------------------------------
// Pure module: standing classification + eligibility
// ---------------------------------------------------------------------------
const DOM = 'coop.example';
const okRead = (body) => ({ ok: true, body });
const member = { did: 'did:icn:example-a-not-live', domains: [{ domain_id: DOM, status: 'member' }] };

test('standing: member of this institution -> eligible', () => {
  eq(mod().classifyStanding(okRead(member), DOM).state, 'eligible');
});
test('standing: well-formed standing without this institution -> ineligible (not a member)', () => {
  const s = mod().classifyStanding(okRead({ did: 'did:icn:x', domains: [{ domain_id: 'other', status: 'member' }] }), DOM);
  eq([s.state, s.reason], ['ineligible', 'not_member']);
  const empty = mod().classifyStanding(okRead({ did: 'did:icn:x', domains: [] }), DOM);
  eq([empty.state, empty.reason], ['ineligible', 'not_member']);
  const susp = mod().classifyStanding(okRead({ did: 'did:icn:x', domains: [{ domain_id: DOM, status: 'suspended' }] }), DOM);
  eq([susp.state, susp.reason, susp.status], ['ineligible', 'membership_status', 'suspended']);
});
test('standing: an entry for this institution with no usable status is unavailable, never a non-member', () => {
  for (const bad of [undefined, null, '', 7, {}, []]) {
    const entry = { domain_id: DOM };
    if (bad !== undefined) { entry.status = bad; }
    const s = mod().classifyStanding(okRead({ did: 'did:icn:x', domains: [entry] }), DOM);
    eq([s.state, s.reason], ['unavailable', 'not_a_standing_response']);
  }
});
test('standing: failed or malformed read -> unavailable, NEVER ineligible', () => {
  const c = (read, d) => mod().classifyStanding(read, d === undefined ? DOM : d);
  eq([c({ ok: false, error: 'HTTP 503' }).state, c({ ok: false, error: 'HTTP 503' }).reason], ['unavailable', 'read_failed']);
  eq(c(null).state, 'unavailable');
  eq([c(okRead({ error: 'standing service unavailable' })).state, c(okRead({ error: 'x' })).reason], ['unavailable', 'not_a_standing_response']);
  eq(c(okRead(null)).state, 'unavailable');
  eq(c(okRead({ did: 'did:icn:x', domains: 'none' })).state, 'unavailable');
  eq(c(okRead({ did: 'did:icn:x', domains: [null] })).state, 'unavailable');
  eq(c(okRead({ domains: [] })).state, 'unavailable');
  eq([c(okRead(member), '').state, c(okRead(member), '').reason], ['unavailable', 'no_context']);
});
test('eligibility: refusal reasons and precedence', () => {
  const open = ev(null, sc(5, 2, 1, 1, true));
  const closed = ev(null, sc(5, 2, 1, 1, false));
  const S = (state) => ({ state });
  eq(mod().canVote(S('eligible'), open), { allowed: true, reason: null });
  eq(mod().canVote(S('eligible'), closed), { allowed: false, reason: 'voting_closed' });
  eq(mod().canVote(S('ineligible'), open), { allowed: false, reason: 'not_member' });
  eq(mod().canVote(S('unavailable'), open), { allowed: false, reason: 'standing_unavailable' });
  eq(mod().canVote(S('unavailable'), closed), { allowed: false, reason: 'standing_unavailable' });
  eq(mod().canVote(null, open), { allowed: false, reason: 'standing_unavailable' });
  eq(mod().canVote(S('eligible'), ev(null, sc(3, 2, 1, 1, true))), { allowed: false, reason: 'invalid_fixture' });
});

// ---------------------------------------------------------------------------
// Pure module: four evidence stages never collapse
// ---------------------------------------------------------------------------
const PROP = 'prop-x';
const AI = { id: 'ai-x', proposal_id: PROP, summary: 's' };
const ATT = { id: 'att-x', action_item_id: 'ai-x', summary: 'started' };
const RCPT = { item_id: 'ai-x', transition: 'completed', completed_at: 1, record_hash: [] };
const carried = () => ev(null, sc(5, 3, 1, 0, false));
const stages = (res, evd) => mod().evidenceStages(res, evd, PROP).map((s) => s.stage + ':' + s.status);

test('stages: decision alone -> decided only; authorized/attempted/completed absent', () => {
  eq(stages(carried(), {}), ['decided:present', 'authorized:absent', 'attempted:absent', 'completed:absent']);
  eq(stages(carried(), undefined), ['decided:present', 'authorized:absent', 'attempted:absent', 'completed:absent']);
});
test('stages: attempted but not demonstrated complete', () => {
  eq(stages(carried(), { action_item: AI, execution_attempt: ATT }), ['decided:present', 'authorized:present', 'attempted:present', 'completed:absent']);
});
test('stages: fully evidenced', () => {
  eq(stages(carried(), { action_item: AI, execution_attempt: ATT, completion_receipt: RCPT }), ['decided:present', 'authorized:present', 'attempted:present', 'completed:present']);
});
test('stages: a later stage without its prerequisite is inconsistent, never present', () => {
  eq(stages(carried(), { completion_receipt: RCPT }), ['decided:present', 'authorized:absent', 'attempted:absent', 'completed:inconsistent']);
  eq(stages(carried(), { action_item: AI, completion_receipt: RCPT }), ['decided:present', 'authorized:present', 'attempted:absent', 'completed:inconsistent']);
  eq(stages(carried(), { execution_attempt: ATT }), ['decided:present', 'authorized:absent', 'attempted:inconsistent', 'completed:absent']);
});
test('stages: authorization requires a CARRIED decision about THIS proposal', () => {
  const notCarried = ev(null, sc(5, 1, 3, 0, false));
  eq(stages(notCarried, { action_item: AI }), ['decided:present', 'authorized:inconsistent', 'attempted:absent', 'completed:absent']);
  eq(stages(ev(null, sc(7, 1, 0, 0, false)), { action_item: AI, execution_attempt: ATT, completion_receipt: RCPT }),
    ['decided:absent', 'authorized:inconsistent', 'attempted:inconsistent', 'completed:inconsistent']);
  eq(stages(ev(null, sc(5, 2, 1, 1, true)), { action_item: AI }), ['decided:absent', 'authorized:inconsistent', 'attempted:absent', 'completed:absent']);
  eq(stages(carried(), { action_item: { id: 'ai-x', proposal_id: 'other' } }), ['decided:present', 'authorized:inconsistent', 'attempted:absent', 'completed:absent']);
});
test('stages: completion receipt must match the action item and say completed', () => {
  const base = { action_item: AI, execution_attempt: ATT };
  eq(stages(carried(), Object.assign({ completion_receipt: Object.assign({}, RCPT, { item_id: 'ai-other' }) }, base))[3], 'completed:inconsistent');
  eq(stages(carried(), Object.assign({ completion_receipt: Object.assign({}, RCPT, { transition: 'started' }) }, base))[3], 'completed:inconsistent');
  eq(stages(carried(), Object.assign({}, base, { execution_attempt: { id: 'att', action_item_id: 'ai-other' } }))[2], 'attempted:inconsistent');
});

// ---------------------------------------------------------------------------
// Pure module: fixture-only GET guard
// ---------------------------------------------------------------------------
test('guard: only fixtures/decision-walkthrough/*.json paths pass', () => {
  const g = mod().isDecisionFixturePath;
  ok(g('fixtures/decision-walkthrough/context.json'), 'context.json must pass');
  ok(g('fixtures/decision-walkthrough/standing-member.json'), 'standing file must pass');
  [
    'fixtures/decision-walkthrough/../../v1/gov/me/standing', '../pilot-ui/fixtures/icn-organizer-demo/standing.json',
    '/v1/gov/me/standing', 'http://127.0.0.1:8080/v1/gov/me/standing', '//evil.example/x.json',
    'fixtures/decision-walkthrough/x.txt', 'fixtures/decision-walkthrough//x.json', 'fixtures/other/x.json',
    'fixtures/decision-walkthrough/a.json?x=1', 'fixtures/decision-walkthrough/..json', 'FIXTURES/decision-walkthrough/x.json',
    ' fixtures/decision-walkthrough/x.json', null, undefined, 42, {}
  ].forEach((p) => ok(!g(p), 'must refuse ' + JSON.stringify(p)));
});

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------
function readFixtures() {
  return fs.readdirSync(FIX).filter((f) => f.endsWith('.json')).map((f) => ({ f, text: fs.readFileSync(path.join(FIX, f), 'utf8') }));
}
test('fixtures: present, valid JSON, fictional ids, no forbidden words', () => {
  const files = readFixtures();
  ['context.json', 'personas.json', 'scenarios.json'].forEach((n) => ok(files.some((x) => x.f === n), 'missing ' + n));
  files.forEach(({ f, text }) => {
    JSON.parse(text);
    const m = text.match(FORBIDDEN); ok(!m, f + ' contains forbidden word ' + (m && m[0]));
    (text.match(/did:icn:[A-Za-z0-9._:-]+/g) || []).forEach((d) => ok(/^did:icn:example-.*-not-live$/.test(d), f + ' non-fictional DID ' + d));
  });
  const personas = JSON.parse(fs.readFileSync(path.join(FIX, 'personas.json'), 'utf8')).personas;
  eq(personas.length, 3, 'three personas');
  personas.forEach((p) => {
    ok(mod().isDecisionFixturePath(p.standing_fixture), 'persona path guarded: ' + p.standing_fixture);
    ok(fs.existsSync(path.join(MS, p.standing_fixture)), 'persona standing fixture exists: ' + p.standing_fixture);
  });
});
test('fixtures: scenario pack covers open, unresolved, decided-only, attempted-only, fully evidenced', () => {
  const ctx = JSON.parse(fs.readFileSync(path.join(FIX, 'context.json'), 'utf8'));
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8'));
  const seen = pack.scenarios.map((s) => {
    const r = mod().evaluate(ctx.rule, s, null);
    return r.outcome + '|' + mod().evidenceStages(r, s.evidence, s.proposal.id).map((x) => x.status).join(',');
  });
  ok(seen.indexOf('open|absent,absent,absent,absent') !== -1, 'an open scenario with no evidence: ' + seen);
  ok(seen.some((x) => x.indexOf('unresolved|') === 0), 'an unresolved scenario');
  ok(seen.indexOf('carried|present,absent,absent,absent') !== -1, 'decided-only');
  ok(seen.indexOf('carried|present,present,present,absent') !== -1, 'attempted-not-completed');
  ok(seen.indexOf('carried|present,present,present,present') !== -1, 'fully evidenced');
  pack.scenarios.forEach((s) => ok(!/ballot/i.test(JSON.stringify(s)), 'scenario fixtures carry aggregate counts only'));
});

// ---------------------------------------------------------------------------
// Rendered surface (node DOM harness)
// ---------------------------------------------------------------------------
async function open(opts) {
  const page = await loadShell(Object.assign({ msDir: MS, query: QUERY }, opts || {}));
  ok(page.errors.length === 0, 'script errors: ' + page.errors.join(' | '));
  return page;
}
const q = (page, sel) => page.document.querySelector(sel);
async function persona(page, id) { const b = q(page, '[data-persona-id="' + id + '"]'); ok(b, 'persona button ' + id); await page.click(b); }
async function scenario(page, id) { const b = q(page, '[data-scenario-id="' + id + '"]'); ok(b, 'scenario button ' + id); await page.click(b); }
const sectionText = (page) => page.visibleText(page.byId('decision-section'));
const voteButtons = (page) => ['yes', 'no', 'withhold'].map((v) => q(page, '[data-vote="' + v + '"]')).filter(Boolean);
const stageMap = (page) => {
  const out = {};
  page.document.querySelectorAll('[data-stage]').forEach((li) => { out[li.getAttribute('data-stage')] = li.getAttribute('data-stage-status'); });
  return out;
};

test('surface: index.html loads the pure module before shell.js', async () => {
  const page = await open();
  const i = page.scripts.indexOf('decision-walkthrough.js'), j = page.scripts.indexOf('shell.js');
  ok(i !== -1 && j !== -1 && i < j, 'script order: ' + page.scripts.join(','));
});

test('surface: context, banner, standing and rule are rendered (positive baseline)', async () => {
  const page = await open();
  const sec = page.byId('decision-section');
  ok(sec && !sec.hidden, 'decision section visible');
  const banner = page.byId('honesty-banner').textContent;
  ok(/Fixture-backed demo/.test(banner) && /nothing is live/.test(banner) && /nothing is signed/.test(banner), 'banner: ' + banner);
  const text = sectionText(page);
  ok(/Juniper Row Tool Cooperative/.test(text), 'institution named');
  ok(/cooperative/i.test(q(page, '#decision-context').textContent), 'context kind');
  ok(/more Yes than No/i.test(text) && /tie is not carried/i.test(text), 'rule written out');
  ok(/withheld/i.test(text) && /quorum/i.test(text), 'rule mentions withheld + quorum');
  eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'eligible', 'default persona is the member');
  ok(page.byId('standing-section').hidden && page.byId('cards-section').hidden, 'ordinary demo sections stay hidden');
  eq(page.violations, [], 'no innerHTML/storage violations');
});

test('surface: eligible member gets controls, votes yes, decision carries; stages ii-iv absent', async () => {
  const page = await open();
  eq(voteButtons(page).length, 3, 'yes/no/withhold controls');
  voteButtons(page).forEach((b) => eq(b.getAttribute('type'), 'button', 'vote controls are type=button'));
  ok(/You have not voted/.test(sectionText(page)), 'not-voted state stated');
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'open');
  await page.click(q(page, '[data-vote="yes"]'));
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'carried');
  const text = sectionText(page);
  ok(/Your practice vote: Yes/.test(text), 'own vote shown');
  ok(/Decided: carried/.test(text), 'carried shown');
  eq(stageMap(page), { decided: 'present', authorized: 'absent', attempted: 'absent', completed: 'absent' });
  ok(!/Completed \(receipt shown\)/.test(text), 'a decision never renders as completion');
  ok(/practice/i.test(page.byId('decision-status').textContent), 'status region announces the practice vote');
  ok(q(page, '#decision-vote-reset'), 'reset offered');
  eq(voteButtons(page).length, 0, 'no second vote while one is held');
});

test('surface: eligible member votes no -> tie -> not carried (decided, not unresolved)', async () => {
  const page = await open();
  await page.click(q(page, '[data-vote="no"]'));
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'not_carried');
  ok(/tied/i.test(q(page, '#decision-outcome').textContent), 'tie explained');
  ok(!/Unresolved/.test(q(page, '#decision-outcome').textContent), 'tie is not unresolved');
});

test('surface: withholding is visibly different from not voting and is explained by the rule', async () => {
  const page = await open();
  const before = q(page, '#decision-tally').textContent;
  ok(/Withheld: 1/.test(before) && /Not yet taken part: 1/.test(before), 'initial tally: ' + before);
  await page.click(q(page, '[data-vote="withhold"]'));
  const after = q(page, '#decision-tally').textContent;
  ok(/Withheld: 2/.test(after) && /Not yet taken part: 0/.test(after), 'tally after withhold: ' + after);
  ok(/counts? toward quorum/i.test(after) && /not toward the majority/i.test(after), 'withheld treatment stated');
  ok(/neither/i.test(after), 'not-voted treatment stated');
  const text = sectionText(page);
  ok(/You withheld your vote/.test(text) && !/You have not voted/.test(text), 'own withheld state shown');
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'carried');
  await page.click(q(page, '#decision-vote-reset'));
  ok(/You have not voted/.test(sectionText(page)), 'reset returns to not-voted');
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'open');
});

test('surface: ineligible persona is refused with a plain reason and no vote control', async () => {
  const page = await open();
  await persona(page, 'not-a-member');
  eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'ineligible');
  const st = q(page, '#decision-standing').textContent;
  ok(/not a member of Juniper Row Tool Cooperative/.test(st), 'standing text: ' + st);
  eq(voteButtons(page).length, 0, 'no vote controls');
  const refusal = q(page, '[data-refusal-reason]');
  ok(refusal, 'refusal rendered');
  eq(refusal.getAttribute('data-refusal-reason'), 'not_member');
  ok(/Action unavailable/.test(refusal.textContent) && /only members/i.test(refusal.textContent), 'refusal text: ' + refusal.textContent);
});

test('surface: a stale vote control (detached by a persona switch) cannot cast a vote for the new persona', async () => {
  // Not a normal user path (a detached button cannot be clicked by a person);
  // it exercises the eligibility re-check inside the vote handler, which is
  // the defence-in-depth behind "no control is rendered when refused".
  for (const id of ['not-a-member', 'standing-unavailable']) {
    const page = await open();
    const stale = q(page, '[data-vote="yes"]');
    ok(stale, 'eligible persona had a control');
    await persona(page, id);
    stale.click();
    await page.settle();
    const text = sectionText(page);
    ok(!/Your practice vote/.test(text), id + ': stale control cast a vote');
    eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'open', id + ': outcome unchanged');
    eq(page.byId('decision-status').textContent, '', id + ': nothing announced');
  }
});

test('surface: standing unavailable is refused, never shown as "not a member" or as eligible', async () => {
  const page = await open();
  await persona(page, 'standing-unavailable');
  eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'unavailable');
  const st = q(page, '#decision-standing').textContent;
  ok(/could not be read/.test(st), 'unavailable text: ' + st);
  ok(!/You are not a member/.test(st) && !/You are a member/.test(st), 'unavailable is neither member nor non-member');
  ok(/does not mean you are not a member/.test(st), 'explicitly not a non-membership claim');
  eq(voteButtons(page).length, 0, 'no vote controls');
  eq(q(page, '[data-refusal-reason]').getAttribute('data-refusal-reason'), 'standing_unavailable');
  ok(/could not be read/.test(q(page, '[data-refusal-reason]').textContent), 'refusal names the read failure');
});

test('surface: real read failures (network reject, 404, guard-refused path) are all "unavailable"', async () => {
  for (const mode of ['reject', '404']) {
    const page = await open({ routes: (url) => (url.pathname.endsWith('/standing-member.json') ? (mode === 'reject' ? 'reject' : { status: 404, body: 'Not Found' }) : null) });
    eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'unavailable', mode);
    eq(voteButtons(page).length, 0, mode + ': no controls');
  }
  // A hostile persona fixture pointing at a gateway route: refused by the
  // fixture-only guard BEFORE any request, and rendered as unavailable.
  const personas = JSON.parse(fs.readFileSync(path.join(FIX, 'personas.json'), 'utf8'));
  personas.personas[0].standing_fixture = 'fixtures/decision-walkthrough/../../../v1/gov/me/standing';
  const page = await open({ routes: (url) => (url.pathname.endsWith('/personas.json') ? { status: 200, body: personas } : null) });
  eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'unavailable', 'guarded path');
  ok(!page.requests.some((r) => /\/v1\//.test(r.path)), 'no request to a gateway route: ' + page.requests.map((r) => r.path).join(','));
  // Traversal paths that DO end in .json and DO resolve to real, well-formed
  // standing files: one outside the decision folder (would read as
  // "ineligible"), one back into it (would read as "eligible"). Both must be
  // refused before any request and render as unavailable.
  const trav = JSON.parse(fs.readFileSync(path.join(FIX, 'personas.json'), 'utf8'));
  trav.personas[1].standing_fixture = 'fixtures/decision-walkthrough/../../../pilot-ui/fixtures/icn-organizer-demo/standing.json';
  trav.personas[2].standing_fixture = 'fixtures/decision-walkthrough/x/../standing-member.json';
  const p2 = await open({ routes: (url) => (url.pathname.endsWith('/personas.json') ? { status: 200, body: trav } : null) });
  for (const id of ['not-a-member', 'standing-unavailable']) {
    await persona(p2, id);
    eq(q(p2, '#decision-standing').getAttribute('data-standing-state'), 'unavailable', 'traversal path for ' + id);
    eq(voteButtons(p2).length, 0, id + ': no controls via traversal');
  }
  const outside = p2.requests.filter((r) => !/^\/member-shell\/fixtures\/decision-walkthrough\/[A-Za-z0-9._-]+\.json$/.test(r.path));
  eq(outside.map((r) => r.path), [], 'requests outside the decision fixture folder');
});

test('surface: unresolved scenario renders as unresolved, not rejected; eligible member refused as closed', async () => {
  const page = await open();
  await scenario(page, 'closed-quorum-not-met');
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'unresolved');
  const out = q(page, '#decision-outcome').textContent;
  ok(/Unresolved/.test(out) && /not a rejection/i.test(out), 'unresolved text: ' + out);
  ok(!/not carried/i.test(out) && !/rejected\b/i.test(out.replace(/not a rejection/i, '')), 'never rendered as rejected');
  eq(stageMap(page), { decided: 'absent', authorized: 'absent', attempted: 'absent', completed: 'absent' });
  eq(voteButtons(page).length, 0, 'no controls after close');
  eq(q(page, '[data-refusal-reason]').getAttribute('data-refusal-reason'), 'voting_closed');
});

test('surface: decided-only / attempted-only / fully-evidenced stage labels come from fixture evidence', async () => {
  const page = await open();
  await scenario(page, 'decided-nothing-authorized');
  eq(stageMap(page), { decided: 'present', authorized: 'absent', attempted: 'absent', completed: 'absent' });
  let t = q(page, '#decision-stages').textContent;
  ok(/Decided/.test(t) && /Not authorized/.test(t) && /Not attempted/.test(t) && /Not completed/.test(t), 'decided-only labels: ' + t);
  ok(!q(page, '#decision-receipt'), 'no receipt for decided-only');

  await scenario(page, 'attempted-not-completed');
  eq(stageMap(page), { decided: 'present', authorized: 'present', attempted: 'present', completed: 'absent' });
  t = q(page, '#decision-stages').textContent;
  ok(/Authorized/.test(t) && /Attempted/.test(t) && /Not completed/.test(t) && !/Completed \(receipt shown\)/.test(t), 'attempted-only labels: ' + t);
  ok(!q(page, '#decision-receipt'), 'no receipt for attempted-only');

  await scenario(page, 'fully-evidenced');
  eq(stageMap(page), { decided: 'present', authorized: 'present', attempted: 'present', completed: 'present' });
  t = q(page, '#decision-stages').textContent;
  ok(/Completed \(receipt shown\)/.test(t), 'completed label: ' + t);
  const rc = q(page, '#decision-receipt');
  ok(rc, 'receipt rendered');
  ok(/Action completed/.test(rc.textContent) && /not signed/i.test(rc.textContent), 'receipt plain summary + illustrative caption');
  // Each stage carries its own provenance line.
  page.document.querySelectorAll('[data-stage]').forEach((li) => ok(li.querySelector('.provenance'), 'provenance line on ' + li.getAttribute('data-stage')));
  ok(/computed on this page/i.test(q(page, '[data-stage="decided"] .provenance').textContent), 'decided provenance is the computation');
  ok(/fixture/i.test(q(page, '[data-stage="completed"] .provenance').textContent), 'completion provenance is the fixture');
});

test('surface: evidence attached to a non-carried or open decision is never shown as authorized/completed', async () => {
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8'));
  const full = pack.scenarios.filter((s) => s.id === 'fully-evidenced')[0];
  pack.scenarios.forEach((s) => { if (s.id === 'open-your-vote-counts' || s.id === 'closed-quorum-not-met') { s.evidence = full.evidence; } });
  const page = await open({ routes: (url) => (url.pathname.endsWith('/scenarios.json') ? { status: 200, body: pack } : null) });
  for (const id of ['open-your-vote-counts', 'closed-quorum-not-met']) {
    await scenario(page, id);
    const m = stageMap(page);
    eq([m.authorized, m.attempted, m.completed], ['inconsistent', 'inconsistent', 'inconsistent'], id);
    const t = q(page, '#decision-stages').textContent;
    ok(!/Completed \(receipt shown\)/.test(t) && !/Authorized —/.test(t), id + ' labels: ' + t);
    ok(!q(page, '#decision-receipt'), id + ': no receipt rendered');
  }
});

test('surface: individual ballots and technical ids stay out of the default view', async () => {
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8'));
  pack.scenarios.forEach((s) => { s.ballots = [{ voter_label: 'CANARY-VOTER-LABEL', voter_did: 'did:icn:example-canary-not-live', vote: 'no' }]; });
  const page = await open({ routes: (url) => (url.pathname.endsWith('/scenarios.json') ? { status: 200, body: pack } : null) });
  const scen = page.document.querySelectorAll('[data-scenario-id]').map((b) => b.getAttribute('data-scenario-id'));
  ok(scen.length >= 5, 'scenarios listed');
  for (const id of scen) {
    await scenario(page, id);
    const all = page.allText(page.byId('decision-section'));
    ok(!/CANARY/.test(all) && !/example-canary/.test(all), id + ': ballot canary leaked');
    const vis = sectionText(page);
    ok(!/did:icn:/.test(vis), id + ': DID in default view');
    ok(!/\b(prop|ai|attempt)-example-/.test(vis), id + ': technical id in default view');
    ok(/Show technical detail/.test(vis), id + ': technical detail disclosure offered');
  }
  // The ids DO exist under the disclosure (positive control for the check above).
  await scenario(page, 'fully-evidenced');
  ok(/did:icn:example-/.test(page.allText(page.byId('decision-section'))), 'ids are available under disclosures');
});

test('surface: no request except GETs of its own fixture files, across every persona, scenario and vote', async () => {
  const page = await open();
  const personas = page.document.querySelectorAll('[data-persona-id]').map((b) => b.getAttribute('data-persona-id'));
  const scen = page.document.querySelectorAll('[data-scenario-id]').map((b) => b.getAttribute('data-scenario-id'));
  eq(personas.length, 3, 'three personas');
  let votes = 0;
  for (const p of personas) {
    await persona(page, p);
    for (const s of scen) {
      await scenario(page, s);
      for (const v of ['yes', 'no', 'withhold']) {
        const b = q(page, '[data-vote="' + v + '"]');
        if (b) { await page.click(b); votes++; await page.click(q(page, '#decision-vote-reset')); }
      }
    }
  }
  ok(votes >= 3, 'votes were actually exercised (' + votes + ')');
  const bad = page.requests.filter((r) => r.method !== 'GET' || r.kind !== 'fetch' || !/^\/member-shell\/fixtures\/decision-walkthrough\/[A-Za-z0-9._-]+\.json$/.test(r.path));
  eq(bad, [], 'non-fixture or non-GET requests');
  const paths = new Set(page.requests.map((r) => r.path));
  ['context', 'personas', 'scenarios', 'standing-member', 'standing-nonmember', 'standing-unavailable'].forEach((n) =>
    ok(paths.has('/member-shell/fixtures/decision-walkthrough/' + n + '.json'), 'expected GET of ' + n + '.json (spy installed)'));
  eq(page.violations, [], 'no violations');
});

test('surface: no forbidden words in any rendered state (and text is non-empty)', async () => {
  const page = await open();
  const personas = page.document.querySelectorAll('[data-persona-id]').map((b) => b.getAttribute('data-persona-id'));
  const scen = page.document.querySelectorAll('[data-scenario-id]').map((b) => b.getAttribute('data-scenario-id'));
  let checked = 0;
  const check = (label) => {
    const all = page.allText(page.document.body);
    ok(all.length > 500 && /Follow a decision/.test(all), label + ': rendered text present');
    const m = all.match(FORBIDDEN); ok(!m, label + ': forbidden word "' + (m && m[0]) + '"');
    ok(!/\bdecision\.[a-z][A-Za-z.]+\b/.test(page.allText(page.byId('decision-section'))), label + ': raw i18n key rendered');
    checked++;
  };
  for (const p of personas) {
    await persona(page, p);
    for (const s of scen) {
      await scenario(page, s); check(p + '/' + s);
      const b = q(page, '[data-vote="withhold"]');
      if (b) { await page.click(b); check(p + '/' + s + '/withhold'); await page.click(q(page, '#decision-vote-reset')); }
    }
  }
  ok(checked >= 15, 'states checked: ' + checked);
});

test('surface: hostile fixture strings are escaped, never parsed as markup', async () => {
  const HOSTILE = '<img src=x onerror="alert(1)"><script>alert(2)</script>&amp;';
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8'));
  pack.scenarios.forEach((s) => { s.label = HOSTILE; s.description = HOSTILE; s.proposal.title = HOSTILE; s.proposal.summary = HOSTILE; if (s.evidence && s.evidence.action_item) { s.evidence.action_item.summary = HOSTILE; s.evidence.action_item.assignee_label = HOSTILE; } if (s.evidence && s.evidence.execution_attempt) { s.evidence.execution_attempt.summary = HOSTILE; } });
  const ctx = JSON.parse(fs.readFileSync(path.join(FIX, 'context.json'), 'utf8'));
  ctx.institution.name = HOSTILE;
  const personas = JSON.parse(fs.readFileSync(path.join(FIX, 'personas.json'), 'utf8'));
  personas.personas.forEach((p) => { p.label = HOSTILE; p.description = HOSTILE; });
  const page = await open({ routes: (url) => {
    if (url.pathname.endsWith('/scenarios.json')) { return { status: 200, body: pack }; }
    if (url.pathname.endsWith('/context.json')) { return { status: 200, body: ctx }; }
    if (url.pathname.endsWith('/personas.json')) { return { status: 200, body: personas }; }
    return null;
  } });
  await scenario(page, 'fully-evidenced');
  const sec = page.byId('decision-section');
  eq(sec.querySelectorAll('img').length + sec.querySelectorAll('script').length, 0, 'no injected elements');
  const html = page.serialize(sec);
  ok(html.indexOf('&lt;img src=x onerror="alert(1)"&gt;&lt;script&gt;') !== -1, 'hostile text serialized escaped');
  ok(sec.textContent.indexOf(HOSTILE) !== -1, 'hostile text shown literally');
  eq(page.violations, [], 'no innerHTML writes');
});

test('surface: fixture load failure degrades honestly (no controls, no outcome)', async () => {
  const page = await open({ routes: (url) => (url.pathname.endsWith('/scenarios.json') ? { status: 404, body: 'Not Found' } : null) });
  eq(voteButtons(page).length, 0, 'no controls');
  ok(!q(page, '#decision-outcome'), 'no outcome rendered');
  ok(/could not be loaded/i.test(sectionText(page)), 'failure stated: ' + sectionText(page));
  ok(/Sync delayed \/ degraded/.test(page.byId('sync-chip').textContent), 'closed-vocabulary degraded chip');
});

test('surface: pseudo-locale flips the new chrome strings (i18n coverage)', async () => {
  const page = await open({ query: QUERY + '&lang=qps-ploc' });
  const h = page.byId('decision-h').textContent;
  ok(/^⟦.*⟧$/.test(h), 'heading wrapped: ' + h);
  const stillEnglish = ['Your standing here', 'The decision rule', 'From decision to completed work', 'Show technical detail'].filter((s) => page.allText(page.byId('decision-section')).indexOf(s) !== -1);
  eq(stillEnglish, [], 'unextracted strings');
});

test('regression: default demo and live routes do not show or fetch the decision surface', async () => {
  for (const qs of ['?mode=demo', '?mode=demo&set=community', '?mode=live', '?mode=live&surface=decision', '?mode=live&surface=organizer']) {
    const page = await open({ query: qs });
    ok(page.byId('decision-section') ? page.byId('decision-section').hidden : true, qs + ': decision section hidden');
    ok(!page.requests.some((r) => /decision-walkthrough/.test(r.path)), qs + ': no decision fixture requests');
  }
  const demo = await open({ query: '?mode=demo' });
  ok(!demo.byId('standing-section').hidden && !demo.byId('cards-section').hidden, 'default demo still renders standing + cards');
});

// ---------------------------------------------------------------------------
// r2 (S47 corrective): accessible announcement of standing / refusal changes
// ---------------------------------------------------------------------------
// Two persistent live regions, present in the static page (not rebuilt by
// re-renders): a polite one for expected, rule-based states (eligible, not a
// member, voting closed) and an assertive one for failure states (standing
// could not be read, inconsistent fixture). Both stay EMPTY on first render;
// they are populated only after a user-initiated persona / scenario change has
// been rendered. #decision-status stays reserved for practice-vote messages.
const GLYPHS = /[✓✗⚠○◔●]/;
const politeText = (page) => page.byId('decision-announce').textContent;
const alertText = (page) => page.byId('decision-alert').textContent;

test('announce: polite + assertive live regions exist in the static page and are silent on first render', async () => {
  const html = fs.readFileSync(path.join(MS, 'index.html'), 'utf8');
  ok(/<p id="decision-announce"[^>]*role="status"[^>]*aria-live="polite"[^>]*aria-atomic="true"/.test(html), 'polite region in static index.html');
  ok(/<p id="decision-alert"[^>]*role="alert"[^>]*aria-live="assertive"[^>]*aria-atomic="true"/.test(html), 'assertive region in static index.html');
  const page = await open();
  const pol = page.byId('decision-announce'), al = page.byId('decision-alert');
  ok(pol && al, 'both regions present');
  ok(pol.parentNode === page.byId('decision-section') && al.parentNode === page.byId('decision-section'), 'regions live outside the re-rendered body');
  eq([pol.textContent, al.textContent, page.byId('decision-status').textContent], ['', '', ''], 'no first-render announcement');
});

test('announce: switching to the non-member announces standing and the refusal in words (polite)', async () => {
  const page = await open();
  const pol = page.byId('decision-announce');
  await persona(page, 'not-a-member');
  ok(page.byId('decision-announce') === pol, 'same live-region node after re-render');
  const a = politeText(page);
  ok(/Blake/.test(a), 'names the person: ' + a);
  ok(/not a member of Juniper Row Tool Cooperative/.test(a), 'standing in words: ' + a);
  ok(/Action unavailable/.test(a) && /only members/i.test(a), 'refusal in words: ' + a);
  ok(!GLYPHS.test(a), 'no glyphs in the announcement: ' + a);
  eq(alertText(page), '', 'assertive region not used for an expected rule-based refusal');
  eq(page.byId('decision-status').textContent, '', 'vote status region untouched');
});

test('announce: switching to standing-unavailable announces assertively, never as "not a member"', async () => {
  const page = await open();
  await persona(page, 'not-a-member');
  await persona(page, 'standing-unavailable');
  const a = alertText(page);
  ok(/Casey/.test(a) && /could not be read/.test(a), 'unavailable in words: ' + a);
  ok(/does not mean you are not a member/.test(a), 'explicitly not a non-membership claim: ' + a);
  ok(!/You are not a member/.test(a) && !GLYPHS.test(a), 'no non-member claim, no glyphs: ' + a);
  eq(politeText(page), '', 'the earlier polite announcement is cleared, not left stale');
});

test('announce: switching back to the member announces eligibility and that a practice vote is offered', async () => {
  const page = await open();
  await persona(page, 'standing-unavailable');
  await persona(page, 'member');
  const a = politeText(page);
  ok(/Avery/.test(a) && /You are a member of Juniper Row Tool Cooperative/.test(a), 'eligible in words: ' + a);
  ok(/practice vote/i.test(a), 'vote availability stated: ' + a);
  eq(alertText(page), '', 'assertive region cleared');
});

test('announce: a scenario switch announces the closed-voting refusal; a superseded standing read announces nothing', async () => {
  const page = await open();
  await scenario(page, 'closed-quorum-not-met');
  const a = politeText(page);
  ok(/Set quiet hours for power tools|too few members/.test(a), 'names the situation: ' + a);
  ok(/Action unavailable/.test(a) && /closed/i.test(a), 'closed refusal in words: ' + a);
  ok(!GLYPHS.test(a), 'no glyphs: ' + a);
  // Two switches inside one task: only the LATEST persona's read may announce.
  q(page, '[data-persona-id="standing-unavailable"]').click();
  q(page, '[data-persona-id="not-a-member"]').click();
  await page.settle();
  ok(/Blake/.test(politeText(page)) && !/Casey/.test(politeText(page) + alertText(page)), 'stale read did not announce: ' + politeText(page) + ' | ' + alertText(page));
  eq(alertText(page), '', 'superseded unavailable read left the assertive region empty');
});

test('announce: a person switch clears both regions at once, so nothing stale is live while the new standing is read', async () => {
  const page = await open();
  await persona(page, 'standing-unavailable');
  ok(alertText(page) !== '', 'precondition: an assertive announcement is present');
  q(page, '[data-persona-id="not-a-member"]').click();   // no settle: the standing read is still in flight
  eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'loading', 'read in flight');
  eq([politeText(page), alertText(page)], ['', ''], 'regions cleared at the switch');
  await page.settle();
  ok(/Blake/.test(politeText(page)), 'then the new state is announced');
});

test('announce: an inconsistent-fixture situation is announced assertively, and moving to a valid one clears it', async () => {
  const page = await open(withScenarios((list) => { list.filter((x) => x.id === 'decided-nothing-authorized')[0].voting_status = 'open'; }));
  await scenario(page, 'decided-nothing-authorized');
  const a = alertText(page);
  ok(/inconsistent/i.test(a) && /Action unavailable/.test(a) && !GLYPHS.test(a), 'invalid fixture in words: ' + a);
  eq(politeText(page), '', 'not in the polite region');
  await scenario(page, 'closed-quorum-not-met');
  eq(alertText(page), '', 'stale assertive announcement cleared');
  ok(/closed/i.test(politeText(page)), 'new state announced politely: ' + politeText(page));
});

test('announce: a superseded standing read that resolves LATE neither renders nor announces', async () => {
  // The unavailable persona's read is made to fail fast (network reject), so
  // it settles BEFORE the earlier, slower member read: the stale read must be
  // dropped, not rendered over the newer selection.
  const page = await open({ routes: (url) => (url.pathname.endsWith('/standing-unavailable.json') ? 'reject' : null) });
  q(page, '[data-persona-id="not-a-member"]').click();
  q(page, '[data-persona-id="standing-unavailable"]').click();
  await page.settle();
  eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'unavailable', 'the latest selection owns the view');
  ok(/Casey/.test(alertText(page)) && !/Blake/.test(politeText(page) + alertText(page)), 'stale read announced: ' + politeText(page) + ' | ' + alertText(page));
});

// ---------------------------------------------------------------------------
// r2: one deadline / closure rule; fixture closure validation
// ---------------------------------------------------------------------------
test('closure: one rule for open / closed at deadline / closed early', () => {
  const c = (s, v) => mod().closure(ev(null, s, v), s);
  const open = sc(5, 2, 1, 1, true);
  eq([c(open).state, c(open).closedAt], ['open', null]);
  const dl = sc(5, 2, 1, 1, false);
  eq([c(dl).state, c(dl).closedAt], ['closed_deadline', DEADLINE]);
  ok(c(dl).closedAt <= dl.as_of, 'a deadline closure date is never after the fixture clock');
  const early = sc(4, 2, 1, 1, true);   // others already fill the eligible count
  eq([c(early).state, c(early).closedAt, c(early).deadlinePassed], ['closed_early', null, false]);
  eq(c(open, 'yes').state, 'closed_early', 'the last eligible vote closes early');
  eq(c(sc(3, 2, 1, 1, false)).state, 'invalid');
});

test('closure: a scenario declared closed while its deadline is after as_of (and not everyone took part) is an invalid fixture', () => {
  const bad = Object.assign(sc(5, 2, 1, 0, true), { voting_status: 'closed' });
  const r = ev(null, bad);
  eq([r.valid, r.outcome, r.reason], [false, 'invalid', 'closed_before_deadline']);
  eq(mod().canVote({ state: 'eligible' }, r), { allowed: false, reason: 'invalid_fixture' });
  const openLate = Object.assign(sc(5, 2, 1, 0, false), { voting_status: 'open' });
  eq(ev(null, openLate).reason, 'open_after_close');
  eq(ev(null, Object.assign(sc(5, 2, 1, 0, true), { voting_status: 'maybe' })).reason, 'invalid_voting_status');
  // Consistent declarations stay valid: open, closed at deadline, closed early.
  eq(ev(null, Object.assign(sc(5, 2, 1, 0, true), { voting_status: 'open' })).outcome, 'open');
  eq(ev(null, Object.assign(sc(5, 2, 1, 0, false), { voting_status: 'closed' })).valid, true);
  eq(ev(null, Object.assign(sc(4, 2, 1, 1, true), { voting_status: 'closed' })).closedBy, 'all_participated');
  // The declaration is about the OTHERS' tally: the viewer's last vote closing it early is fine.
  eq(ev(null, Object.assign(sc(5, 2, 1, 1, true), { voting_status: 'open' }), 'yes').closedBy, 'all_participated');
});

test('fixtures: every committed scenario declares voting_status consistent with its own clock', () => {
  const ctx = JSON.parse(fs.readFileSync(path.join(FIX, 'context.json'), 'utf8'));
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8'));
  pack.scenarios.forEach((s) => {
    ok(s.voting_status === 'open' || s.voting_status === 'closed', s.id + ' declares voting_status');
    const r = mod().evaluate(ctx.rule, s, null);
    ok(r.valid, s.id + ' valid: ' + r.reason);
    eq(r.voting, s.voting_status, s.id + ' declared vs computed');
  });
});

function withScenarios(mutate) {
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8'));
  mutate(pack.scenarios);
  return { routes: (url) => (url.pathname.endsWith('/scenarios.json') ? { status: 200, body: pack } : null) };
}
const closedAtNodes = (page) => page.byId('decision-section').querySelectorAll('[data-closed-at]');

test('surface: voting closed early never shows the future deadline as a closing date (C1-F2)', async () => {
  const page = await open(withScenarios((list) => {
    const s = list.filter((x) => x.id === 'open-your-vote-counts')[0];
    s.tally_from_others = { yes: 2, no: 2, withheld: 1 };   // others already == eligible, deadline in the future
    s.voting_status = 'closed';
  }));
  ok(q(page, '#decision-proposal').getAttribute('data-closure') === 'closed_early', 'closure state attribute');
  const refusal = q(page, '[data-refusal-reason]');
  eq(refusal.getAttribute('data-refusal-reason'), 'voting_closed');
  ok(/early/i.test(refusal.textContent) && /every eligible member/i.test(refusal.textContent), 'early-closure reason stated: ' + refusal.textContent);
  ok(!/closed \(/.test(refusal.textContent), 'no "closed (<date>)" claim: ' + refusal.textContent);
  eq(closedAtNodes(page).length, 0, 'no closing date rendered for an early closure');
  ok(/closed early/i.test(q(page, '#decision-proposal').textContent) && /before its deadline/i.test(q(page, '#decision-proposal').textContent), 'deadline line uses the early rule');
});

test('surface: every rendered closing date is at or before the fixture clock, in every scenario and after the last vote', async () => {
  const page = await open();
  const scen = page.document.querySelectorAll('[data-scenario-id]').map((b) => b.getAttribute('data-scenario-id'));
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8')).scenarios;
  let dated = 0;
  for (const id of scen) {
    await scenario(page, id);
    const s = pack.filter((x) => x.id === id)[0];
    const state = q(page, '#decision-proposal').getAttribute('data-closure');
    ok(['open', 'closed_deadline', 'closed_early'].indexOf(state) !== -1, id + ' closure state ' + state);
    closedAtNodes(page).forEach((n) => { dated++; ok(Number(n.getAttribute('data-closed-at')) <= s.as_of, id + ': closing date after the fixture clock'); });
    if (state === 'closed_deadline') { ok(closedAtNodes(page).length >= 1, id + ': deadline closure names its date'); }
    const dlNode = q(page, '#decision-proposal [data-deadline]');
    ok(dlNode && Number(dlNode.getAttribute('data-deadline')) === s.deadline, id + ': deadline carried consistently');
  }
  ok(dated >= 4, 'closed-at-deadline dates were checked (' + dated + ')');
  await scenario(page, 'open-your-vote-counts');
  await page.click(q(page, '[data-vote="yes"]'));
  eq(q(page, '#decision-proposal').getAttribute('data-closure'), 'closed_early', 'the last vote closes early');
  eq(closedAtNodes(page).length, 0, 'no future closing date after the last vote');
  ok(/closed early/i.test(q(page, '#decision-proposal').textContent), 'early closure stated');
});

test('surface: a scenario declared closed with its deadline after the fixture clock renders an explicit invalid-fixture state', async () => {
  const page = await open(withScenarios((list) => {
    const s = list.filter((x) => x.id === 'open-your-vote-counts')[0];
    s.voting_status = 'closed';
  }));
  const inv = q(page, '[data-invalid-reason]');
  ok(inv, 'invalid-fixture state rendered');
  eq(inv.getAttribute('data-invalid-reason'), 'closed_before_deadline');
  ok(/inconsistent/i.test(inv.textContent) && /deadline/i.test(inv.textContent) && /fixture clock/i.test(inv.textContent), 'explains the inconsistency: ' + inv.textContent);
  eq(voteButtons(page).length, 0, 'no vote controls');
  eq(q(page, '[data-refusal-reason]').getAttribute('data-refusal-reason'), 'invalid_fixture');
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'invalid');
  eq(closedAtNodes(page).length, 0, 'no closing date claimed');
  ok(!/Voting closed/.test(sectionText(page)), 'never presented as closed');
});

// ---------------------------------------------------------------------------
// r2: the rule is THIS fictional fixture's rule; fixtures are not live activity
// ---------------------------------------------------------------------------
test('rule semantics: tie, withheld, quorum fraction and early closure are stated as properties of this fictional, fixture-defined rule', async () => {
  const page = await open();
  const p = q(page, '#decision-proposal');
  const intro = q(page, '#decision-rule-scope');
  ok(intro, 'rule scope statement rendered');
  const s = intro.textContent;
  ok(/fictional/i.test(s) && /fixture/i.test(s), 'fictional + fixture-defined: ' + s);
  ok(/not (a )?general governance rules?/i.test(s), 'not universal: ' + s);
  ['tie', 'withheld', 'quorum', 'clos'].forEach((w) => ok(new RegExp(w, 'i').test(s), 'scope names ' + w + ': ' + s));
  const items = p.querySelectorAll('li').map((li) => li.textContent);
  ['tie is not carried', 'Withheld votes', 'Quorum', 'Voting closes'].forEach((needle) => {
    const li = items.filter((x) => x.indexOf(needle) !== -1)[0];
    ok(li && /this fictional rule/i.test(li), 'rule line marked as this fictional rule: ' + needle + ' -> ' + li);
  });
  // Outcomes computed by the rule say so too.
  for (const id of ['closed-quorum-not-met', 'decided-nothing-authorized']) {
    await scenario(page, id);
    ok(/this fictional co-op's fixture-defined rule/i.test(q(page, '#decision-outcome').textContent), id + ': outcome names the fictional rule');
  }
  await scenario(page, 'open-your-vote-counts');
  await page.click(q(page, '[data-vote="no"]'));
  ok(/under this fictional rule a tie is not carried/i.test(q(page, '#decision-outcome').textContent), 'tie outcome names the fictional rule');
});

test('fixture notice: identities, votes and the completion receipt are said to be fixtures, not live institutional activity', async () => {
  const page = await open();
  const ctxText = page.visibleText(q(page, '#decision-context'));
  ok(/fixtures?/i.test(ctxText) && /not live institutional activity/i.test(ctxText), 'context notice: ' + ctxText);
  ['people', 'identities', 'votes', 'completion receipt'].forEach((w) => ok(new RegExp(w, 'i').test(ctxText), 'notice names ' + w));
  ok(/fixture totals?, not live votes/i.test(page.visibleText(q(page, '#decision-tally'))), 'tally says fixture totals');
  await scenario(page, 'fully-evidenced');
  const rc = page.visibleText(q(page, '#decision-receipt'));
  ok(/fixture/i.test(rc) && /not (a record of )?live institutional activity/i.test(rc), 'receipt notice in the default view: ' + rc);
});

// ---------------------------------------------------------------------------
// r3 (S47): close the delta-review C1 conditions
// ---------------------------------------------------------------------------
// (a) Every string that states a rule outcome or a closure carries the
// fictional-rule label itself. Structural, two ways: over the whole decision.*
// catalog (so a NEW unlabelled outcome/closure string fails by default), and
// over every rendered state plus both live regions (spoken without their
// surroundings, so the label cannot be borrowed from a nearby block).
const RULE_STATEMENT = /\b(clos(e|es|ed|ing|ure)|carried|unresolved|quorum|tie|tied|majority)\b/i;
const RULE_LABEL = /this fictional (co-op's )?(fixture-defined )?rule/i;
// Not rule statements, each with its reason. Kept deliberately short.
const RULE_LABEL_EXEMPT = {
  'decision.outcomeWord.carried': 'a one-word fragment interpolated into decision.stage.decided.present, which carries the label',
  'decision.outcomeWord.notCarried': 'a one-word fragment interpolated into decision.stage.decided.present, which carries the label',
  'decision.stage.authorized.means': 'explains the evidence-stage model (authorization), not a voting-rule outcome'
};
const RULE_LABEL_EXEMPT_PREFIX = { 'decision.invalid.': 'reports what an inconsistent fixture claims; no rule outcome is shown in that state' };

test('label (a): every catalog string that states a rule outcome or closure carries the fictional-rule label', async () => {
  const page = await open();
  const en = page.window.ICNI18n.MESSAGES.en;
  const keys = Object.keys(en).filter((k) => k.indexOf('decision.') === 0);
  ok(keys.length > 50, 'decision catalog found');
  const unlabelled = keys.filter((k) => RULE_STATEMENT.test(en[k]) && !RULE_LABEL.test(en[k]) &&
    !RULE_LABEL_EXEMPT[k] && !Object.keys(RULE_LABEL_EXEMPT_PREFIX).some((p) => k.indexOf(p) === 0));
  eq(unlabelled, [], 'unlabelled rule-outcome/closure strings');
  // Exemptions must stay real catalog keys (a stale exemption hides nothing).
  Object.keys(RULE_LABEL_EXEMPT).forEach((k) => ok(typeof en[k] === 'string', 'exempt key exists: ' + k));
  // The three early-closure strings the review named are covered by the predicate.
  ['decision.voting.closedAll', 'decision.time.closedEarly', 'decision.refusal.votingClosedEarly'].forEach((k) => ok(RULE_STATEMENT.test(en[k]), k + ' is a closure statement'));
});

// Text the page renders verbatim from fixtures (titles, labels, descriptions):
// fixture data, not the page's rule statements.
function fixtureStrings() {
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8'));
  const out = new Set();
  pack.scenarios.forEach((s) => { [s.label, s.description, s.proposal && s.proposal.title, s.proposal && s.proposal.summary].forEach((x) => { if (x) { out.add(String(x).trim()); } }); });
  return out;
}
function leafTexts(page) {
  // Visible leaf blocks only: <details> (technical ids / raw enum codes) is skipped.
  const out = [];
  page.byId('decision-body').querySelectorAll('p, li, h3, h4').forEach((n) => {
    for (let a = n; a; a = a.parentNode) { if (a.localName === 'details') { return; } }
    if (n.querySelectorAll('p, li').length) { return; }
    if (n.hasAttribute && n.hasAttribute('data-invalid-reason')) { return; }
    out.push(n.textContent.replace(/\s+/g, ' ').trim());
  });
  return out;
}
const unquote = (s) => s.replace(/“[^”]*”/g, '“…”');

test('label (a): in every rendered state and in both live regions, a rule outcome or closure is stated with the label', async () => {
  const fx = fixtureStrings();
  const page = await open();
  const en = page.window.ICNI18n.MESSAGES.en;
  Object.keys(RULE_LABEL_EXEMPT).forEach((k) => fx.add(en[k]));   // exempt catalog strings, rendered verbatim
  const personas = page.document.querySelectorAll('[data-persona-id]').map((b) => b.getAttribute('data-persona-id'));
  const scens = page.document.querySelectorAll('[data-scenario-id]').map((b) => b.getAttribute('data-scenario-id'));
  const bad = [];
  let statements = 0, spoken = 0;
  const check = (where) => {
    leafTexts(page).forEach((txt) => {
      if (fx.has(txt) || !RULE_STATEMENT.test(txt)) { return; }
      statements++;
      if (!RULE_LABEL.test(txt)) { bad.push(where + ': ' + txt); }
    });
    [politeText(page), alertText(page)].forEach((a) => {
      const s = unquote(a);   // the quoted situation name is fixture text
      if (!s || !RULE_STATEMENT.test(s)) { return; }
      spoken++;
      if (!RULE_LABEL.test(s)) { bad.push(where + ' [announced]: ' + a); }
    });
  };
  for (const p of personas) {
    await persona(page, p);
    for (const s of scens) {
      await scenario(page, s);
      check(p + '/' + s);
      if (voteButtons(page).length) {
        for (const v of ['yes', 'no', 'withhold']) {
          await page.click(q(page, '[data-vote="' + v + '"]'));
          check(p + '/' + s + '/' + v);
          await page.click(q(page, '#decision-vote-reset'));
        }
      }
    }
  }
  ok(statements >= 20 && spoken >= 3, 'statements were actually checked (' + statements + ' rendered, ' + spoken + ' spoken)');
  eq(bad.slice(0, 8), [], 'unlabelled rule statements (' + bad.length + ')');
});

// (b) voting_status is REQUIRED by the page: a scenario that does not declare
// it renders an explicit "status unknown" refusal state, never open/closed.
function sansStatus(id, futureDeadline) {
  return withScenarios((list) => {
    const s = list.filter((x) => x.id === id)[0];
    delete s.voting_status;
    if (futureDeadline) { s.deadline = s.as_of + 86400; }
  });
}

test('status (b): the page-level evaluator refuses a scenario without voting_status; null stays an invalid declaration', () => {
  const m = mod();
  ok(typeof m.evaluateScenario === 'function', 'evaluateScenario exported');
  const r = m.evaluateScenario(RULE, sc(5, 2, 1, 1, true), null);
  eq([r.valid, r.outcome, r.reason, r.voting], [false, 'invalid', 'voting_status_missing', 'closed']);
  eq(m.canVote({ state: 'eligible' }, r), { allowed: false, reason: 'voting_status_unknown' });
  eq(m.closure(r, sc(5, 2, 1, 1, true)).state, 'invalid', 'never open or closed');
  // Standing refusals keep their precedence over an unknown status.
  eq(m.canVote({ state: 'ineligible' }, r).reason, 'not_member');
  eq(m.canVote({ state: 'unavailable' }, r).reason, 'standing_unavailable');
  // A declared status still goes through the full rule.
  eq(m.evaluateScenario(RULE, Object.assign(sc(5, 2, 1, 1, true), { voting_status: 'open' }), 'yes').outcome, 'carried');
  eq(m.evaluateScenario(RULE, Object.assign(sc(5, 2, 1, 0, true), { voting_status: 'closed' }), null).reason, 'closed_before_deadline');
  // null is a present-but-invalid declaration (RM5 lock), in both evaluators.
  eq(ev(null, Object.assign(sc(5, 2, 1, 1, true), { voting_status: null })).reason, 'invalid_voting_status');
  eq(m.evaluateScenario(RULE, Object.assign(sc(5, 2, 1, 1, true), { voting_status: null }), null).reason, 'invalid_voting_status');
  eq(m.evaluateScenario(RULE, null, null).valid, false);
});

test('status (b): a "Closed" scenario missing voting_status (future deadline) renders "status unknown", offers no action', async () => {
  const page = await open(sansStatus('closed-quorum-not-met', true));
  await scenario(page, 'closed-quorum-not-met');
  const p = q(page, '#decision-proposal');
  eq(p.getAttribute('data-closure'), 'invalid', 'never rendered as open');
  const inv = q(page, '[data-invalid-reason]');
  ok(inv && inv.getAttribute('data-invalid-reason') === 'voting_status_missing', 'explicit invalid reason');
  ok(/voting status is unknown/i.test(inv.textContent), 'status-unknown wording: ' + inv.textContent);
  eq(voteButtons(page).length, 0, 'no vote controls');
  eq(q(page, '[data-refusal-reason]').getAttribute('data-refusal-reason'), 'voting_status_unknown');
  ok(/voting status is unknown/i.test(q(page, '[data-refusal-reason]').textContent), 'refusal says status unknown');
  eq(q(page, '#decision-outcome').getAttribute('data-outcome'), 'invalid');
  ok(!/Voting is open|Tally so far|Final tally/.test(sectionText(page)), 'no open state and no tally');
  const a = alertText(page);
  ok(/voting status is unknown/i.test(a) && !GLYPHS.test(a), 'announced assertively in words: ' + a);
  eq(politeText(page), '', 'not in the polite region');
});

test('status (b): the open scenario without voting_status is also "status unknown", and a stale vote control cannot vote on it', async () => {
  const page = await open(sansStatus('open-your-vote-counts', false));
  eq(q(page, '#decision-proposal').getAttribute('data-closure'), 'invalid', 'boot render: not open');
  eq(voteButtons(page).length, 0, 'no controls on first render');
  // closed-quorum-not-met with a future deadline: by the tally alone it would be OPEN.
  const p2 = await open(sansStatus('closed-quorum-not-met', true));
  const stale = q(p2, '[data-vote="yes"]');
  ok(stale, 'open scenario offers controls');
  await scenario(p2, 'closed-quorum-not-met');
  stale.click();
  await p2.settle();
  eq(p2.byId('decision-status').textContent, '', 'stale control recorded nothing');
  ok(!/Your practice vote/.test(sectionText(p2)), 'no practice vote shown');
  eq(q(p2, '#decision-outcome').getAttribute('data-outcome'), 'invalid');
});

// (c) Discriminating lock for the old future-date bug (C1-F2 / reviewer RM12):
// no sentence that says voting CLOSED, anywhere on the page or in either live
// region, names a time after the fixture clock. Locale-independent: every
// candidate time from the scenario is formatted exactly as the page formats it
// (toLocaleString in this same process, same ICU locale, TZ pinned by the
// harness) and searched for in each "closed" sentence.
function scenarioStamps(s) {
  const ev = (s && s.evidence) || {};
  return [s.deadline, s.as_of,
    ev.action_item && ev.action_item.created_at,
    ev.execution_attempt && ev.execution_attempt.started_at,
    ev.completion_receipt && ev.completion_receipt.completed_at].filter((x) => typeof x === 'number');
}
function closedSentenceDates(text, stamps) {
  const out = [];
  String(text).split(/(?<=\.)\s+/).forEach((sent) => {
    if (!/\bclosed\b/i.test(sent)) { return; }
    stamps.forEach((sec) => { if (sent.indexOf(new Date(sec * 1000).toLocaleString()) !== -1) { out.push({ sent, sec }); } });
  });
  return out;
}

test('date (c): the formatter used by the page yields date strings this lock can read', async () => {
  const page = await open();
  await scenario(page, 'closed-quorum-not-met');
  const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8')).scenarios;
  const s = pack.filter((x) => x.id === 'closed-quorum-not-met')[0];
  const found = closedSentenceDates(leafTexts(page).join(' '), scenarioStamps(s));
  ok(found.length >= 1, 'a deadline closure names its date in a "closed" sentence');
  ok(found.every((f) => f.sec === s.deadline), 'found the deadline: ' + JSON.stringify(found));
});

test('date (c): no "closed" sentence in the page or either live region names a time after the fixture clock', async () => {
  const early = withScenarios((list) => {
    const s = list.filter((x) => x.id === 'open-your-vote-counts')[0];
    s.tally_from_others = { yes: 2, no: 2, withheld: 1 };   // closed early, deadline in the future
    s.voting_status = 'closed';
  });
  const runs = [{ opts: {}, votes: true }, { opts: early, votes: false }];
  let checked = 0;
  const bad = [];
  for (const run of runs) {
    const page = await open(run.opts);
    const pack = JSON.parse(fs.readFileSync(path.join(FIX, 'scenarios.json'), 'utf8')).scenarios;
    const scens = page.document.querySelectorAll('[data-scenario-id]').map((b) => b.getAttribute('data-scenario-id'));
    for (const p of ['not-a-member', 'member']) {
      await persona(page, p);
      for (const id of scens) {
        await scenario(page, id);
        const sc0 = pack.filter((x) => x.id === id)[0];
        const asOf = sc0.as_of;
        const look = () => {
          const texts = [leafTexts(page).join(' '), politeText(page), alertText(page)];
          texts.forEach((tx) => closedSentenceDates(tx, scenarioStamps(sc0)).forEach((f) => { checked++; if (f.sec > asOf) { bad.push(p + '/' + id + ': ' + f.sent); } }));
        };
        look();
        if (run.votes && voteButtons(page).length) {
          await page.click(q(page, '[data-vote="yes"]'));   // the last seat: closes early
          look();
          await page.click(q(page, '#decision-vote-reset'));
        }
      }
    }
    // The early-closure states must actually have been reached and read.
    if (!run.votes) {
      await persona(page, 'member');
      await scenario(page, 'open-your-vote-counts');
      eq(q(page, '#decision-proposal').getAttribute('data-closure'), 'closed_early', 'injected early closure reached');
      ok(/closed early/i.test(q(page, '[data-refusal-reason]').textContent + politeText(page)), 'early-closure refusal present');
    }
  }
  ok(checked >= 8, 'closing dates were checked (' + checked + ')');
  eq(bad.slice(0, 5), [], 'future dates in "closed" sentences (' + bad.length + ')');
});

// (d) Fixture consistency: standing identity, duplicate entries, evidence dates.
test('standing (d): an empty network identity or a duplicated institution entry is unavailable, never eligible or first-wins', () => {
  const c = (body) => mod().classifyStanding(okRead(body), DOM);
  const empty = c({ did: '', domains: [{ domain_id: DOM, status: 'member' }] });
  eq([empty.state, empty.reason], ['unavailable', 'missing_did']);
  eq(c({ did: '   ', domains: [{ domain_id: DOM, status: 'member' }] }).state, 'unavailable');
  for (const pair of [['suspended', 'member'], ['member', 'suspended'], ['member', 'member']]) {
    const d = c({ did: 'did:icn:x', domains: [{ domain_id: DOM, status: pair[0] }, { domain_id: 'other', status: 'member' }, { domain_id: DOM, status: pair[1] }] });
    eq([d.state, d.reason], ['unavailable', 'duplicate_entries'], pair.join('+'));
  }
  // A duplicate for ANOTHER institution does not matter here.
  eq(c({ did: 'did:icn:x', domains: [{ domain_id: DOM, status: 'member' }, { domain_id: 'o', status: 'member' }, { domain_id: 'o', status: 'left' }] }).state, 'eligible');
});

test('standing (d): the page shows an inconsistent standing fixture as unavailable, with no vote and an assertive announcement', async () => {
  for (const [label, body] of [
    ['empty did', { did: '', domains: [{ domain_id: 'coop.juniper-row-tool-cooperative-example-not-live', status: 'member' }] }],
    ['duplicate entries', { did: 'did:icn:example-dup-not-live', domains: [
      { domain_id: 'coop.juniper-row-tool-cooperative-example-not-live', status: 'suspended' },
      { domain_id: 'coop.juniper-row-tool-cooperative-example-not-live', status: 'member' }] }]
  ]) {
    const page = await open({ routes: (url) => (url.pathname.endsWith('/standing-nonmember.json') ? { status: 200, body } : null) });
    await persona(page, 'not-a-member');
    eq(q(page, '#decision-standing').getAttribute('data-standing-state'), 'unavailable', label);
    const st = page.visibleText(q(page, '#decision-standing'));
    ok(/inconsistent/i.test(st) && /does not mean you are not a member/i.test(st), label + ': visible inconsistency: ' + st);
    eq(voteButtons(page).length, 0, label + ': no controls');
    eq(q(page, '[data-refusal-reason]').getAttribute('data-refusal-reason'), 'standing_unavailable', label);
    ok(/inconsistent/i.test(alertText(page)) && politeText(page) === '', label + ': assertive: ' + alertText(page));
  }
});

const AT = 1000000;
test('stages (d): with the fixture clock given, evidence dated after it or out of order is inconsistent, never present', () => {
  const S = (evd) => mod().evidenceStages(carried(), evd, PROP, AT).map((s) => s.stage + ':' + s.status + (s.status === 'inconsistent' ? '/' + s.reason : ''));
  const item = Object.assign({}, AI, { created_at: AT - 300 });
  const att = Object.assign({}, ATT, { started_at: AT - 200 });
  const rc = Object.assign({}, RCPT, { completed_at: AT - 100 });
  eq(S({ action_item: item, execution_attempt: att, completion_receipt: rc }), ['decided:present', 'authorized:present', 'attempted:present', 'completed:present']);
  eq(S({ action_item: item, execution_attempt: att, completion_receipt: Object.assign({}, rc, { completed_at: AT }) })[3], 'completed:present', 'at the clock is fine');
  eq(S({ action_item: item, execution_attempt: att, completion_receipt: Object.assign({}, rc, { completed_at: AT + 1 }) })[3], 'completed:inconsistent/dated_after_clock');
  eq(S({ action_item: item, execution_attempt: Object.assign({}, att, { started_at: AT + 1 }), completion_receipt: rc }).slice(2),
    ['attempted:inconsistent/dated_after_clock', 'completed:inconsistent/prerequisite']);
  eq(S({ action_item: Object.assign({}, item, { created_at: AT + 1 }), execution_attempt: att, completion_receipt: rc }).slice(1),
    ['authorized:inconsistent/dated_after_clock', 'attempted:inconsistent/prerequisite', 'completed:inconsistent/prerequisite']);
  eq(S({ action_item: item, execution_attempt: Object.assign({}, att, { started_at: AT - 400 }) })[2], 'attempted:inconsistent/dated_out_of_order');
  eq(S({ action_item: item, execution_attempt: att, completion_receipt: Object.assign({}, rc, { completed_at: AT - 250 }) })[3], 'completed:inconsistent/dated_out_of_order');
  eq(S({ action_item: Object.assign({}, item, { created_at: 'yesterday' }) })[1], 'authorized:inconsistent/unusable_date', 'a present non-numeric date is not usable');
  // Undated evidence (the pure fixtures above) is judged on its links only.
  eq(S({ action_item: AI, execution_attempt: ATT }).slice(1, 3), ['authorized:present', 'attempted:present']);
});

test('stages (d): the page passes its fixture clock; a future-dated receipt or attempt renders as a visible inconsistency', async () => {
  const shift = (field, which) => withScenarios((list) => {
    const s = list.filter((x) => x.id === 'fully-evidenced')[0];
    s.evidence[which][field] = s.as_of + 365 * 86400;
  });
  const cases = [
    ['completed_at', 'completion_receipt', { authorized: 'present', attempted: 'present', completed: 'inconsistent' }],
    ['started_at', 'execution_attempt', { authorized: 'present', attempted: 'inconsistent', completed: 'inconsistent' }],
    ['created_at', 'action_item', { authorized: 'inconsistent', attempted: 'inconsistent', completed: 'inconsistent' }]
  ];
  for (const [field, which, want] of cases) {
    const page = await open(shift(field, which));
    await scenario(page, 'fully-evidenced');
    const m = stageMap(page);
    eq({ authorized: m.authorized, attempted: m.attempted, completed: m.completed }, want, field);
    ok(!q(page, '#decision-receipt'), field + ': no receipt rendered');
    const t = page.visibleText(q(page, '#decision-stages'));
    ok(/after the fixture clock/i.test(t), field + ': date inconsistency stated: ' + t);
    ok(!/Completed \(receipt shown\)/.test(t), field + ': never shown as completed');
  }
});

// ---------------------------------------------------------------------------
(async () => {
  let pass = 0;
  const failures = [];
  for (const t of tests) {
    try { await t.fn(); pass++; console.log('  PASS', t.name); }
    catch (e) {
      const msg = String(e && e.message).length > 400 ? String(e.message).slice(0, 400) + '…' : String(e && e.message);
      failures.push(t.name + ' — ' + msg); console.log('  FAIL', t.name, '—', msg);
    }
  }
  console.log('\n' + pass + ' passed, ' + failures.length + ' failed, ' + tests.length + ' total');
  if (failures.length) { console.log('TESTS_FAILED'); process.exit(1); }
  console.log('ALL_TESTS_PASSED');
})();
