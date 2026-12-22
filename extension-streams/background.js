// Stream Sniffer v2: captura TODO el trafico.
// - webRequest: una entrada por requestId, fusionando onBeforeRequest,
//   onSendHeaders, onHeadersReceived, onCompleted y onErrorOccurred
//   (metodo, URL, tipo, estado, tiempos y cabeceras req/resp).
// - hook de pagina (fetch/XHR/perf/DOM) via content script, con dedupe
//   ventana de 4s frente a lo ya capturado por webRequest.
// La exportacion a JSON se hace desde el popup (getTraffic + downloads).
const MAX_TRAFFIC = 2500;
const MAX_STREAMS = 400;
let traffic = [];
let playable = [];
let inflight = new Map();
const loadP = (async () => {
  try {
    const r = await chrome.storage.local.get(['trafficV2', 'streamsV1']);
    if (Array.isArray(r.trafficV2)) traffic = r.trafficV2.slice(-MAX_TRAFFIC);
    if (Array.isArray(r.streamsV1)) playable = r.streamsV1.filter(s => s.kind !== 'segment');
  } catch (e) {}
})();
let persistTimer = 0;
function schedulePersist() {
  if (persistTimer) return;
  persistTimer = setTimeout(async () => {
    persistTimer = 0;
    try { await chrome.storage.local.set({ trafficV2: traffic.slice(-MAX_TRAFFIC), streamsV1: playable.slice(-MAX_STREAMS) }); } catch (e) {}
  }, 1500);
}
function kindOf(url, ct) {
  // Solo manda la extension del PATH (v1.1.0): una query con
  // "mu=...master.m3u8" o un ".webmanifest" no cuentan como stream.
  let path = '';
  try { path = new URL(url).pathname.toLowerCase(); }
  catch (e) { path = String(url || '').toLowerCase().split('?')[0]; }
  const m = path.match(/\.([a-z0-9]+)$/);
  const ext = m ? m[1] : '';
  if (ext === 'm3u8') return 'm3u8';
  if (ext === 'mpd') return 'mpd';
  if (ext === 'mp4' || ext === 'webm' || ext === 'mov' || ext === 'mkv') return 'mp4';
  if (ext === 'ts' || ext === 'm4s' || ext === 'aac' || ext === 'm4a' || ext === 'vtt') return 'segment';
  if (ext) return null;
  ct = ct || '';
  if (ct.includes('mpegurl')) return 'm3u8';
  if (ct.includes('dash+xml')) return 'mpd';
  if (ct.startsWith('video/')) return 'mp4';
  return null;
}
function headersObj(headers) {
  const o = {};
  if (!headers) return o;
  for (const h of headers) o[h.name.toLowerCase()] = String(h.value || '').slice(0, 1000);
  return o;
}
function clip(s, n) { s = String(s || ''); return s.length > n ? s.slice(0, n) : s; }
function updateBadge() {
  try {
    chrome.action.setBadgeText({ text: playable.length ? String(playable.length) : '' });
    chrome.action.setBadgeBackgroundColor({ color: '#d40000' });
  } catch (e) {}
}
function pushTraffic(e) {
  traffic.push(e);
  if (traffic.length > MAX_TRAFFIC) traffic.splice(0, traffic.length - MAX_TRAFFIC);
  if (e.kind && e.kind !== 'segment' && !playable.some(s => s.url === e.url)) {
    playable.push({
      url: e.url, kind: e.kind, tabId: e.tabId, initiator: e.initiator || '',
      referer: (e.reqHeaders && e.reqHeaders.referer) || '',
      ua: (e.reqHeaders && e.reqHeaders['user-agent']) || '',
      ct: (e.respHeaders && e.respHeaders['content-type']) || '',
      status: e.status || 0, time: e.time
    });
    if (playable.length > MAX_STREAMS) playable.splice(0, playable.length - MAX_STREAMS);
  }
  schedulePersist();
  updateBadge();
}
function newEntry(d) {
  const e = {
    id: d.requestId, time: Math.round(d.timeStamp || Date.now()), endTime: 0, durationMs: 0,
    method: d.method || '', url: clip(d.url, 4000), type: d.type || '',
    tabId: d.tabId, initiator: d.initiator || '', documentUrl: d.documentUrl || '',
    frameId: d.frameId, status: 0, error: '', kind: null,
    reqHeaders: {}, respHeaders: {}, source: 'webRequest'
  };
  inflight.set(d.requestId, e);
  return e;
}
function getInflight(d) { return inflight.get(d.requestId) || newEntry(d); }
function finalize(d) {
  const e = inflight.get(d.requestId);
  if (!e) return;
  inflight.delete(d.requestId);
  if (d.statusCode) e.status = d.statusCode;
  if (d.error) e.error = d.error;
  e.endTime = Math.round(d.timeStamp || Date.now());
  e.durationMs = Math.max(0, e.endTime - e.time);
  e.kind = kindOf(e.url, e.respHeaders['content-type'] || '');
  pushTraffic(e);
}
chrome.webRequest.onBeforeRequest.addListener(d => { newEntry(d); }, { urls: ['*://*/*'] });
chrome.webRequest.onSendHeaders.addListener(d => {
  const e = getInflight(d);
  e.reqHeaders = headersObj(d.requestHeaders);
  if (!e.method) e.method = d.method || '';
}, { urls: ['*://*/*'] }, ['requestHeaders']);
chrome.webRequest.onHeadersReceived.addListener(d => {
  const e = getInflight(d);
  if (d.statusCode) e.status = d.statusCode;
  e.respHeaders = headersObj(d.responseHeaders);
  e.fromCache = !!d.fromCache;
  if (d.redirectUrl) e.redirectUrl = clip(d.redirectUrl, 2000);
}, { urls: ['*://*/*'] }, ['responseHeaders']);
chrome.webRequest.onCompleted.addListener(d => { getInflight(d); finalize(d); }, { urls: ['*://*/*'] });
chrome.webRequest.onErrorOccurred.addListener(d => { finalize(d); }, { urls: ['*://*/*'] });
chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  if (!msg || !msg.type) return;
  if (msg.type === 'captured') {
    const url = String(msg.url || '');
    if (!url || url.startsWith('data:') || url.startsWith('blob:')) return;
    const now = Date.now();
    // Dedupe frente a webRequest: si la misma URL salio hace <4s, ya esta.
    for (let i = traffic.length - 1; i >= 0 && i > traffic.length - 50; i--) {
      const t = traffic[i];
      if (t.url === url && Math.abs(now - t.time) < 4000) return;
    }
    pushTraffic({
      id: 'hook-' + now + '-' + Math.random().toString(36).slice(2, 8),
      time: now, endTime: now, durationMs: 0,
      method: msg.method || '', url: clip(url, 4000),
      type: msg.via || 'hook', kind: kindOf(url, msg.ct || ''),
      tabId: sender.tab ? sender.tab.id : undefined,
      initiator: msg.initiator || '', documentUrl: msg.initiator || '',
      frameId: 0, status: msg.status || 0, error: '',
      reqHeaders: {}, respHeaders: {},
      transferSize: msg.transferSize || 0,
      source: msg.via || 'hook'
    });
    return;
  }
  if (msg.type === 'getTraffic') {
    (async () => {
      await loadP;
      let list = traffic.slice().reverse();
      if (msg.tabId >= 0) list = list.filter(t => t.tabId === msg.tabId);
      sendResponse({ traffic: list, playable: playable.slice().reverse(), total: traffic.length });
    })();
    return true;
  }
  if (msg.type === 'getStreams') {
    (async () => {
      await loadP;
      let list = playable.slice().reverse();
      if (msg.tabId >= 0) list = list.filter(s => s.tabId === msg.tabId || s.tabId === undefined);
      sendResponse({ streams: list });
    })();
    return true;
  }
  if (msg.type === 'clearTraffic' || msg.type === 'clearStreams') {
    (async () => {
      await loadP;
      if (msg.tabId >= 0) {
        traffic = traffic.filter(t => t.tabId !== msg.tabId);
        playable = playable.filter(s => s.tabId !== msg.tabId);
      } else { traffic = []; playable = []; }
      inflight.clear();
      try { await chrome.storage.local.set({ trafficV2: traffic, streamsV1: playable }); } catch (e) {}
      updateBadge();
      sendResponse({ ok: true });
    })();
    return true;
  }
});
