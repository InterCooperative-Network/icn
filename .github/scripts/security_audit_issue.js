// Reports a failed weekly Security Audit run on ONE open tracking issue.
//
// Called from .github/workflows/security-audit.yml through actions/github-script.
// Tested by test_security_audit_issue.js (node --test).
//
// Why this is a module and not an inline script: the inline version looked up an
// existing issue by the label `security-audit` but created issues without it (and
// the label never existed), so the lookup could not match and every failing run
// opened a duplicate (#2737, #2784, #2804, #2805, #2815). The lookup key and the
// creation labels now come from one constant, and the tests pin that.
'use strict';

const TITLE = 'Weekly Security Audit Failed';
const DEDUP_LABEL = 'security-audit';
const CREATE_LABELS = ['priority:critical', 'type:impl', DEDUP_LABEL];

// The tracker is an issue this workflow itself opened. On a public repository anyone
// can open an issue with this title (and the title is all the legacy fallback has),
// so trusting the title alone would let an outside account receive the audit's
// failure reports -- and then close or edit them away. Issues created with the
// workflow's GITHUB_TOKEN are authored by the reserved app login below.
const WORKFLOW_AUTHOR = 'github-actions[bot]';

const isTracker = (issue) =>
  issue.title === TITLE &&
  issue.state === 'open' &&
  !issue.pull_request &&
  issue.user != null &&
  issue.user.login === WORKFLOW_AUTHOR &&
  issue.user.type === 'Bot';

// Deterministic choice among several candidates: the most recently opened.
const newest = (issues) => issues.reduce((a, b) => (b.number > a.number ? b : a));

// What the audit established, for people who read only the issue. The states come from security_audit_result.py. With no
// state, or one that contradicts a failed job, the audit job did not get to judge itself.
const NOT_A_STATEMENT = 'It says nothing about whether the dependencies are safe.';
const MEANING = {
  findings: 'The audit ran to the end and has findings.',
  'install-failed': `The audit did NOT run in full: a tool could not be installed. ${NOT_A_STATEMENT}`,
  skipped: `The audit did NOT run in full: a check was skipped. ${NOT_A_STATEMENT}`,
  incomplete: `The audit did NOT finish. ${NOT_A_STATEMENT}`,
};

function describe({ result, state, headline } = {}) {
  if (Object.hasOwn(MEANING, state ?? '')) {
    return [`**Result: ${state}.** ${MEANING[state]}`, ...(headline ? ['', headline] : [])];
  }
  return [
    `**Result: infrastructure-failure.** The audit job ended (${result || 'unknown'}) before it could judge itself. ${NOT_A_STATEMENT}`,
  ];
}

async function ensureDedupLabel(github, repo) {
  try {
    await github.rest.issues.getLabel({ ...repo, name: DEDUP_LABEL });
  } catch (error) {
    if (error.status !== 404) throw error;
    await github.rest.issues.createLabel({
      ...repo,
      name: DEDUP_LABEL,
      color: 'b60205',
      description: 'Tracking issue for the weekly Security Audit workflow (its deduplication key)',
    });
  }
}

async function findTracker(github, repo) {
  const labelled = await github.paginate(github.rest.issues.listForRepo, {
    ...repo,
    state: 'open',
    labels: DEDUP_LABEL,
    per_page: 100,
  });
  const byLabel = labelled.filter(isTracker);
  if (byLabel.length > 0) return { issue: newest(byLabel), adopted: false };

  // Trackers opened before the label was applied at creation carry no dedup label.
  // Adopt the newest such issue instead of opening yet another duplicate.
  const open = await github.paginate(github.rest.issues.listForRepo, {
    ...repo,
    state: 'open',
    per_page: 100,
  });
  const legacy = open.filter(isTracker);
  if (legacy.length > 0) return { issue: newest(legacy), adopted: true };

  return null;
}

async function reportAuditFailure({ github, context, audit }) {
  const repo = { owner: context.repo.owner, repo: context.repo.repo };
  const runUrl = `${context.serverUrl}/${repo.owner}/${repo.repo}/actions/runs/${context.runId}`;

  const found = await findTracker(github, repo);
  if (found) {
    if (found.adopted) {
      await ensureDedupLabel(github, repo);
      await github.rest.issues.addLabels({ ...repo, issue_number: found.issue.number, labels: [DEDUP_LABEL] });
    }
    await github.rest.issues.createComment({
      ...repo,
      issue_number: found.issue.number,
      body: ['The weekly security audit did not pass again.', '', ...describe(audit), '', `**Workflow Run:** ${runUrl}`].join('\n'),
    });
    return { action: 'commented', number: found.issue.number, adopted: found.adopted };
  }

  await ensureDedupLabel(github, repo);
  const { data } = await github.rest.issues.create({
    ...repo,
    title: TITLE,
    body: [
      'The weekly security audit did not pass.',
      '',
      ...describe(audit),
      '',
      `**Workflow Run:** ${runUrl}`,
      '',
      'The summary page of the run lists every check. Later runs that do not pass are added as comments.',
      '',
      '---',
      '_This issue was automatically created by the weekly security audit workflow._',
    ].join('\n'),
    labels: CREATE_LABELS,
  });
  return { action: 'created', number: data.number };
}

module.exports = reportAuditFailure;
Object.assign(module.exports, { reportAuditFailure, TITLE, DEDUP_LABEL, CREATE_LABELS, WORKFLOW_AUTHOR });
