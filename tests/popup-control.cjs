// Verifies L3: popup.js displays clear feedback when /control or /diagnostics is rejected (e.g. 403/504)
// and recovers btnCheckUpdate state instead of staying stuck on "Đang kiểm tra...".
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const popupHtml = fs.readFileSync(require.resolve('../youtube-extension/popup.html'), 'utf8');
const popupJs = fs.readFileSync(require.resolve('../youtube-extension/popup.js'), 'utf8');

class FakeClassList {
  constructor() { this.set = new Set(); }
  add(...xs) { xs.forEach((x) => this.set.add(x)); }
  remove(...xs) { xs.forEach((x) => this.set.delete(x)); }
  toggle(x, force) {
    if (force === undefined) {
      if (this.set.has(x)) this.set.delete(x); else this.set.add(x);
    } else if (force) this.set.add(x);
    else this.set.delete(x);
  }
  contains(x) { return this.set.has(x); }
}

class FakeEl {
  constructor(id) {
    this.id = id;
    this.value = '';
    this.textContent = '';
    this.title = '';
    this.checked = false;
    this.disabled = false;
    this.open = false;
    this.innerHTML = '';
    this.dataset = {};
    this.style = {};
    this.classList = new FakeClassList();
    this.handlers = {};
  }
  addEventListener(type, fn) { (this.handlers[type] ||= []).push(fn); }
  fire(type, ev = {}) { (this.handlers[type] || []).forEach((fn) => fn({ preventDefault() {}, stopPropagation() {}, ...ev })); }
  setAttribute() {}
  removeAttribute() {}
  querySelector() { return null; }
  querySelectorAll() { return []; }
  appendChild() {}
  focus() {}
}

const ids = [...popupHtml.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]);
assert.ok(ids.includes('controlErrorBanner'), 'popup.html must provide #controlErrorBanner for rejected /control commands');

const els = new Map();
const getEl = (id) => {
  if (!els.has(id)) els.set(id, new FakeEl(id));
  return els.get(id);
};

let nextControlResponse = { ok: false, status: 403, body: { ok: false, error: 'extension_origin_required' } };
let nextDiagResponse = { ok: false, status: 403, body: { ok: false, error: 'extension_origin_mismatch' } };

const ctx = vm.createContext({
  URL,
  AbortSignal: { timeout: () => undefined },
  crypto: { randomUUID: () => 'test-uuid' },
  setTimeout: () => 1,
  clearTimeout: () => {},
  setInterval: () => 1,
  clearInterval: () => {},
  navigator: { clipboard: { writeText: async () => {} } },
  window: { addEventListener() {} },
  document: {
    activeElement: null,
    documentElement: { style: { setProperty() {} } },
    getElementById: getEl,
    querySelector: () => null,
    querySelectorAll: () => [],
    createElement: () => new FakeEl('dyn'),
    createDocumentFragment: () => ({ appendChild() {} }),
  },
  chrome: {
    runtime: {
      getManifest: () => ({ version: '1.7.0' }),
      getURL: (p) => `chrome-extension://test/${p}`,
      sendMessage: (_m, cb) => cb && cb({ ok: true }),
      lastError: null,
    },
    tabs: { query: async () => [], create: async () => {}, sendMessage: async () => ({ ok: true }) },
    storage: { local: { get: async () => ({}), set: async () => {} } },
  },
  fetch: async (url) => {
    if (String(url).endsWith('/state')) {
      return { ok: true, status: 200, json: async () => ({ ok: true, trackTitle: 'Demo', updateStatus: {} }) };
    }
    if (String(url).endsWith('/control')) {
      return { ok: nextControlResponse.ok, status: nextControlResponse.status, json: async () => nextControlResponse.body };
    }
    if (String(url).endsWith('/diagnostics')) {
      return { ok: nextDiagResponse.ok, status: nextDiagResponse.status, json: async () => nextDiagResponse.body };
    }
    return { ok: false, status: 404, json: async () => ({ ok: false }) };
  },
});

vm.runInContext(popupJs, ctx);

const flush = () => new Promise((r) => setImmediate(r));

(async () => {
  await flush();
  await flush();

  // 1. Clicking btnCheckUpdate when /control returns 403 must surface error and unstick button!
  getEl('btnCheckUpdate').fire('click');
  await flush();
  await flush();
  assert.equal(getEl('btnCheckUpdate').disabled, false, 'btnCheckUpdate must re-enable after 403 error');
  assert.equal(getEl('btnCheckUpdateLabel').textContent, 'Kiểm tra cập nhật', 'btnCheckUpdateLabel must restore after error');
  assert.ok(!getEl('controlErrorBanner').classList.contains('hidden'), 'controlErrorBanner must be visible on 403');
  assert.ok(getEl('controlErrorBanner').textContent.includes('403'), 'controlErrorBanner must show HTTP 403 reason');

  // 2. Subsequent successful /control clears controlErrorBanner
  nextControlResponse = { ok: true, status: 200, body: { ok: true, trackTitle: 'Demo', updateStatus: {} } };
  getEl('btnAppClearCache').fire('click');
  await flush();
  await flush();
  assert.ok(getEl('controlErrorBanner').classList.contains('hidden'), 'controlErrorBanner must hide after next successful control');

  // 3. Clicking btnCopyFeedback when /diagnostics returns 403 must surface HTTP 403 clearly
  getEl('btnCopyFeedback').fire('click');
  await flush();
  await flush();
  assert.ok(getEl('feedbackInlineMsg').textContent.includes('403'), 'feedbackInlineMsg must include HTTP 403 status');

  // 4. H6: Hybrid CC with 0 anchors / 1.0x / 0ms enables btnResetTimeMap and btnSaveWarpedLrc
  nextControlResponse = {
    ok: true,
    status: 200,
    body: {
      ok: true,
      trackTitle: 'Hybrid Demo',
      isHybridCc: true,
      anchorsCount: 0,
      lyricRate: 1.0,
      currentOffsetMs: 0,
      syncPreviewLines: [{ idx: 0, startSec: 5.0, text: 'Line one' }],
      updateStatus: {},
    },
  };
  getEl('btnAppClearCache').fire('click');
  await flush();
  await flush();
  assert.equal(getEl('btnResetTimeMap').disabled, false, 'Hybrid CC must enable btnResetTimeMap');
  assert.equal(getEl('btnSaveWarpedLrc').disabled, false, 'Hybrid CC must enable btnSaveWarpedLrc');
  assert.equal(getEl('remixStatusBadge').textContent, 'Hybrid CC');

  nextControlResponse = {
    ok: true,
    status: 200,
    body: {
      ok: true,
      trackTitle: 'Normal Demo',
      isHybridCc: false,
      anchorsCount: 0,
      lyricRate: 1.0,
      currentOffsetMs: 0,
      syncPreviewLines: [{ idx: 0, startSec: 5.0, text: 'Line one' }],
      updateStatus: {},
    },
  };
  getEl('btnAppClearCache').fire('click');
  await flush();
  await flush();
  assert.equal(getEl('btnResetTimeMap').disabled, true, 'Non-Hybrid identity map disables btnResetTimeMap');
  assert.equal(getEl('btnSaveWarpedLrc').disabled, true, 'Non-Hybrid identity map disables btnSaveWarpedLrc');

  console.log('Popup control error, diagnostics, and Hybrid CC UI checks passed');
})().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
