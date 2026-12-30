// Run with node --test web/member-shell/completion-recovery.test.cjs
const test = require('node:test');
const assert = require('node:assert/strict');
const vm = require('node:vm');
const fs = require('node:fs');
const read = name => fs.readFileSync(__dirname + '/' + name, 'utf8');

function element() {
  return {
    children: [],
    appendChild(child) { this.children.push(child); },
    setAttribute(k, v) { this[k] = v; },
    addEventListener(k, fn) { this[k] = fn; },
    focus() {}
  };
}

// Exercise the real request and render handlers without browser startup.
async function complete(response) {
  const calls = [];
  const context = vm.createContext({
    window: { location: { search: '' } }, navigator: { language: 'en' },
    document: { createElement: element }, URLSearchParams,
    fetch: async (_, opts) => { calls.push(opts.method); return response(); }
  });
  vm.runInContext(read('i18n.js'), context);
  vm.runInContext(read('shell.js').replace('  init();', '  window.build = buildCompleteFlow;'), context);
  const chip = element();
  const [open, panel] = context.window.build({ domain_id: 'demo', source_id: 'task' }, chip).children;
  open.click();
  const [actions, status] = panel.children.slice(-2);
  const confirm = actions.children[0];
  confirm.click();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(status.role, 'status');
  assert.equal(status['aria-live'], 'polite');
  return { calls, chip, confirm, status };
}

for (const [label, response] of [
  ['lost response', () => { throw Error('offline'); }],
  ['unreadable success', () => new Response('{')],
  ['server error', () => new Response('unknown', { status: 500 })],
  ['conflict', () => new Response('changed', { status: 409 })]
]) {
  test(label + ' does not invite duplicate completion', async () => {
    const { calls, chip, confirm, status } = await complete(response);
    assert.deepEqual(calls, ['PUT']);
    assert.equal(confirm.disabled, true);
    assert.match(chip.textContent, /Review required/);
    assert.match(status.textContent, /Do not submit it again/);
  });
}

test('explicit refusal remains distinct', async () => {
  const { status, confirm } = await complete(() => new Response('denied', { status: 403 }));
  assert.equal(confirm.disabled, false);
  assert.match(status.textContent, /declined/);
});

test('accepted write survives failed receipt read', async () => {
  let n = 0;
  const { status, calls, confirm } = await complete(() => new Response('{}', { status: ++n === 1 ? 200 : 503 }));
  assert.deepEqual(calls, ['PUT', 'GET']);
  assert.equal(confirm.disabled, true);
  assert.match(status.textContent, /completion was accepted/);
});
