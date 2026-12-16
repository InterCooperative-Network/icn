/* ICN member-shell — decision walkthrough driver (no browser).
 *
 * DEV/TEST TOOL — NOT part of the member shell, NOT loaded by index.html, NOT
 * shipped. Drives the REAL page scripts (index.html → i18n.js →
 * decision-walkthrough.js → shell.js) inside the node DOM harness
 * (dom-harness.cjs) through the walkthrough steps, prints the default-view
 * text of the decision section per step, and writes one static HTML snapshot
 * per step (scripts stripped, shell.css inlined) to <outDir>.
 *
 *   node web/member-shell/walkthrough-decision.cjs [outDir]
 *
 * The harness is NOT a browser: these snapshots show the DOM the code built,
 * not how a browser lays it out, and say nothing about assistive technology.
 */
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const { loadShell, parseInto, Document } = require('./dom-harness.cjs');

const SNAPSHOT_NOTE = '<!-- STATIC SNAPSHOT from the node DOM harness (walkthrough-decision.cjs). Scripts removed; not interactive; not a browser rendering. -->';
const isScriptElement = (n) => n.nodeType === 1 && n.localName === 'script';

// The static snapshot of the page's current DOM: <script> elements are left out
// of the serialization by STRUCTURE (an element test on the node, not a pattern
// over the serialized text), the stylesheet link becomes an inline <style>, and
// the result is then RE-PARSED to prove the property it is meant to have: no
// <script> element, and no text that opens one in any letter case.
function snapshotHtml(page, css) {
  let html = '<!DOCTYPE html>\n' + page.serialize(page.document.documentElement, isScriptElement);
  html = html.replace('<link rel="stylesheet" href="shell.css">', () => '<style>\n' + css + '\n</style>');
  html = html.replace('<body>', () => '<body>\n' + SNAPSHOT_NOTE);
  const check = new Document({ violations: [] });
  parseInto(check, check, html);
  if (check.documentElement.querySelectorAll('script').length !== 0) { throw new Error('snapshot still contains a <script> element'); }
  if (/<script/i.test(html)) { throw new Error('snapshot still contains the text "<script"'); }
  return html;
}

function snapshot(page, name, outDir, css) {
  fs.writeFileSync(path.join(outDir, name + '.html'), snapshotHtml(page, css));
}

function attrs(page) {
  const g = (sel, a) => { const n = page.document.querySelector(sel); return n ? n.getAttribute(a) : '(none)'; };
  const stages = page.document.querySelectorAll('[data-stage]').map((li) => li.getAttribute('data-stage') + '=' + li.getAttribute('data-stage-status')).join(' ');
  const refusal = page.document.querySelector('[data-refusal-reason]');
  return 'standing=' + g('#decision-standing', 'data-standing-state') +
    ' vote=' + g('#decision-vote', 'data-vote-state') +
    (refusal ? ' refusal=' + refusal.getAttribute('data-refusal-reason') : '') +
    ' outcome=' + g('#decision-outcome', 'data-outcome') + ' | ' + stages;
}

async function main() {
  const outDir = path.resolve(process.argv[2] || 'decision-walkthrough-out');
  const css = fs.readFileSync(path.join(__dirname, 'shell.css'), 'utf8');
  fs.mkdirSync(outDir, { recursive: true });
  const page = await loadShell({ query: '?mode=demo&surface=decision' });
  if (page.errors.length) { throw new Error('script errors: ' + page.errors.join(' | ')); }
  const q = (sel) => { const n = page.document.querySelector(sel); if (!n) { throw new Error('missing ' + sel); } return n; };
  const persona = (id) => page.click(q('[data-persona-id="' + id + '"]'));
  const scenario = (id) => page.click(q('[data-scenario-id="' + id + '"]'));

  let n = 0;
  async function step(name, title, actions) {
    await actions();
    n++;
    const file = String(n).padStart(2, '0') + '-' + name;
    snapshot(page, file, outDir, css);
    console.log('\n=== STEP ' + n + ': ' + title + ' (' + file + '.html)');
    console.log('[state] ' + attrs(page));
    console.log('[status region] ' + (page.byId('decision-status').textContent || '(empty)'));
    console.log('[default-view text] ' + page.visibleText(page.byId('decision-section')));
  }

  console.log('[banner] ' + page.byId('honesty-banner').textContent);
  await step('eligible-open', 'Eligible member (Avery), open proposal, before voting', async () => {});
  await step('eligible-votes-yes', 'Eligible member votes Yes: the last eligible member took part, voting closes, decision carries', async () => { await page.click(q('[data-vote="yes"]')); });
  await step('eligible-votes-no-tie', 'Eligible member votes No instead: 2-2 tie, decided not carried', async () => { await page.click(q('#decision-vote-reset')); await page.click(q('[data-vote="no"]')); });
  await step('eligible-withholds', 'Eligible member withholds instead: counts toward quorum, not majority', async () => { await page.click(q('#decision-vote-reset')); await page.click(q('[data-vote="withhold"]')); });
  await step('ineligible-refused', 'Not a member of this co-op (Blake): refused, no vote control', async () => { await persona('not-a-member'); });
  await step('unavailable-refused', 'Standing read fails (Casey): refused, shown as unavailable (not as non-member)', async () => { await persona('standing-unavailable'); });
  await step('unresolved', 'Eligible member, closed proposal without quorum: unresolved, not rejected', async () => { await persona('member'); await scenario('closed-quorum-not-met'); });
  await step('decided-only', 'Decided (carried) but nothing authorized: stages ii-iv absent', async () => { await scenario('decided-nothing-authorized'); });
  await step('attempted-only', 'Authorized and attempted, completion not demonstrated', async () => { await scenario('attempted-not-completed'); });
  await step('fully-evidenced', 'Fully evidenced: decided, authorized, attempted, completed (receipt shown)', async () => { await scenario('fully-evidenced'); });

  console.log('\n=== REQUEST LOG (' + page.requests.length + ' requests)');
  page.requests.forEach((r) => console.log('  ' + r.kind + ' ' + r.method + ' ' + r.path));
  const bad = page.requests.filter((r) => r.method !== 'GET' || !/^\/member-shell\/fixtures\/decision-walkthrough\//.test(r.path));
  console.log('non-GET or non-fixture requests: ' + bad.length);
  console.log('harness violations (innerHTML/storage): ' + page.violations.length);
  console.log('snapshots written to ' + outDir);
  if (bad.length || page.violations.length) { process.exit(1); }
}

if (require.main === module) { main().catch((e) => { console.error(e); process.exit(1); }); }

module.exports = { snapshotHtml, isScriptElement };
