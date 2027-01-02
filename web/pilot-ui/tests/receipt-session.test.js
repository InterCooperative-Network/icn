// Run via Jest or node --test web/pilot-ui/tests/receipt-session.test.js
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const check = globalThis.test || require('node:test');

const hash = 'a'.repeat(64);
const signedIn = { gatewayUrl: 'https://gateway.invalid/base/', coopId: 'café', token: 'fixture' };
const proofReceipt = { decision_hash: hash, proposal_id: 'p1', domain_id: signedIn.coopId };
const empty = { decisionHash: hash, allocations: [], intents: [] };
const response = (status, data) => ({ ok: status === 200, status, json: async () => data });
const pilot = path.resolve(__dirname, '..');
const gateway = path.resolve(pilot, '../../icn/crates/icn-gateway/static');
const source = (dir, file) => fs.readFileSync(path.join(dir, file), 'utf8');

// Run both classic scripts in the same realm as the page, without starting
// unrelated timers or connecting to a gateway.
function page(dir, fetch) {
    const nodes = new Map();
    function element() {
        const classes = new Set();
        return {
            handlers: {}, value: '', style: {}, dataset: {},
            classList: { add: c => classes.add(c), remove: c => classes.delete(c), contains: c => classes.has(c) },
            addEventListener(k, fn) { this.handlers[k] = fn; },
            appendChild() {}, querySelectorAll: () => [],
            set textContent(v) { this.innerHTML = String(v); },
            get textContent() { return this.innerHTML || ''; },
        };
    }
    const get = id => {
        if (!nodes.has(id)) nodes.set(id, element());
        return nodes.get(id);
    };
    const context = vm.createContext({
        document: { readyState: 'loading', addEventListener() {}, getElementById: get,
            querySelectorAll: () => [], querySelector: () => null, createElement: element,
            createTextNode: text => ({ textContent: text }), body: element() },
        localStorage: { getItem: () => 'stale', removeItem() {} },
        navigator: { onLine: true }, location: { search: '' },
        URL, URLSearchParams, fetch, setInterval() {}, setTimeout() {}, addEventListener() {},
    });
    context.window = context;
    const run = code => vm.runInContext(code, context);
    run(source(dir, 'app.js'));
    context.document.readyState = 'complete';
    run(source(dir, 'receipts.js'));
    const state = run('state');
    Object.assign(state, signedIn);
    get('decision-hash-input').value = hash;
    return { get, state, run, query: get('query-chain-btn').handlers.click };
}

