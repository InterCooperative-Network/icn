const fs = require('fs');
const path = require('path');

const appPaths = [
  path.join(__dirname, '..', 'app.js'),
  path.join(__dirname, '..', '..', '..', 'icn', 'crates', 'icn-gateway', 'static', 'app.js'),
];

function extractFunction(source, name) {
  const marker = `function ${name}(`;
  const start = source.indexOf(marker);
  if (start === -1) {
    throw new Error(`missing ${name}`);
  }

  const bodyStart = source.indexOf('{', start);
  let depth = 0;
  for (let index = bodyStart; index < source.length; index += 1) {
    if (source[index] === '{') depth += 1;
    if (source[index] === '}') depth -= 1;
    if (depth === 0) return source.slice(start, index + 1);
  }

  throw new Error(`unterminated ${name}`);
}

function loadNameHelpers(source, cachedName) {
  const definitions = [
    extractFunction(source, 'truncateDid'),
    extractFunction(source, 'getNameSync'),
    extractFunction(source, 'escapeHtml'),
    extractFunction(source, 'getNameHtml'),
    extractFunction(source, 'renderMemberList'),
  ].join('\n');

  const state = {
    nameCache: new Map([
      ['did:icn:member', { name: cachedName, fetchedAt: Date.now() }],
    ]),
  };

  const elements = { memberList: document.createElement('section') };

  return Function(
    'state',
    'document',
    'elements',
    `${definitions}; return { getNameSync, getNameHtml, renderMemberList, memberList: elements.memberList };`
  )(state, document, elements);
}

describe.each(appPaths)('member-name rendering in %s', (appPath) => {
  const source = fs.readFileSync(appPath, 'utf8');

  test('encodes stored markup before interpolation into HTML', () => {
    const helpers = loadNameHelpers(source, '<img src=x onerror="steal()">');

    expect(helpers.getNameHtml('did:icn:member')).toBe(
      '&lt;img src=x onerror=&quot;steal()&quot;&gt;'
    );
  });

  test('encodes closing tags and SVG handlers as text', () => {
    const helpers = loadNameHelpers(source, '</span><svg onload=steal()>');

    expect(helpers.getNameHtml('did:icn:member')).toBe(
      '&lt;/span&gt;&lt;svg onload=steal()&gt;'
    );
  });

  test('renders a stored event-handler name as exact text without creating markup', () => {
    const payload = '<img src=x onerror="steal()">';
    const helpers = loadNameHelpers(source, payload);

    helpers.renderMemberList([{ did: 'did:icn:member', role: 'Member' }]);

    const renderedName = helpers.memberList.querySelector('.member-did');
    expect(renderedName.textContent).toBe(payload);
    expect(renderedName.querySelector('img, svg, script')).toBeNull();
  });

  test('preserves the raw display name for text-only DOM APIs', () => {
    const helpers = loadNameHelpers(source, 'Alice & Bob');

    expect(helpers.getNameSync('did:icn:member')).toBe('Alice & Bob');
    expect(helpers.getNameHtml('did:icn:member')).toBe('Alice &amp; Bob');
  });

  test('uses the encoded helper at direct HTML name sinks', () => {
    expect(source).not.toMatch(/<[^`]*\$\{getNameSync\(/s);
    expect(source).toContain('${escapeHtml(filter.label)}');
    expect(source).toContain('${escapeHtml((() => { const n = getNameSync(member.did);');
  });
});
