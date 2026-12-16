/* ICN member-shell — minimal in-process DOM harness for node (no browser).
 *
 * DEV/TEST support module — NOT part of the member shell, NOT loaded by
 * index.html, NOT shipped. Dependency-free (no jsdom, no npm).
 *
 * Why this exists: the decision walkthrough (`?mode=demo&surface=decision`)
 * must be testable on hosts where no browser can run. This harness parses
 * index.html into a tiny DOM, runs the page's own <script src> files (in
 * document order) inside a node `vm` context, and records every network-ish
 * call the page makes (fetch, XMLHttpRequest, sendBeacon, WebSocket,
 * EventSource, form submission, location changes).
 *
 * It is NOT a browser and NOT a substitute for browser or assistive-technology
 * evidence: no layout, no CSS, no focus rings, no real event loop semantics, no
 * accessibility tree. Unsupported selectors THROW rather than silently match
 * nothing, and `innerHTML`/`outerHTML` writes are recorded as violations (the
 * shell's rule is element construction + textContent only) while still being
 * parsed, so a markup-injection regression produces real elements a test can
 * see.
 *
 * Usage:
 *   const { loadShell } = require('./dom-harness.cjs');
 *   const page = await loadShell({ query: '?mode=demo&surface=decision' });
 *   page.requests      // [{ method, url, path, kind }]
 *   page.violations    // ['innerHTML write on <div>', ...]
 *   page.visibleText() // default-view text (skips hidden + closed <details>)
 *
 * Options:
 *   msDir    directory holding index.html + scripts (default: this directory;
 *            the mutation runner points it at a scratch copy)
 *   webRoot  directory served as "/" for paths outside /member-shell/
 *            (default: <this dir>/..)
 *   routes   optional (url, method) => { status, body } | 'reject' | null
 *            override, consulted before the disk is read
 */
'use strict';

process.env.TZ = 'UTC';

const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const VOID = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'source', 'track', 'wbr']);
const RAW_TEXT = new Set(['script', 'style']);
const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', hellip: '…', mdash: '—', ndash: '–', ldquo: '“', rdquo: '”', lsquo: '‘', rsquo: '’' };