for (const dir of [pilot, gateway]) {
    const name = path.basename(dir);
    check(name + ' uses one active session and never reuses stored credentials', async () => {
        const calls = [];
        const p = page(dir, async (url, options) => {
            calls.push({ url, options });
            return response(200, calls.length === 1 ? empty : { transactions: [] });
        });
        await p.run(`
            Object.assign(state, { gatewayUrl: '', token: '', coopId: '' });
            elements.gatewayUrl.value = 'https://gateway.invalid/base/';
            elements.coopId.value = 'café';
            elements.did.value = 'did:test:user';
            elements.token.value = 'fixture';
            apiRequest = resolveName = loadAllData = async () => {};
            updateConnectionStatus = connectWebSocket = updateTokenExpiry = showToast = localStorage.setItem = () => {};
            if (typeof refreshDemoGuideContext === 'function') refreshDemoGuideContext = () => {};
            login();
        `);
        assert.ok(p.run("elements.loginScreen.classList.contains('hidden')"));
        p.get('decision-hash-input').value = hash;
        await p.query();
        const base = signedIn.gatewayUrl + 'v1/';
        assert.deepEqual(calls.map(c => c.url), [
            base + 'receipts/chain?decision_hash=' + hash,
            base + 'ledger/caf%C3%A9/entries/by-decision?decision_hash=' + hash,
        ]);
        for (const { options } of calls) {
            assert.equal(options.headers.Authorization, 'Bearer fixture');
            assert.equal(options.cache, 'no-store');
            assert.equal(options.redirect, 'error');
        }
        assert.equal(p.get('chain-status').textContent, 'No data found');
        p.state.token = '';
        await p.query();
        assert.equal(calls.length, 2);
        assert.match(p.get('receipt-error-message').textContent, /Sign in/);
    });

    check(name + ' uses the approved QR session and explains its limited scope', async () => {
        const calls = [];
        const p = page(dir, async (url, options) => {
            if (url.includes('/sessions/')) {
                assert.equal(options.cache, 'no-store');
                return response(200, { status: 'approved', token: 'qr-value', did: 'qr-user', scopes: ['ledger:read'] });
            }
            calls.push([url, options.headers.Authorization]);
            return response(403);
        });
        await p.run(`
            qrLoginState.sessionId = 'test';
            qrLoginState.expiresAt = Date.now() + 120000;
            setInterval = fn => { window.poll = fn; };
            stopQrLogin = closeQrLoginModal = initializeApp = showToast = localStorage.setItem = () => {};
            startSessionPolling('https://qr.invalid', 'qr-coop');
            elements.coopId.value = 'changed-form-value';
            poll();
        `);
        p.get('decision-hash-input').value = hash;
        await p.query();
        assert.deepEqual(calls, [
            ['https://qr.invalid/v1/receipts/chain?decision_hash=' + hash, 'Bearer qr-value'],
        ]);
        assert.equal(p.state.coopId, 'qr-coop');
        assert.match(p.get('receipt-error-message').textContent, /403.*settlements:read/);
    });

    check(name + ' displays and copies a complete authorized economic chain', async () => {
        const intentHash = 'b'.repeat(64);
        const allocation = { canonicalHash: 'c'.repeat(64), decisionHash: hash, scope: 'Cooperative',
            createdAt: 1700000000, intentCount: 1, intentHashes: [intentHash] };
        const intent = { canonicalHash: intentHash, decisionHash: hash, decisionReceiptId: 'vote',
            assetType: 'Credit', from: 'alice', to: 'bob', amount: 5, unit: 'hours',
            scope: 'Cooperative', memo: null, createdAt: 1700000000 };
        const tx = { id: 'journal', timestamp: 1700000001, author: 'alice',
            decision_hash: hash, decision_receipt_id: 'vote',
            accounts: [{ account_id: 'bob', credit: 5, debit: null, unit: 'hours' }] };
        const p = page(dir, async url => response(200, url.includes('ledger/')
            ? { transactions: [tx], pagination: { count: 1 } }
            : { decisionHash: hash, allocations: [allocation], intents: [intent] }));
        await p.query();
        assert.equal(p.get('chain-status').textContent, '3 items found');
        assert.match(p.get('allocations-list').innerHTML, /canonicalized/);
        assert.match(p.get('intents-list').innerHTML, /5 hours/);
        assert.match(p.get('ledger-list').innerHTML, /bob: [+]5 hours/);
        p.run('navigator.clipboard = { writeText: async t => { window.copied = t; } }');
        await p.get('copy-chain-btn').handlers.click();
        const copied = p.run('copied');
        assert.ok(copied.includes(intentHash));
        assert.match(copied, /journal by alice/);
        assert.match(copied, /bob: [+]5 hours/);
    });

    check(name + ' rejects a proposal response for a different clicked ID', async () => {
        const p = page(dir, async () => response(500));
        await p.run(`
            currentDetailProposalId = 'p1';
            apiRequest = async () => ({ id: 'other' });
            loadProposalDetail('p1');
        `);
        assert.match(p.get('proposal-detail-header').innerHTML, /Unexpected proposal ID/);
    });

    check(name + ' checks the proof domain before displaying standalone proofs', async () => {
        const p = page(dir, async () => response(200, { receipt: { ...proofReceipt, domain_id: 'other' } }));
        await p.run(`
            currentDetailProposalId = 'p1';
            showToast = msg => { window.message = msg; };
            viewProposalProof('p1');
        `);
        assert.match(p.run('message'), /Decision proof: invalid response/);
    });

    check(name + ' restricts bearer requests to HTTPS and HTTP loopback', async () => {
        const calls = [];
        const p = page(dir, async (url, options) => {
            calls.push([url, options.headers.Authorization]);
            return response(403);
        });
        for (const host of ['gateway.invalid', '127.0.0.1.invalid', 'localhost.invalid', '192.0.2.1', '[::2]']) {
            p.state.gatewayUrl = 'http://' + host;
            await p.query();
            assert.match(p.get('receipt-error-message').textContent, /HTTPS/);
        }
        assert.equal(calls.length, 0);
        for (const host of ['localhost', '127.0.0.1', '[::1]']) {
            p.state.gatewayUrl = 'http://' + host + ':8080';
            await p.query();
            assert.deepEqual(calls.pop(), [p.state.gatewayUrl + '/v1/receipts/chain?decision_hash=' + hash, 'Bearer fixture']);
        }
    });

    for (const field of ['allocations', 'intents']) {
        check(name + ' rejects mixed decisions in ' + field, async () => {
            let calls = 0;
            const p = page(dir, async () => {
                calls++;
                return response(200, { ...empty, [field]: [{ decisionHash: hash }, { decisionHash: 'b'.repeat(64) }] });
            });
            await p.query();
            assert.equal(calls, 1);
            assert.match(p.get('receipt-error-message').textContent, /invalid response/);
            assert.ok(p.get('receipt-chain-results').classList.contains('hidden'));
        });
    }

    check(name + ' never displays or copies mismatched ledger rows', async () => {
        const p = page(dir, async url => response(200, url.includes('ledger/')
            ? { transactions: [{ decision_hash: hash }, { id: 'other-journal', decision_hash: 'b'.repeat(64) }] }
            : empty));
        await p.query();
        assert.match(p.get('ledger-list').textContent, /invalid response/);
        assert.doesNotMatch(p.get('ledger-list').textContent, /other-journal/);
        p.run('navigator.clipboard = { writeText: async t => { window.copied = t; } }');
        await p.get('copy-chain-btn').handlers.click();
        assert.match(p.run('copied'), /Ledger: invalid response/);
        assert.doesNotMatch(p.run('copied'), /other-journal/);
    });

    check(name + ' suppresses results for a different decision', async () => {
        let calls = 0;
        const p = page(dir, async () => {
            calls++;
            return response(200, { ...empty, decisionHash: 'b'.repeat(64) });
        });
        await p.query();
        assert.equal(calls, 1);
        assert.match(p.get('receipt-error-message').textContent, /invalid response/);
    });

    for (const [status, expected] of [[401, /401/], [403, /403/], [404, /unavailable \(404\)/],
                                    [503, /503/], [0, /unreachable/], [200, /invalid response/]]) {
        check(name + ' fails closed before ledger lookup, status ' + status, async () => {
            let calls = 0;
            const p = page(dir, async () => {
                calls++;
                if (!status) throw new Error('network');
                return response(status, { error: 'private detail' });
            });
            await p.query();
            assert.equal(calls, 1);
            assert.match(p.get('receipt-error-message').textContent, expected);
            assert.doesNotMatch(p.get('receipt-error-message').textContent, /private detail/);
            assert.ok(p.get('receipt-chain-results').classList.contains('hidden'));
        });
    }

    check(name + ' keeps authorized receipts visible on denied ledger access', async () => {
        const p = page(dir, async url => url.includes('ledger/')
            ? response(403) : response(200, { ...empty, allocations: [{ decisionHash: hash, scope: 'Member' }] }));
        await p.query();
        assert.match(p.get('allocations-list').innerHTML, /Member/);
        assert.match(p.get('ledger-list').textContent, /403.*ledger:read/);
        assert.match(p.get('chain-status').textContent, /Partial view/);
    });

    check(name + ' rejects stale results after logout and a new sign-in', async () => {
        let release;
        let calls = 0;
        const p = page(dir, () => {
            calls++;
            return new Promise(resolve => { release = resolve; });
        });
        const pending = p.query();
        p.run('showToast = () => {}; disconnectWebSocket = () => {}; logout()');
        Object.assign(p.state, signedIn);
        release(response(200, { ...empty, allocations: [{ decisionHash: hash, scope: 'Stale' }] }));
        await pending;
        assert.equal(calls, 1);
        assert.ok(p.get('receipt-chain-results').classList.contains('hidden'));
        await p.get('copy-chain-btn').handlers.click();
        assert.match(p.get('receipt-error-message').textContent, /No chain data/);
    });

    check(name + ' clears displayed data on logout and does not copy for a new tenant', async () => {
        const p = page(dir, async url => response(200, url.includes('ledger/')
            ? { transactions: [] } : { ...empty, allocations: [{ decisionHash: hash, scope: 'Cooperative' }] }));
        await p.query();
        assert.match(p.get('allocations-list').innerHTML, /Cooperative/);
        p.run('showToast = () => {}; disconnectWebSocket = () => {}; logout()');
        Object.assign(p.state, { ...signedIn, coopId: 'other' });
        assert.equal(p.get('allocations-list').textContent, '');
        assert.equal(p.get('decision-hash-input').value, '');
        await p.get('copy-chain-btn').handlers.click();
        assert.match(p.get('receipt-error-message').textContent, /No chain data/);
    });

    check(name + ' never replays cached data for no-store reads', () => {
        const events = {};
        vm.runInNewContext(source(dir, 'sw.js'), {
            importScripts() {}, self: { addEventListener: (k, cb) => { events[k] = cb; } }, URL,
        });
        for (const path of ['receipts/chain', 'ledger/a/entries/by-decision', 'gov/proposals/p/proof']) {
            events.fetch({
                request: { method: 'GET', url: 'https://gateway.invalid/v1/' + path, cache: 'no-store' },
                respondWith() { assert.fail('Service worker intercepted a no-store read'); },
            });
        }
    });
}

