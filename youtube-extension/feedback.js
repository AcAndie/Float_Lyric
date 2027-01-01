(function () {
  'use strict';
  const F = globalThis.FloatLyricFeedback;
  const $ = id => document.getElementById(id);
  const category = $('category'), note = $('note'), preview = $('reportPreview');
  let reports = [], selected = null, dirty = false, busy = false;
  for (const c of F.CATEGORIES) { const option = document.createElement('option'); option.value = c; option.textContent = c; category.append(option); }
  function setStatus(message, error = false) { $('status').textContent = message; $('status').classList.toggle('error', error); }
  function setBusy(value) {
    busy = value;
    for (const id of ['saveReport','copyReport','deleteReport','copyAll','category','note']) $(id).disabled = value;
    if (!value) $('copyAll').disabled = !reports.some(r => r.saved);
  }
  function label(r) { return r.browser?.title || r.native?.title || r.browser?.videoId || 'Chưa xác định bài'; }
  function current() { return selected ? {...selected, category: category.value, note: note.value.trim()} : null; }
  function renderDraft() {
    $('savedStatus').textContent = dirty ? 'Chưa lưu thay đổi' : selected?.saved ? 'Đã lưu nhận xét' : 'Đã chụp mốc · chưa lưu nhận xét';
    $('noteCount').textContent = `${note.value.length}/3000 ký tự`;
    if (selected) preview.value = F.formatReport(current());
  }
  function renderList() {
    $('reportList').replaceChildren();
    $('count').textContent = `(${reports.length}/${F.MAX_REPORTS})`;
    for (const r of reports) {
      const b = document.createElement('button'); b.type = 'button'; b.className = 'report-item';
      b.classList.toggle('active', r.id === selected?.id); b.setAttribute('aria-pressed', String(r.id === selected?.id));
      const title = document.createElement('strong'), meta = document.createElement('span');
      title.textContent = label(r); meta.textContent = `${F.time(r.browser?.position ?? r.native?.position)} · ${r.saved ? r.category || 'Đã lưu' : 'Nháp'}`;
      b.append(title,meta); b.addEventListener('click', () => { if (!busy && (!dirty || confirm('Bỏ thay đổi chưa lưu?'))) choose(r.id); });
      $('reportList').append(b);
    }
    $('copyAll').disabled = busy || !reports.some(r => r.saved);
  }
  function choose(id) {
    selected = reports.find(r => r.id === id) || null; dirty = false;
    $('empty').hidden = !!selected; $('editor').hidden = !selected;
    setStatus('');
    if (selected) {
      category.value = selected.category || ''; note.value = selected.note || '';
      $('trackTitle').textContent = label(selected);
      $('trackTime').textContent = F.time(selected.browser?.position ?? selected.native?.position);
      $('trackSource').textContent = selected.native?.source || 'Chưa xác minh';
      const link = F.makeLink(selected.browser?.videoId, selected.browser?.position, selected.browser?.site);
      $('trackLink').hidden = !link; if (link) $('trackLink').href = link; else $('trackLink').removeAttribute('href');
      $('contextWarning').hidden = !selected.nativeReason; $('contextWarning').textContent = selected.nativeReason;
      renderDraft();
    }
    renderList();
  }
  async function refresh() { reports = F.listReports(await chrome.storage.local.get(null)); renderList(); }
  async function save() {
    const draft = current(); if (!draft || !draft.category) throw new Error('Chọn loại phản hồi trước khi lưu.');
    const key = F.PREFIX + draft.id;
    const previous = (await chrome.storage.local.get(key))[key];
    if (!previous || previous.updatedAt !== selected.updatedAt) throw new Error('Ghi nhận đã thay đổi hoặc bị xóa ở tab khác. Tải lại trang trước khi sửa.');
    draft.saved = true; draft.updatedAt = new Date().toISOString();
    await chrome.storage.local.set({[key]: draft});
    selected = draft; dirty = false; await refresh(); renderDraft(); return draft;
  }
  async function copy(text) {
    try { await navigator.clipboard.writeText(text); }
    catch { preview.value = text; document.querySelector('.preview').open = true; preview.focus(); preview.select(); throw new Error('Trình duyệt không cho copy tự động. Nội dung đã được chọn, bấm Ctrl+C.'); }
  }
  async function action(fn) { if (busy) return; setBusy(true); try { await fn(); } catch (e) {setStatus(e.message || 'Thao tác thất bại.', true);} finally {setBusy(false);} }
  for (const input of [note,category]) input.addEventListener('input', () => { dirty = true; renderDraft(); });
  $('saveReport').addEventListener('click', () => void action(async () => {await save(); setStatus('Đã lưu nhận xét trên trình duyệt.');}));
  $('copyReport').addEventListener('click', () => void action(async () => {const draft = await save(); await copy(F.formatReport(draft)); setStatus('Đã lưu và copy báo cáo. Dán (Ctrl+V) để gửi.');}));
  $('copyAll').addEventListener('click', () => void action(async () => {
    if (dirty) await save(); await refresh();
    const saved = reports.filter(r => r.saved); if (!saved.length) throw new Error('Chưa có nhận xét đã lưu.');
    const text = saved.map(F.formatReport).join('\n\n----------------------------------------\n\n');
    try { await navigator.clipboard.writeText(text); setStatus(`Đã copy ${saved.length} báo cáo đã lưu.`); }
    catch { if (!selected) choose(saved[0].id); await copy(text); setStatus(`Đã copy ${saved.length} báo cáo đã lưu.`); }
  }));
  $('deleteReport').addEventListener('click', () => void action(async () => {
    if (!selected || !confirm('Xóa riêng ghi nhận này khỏi trình duyệt?')) return;
    await chrome.storage.local.remove(F.PREFIX + selected.id); dirty = false; await refresh(); choose(reports[0]?.id); setStatus('Đã xóa ghi nhận.');
  }));
  window.addEventListener('beforeunload', e => { if (dirty) { e.preventDefault(); e.returnValue = ''; } });
  void action(async () => { await refresh(); const id = new URL(location.href).searchParams.get('id'); choose(reports.some(r => r.id === id) ? id : reports[0]?.id); });
})();
