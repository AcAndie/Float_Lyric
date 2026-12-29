// On-demand Web Story & Article Reader Extractor + Clean Read Mode Overlay.
// Injected ONLY when the user triggers reading on the active tab (zero idle background overhead).
(function () {
  'use strict';

  if (typeof window.__floatLyricReaderCleanup === 'function') {
    try {
      window.__floatLyricReaderCleanup();
    } catch {
      // Ignore cleanup errors from invalidated context
    }
  }

  const IGNORED_TAGS = new Set([
    'SCRIPT',
    'STYLE',
    'NOSCRIPT',
    'IFRAME',
    'SVG',
    'CANVAS',
    'NAV',
    'HEADER',
    'FOOTER',
    'ASIDE',
    'FORM',
    'BUTTON',
    'SELECT',
    'INPUT',
    'TEXTAREA',
    'AUDIO',
    'VIDEO',
    'FIGURE',
    'FIGCAPTION',
  ]);

  const STORY_SELECTORS = [
    '#chapter-c',
    '.chapter-c',
    '#chapter-content',
    '.chapter-content',
    '.chapter_content',
    '#content-chapter',
    '.reading-content',
    '#chapter-detail',
    '.box-chap',
    '#contentbox',
    '#vung_doc',
    '.chapter-body',
    '.chap-content',
    '.entry-content',
    '.post-content',
    '.article-content',
    'article',
    'main',
  ];

  // Match standalone noise tokens (never match hyphenated layout wrappers like `has-sidebar` or `article-header-body`!)
  const NOISE_TOKEN_RE =
    /^(ads?|advert|banner|comment|comments|sidebar|widget|menu|nav|navbar|breadcrumb|breadcrumbs|share|social|related|recommend|footer|header|popup|modal|cookie|pagination|chapter-nav|chap-nav|site-header|site-footer|main-nav|top-nav|side-bar)$/i;

  function hasNoiseClassOrId(el) {
    const cls = typeof el.className === 'string' ? el.className : '';
    if (cls) {
      for (const tok of cls.split(/\s+/)) {
        if (tok && NOISE_TOKEN_RE.test(tok)) return true;
      }
    }
    const id = (el.id || '').trim();
    if (id && NOISE_TOKEN_RE.test(id)) return true;
    return false;
  }

  const BOILERPLATE_LINE_RE =
    /^(chương\s*(trước|sau|tiếp(\s*theo)?)|báo\s*lỗi(\s*chương)?|danh\s*sách\s*chương|bình\s*luận|quảng\s*cáo|nguồn\s*truyện|đọc\s*truyện\s*tại|previous\s*chapter|next\s*chapter|table\s*of\s*contents)\s*[:\-–—]?$/i;

  const NEXT_CHAP_SELECTORS = [
    'link[rel="next"]',
    'a[rel="next"]',
    '#next_chap',
    '.next-chap a',
    'a.next-chap',
    'a.next_chap',
    'a.btn-next',
    '.chap-nav a.next',
    '[data-action="next-chapter"]',
  ];

  const NEXT_TEXT_RE =
    /^(chương\s*(sau|tiếp(\s*theo)?)|tập\s*(sau|tiếp)|phần\s*(sau|tiếp)|trang\s*(sau|tiếp)|tiếp(\s*theo)?|next(\s*(chapter|page))?|›|»|→)$/i;

  let paraElements = [];
  let sentenceParaMap = [];
  let extractedSentences = [];
  let extractedTitle = '';
  let extractedNextUrl = '';
  let readModeHost = null;
  let readModeShadow = null;
  let readModeActiveIdx = -1;

  function isElementHidden(el) {
    if (!el || el.nodeType !== 1) return false;
    if (IGNORED_TAGS.has(el.tagName)) return true;
    if (el.hidden || el.getAttribute('aria-hidden') === 'true') return true;
    if (hasNoiseClassOrId(el)) return true;
    try {
      const st = window.getComputedStyle(el);
      if (
        st.display === 'none' ||
        st.visibility === 'hidden' ||
        parseFloat(st.opacity) < 0.05 ||
        parseFloat(st.fontSize) < 2
      ) {
        return true;
      }
    } catch {
      // Ignore style read failures
    }
    return false;
  }

  function cleanText(s) {
    return (s || '')
      .replace(/\u00A0/g, ' ')
      .replace(/[\u200B-\u200D\uFEFF]/g, '')
      .replace(/\s+/g, ' ')
      .trim();
  }

  function splitIntoSentences(rawText) {
    const text = cleanText(rawText);
    if (!text || text.length < 2 || BOILERPLATE_LINE_RE.test(text)) return [];

    // Split on natural Latin & CJK sentence boundaries (. ! ? … ; 。 ！ ？ ；) keeping quotes attached
    const rough = text.match(/[^.!?;…！？。；\n]+(?:[.!?;…！？。；]+["”’')\]」』》】]*|$)/g) || [text];
    const out = [];

    for (let seg of rough) {
      seg = cleanText(seg);
      if (!seg || seg.length < 2) continue;
      if (seg.length <= 175) {
        out.push(seg);
        continue;
      }

      // Break overly long sentences gently along commas, CJK commas, or spaces so TTS & Float Lyric stay crisp
      let rest = seg;
      while (rest.length > 175) {
        let cut = rest.lastIndexOf(', ', 165);
        if (cut < 55) cut = rest.lastIndexOf('，', 165);
        if (cut < 55) cut = rest.lastIndexOf('、', 165);
        if (cut < 55) cut = rest.lastIndexOf(' - ', 165);
        if (cut < 55) cut = rest.lastIndexOf(' ', 165);
        if (cut < 40) cut = 165;
        const head = cleanText(rest.slice(0, cut + 1));
        if (head) out.push(head);
        rest = cleanText(rest.slice(cut + 1));
      }
      if (rest) out.push(rest);
    }

    // Merge tiny trailing fragments (<20 chars for Latin, <4 chars for CJK) into the preceding sentence
    const merged = [];
    const hasCjkRe = /[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]/;
    for (const s of out) {
      const isCjk = hasCjkRe.test(s);
      const minLen = isCjk ? 4 : 20;
      if (
        merged.length > 0 &&
        s.length < minLen &&
        merged[merged.length - 1].length + s.length + 1 <= 185
      ) {
        const sep = isCjk && hasCjkRe.test(merged[merged.length - 1]) ? '' : ' ';
        merged[merged.length - 1] = `${merged[merged.length - 1]}${sep}${s}`;
      } else {
        merged.push(s);
      }
    }
    return merged;
  }

  function getVisibleTextLength(el) {
    if (!el || isElementHidden(el)) return 0;
    const raw = cleanText(el.innerText || el.textContent || '');
    return raw.length;
  }

  function findStoryContainer() {
    for (const sel of STORY_SELECTORS) {
      const candidates = document.querySelectorAll(sel);
      for (const el of candidates) {
        if (el.id === 'fl-read-mode-root') continue;
        if (getVisibleTextLength(el) >= 220) {
          return el;
        }
      }
    }

    // Readability-style density fallback across block containers
    // Pre-filter cheaply by tag/hidden/noise/textContent length BEFORE calling getComputedStyle/innerText!
    let bestEl = document.body;
    let bestScore = 0;
    const blocks = document.querySelectorAll('article, main, section, div');
    for (const el of blocks) {
      if (
        el.id === 'fl-read-mode-root' ||
        IGNORED_TAGS.has(el.tagName) ||
        el.hidden ||
        el.getAttribute('aria-hidden') === 'true' ||
        hasNoiseClassOrId(el)
      ) {
        continue;
      }
      if ((el.textContent || '').length < 240) continue;
      if (isElementHidden(el)) continue;
      const text = cleanText(el.innerText || '');
      if (text.length < 240) continue;
      const pCount = el.querySelectorAll('p').length;
      const links = el.querySelectorAll('a');
      let linkLen = 0;
      for (const a of links) {
        linkLen += (a.textContent || '').trim().length;
      }
      const linkRatio = linkLen / Math.max(1, text.length);
      if (linkRatio > 0.35) continue;
      const depthPenalty = el.querySelectorAll('div').length * 14;
      const score = text.length + pCount * 45 - linkLen * 1.8 - depthPenalty;
      if (score > bestScore) {
        bestScore = score;
        bestEl = el;
      }
    }
    return bestEl;
  }

  function collectBlocksFromContainer(container) {
    const blocks = [];
    let inlineBuf = '';
    let inlineAnchor = container;

    function flushInline() {
      const txt = cleanText(inlineBuf);
      inlineBuf = '';
      if (txt.length >= 2 && !BOILERPLATE_LINE_RE.test(txt)) {
        blocks.push({ text: txt, el: inlineAnchor });
      }
    }

    function walk(node) {
      if (!node) return;
      if (node.nodeType === 3) {
        const val = node.nodeValue || '';
        if (val) {
          // Concatenate inline text nodes naturally without injecting spurious spaces inside `<b>H</b>ello`
          inlineBuf += val;
          if (val.trim() && node.parentElement && node.parentElement !== container) {
            inlineAnchor = node.parentElement;
          }
        }
        return;
      }
      if (node.nodeType !== 1) return;
      if (node.id === 'fl-read-mode-root' || isElementHidden(node)) return;

      const tag = node.tagName;
      if (tag === 'BR') {
        flushInline();
        return;
      }

      const isBlock =
        tag === 'P' ||
        tag === 'DIV' ||
        tag === 'H1' ||
        tag === 'H2' ||
        tag === 'H3' ||
        tag === 'H4' ||
        tag === 'LI' ||
        tag === 'BLOCKQUOTE' ||
        tag === 'SECTION' ||
        tag === 'ARTICLE';

      if (isBlock) {
        flushInline();
        const prevAnchor = inlineAnchor;
        inlineAnchor = node;
        for (const child of node.childNodes) {
          walk(child);
        }
        flushInline();
        inlineAnchor = prevAnchor;
      } else {
        for (const child of node.childNodes) {
          walk(child);
        }
      }
    }

    walk(container);
    flushInline();
    return blocks;
  }

  function extractTitle() {
    const titleSelectors = [
      '.chapter-title',
      '.chap-title',
      'h1.chapter-title',
      'h2.chapter-title',
      'article h1',
      'main h1',
      'h1',
    ];
    for (const sel of titleSelectors) {
      const el = document.querySelector(sel);
      if (el && !isElementHidden(el)) {
        const t = cleanText(el.textContent);
        if (t.length >= 3 && t.length <= 160) return t;
      }
    }
    return cleanText(document.title.replace(/\s*[-|–—]\s*[^-|–—]+$/, '')) || document.title;
  }

  function isValidNavUrl(href) {
    if (!href) return false;
    try {
      const u = new URL(href, location.href);
      if (u.protocol !== 'http:' && u.protocol !== 'https:') return false;
      // Restrict next-chapter navigation strictly to same-origin to prevent ad/external hijack
      if (u.origin !== location.origin) return false;
      if (u.href === location.href || u.href === `${location.href}#`) return false;
      if (u.pathname === location.pathname && u.search === location.search) return false;
      return true;
    } catch {
      return false;
    }
  }

  function findNextChapterUrl() {
    for (const sel of NEXT_CHAP_SELECTORS) {
      const el = document.querySelector(sel);
      if (!el) continue;
      if (el.tagName !== 'LINK' && isElementHidden(el)) continue;
      if (el.classList?.contains('disabled') || el.hasAttribute('disabled')) continue;
      const href = el.getAttribute('href');
      if (isValidNavUrl(href)) {
        return new URL(href, location.href).href;
      }
    }

    const anchors = document.querySelectorAll('a[href]');
    for (const a of anchors) {
      if (a.classList?.contains('disabled') || isElementHidden(a)) continue;
      const txt = cleanText(a.textContent || a.getAttribute('title') || a.getAttribute('aria-label') || '');
      if (!txt || txt.length > 36) continue;
      if (NEXT_TEXT_RE.test(txt)) {
        const href = a.getAttribute('href');
        if (isValidNavUrl(href)) {
          return new URL(href, location.href).href;
        }
      }
    }
    return '';
  }

  function detectLangHint(sampleText) {
    if (/[ăâđêôơưàáạảãầấậẩẫằắặẳẵèéẹẻẽềếệểễìíịỉĩòóọỏõồốộổỗờớợởỡùúụủũừứựửữỳýỵỷỹ]/i.test(sampleText)) {
      return 'vi';
    }
    const htmlLang = (document.documentElement.lang || '').toLowerCase();
    if (htmlLang.startsWith('vi')) return 'vi';
    if (htmlLang.startsWith('en')) return 'en';
    if (htmlLang.startsWith('ja')) return 'ja';
    if (htmlLang.startsWith('zh')) return 'zh';
    if (htmlLang.startsWith('ko')) return 'ko';
    return 'vi';
  }

  function extractChapter(fromSelection = false) {
    paraElements = [];
    sentenceParaMap = [];
    extractedSentences = [];

    extractedTitle = extractTitle();
    extractedNextUrl = findNextChapterUrl();

    const sel = window.getSelection();
    const selText = sel ? cleanText(sel.toString()) : '';
    if (fromSelection && selText.length >= 2) {
      const sentences = splitIntoSentences(selText);
      const anchorEl =
        sel.anchorNode?.nodeType === 1 ? sel.anchorNode : sel.anchorNode?.parentElement || null;
      paraElements = anchorEl ? [anchorEl] : [];
      extractedSentences = sentences;
      sentenceParaMap = sentences.map(() => (anchorEl ? 0 : -1));
      return {
        ok: sentences.length > 0,
        title: extractedTitle,
        hostname: location.hostname,
        lang: detectLangHint(sentences.slice(0, 5).join(' ')),
        sentences,
        nextUrl: extractedNextUrl,
        fromSelection: true,
      };
    }

    const container = findStoryContainer();
    const blocks = collectBlocksFromContainer(container);

    // Prepend chapter title as first spoken line if not already identical to block 0
    if (
      extractedTitle &&
      blocks.length > 0 &&
      !blocks[0].text.toLowerCase().includes(extractedTitle.toLowerCase().slice(0, 20))
    ) {
      extractedSentences.push(extractedTitle);
      sentenceParaMap.push(-1);
    }

    for (const blk of blocks) {
      const parts = splitIntoSentences(blk.text);
      if (parts.length === 0) continue;
      const paraIdx = paraElements.length;
      paraElements.push(blk.el);
      for (const s of parts) {
        extractedSentences.push(s);
        sentenceParaMap.push(paraIdx);
      }
    }

    return {
      ok: extractedSentences.length > 0,
      title: extractedTitle,
      hostname: location.hostname,
      lang: detectLangHint(extractedSentences.slice(0, 8).join(' ')),
      sentences: extractedSentences,
      nextUrl: extractedNextUrl,
      fromSelection: false,
    };
  }

  // ---- Page Highlight & Clean Read Mode Overlay (Shadow DOM isolated) ----

  function ensurePageHighlightStyle() {
    if (document.getElementById('fl-tts-page-style')) return;
    const style = document.createElement('style');
    style.id = 'fl-tts-page-style';
    style.textContent = `
      .fl-tts-active-para {
        outline: 2px solid rgba(94, 234, 212, 0.72) !important;
        background: rgba(20, 184, 166, 0.13) !important;
        border-radius: 6px !important;
        transition: background 0.2s ease, outline-color 0.2s ease !important;
      }
    `;
    (document.head || document.documentElement).appendChild(style);
  }

  function clearPageHighlight() {
    document.querySelectorAll('.fl-tts-active-para').forEach((el) => {
      el.classList.remove('fl-tts-active-para');
    });
  }

  function closeReadMode() {
    if (readModeHost) {
      readModeHost.remove();
      readModeHost = null;
      readModeShadow = null;
      readModeActiveIdx = -1;
    }
  }

  function safeSend(payload) {
    try {
      const res = chrome.runtime.sendMessage(payload);
      if (res && typeof res.then === 'function') {
        return res.catch(() => null);
      }
      return Promise.resolve(res ?? null);
    } catch {
      // Extension context may be invalidated on reload
      return Promise.resolve(null);
    }
  }

  function ensureReadModeOverlay(title, sentences, nextUrl) {
    if (readModeHost && readModeShadow) return;

    readModeHost = document.createElement('div');
    readModeHost.id = 'fl-read-mode-root';
    readModeHost.style.cssText =
      'position:fixed;inset:0;z-index:2147483640;display:block;pointer-events:auto;';
    readModeShadow = readModeHost.attachShadow({ mode: 'closed' });

    const style = document.createElement('style');
    style.textContent = `
      :host { all: initial; font-family: "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif; }
      .shell {
        position: fixed; inset: 0; background: #090f1d; color: #e2e8f0;
        display: flex; flex-direction: column; overflow: hidden;
      }
      .bar {
        display: flex; align-items: center; justify-content: space-between; gap: 12px;
        padding: 12px 22px; background: rgba(15, 23, 42, 0.94);
        border-bottom: 1px solid rgba(125, 211, 252, 0.18); flex-shrink: 0;
      }
      .bar-title {
        font-size: 14px; font-weight: 600; color: #7dd3fc;
        white-space: nowrap; overflow: hidden; text-overflow: ellipsis; max-width: 55vw;
      }
      .bar-meta { font-size: 12px; color: #94a3b8; margin-right: auto; }
      .bar-actions { display: flex; gap: 8px; }
      button {
        border: 1px solid rgba(148, 163, 184, 0.25); background: rgba(30, 41, 59, 0.9);
        color: #f1f5f9; border-radius: 8px; padding: 6px 12px; font-size: 12px;
        cursor: pointer; transition: background 0.15s, border-color 0.15s;
      }
      button:hover { background: rgba(51, 65, 85, 0.95); border-color: rgba(125, 211, 252, 0.55); }
      button.primary { background: rgba(14, 165, 233, 0.24); border-color: rgba(125, 211, 252, 0.5); color: #e0f2fe; }
      .bar-err {
        display: none; padding: 8px 22px; font-size: 12px; color: #fda4af;
        background: rgba(159, 18, 57, 0.25); border-bottom: 1px solid rgba(251, 113, 133, 0.35);
        flex-shrink: 0;
      }
      .scroll {
        flex: 1; overflow-y: auto; padding: 28px 20px 96px;
        scroll-behavior: smooth;
      }
      .article { max-width: 740px; margin: 0 auto; }
      h1 {
        font-size: 24px; line-height: 1.35; margin: 0 0 22px; color: #f8fafc;
        font-weight: 700;
      }
      .sent {
        font-size: 19px; line-height: 1.85; color: #cbd5e1;
        padding: 5px 10px; margin: 4px 0; border-radius: 8px;
        cursor: pointer; transition: background 0.18s, color 0.18s;
      }
      .sent:hover { background: rgba(148, 163, 184, 0.10); color: #f8fafc; }
      .sent.active {
        background: rgba(56, 189, 248, 0.18);
        box-shadow: inset 3px 0 0 #5eead4;
        color: #ffffff;
      }
    `;

    const shell = document.createElement('div');
    shell.className = 'shell';
    if (typeof shell.setAttribute === 'function') {
      shell.setAttribute('role', 'dialog');
      shell.setAttribute('aria-modal', 'true');
      shell.setAttribute('aria-label', title || 'Float Lyric Read Mode');
    }

    const bar = document.createElement('div');
    bar.className = 'bar';
    const titleEl = document.createElement('div');
    titleEl.className = 'bar-title';
    titleEl.textContent = title || 'Float Lyric Read Mode';

    const metaEl = document.createElement('div');
    metaEl.className = 'bar-meta';
    metaEl.id = 'fl-rm-meta';
    metaEl.textContent = `${sentences.length} câu`;

    const actions = document.createElement('div');
    actions.className = 'bar-actions';

    const errBanner = document.createElement('div');
    errBanner.className = 'bar-err';
    errBanner.id = 'fl-rm-err';

    if (nextUrl) {
      const nextBtn = document.createElement('button');
      nextBtn.className = 'primary';
      nextBtn.textContent = 'Chương sau →';
      nextBtn.addEventListener('click', async () => {
        errBanner.style.display = 'none';
        const res = await safeSend({ type: 'FL_TTS_NEXT_CHAPTER' });
        if (res && !res.ok && res.error) {
          errBanner.textContent = `⚠ ${res.error}`;
          errBanner.style.display = 'block';
        }
      });
      actions.appendChild(nextBtn);
    }

    const closeBtn = document.createElement('button');
    closeBtn.textContent = 'Đóng Read Mode (Esc)';
    closeBtn.addEventListener('click', () => {
      closeReadMode();
      safeSend({ type: 'FL_TTS_READ_MODE_CLOSED' });
    });
    actions.appendChild(closeBtn);

    bar.append(titleEl, metaEl, actions);

    const scroll = document.createElement('div');
    scroll.className = 'scroll';
    const article = document.createElement('div');
    article.className = 'article';

    const h1 = document.createElement('h1');
    h1.textContent = title || document.title;
    article.appendChild(h1);

    sentences.forEach((s, idx) => {
      const p = document.createElement('div');
      p.className = 'sent';
      p.dataset.idx = String(idx);
      p.textContent = s;
      p.addEventListener('click', () => {
        safeSend({ type: 'FL_TTS_JUMP', index: idx });
      });
      article.appendChild(p);
    });

    scroll.appendChild(article);
    shell.append(bar, errBanner, scroll);
    readModeShadow.append(style, shell);
    document.documentElement.appendChild(readModeHost);
    try {
      if (typeof closeBtn.focus === 'function') closeBtn.focus();
    } catch {
      // Ignore focus errors on restricted pages
    }
  }

  function onKeyDown(e) {
    if (e.key === 'Escape' && readModeHost) {
      closeReadMode();
      safeSend({ type: 'FL_TTS_READ_MODE_CLOSED' });
    }
  }
  window.addEventListener('keydown', onKeyDown);

  function applyHighlight(index, readMode, highlightPage = true) {
    if (readMode) {
      clearPageHighlight();
      ensureReadModeOverlay(extractedTitle, extractedSentences, extractedNextUrl);
      if (readModeShadow) {
        if (readModeActiveIdx >= 0) {
          const prev = readModeShadow.querySelector(`.sent[data-idx="${readModeActiveIdx}"]`);
          if (prev) prev.classList.remove('active');
        }
        const curr = readModeShadow.querySelector(`.sent[data-idx="${index}"]`);
        if (curr) {
          curr.classList.add('active');
          curr.scrollIntoView({ behavior: 'smooth', block: 'center' });
        }
        const meta = readModeShadow.getElementById('fl-rm-meta');
        if (meta) {
          meta.textContent = `Câu ${index + 1} / ${extractedSentences.length}`;
        }
        readModeActiveIdx = index;
      }
      return;
    }

    closeReadMode();
    clearPageHighlight();
    if (!highlightPage) return;

    ensurePageHighlightStyle();
    const paraIdx = sentenceParaMap[index];
    if (typeof paraIdx === 'number' && paraIdx >= 0 && paraElements[paraIdx]) {
      const el = paraElements[paraIdx];
      el.classList.add('fl-tts-active-para');
      try {
        el.scrollIntoView({ behavior: 'smooth', block: 'center' });
      } catch {
        // Ignore scroll errors
      }
    }
  }

  function onMessage(msg, _sender, sendResponse) {
    if (!msg || !msg.type) return;

    if (msg.type === 'FL_READER_EXTRACT') {
      clearPageHighlight();
      const result = extractChapter(Boolean(msg.fromSelection));
      if (result.ok && msg.readMode) {
        ensureReadModeOverlay(result.title, result.sentences, result.nextUrl);
      }
      sendResponse(result);
      return false;
    }

    if (msg.type === 'FL_READER_HIGHLIGHT') {
      applyHighlight(msg.index, Boolean(msg.readMode), msg.highlightPage !== false);
      sendResponse({ ok: true });
      return false;
    }

    if (msg.type === 'FL_READER_SET_MODE') {
      const hl = msg.highlightPage !== false;
      if (msg.readMode && extractedSentences.length > 0) {
        ensureReadModeOverlay(extractedTitle, extractedSentences, extractedNextUrl);
        if (typeof msg.index === 'number' && msg.index >= 0) {
          applyHighlight(msg.index, true, hl);
        }
      } else {
        closeReadMode();
        if (typeof msg.index === 'number' && msg.index >= 0) {
          applyHighlight(msg.index, false, hl);
        } else {
          clearPageHighlight();
        }
      }
      sendResponse({ ok: true });
      return false;
    }

    if (msg.type === 'FL_READER_PROBE_NEXT') {
      const nextUrl = extractedNextUrl || findNextChapterUrl();
      sendResponse({ ok: true, nextUrl });
      return false;
    }

    if (msg.type === 'FL_READER_CLEAR') {
      clearPageHighlight();
      if (msg.closeOverlay) {
        closeReadMode();
      }
      sendResponse({ ok: true });
      return false;
    }
  }

  chrome.runtime.onMessage.addListener(onMessage);

  window.__floatLyricReaderCleanup = () => {
    clearPageHighlight();
    document.getElementById('fl-tts-page-style')?.remove();
    closeReadMode();
    window.removeEventListener('keydown', onKeyDown);
    try {
      chrome.runtime.onMessage.removeListener(onMessage);
    } catch {
      // Extension context may already be invalidated on reload
    }
  };
})();
