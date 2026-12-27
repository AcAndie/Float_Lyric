// Manifest V3 Service Worker: relays YouTube CC & media state from content script to local Float Lyric app.
// Using background fetch avoids HTTPS -> HTTP Mixed Content / Private Network Access blocks in Chrome/Edge.

const BRIDGE_ENDPOINT = 'http://127.0.0.1:18973/update';

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (!message || message.type !== 'FLOAT_LYRIC_UPDATE') return;

  fetch(BRIDGE_ENDPOINT, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(message.payload),
  })
    .then(() => sendResponse({ ok: true }))
    .catch(() => sendResponse({ ok: false }));

  return true;
});