check('inline proposal shows denied, hidden and unavailable reads separately from empty success', async () => {
    for (const [status, expected] of [[401, /401/], [403, /403/], [404, /404/], [0, /unreachable/], [200, /None recorded/]]) {
        const p = page(pilot, async url => {
            if (url.endsWith('/proof')) return response(200, { receipt: proofReceipt });
            if (!status) throw new Error('network');
            return response(status, empty);
        });
        await p.run("loadProposalReceiptChain('p1', document.getElementById('proposal-detail-receipts'))");
        const html = p.get('proposal-detail-receipts').innerHTML;
        assert.match(html, expected);
        assert.doesNotMatch(html, /Pending/);
    }
});

check('fixture-only mode cannot issue a gateway request', async () => {
    let calls = 0;
    const p = page(pilot, () => { calls++; });
    p.state.demoBootstrapped = true;
    await p.query();
    assert.equal(calls, 0);
});

check('inline proposal discards an old proof after the gateway changes', async () => {
    let calls = 0;
    const p = page(pilot, async () => {
        calls++;
        p.state.gatewayUrl = 'https://other.invalid';
        return response(200, { receipt: proofReceipt });
    });
    await p.run("loadProposalReceiptChain('p1', document.getElementById('proposal-detail-receipts'))");
    assert.equal(calls, 1);
    assert.doesNotMatch(p.get('proposal-detail-receipts').innerHTML, /Governance Receipt/);
});

