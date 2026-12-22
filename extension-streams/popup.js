const $ = id => document.getElementById(id);
const listEl = $('list'), countEl = $('count'), onlyEl = $('onlyPlayable'), qEl = $('q');
let trafficAll = [], playableAll = [], shown = [], currentTabId = -1, tabInfo = null;

function esc(s) {
  return String(s == null ? '' : s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}
function isPlayable(t) { return t.kind === 'm3u8' || t.kind === 'mp4' || t.kind === 'mpd'; }
async function send(type, tabId) {
  try { return await chrome.runtime.sendMessage({ type: type, tabId: tabId }); } catch (e) { return null; }
}
async function refresh() {
  listEl.innerHTML = '<p class="muted">Cargando…</p>';
  currentTabId = -1; tabInfo = null;
  try {
    const tabs = await chrome.tabs.query({ active: true, currentWindow: true });
    if (tabs && tabs[0]) { currentTabId = tabs[0].id; tabInfo = { url: tabs[0].url || '', title: tabs[0].title || '' }; }
  } catch (e) {}
  let r = await send('getTraffic', currentTabId);
  if (!r || !r.traffic || !r.traffic.length) r = await send('getTraffic', -1);
  trafficAll = (r && r.traffic) || [];
  playableAll = (r && r.playable) || [];
  render();
}
function entryHtml(t, i) {
  const badge = t.kind ? String(t.kind).toUpperCase() : (t.type || '?').toUpperCase();
  const cls = t.kind ? 'k-' + t.kind : 'k-segment';
  const meth = t.method ? '<b>' + esc(t.method) + '</b> ' : '';
  const status = t.status ? ' · HTTP ' + t.status : (t.error ? ' · ' + esc(t.error) : '');
  const time = t.time ? new Date(t.time).toLocaleTimeString() : '';
  const det = {
    url: t.url, type: t.type || '', kind: t.kind || null, tabId: t.tabId,
    initiator: t.initiator || '', documentUrl: t.documentUrl || '', source: t.source || '',
    durationMs: t.durationMs || 0, transferSize: t.transferSize || 0,
    reqHeaders: t.reqHeaders || {}, respHeaders: t.respHeaders || {}, error: t.error || ''
  };
  return '<div class="item"><div class="top"><span class="badge ' + cls + '">' + esc(badge) + '</span>' +
    '<span class="t">' + esc(time) + status + '</span></div>' +
    '<div class="url" title="' + esc(t.url) + '">' + meth + esc(t.url) + '</div>' +
    '<details><summary>Detalle (cabeceras)</summary><pre>' + esc(JSON.stringify(det, null, 1)) + '</pre></details>' +
    '<div class="actions"><button data-copy="' + i + '">Copiar URL</button></div></div>';
}
function render() {
  const q = (qEl.value || '').toLowerCase().trim();
  const only = onlyEl.checked;
  shown = trafficAll.filter(t => {
    if (only && !isPlayable(t)) return false;
    if (!q) return true;
    const hay = ((t.method || '') + ' ' + (t.url || '') + ' ' + (t.type || '') + ' ' + (t.kind || '') + ' ' + (t.status || '')).toLowerCase();
    return hay.indexOf(q) >= 0;
  }).slice(0, 150);
  countEl.textContent = trafficAll.length + ' peticiones · ' + playableAll.length + ' jugables';
  if (!shown.length) {
    listEl.innerHTML = '<p class="muted">Nada que mostrar con ese filtro. Recarga la página, deja que cargue unos segundos y pulsa ↻ Actualizar.</p>';
    return;
  }
  listEl.innerHTML = shown.map(entryHtml).join('');
  listEl.querySelectorAll('[data-copy]').forEach(b => {
    b.onclick = async () => {
      const t = shown[+b.dataset.copy];
      try { await navigator.clipboard.writeText(t.url); b.textContent = '¡Copiada!'; }
      catch (e) { b.textContent = 'Error'; }
      setTimeout(() => { b.textContent = 'Copiar URL'; }, 1200);
    };
  });
}
function playableUrlsChronological(list) {
  const seen = new Set(), out = [];
  for (let i = list.length - 1; i >= 0; i--) {
    const t = list[i];
    if (isPlayable(t) && !seen.has(t.url)) { seen.add(t.url); out.push(t.url); }
  }
  return out;
}
function countsByType(list) {
  const o = {};
  for (const t of list) { const k = t.type || '?'; o[k] = (o[k] || 0) + 1; }
  return o;
}
async function downloadJson(payload, filename) {
  const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  try { await chrome.downloads.download({ url: url, filename: filename, saveAs: true }); }
  catch (e) {
    const a = document.createElement('a');
    a.href = url; a.download = filename; a.click();
  }
  setTimeout(() => URL.revokeObjectURL(url), 5000);
}
async function exportJson(playableOnly) {
  let r = await send('getTraffic', currentTabId >= 0 ? currentTabId : -1);
  let list = (r && r.traffic) || trafficAll;
  if (!list.length) { const r2 = await send('getTraffic', -1); list = (r2 && r2.traffic) || []; }
  const chrono = list.slice().reverse();
  const requests = playableOnly ? chrono.filter(isPlayable) : chrono;
  const stamp = new Date().toISOString().replace(/[:.]/g, '-');
  const payload = {
    tool: 'Stream Sniffer', version: '2.0.0', exportedAt: new Date().toISOString(),
    exportContext: {
      tabId: currentTabId,
      tabUrl: tabInfo ? tabInfo.url : '',
      tabTitle: tabInfo ? tabInfo.title : '',
      playableOnly: playableOnly
    },
    total: requests.length,
    totalAllCaptured: chrono.length,
    countsByType: countsByType(requests),
    playable: playableUrlsChronological(chrono),
    requests: requests
  };
  await downloadJson(payload, 'stream-sniffer-' + (playableOnly ? 'jugables-' : 'todo-') + stamp + '.json');
}
$('exportAll').onclick = () => exportJson(false);
$('exportPlayable').onclick = () => exportJson(true);
$('refresh').onclick = refresh;
onlyEl.onchange = render;
qEl.oninput = render;
$('clear').onclick = async () => { await send('clearTraffic', currentTabId); refresh(); };
refresh();