function decodeEntities(s) {
  return s.replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (m, name) => {
    if (name[0] === '#') {
      const code = name[1] === 'x' || name[1] === 'X' ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
      return String.fromCodePoint(code);
    }
    if (Object.prototype.hasOwnProperty.call(ENTITIES, name)) { return ENTITIES[name]; }
    throw new Error('dom-harness: unsupported HTML entity &' + name + ';');
  });
}
function escText(s) { return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;'); }
function escAttr(s) { return String(s).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;'); }

// ---------------------------------------------------------------------------
// Nodes
// ---------------------------------------------------------------------------
class Node {
  constructor(doc) { this.ownerDocument = doc; this.parentNode = null; this.childNodes = []; }
  get firstChild() { return this.childNodes[0] || null; }
  get lastChild() { return this.childNodes[this.childNodes.length - 1] || null; }
  get parentElement() { return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null; }
  get nextSibling() {
    if (!this.parentNode) { return null; }
    const sib = this.parentNode.childNodes;
    return sib[sib.indexOf(this) + 1] || null;
  }
  appendChild(child) { return this.insertBefore(child, null); }
  insertBefore(child, ref) {
    if (child.nodeType === 11) {
      const kids = child.childNodes.slice();
      kids.forEach((k) => this.insertBefore(k, ref));
      return child;
    }
    if (child.parentNode) { child.parentNode.removeChild(child); }
    const idx = ref ? this.childNodes.indexOf(ref) : -1;
    if (ref && idx === -1) { throw new Error('dom-harness: insertBefore reference is not a child'); }
    if (idx === -1) { this.childNodes.push(child); } else { this.childNodes.splice(idx, 0, child); }
    child.parentNode = this;
    return child;
  }
  removeChild(child) {
    const idx = this.childNodes.indexOf(child);
    if (idx === -1) { throw new Error('dom-harness: removeChild of a non-child'); }
    this.childNodes.splice(idx, 1);
    child.parentNode = null;
    return child;
  }
  contains(other) {
    for (let n = other; n; n = n.parentNode) { if (n === this) { return true; } }
    return false;
  }
  get textContent() { return this.childNodes.map((c) => c.textContent).join(''); }
  set textContent(v) {
    this.childNodes.slice().forEach((c) => this.removeChild(c));
    const s = v === null || v === undefined ? '' : String(v);
    if (s !== '') { this.appendChild(new Text(this.ownerDocument, s)); }
  }
}

class Text extends Node {
  constructor(doc, data) { super(doc); this.nodeType = 3; this.nodeName = '#text'; this.data = data; }
  get textContent() { return this.data; }
  set textContent(v) { this.data = String(v); }
}
class Comment extends Node {
  constructor(doc, data) { super(doc); this.nodeType = 8; this.nodeName = '#comment'; this.data = data; }
  get textContent() { return ''; }
}
class Fragment extends Node {
  constructor(doc) { super(doc); this.nodeType = 11; this.nodeName = '#document-fragment'; }
}

class Event {
  constructor(type, init) {
    this.type = type; this.bubbles = !!(init && init.bubbles);
    this.defaultPrevented = false; this._stop = false; this.target = null; this.currentTarget = null;
  }
  preventDefault() { this.defaultPrevented = true; }
  stopPropagation() { this._stop = true; }
}

const BOOL_PROPS = ['hidden', 'disabled', 'required', 'open', 'selected'];

class Element extends Node {
  constructor(doc, tag) {
    super(doc);
    this.nodeType = 1;
    this.localName = tag.toLowerCase();
    this.tagName = this.localName.toUpperCase();
    this.nodeName = this.tagName;
    this.attrs = new Map();
    this.listeners = {};
    this._value = undefined;
    this._checked = undefined;
  }
  get children() { return this.childNodes.filter((c) => c.nodeType === 1); }
  getAttribute(n) { n = n.toLowerCase(); return this.attrs.has(n) ? this.attrs.get(n) : null; }
  setAttribute(n, v) { this.attrs.set(n.toLowerCase(), String(v)); }
  removeAttribute(n) { this.attrs.delete(n.toLowerCase()); }
  hasAttribute(n) { return this.attrs.has(n.toLowerCase()); }
  get id() { return this.getAttribute('id') || ''; }
  set id(v) { this.setAttribute('id', v); }
  get className() { return this.getAttribute('class') || ''; }
  set className(v) { this.setAttribute('class', v); }
  get classList() {
    const self = this;
    const list = () => self.className.split(/\s+/).filter(Boolean);
    return {
      contains: (c) => list().indexOf(c) !== -1,
      add: (c) => { if (list().indexOf(c) === -1) { self.className = list().concat([c]).join(' '); } },
      remove: (c) => { self.className = list().filter((x) => x !== c).join(' '); }
    };
  }
  get type() { return this.getAttribute('type') || (this.localName === 'button' ? 'submit' : this.localName === 'input' ? 'text' : ''); }
  set type(v) { this.setAttribute('type', v); }
  get name() { return this.getAttribute('name') || ''; }
  set name(v) { this.setAttribute('name', v); }
  get href() { return this.getAttribute('href') || ''; }
  set href(v) { this.setAttribute('href', v); }
  get lang() { return this.getAttribute('lang') || ''; }
  set lang(v) { this.setAttribute('lang', v); }
  get dir() { return this.getAttribute('dir') || ''; }
  set dir(v) { this.setAttribute('dir', v); }
  get tabIndex() { const v = this.getAttribute('tabindex'); return v === null ? -1 : Number(v); }
  set tabIndex(v) { this.setAttribute('tabindex', v); }
  get value() {
    if (this.localName === 'select') {
      const opts = this.querySelectorAll('option');
      const sel = opts.filter((o) => o.hasAttribute('selected'))[0] || opts[0];
      return sel ? sel.value : '';
    }
    if (this.localName === 'option') { return this.hasAttribute('value') ? this.getAttribute('value') : this.textContent; }
    if (this._value !== undefined) { return this._value; }
    if (this.localName === 'textarea') { return this.textContent; }
    return this.getAttribute('value') || '';
  }
  set value(v) {
    if (this.localName === 'select') {
      this.querySelectorAll('option').forEach((o) => { if (o.value === String(v)) { o.setAttribute('selected', ''); } else { o.removeAttribute('selected'); } });
      return;
    }
    this._value = String(v);
  }
  get checked() { return this._checked !== undefined ? this._checked : this.hasAttribute('checked'); }
  set checked(v) { this._checked = !!v; }
  get options() { return this.querySelectorAll('option'); }
  addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
  removeEventListener(type, fn) { this.listeners[type] = (this.listeners[type] || []).filter((f) => f !== fn); }
  dispatchEvent(ev) {
    ev.target = ev.target || this;
    for (let n = this; n; n = n.parentNode) {
      ev.currentTarget = n;
      ((n.listeners && n.listeners[ev.type]) || []).slice().forEach((fn) => fn.call(n, ev));
      if (!ev.bubbles || ev._stop) { break; }
    }
    return !ev.defaultPrevented;
  }
  click() {
    if (this.disabled) { return; }
    const ev = new Event('click', { bubbles: true });
    this.dispatchEvent(ev);
    if (!ev.defaultPrevented && this.localName === 'button' && this.type === 'submit') {
      const form = this.closest('form');
      if (form) { form.requestSubmit(); }
    }
  }
  focus() { this.ownerDocument.activeElement = this; }
  blur() { if (this.ownerDocument.activeElement === this) { this.ownerDocument.activeElement = this.ownerDocument.body; } }
  requestSubmit() {
    const ev = new Event('submit', { bubbles: true });
    this.dispatchEvent(ev);
    if (!ev.defaultPrevented) { this.ownerDocument._harness.record('FORM-SUBMIT', this.getAttribute('action') || '(form default action)', 'form'); }
  }
  submit() { this.ownerDocument._harness.record('FORM-SUBMIT', this.getAttribute('action') || '(form.submit())', 'form'); }
  closest(sel) {
    for (let n = this; n && n.nodeType === 1; n = n.parentNode) { if (matchesSelectorList(n, sel)) { return n; } }
    return null;
  }
  matches(sel) { return matchesSelectorList(this, sel); }
  querySelectorAll(sel) {
    const out = [];
    const walk = (node) => {
      node.childNodes.forEach((c) => {
        if (c.nodeType === 1) { if (matchesSelectorList(c, sel, this)) { out.push(c); } walk(c); }
      });
    };
    walk(this);
    return out;
  }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
  get innerHTML() { return this.childNodes.map((c) => serialize(c)).join(''); }
  set innerHTML(html) {
    this.ownerDocument._harness.violations.push('innerHTML write on <' + this.localName + (this.id ? '#' + this.id : '') + '>');
    this.childNodes.slice().forEach((c) => this.removeChild(c));
    parseInto(this.ownerDocument, this, String(html));
  }
  get outerHTML() { return serialize(this); }
  set outerHTML(html) {
    this.ownerDocument._harness.violations.push('outerHTML write on <' + this.localName + '>');
    const frag = new Fragment(this.ownerDocument);
    parseInto(this.ownerDocument, frag, String(html));
    this.parentNode.insertBefore(frag, this);
    this.parentNode.removeChild(this);
  }
  insertAdjacentHTML() {
    this.ownerDocument._harness.violations.push('insertAdjacentHTML on <' + this.localName + '>');
    throw new Error('dom-harness: insertAdjacentHTML is not supported');
  }
  get innerText() { return this.textContent; }
  set innerText(v) { this.textContent = v; }
  scrollIntoView() {}
}
BOOL_PROPS.forEach((p) => {
  Object.defineProperty(Element.prototype, p, {
    get() { return this.hasAttribute(p); },
    set(v) { if (v) { this.setAttribute(p, ''); } else { this.removeAttribute(p); } }
  });
});

class Document extends Node {
  constructor(harness) {
    super(null);
    this.ownerDocument = this;
    this.nodeType = 9;
    this.nodeName = '#document';
    this._harness = harness;
    this.activeElement = null;
    this.listeners = {};
  }
  get documentElement() { return this.childNodes.filter((c) => c.nodeType === 1)[0]; }
  get head() { return this.documentElement.querySelector('head'); }
  get body() { return this.documentElement.querySelector('body'); }
  get title() { const t = this.documentElement.querySelector('title'); return t ? t.textContent : ''; }
  set title(v) { const t = this.documentElement.querySelector('title'); if (t) { t.textContent = v; } }
  createElement(tag) { return new Element(this, tag); }
  createTextNode(s) { return new Text(this, String(s)); }
  createDocumentFragment() { return new Fragment(this); }
  getElementById(id) { return this.documentElement.querySelectorAll('#' + cssIdent(id))[0] || (this.documentElement.id === id ? this.documentElement : null); }
  querySelectorAll(sel) { const root = this.documentElement; return (matchesSelectorList(root, sel) ? [root] : []).concat(root.querySelectorAll(sel)); }
  querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
  addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
  removeEventListener() {}
}
function cssIdent(id) { return String(id).replace(/[^A-Za-z0-9_-]/g, (c) => '\\' + c); }

// ---------------------------------------------------------------------------
// Selectors — a deliberately small subset; anything else throws.
//   compound := tag? (#id | .class | [attr] | [attr="v"] | :checked | :disabled)*
//   selector := compound (' ' compound)*        (descendant combinator only)
//   list     := selector (',' selector)*
// ---------------------------------------------------------------------------
const selectorCache = new Map();
function parseCompound(src) {
  const parts = { tag: null, ids: [], classes: [], attrs: [], pseudo: [] };
  let i = 0;
  const ident = () => {
    let s = '';
    while (i < src.length && /[A-Za-z0-9_\-\\]/.test(src[i])) {
      if (src[i] === '\\') { s += src[i + 1]; i += 2; } else { s += src[i++]; }
    }
    if (!s) { throw new Error('dom-harness: unsupported selector "' + src + '"'); }
    return s;
  };
  if (/[A-Za-z*]/.test(src[0])) { parts.tag = src[0] === '*' ? (i++, null) : ident().toLowerCase(); }
  while (i < src.length) {
    const c = src[i];
    if (c === '#') { i++; parts.ids.push(ident()); }
    else if (c === '.') { i++; parts.classes.push(ident()); }
    else if (c === '[') {
      const end = src.indexOf(']', i);
      if (end === -1) { throw new Error('dom-harness: unsupported selector "' + src + '"'); }
      const body = src.slice(i + 1, end);
      const m = body.match(/^([A-Za-z0-9_-]+)(?:="([^"]*)"|='([^']*)'|=([A-Za-z0-9_-]+))?$/);
      if (!m) { throw new Error('dom-harness: unsupported attribute selector "[' + body + ']"'); }
      parts.attrs.push({ name: m[1].toLowerCase(), value: m[2] !== undefined ? m[2] : m[3] !== undefined ? m[3] : m[4] });
      i = end + 1;
    } else if (c === ':') {
      i++;
      const p = ident();
      if (p !== 'checked' && p !== 'disabled') { throw new Error('dom-harness: unsupported pseudo-class :' + p); }
      parts.pseudo.push(p);
    } else { throw new Error('dom-harness: unsupported selector "' + src + '"'); }
  }
  return parts;
}
function parseSelectorList(sel) {
  if (selectorCache.has(sel)) { return selectorCache.get(sel); }
  if (/[>+~]/.test(sel.replace(/\[[^\]]*\]/g, ''))) { throw new Error('dom-harness: unsupported combinator in "' + sel + '"'); }
  const list = sel.split(',').map((s) => s.trim()).map((s) => {
    if (!s) { throw new Error('dom-harness: empty selector in "' + sel + '"'); }
    return s.split(/\s+/).map(parseCompound);
  });
  selectorCache.set(sel, list);
  return list;
}
function matchCompound(el, c) {
  if (c.tag && el.localName !== c.tag) { return false; }
  if (c.ids.some((id) => el.id !== id)) { return false; }
  const cls = el.className.split(/\s+/);
  if (c.classes.some((k) => cls.indexOf(k) === -1)) { return false; }
  if (c.attrs.some((a) => !el.hasAttribute(a.name) || (a.value !== undefined && el.getAttribute(a.name) !== a.value))) { return false; }
  if (c.pseudo.indexOf('checked') !== -1 && !el.checked) { return false; }
  if (c.pseudo.indexOf('disabled') !== -1 && !el.disabled) { return false; }
  return true;
}
function matchesSelector(el, chain, scope) {
  if (!matchCompound(el, chain[chain.length - 1])) { return false; }
  let k = chain.length - 2;
  for (let n = el.parentNode; k >= 0 && n && n.nodeType === 1; n = n.parentNode) {
    if (scope && n === scope.parentNode) { break; }
    if (matchCompound(n, chain[k])) { k--; }
  }
  return k < 0;
}
function matchesSelectorList(el, sel, scope) {
  return parseSelectorList(sel).some((chain) => matchesSelector(el, chain, scope));
}

// ---------------------------------------------------------------------------
// HTML parsing + serialization
// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// Start-tag scanner. One left-to-right pass over indexes: no regular
// expression over the tag, no backtracking and no re-slicing of the remaining
// input, so the cost is linear in the length of the tag. (The former single
// regular expression had nested optional groups that could match the same text
// in two ways and took exponential time on a start tag that never closes, for
// example `<A !=` followed by many `"" !=`.)
//   <name (ws+ attr-name [ws* = ws* value])* ws* [/] >
//   attr-name  one or more characters other than whitespace, `=`, `>` and `/`
//   value      "..." | '...' | an unquoted run of characters other than
//              whitespace and `>`. A quoted value that is not followed by
//              whitespace, `>` or `/` is read as an unquoted run instead (the
//              former expression reached that reading by backtracking).
//   KNOWN DIFFERENCE from the former expression, on MALFORMED input only: for a
//   quote glued to the next character, e.g. `a="x"y` or `a=''b`, the former
//   expression's two passes read it as `a="x"` plus a separate `y` attribute
//   (browser-like) or `a=''` plus a separate `b`; this scanner reads ONE unquoted run
//   (`a="x"y`, `a=''b`). Found by a 400000-case old-vs-new fuzz (192 differences,
//   all in this class); index.html and the walkthrough snapshots are unaffected.
//   Parser fidelity here is a test-harness property, not a security boundary.
// Returns { name, attrs: [[name, rawValue]], selfClose, end } or null.
// ---------------------------------------------------------------------------
const WS = /\s/;
const isWs = (c) => WS.test(c);
function scanStartTag(html, start) {
  const n = html.length;
  let p = start + 1;
  const nameStart = p;
  while (p < n && /[A-Za-z0-9-]/.test(html[p])) { p++; }
  if (p === nameStart) { return null; }
  const name = html.slice(nameStart, p);
  const attrs = [];
  for (;;) {
    const wsStart = p;
    while (p < n && isWs(html[p])) { p++; }
    if (p >= n) { return null; }
    if (html[p] === '>') { return { name, attrs, selfClose: false, end: p + 1 }; }
    if (html[p] === '/' && html[p + 1] === '>') { return { name, attrs, selfClose: true, end: p + 2 }; }
    if (p === wsStart) { return null; }                     // an attribute needs leading whitespace
    const aStart = p;
    while (p < n && !isWs(html[p]) && html[p] !== '=' && html[p] !== '>' && html[p] !== '/') { p++; }
    if (p === aStart) { return null; }
    const aName = html.slice(aStart, p);
    let q = p;
    while (q < n && isWs(html[q])) { q++; }
    if (html[q] !== '=') { attrs.push([aName, '']); continue; }
    q++;
    while (q < n && isWs(html[q])) { q++; }
    if (q >= n) { return null; }
    let value = null;
    const quote = html[q];
    if (quote === '"' || quote === "'") {
      const close = html.indexOf(quote, q + 1);
      const after = close === -1 ? undefined : html[close + 1];
      if (close !== -1 && after !== undefined && (isWs(after) || after === '>' || after === '/')) {
        value = html.slice(q + 1, close);
        q = close + 1;
      }
    }
    if (value === null) {
      const vStart = q;
      while (q < n && !isWs(html[q]) && html[q] !== '>') { q++; }
      if (q === vStart) { return null; }
      value = html.slice(vStart, q);
    }
    attrs.push([aName, value]);
    p = q;
  }
}

function parseInto(doc, root, html) {
  const stack = [root];
  const top = () => stack[stack.length - 1];
  let i = 0;
  while (i < html.length) {
    if (html.startsWith('<!--', i)) {
      const end = html.indexOf('-->', i + 4);
      if (end === -1) { throw new Error('dom-harness: unterminated comment'); }
      top().appendChild(new Comment(doc, html.slice(i + 4, end)));
      i = end + 3;
    } else if (html.startsWith('<!', i)) {
      const gt = html.indexOf('>', i);
      if (gt === -1) { throw new Error('dom-harness: unterminated declaration'); }
      i = gt + 1;
    } else if (html.startsWith('</', i)) {
      const end = html.indexOf('>', i);
      if (end === -1) { throw new Error('dom-harness: unterminated end tag'); }
      const tag = html.slice(i + 2, end).trim().toLowerCase();
      for (let k = stack.length - 1; k > 0; k--) {
        if (stack[k].localName === tag) { stack.length = k; break; }
      }
      i = end + 1;
    } else if (html[i] === '<' && /[A-Za-z]/.test(html[i + 1] || '')) {
      const tag = scanStartTag(html, i);
      if (!tag) { throw new Error('dom-harness: cannot parse tag at ' + i + ': ' + html.slice(i, i + 40)); }
      const el = new Element(doc, tag.name);
      tag.attrs.forEach((a) => { el.setAttribute(a[0], decodeEntities(a[1])); });
      top().appendChild(el);
      i = tag.end;
      if (RAW_TEXT.has(el.localName)) {
        const close = html.toLowerCase().indexOf('</' + el.localName, i);
        const end = close === -1 ? html.length : close;
        if (end > i) { el.appendChild(new Text(doc, html.slice(i, end))); }
        if (close === -1) { i = html.length; }
        else {
          const gt = html.indexOf('>', close);
          if (gt === -1) { throw new Error('dom-harness: unterminated end tag of <' + el.localName + '>'); }
          i = gt + 1;
        }
      } else if (!VOID.has(el.localName) && !tag.selfClose) {
        stack.push(el);
      }
    } else {
      let end = html.indexOf('<', i);
      if (end === -1) { end = html.length; }
      if (end === i) { end = i + 1; }
      top().appendChild(new Text(doc, decodeEntities(html.slice(i, end))));
      i = end;
    }
  }
}

// serialize(node, omit): `omit(child)` true leaves that child (and its subtree)
// out of the output; it is how a snapshot drops <script> by STRUCTURE.
function serialize(node, omit) {
  const ser = (c) => serialize(c, omit);
  if (node.nodeType === 3) {
    const p = node.parentNode;
    return p && p.nodeType === 1 && RAW_TEXT.has(p.localName) ? node.data : escText(node.data);
  }
  if (node.nodeType === 8) { return '<!--' + node.data + '-->'; }
  if (node.nodeType === 9 || node.nodeType === 11) { return node.childNodes.filter((c) => !(omit && omit(c))).map(ser).join(''); }
  let s = '<' + node.localName;
  node.attrs.forEach((v, k) => { s += v === '' ? ' ' + k : ' ' + k + '="' + escAttr(v) + '"'; });
  s += '>';
  if (VOID.has(node.localName)) { return s; }
  return s + node.childNodes.filter((c) => !(omit && omit(c))).map(ser).join('') + '</' + node.localName + '>';
}

// Default-view text: what a sighted reader sees without opening anything.
// Skips hidden subtrees, <script>/<style>, and — for a <details> without the
// `open` attribute — everything except its <summary>.
function visibleText(node) {
  const out = [];
  const walk = (n) => {
    if (n.nodeType === 3) { out.push(n.data); return; }
    if (n.nodeType !== 1 && n.nodeType !== 9 && n.nodeType !== 11) { return; }
    if (n.nodeType === 1) {
      if (n.hasAttribute('hidden') || RAW_TEXT.has(n.localName) || n.localName === 'head') { return; }
      if (n.localName === 'details' && !n.hasAttribute('open')) {
        n.children.filter((c) => c.localName === 'summary').forEach(walk);
        out.push(' ');
        return;
      }
      if (n.localName === 'select') { return; }
    }
    n.childNodes.forEach((c) => { walk(c); });
    if (n.nodeType === 1 && /^(p|li|h[1-6]|div|section|dt|dd|summary|button|legend|label|ol|ul|dl|header|footer|nav|main|span|strong|code)$/.test(n.localName)) { out.push(' '); }
  };
  walk(node);
  return out.join('').replace(/\s+/g, ' ').trim();
}

// ---------------------------------------------------------------------------
// Page loader
// ---------------------------------------------------------------------------
const ORIGIN = 'http://127.0.0.1:8099';

async function loadShell(opts) {
  opts = opts || {};
  const msDir = path.resolve(opts.msDir || process.env.MS_DIR || __dirname);
  const webRoot = path.resolve(opts.webRoot || path.join(__dirname, '..'));
  const pageUrl = new URL('/member-shell/index.html' + (opts.query || ''), ORIGIN);

  const requests = [];
  const violations = [];
  const errors = [];
  const harness = {
    violations,
    record(method, url, kind) { requests.push({ method: String(method).toUpperCase(), url: String(url), path: safePath(url), kind }); }
  };
  function safePath(u) { try { const x = new URL(u, pageUrl); return x.origin === ORIGIN ? x.pathname : x.href; } catch (e) { return String(u); } }

  const doc = new Document(harness);
  const html = fs.readFileSync(path.join(msDir, 'index.html'), 'utf8');
  parseInto(doc, doc, html);
  doc.activeElement = doc.body;

  function fileFor(pathname) {
    let base, rel;
    if (pathname.startsWith('/member-shell/')) { base = msDir; rel = pathname.slice('/member-shell/'.length); }
    else { base = webRoot; rel = pathname.slice(1); }
    const full = path.resolve(base, decodeURIComponent(rel));
    if (full !== base && !full.startsWith(base + path.sep)) { return null; }
    return full;
  }
  function makeResponse(status, bodyText) {
    return {
      ok: status >= 200 && status < 300, status,
      json: () => Promise.resolve().then(() => JSON.parse(bodyText)),
      text: () => Promise.resolve(bodyText)
    };
  }
  // Added for the requirement presenter, which hashes BYTES (arrayBuffer), never decoded
  // text. A real fetch Response has arrayBuffer(); a harness without it would tempt a
  // consumer to fall back to text() and silently reintroduce a decoded-text gate. Disk
  // fixtures round-trip through their UTF-8 text; a route may pass a Buffer body to serve
  // arbitrary bytes (BOM, invalid UTF-8) unchanged.
  const makeTextResponse = makeResponse;
  makeResponse = function (status, bodyText, bodyBytes) {
    const resp = makeTextResponse(status, bodyText);
    resp.arrayBuffer = () => {
      const b = bodyBytes || Buffer.from(String(bodyText), 'utf8');
      return Promise.resolve(b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength));
    };
    return resp;
  };

  // fetch spy: records EVERY call; only same-origin GETs are served (from disk).
  function fetchSpy(input, init) {
    const method = ((init && init.method) || (input && input.method) || 'GET').toUpperCase();
    const raw = typeof input === 'string' ? input : (input && input.url) || String(input);
    let url;
    try { url = new URL(raw, pageUrl); } catch (e) { harness.record(method, raw, 'fetch'); return Promise.reject(new TypeError('Failed to fetch')); }
    harness.record(method, url.href, 'fetch');
    if (opts.routes) {
      const r = opts.routes(url, method);
      if (r === 'reject') { return Promise.reject(new TypeError('Failed to fetch')); }
      if (r && Buffer.isBuffer(r.body)) { return Promise.resolve(makeResponse(r.status, r.body.toString('utf8'), r.body)); }
      if (r) { return Promise.resolve(makeResponse(r.status, typeof r.body === 'string' ? r.body : JSON.stringify(r.body))); }
    }
    if (url.origin !== ORIGIN) { return Promise.reject(new TypeError('Failed to fetch')); }
    if (method !== 'GET') { return Promise.resolve(makeResponse(405, '{"error":"harness: static server answers GET only"}')); }
    const f = fileFor(url.pathname);
    if (!f || !fs.existsSync(f) || !fs.statSync(f).isFile()) { return Promise.resolve(makeResponse(404, 'Not Found')); }
    return Promise.resolve(makeResponse(200, fs.readFileSync(f, 'utf8')));
  }
  class XHRSpy {
    open(method, url) { this._m = method; this._u = url; }
    setRequestHeader() {}
    send() { harness.record(this._m || 'GET', new URL(this._u, pageUrl).href, 'xhr'); }
    abort() {}
    addEventListener() {}
  }
  class WebSocketSpy { constructor(u) { harness.record('WEBSOCKET', u, 'websocket'); } send() {} close() {} addEventListener() {} }
  class EventSourceSpy { constructor(u) { harness.record('EVENTSOURCE', u, 'eventsource'); } close() {} addEventListener() {} }

  const location = {
    get href() { return pageUrl.href; }, get origin() { return pageUrl.origin; },
    get hostname() { return pageUrl.hostname; }, get pathname() { return pageUrl.pathname; },
    get search() { return pageUrl.search; },
    set search(v) { harness.record('NAVIGATE', '?' + String(v).replace(/^\?/, ''), 'navigation'); },
    set href(v) { harness.record('NAVIGATE', v, 'navigation'); },
    assign(v) { harness.record('NAVIGATE', v, 'navigation'); },
    replace(v) { harness.record('NAVIGATE', v, 'navigation'); },
    reload() { harness.record('NAVIGATE', '(reload)', 'navigation'); }
  };
  const navigator = {
    language: opts.language || 'en-US',
    sendBeacon(u) { harness.record('BEACON', new URL(u, pageUrl).href, 'beacon'); return true; }
  };
  const store = () => ({ getItem() { violations.push('storage read'); return null; }, setItem() { violations.push('storage write'); }, removeItem() {}, clear() {} });

  const sandbox = {
    document: doc, location, navigator,
    fetch: fetchSpy, XMLHttpRequest: XHRSpy, WebSocket: WebSocketSpy, EventSource: EventSourceSpy,
    localStorage: store(), sessionStorage: store(),
    // WebCrypto for the requirement presenter (node's own; a browser has window.crypto on
    // a secure origin). opts.crypto overrides it; null = absent, as on a plain-http LAN origin.
    crypto: Object.prototype.hasOwnProperty.call(opts, 'crypto') ? opts.crypto : globalThis.crypto,
    URL, URLSearchParams, console, setTimeout, clearTimeout, setInterval, clearInterval,
    Event, HTMLElement: Element, Node
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  sandbox.addEventListener = () => {};
  vm.createContext(sandbox);

  // Run the page's own <script src> tags, in document order, from msDir.
  const scripts = doc.querySelectorAll('script').map((s) => s.getAttribute('src')).filter(Boolean);
  for (const src of scripts) {
    const file = path.join(msDir, src);
    try {
      vm.runInContext(fs.readFileSync(file, 'utf8'), sandbox, { filename: file });
    } catch (e) {
      errors.push(src + ': ' + (e && e.stack ? e.stack.split('\n')[0] : String(e)));
    }
  }

  const page = {
    document: doc, window: sandbox, requests, violations, errors, scripts, pageUrl,
    byId: (id) => doc.getElementById(id),
    async settle(rounds) {
      for (let k = 0; k < (rounds || 30); k++) { await new Promise((r) => setImmediate(r)); }
    },
    visibleText: (node) => visibleText(node || doc.body),
    allText: (node) => (node || doc.body).textContent.replace(/\s+/g, ' ').trim(),
    serialize: (node, omit) => serialize(node || doc, omit),
    async click(node) {
      if (!node) { throw new Error('dom-harness: click on a missing element'); }
      node.click();
      await page.settle();
    }
  };
  await page.settle();
  return page;
}

module.exports = { loadShell, parseInto, serialize, visibleText, Document, Element, ORIGIN };