check('inline proposal shows the authorized chain for the requested decision', async () => {
    const calls = [];
    const p = page(pilot, async (url, options) => {
        calls.push([url, options.headers.Authorization]);
        return response(200, url.endsWith('/proof') ? { receipt: {
                proposal_id: 'p/1', domain_id: 'coop:' + signedIn.coopId, decision_hash: Array(32).fill(170),
            } }
            : { decisionHash: hash, allocations: [{ decisionHash: hash }], intents: [{ decisionHash: hash }, { decisionHash: hash }] });
    });
    await p.run("loadProposalReceiptChain('p/1', document.getElementById('proposal-detail-receipts'))");
    const html = p.get('proposal-detail-receipts').innerHTML;
    assert.match(html, /1 receipt/);
    assert.match(html, /2 intents/);
    assert.deepEqual(calls, [
        [signedIn.gatewayUrl + 'v1/gov/proposals/p%2F1/proof', 'Bearer fixture'],
        [signedIn.gatewayUrl + 'v1/receipts/chain?decision_hash=' + hash, 'Bearer fixture'],
    ]);
});

check('a denied governance proof never triggers the chain read', async () => {
    let calls = 0;
    const p = page(pilot, async () => { calls++; return response(403); });
    await p.run("loadProposalReceiptChain('p1', document.getElementById('proposal-detail-receipts'))");
    assert.equal(calls, 1);
    assert.match(p.get('proposal-detail-receipts').innerHTML, /403.*governance:read/);
});

for (const [name, change] of [
    ['another proposal', { proposal_id: 'p2' }],
    ['a missing proposal ID', { proposal_id: undefined }],
    ['another domain', { domain_id: 'coop:other' }],
    ['a missing domain', { domain_id: undefined }],
    ['a doubled prefix', { domain_id: 'coop:coop:' + signedIn.coopId }],
    ['a short hash', { decision_hash: Array(31).fill(170) }],
    ['a negative byte', { decision_hash: Array(32).fill(-1) }],
    ['a non-byte integer', { decision_hash: Array(32).fill(256) }],
    ['fractional bytes', { decision_hash: Array(32).fill(1.5) }],
    ['hex strings masquerading as bytes', { decision_hash: Array(32).fill('aa') }],
]) {
    check('proof rejects ' + name + ' before fetching a chain', async () => {
        let calls = 0;
        const p = page(pilot, async () => {
            calls++;
            return response(200, { receipt: { ...proofReceipt, ...change } });
        });
        await p.run("loadProposalReceiptChain('p1', document.getElementById('proposal-detail-receipts'))");
        assert.equal(calls, 1);
        assert.match(p.get('proposal-detail-receipts').innerHTML, /Decision proof: invalid/);
    });
}
