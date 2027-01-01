const fs = require('fs');
const path = require('path');

// Payment memos, currencies, reactions and notification text come from other
// members or the gateway. Both shipped UI copies must render them as text.
const appPaths = [
  path.join(__dirname, '..', 'app.js'),
  path.join(__dirname, '..', '..', '..', 'icn', 'crates', 'icn-gateway', 'static', 'app.js'),
];

const PAYLOAD = '<img src=x onerror="steal()">';

function extractFunction(source, name) {
  const start = source.indexOf(`function ${name}(`);
  if (start === -1) throw new Error(`missing ${name}`);
  // No extracted function has a brace in its parameter list.
  let depth = 0;
  for (let i = source.indexOf('{', start); i < source.length; i += 1) {
    if (source[i] === '{') depth += 1;
    if (source[i] === '}') depth -= 1;
    if (depth === 0) return source.slice(start, i + 1);
  }
  throw new Error(`unterminated ${name}`);
}

function load(source, names, returns, scope) {
  const body = names.map((name) => extractFunction(source, name)).join('\n');
  return Function(...Object.keys(scope), `${body}; return ${returns};`)(...Object.values(scope));
}

describe.each(appPaths)('member-supplied text in %s', (appPath) => {
  const source = fs.readFileSync(appPath, 'utf8');
  const plain = { formatDate: () => 'd', getNameHtml: () => 'peer', document };

  function expectText(element, selector, text) {
    expect(element.querySelector(selector).textContent).toBe(text);
    expect(element.querySelector('img, svg, script')).toBeNull();
  }

  test('a service history memo is text', () => {
    const create = load(
      source, ['escapeHtml', 'createServiceHistoryItem'], 'createServiceHistoryItem', plain
    );
    const item = create({ to: 'a', from: 'b', memo: PAYLOAD, amount: 1, timestamp: 0 }, 'given');
    expectText(item, '.service-history-description', PAYLOAD);
  });

  test('a filtered transaction memo and currency are text', () => {
    const list = document.createElement('div');
    const render = load(
      source, ['escapeHtml', 'renderFilteredTransactions'], 'renderFilteredTransactions',
      {
        ...plain,
        formatDateTime: () => 'd',
        document: {
          getElementById: (id) => (id === 'transaction-list' ? list : null),
          createElement: (tag) => document.createElement(tag),
        },
      }
    );
    render([{ from: 'a', to: 'b', amount: 1, currency: PAYLOAD, memo: PAYLOAD, timestamp: 0 }]);
    expectText(list, '.transaction-memo', PAYLOAD);
    expect(list.querySelector('.transaction-amount').textContent).toBe(`1 ${PAYLOAD}`);
  });

  test('notification title and message are text', () => {
    const create = load(
      source, ['escapeHtml', 'createNotificationItem'], 'createNotificationItem',
      { document, notificationIcons: { info: 'i' }, formatTimeAgo: () => 'now' }
    );
    const item = create({ title: PAYLOAD, message: PAYLOAD, timestamp: 0 });
    expectText(item, '.notification-title', PAYLOAD);
    expectText(item, '.notification-message', PAYLOAD);
  });

  test('a reaction with an apostrophe stays one string argument', () => {
    const encode = load(source, ['encodeHandlerArg'], 'encodeHandlerArg', {});
    const render = load(
      source, ['escapeHtml', 'encodeHandlerArg', 'domKey', 'renderComment'], 'renderComment',
      { ...plain, getNameSync: () => 'peer', formatDateSafe: () => 'd', truncateDid: (d) => d }
    );
    const emoji = "'*x()*'";
    const box = document.createElement('div');
    box.innerHTML = render(
      { id: "c'1", author: 'a', content: 'hi', created_at: 0, reactions: { [emoji]: 1 } }, 0, {}, "p'1"
    );
    const calls = [];
    const x = jest.fn();
    for (const el of box.querySelectorAll('[onclick]')) {
      const record = (...args) => calls.push(args.map(decodeURIComponent));
      Function('toggleReaction', 'startReply', 'x', el.getAttribute('onclick'))(record, record, x);
    }
    expect(x).not.toHaveBeenCalled();
    expect(calls).toContainEqual(["c'1", emoji]);
    expect(calls).toContainEqual(["p'1", "c'1"]);
    expect(decodeURIComponent(encode(emoji))).toBe(emoji);
  });

  test('no HTML sink interpolates these fields unescaped', () => {
    expect(source).not.toMatch(/>\$\{(tx\.memo|description|notification\.(title|message)|emoji)\b/);
    expect(source).not.toMatch(/>[^<`]*\$\{tx\.currency\}[^<`]*<\//);
  });
});
