// Content script (mundo aislado): inyecta page-hook.js en la página,
// reenvía lo que este capture (fetch/XHR/perf) y escanea el DOM/HTML.
(function () {
  try {
    var s = document.createElement('script');
    s.src = chrome.runtime.getURL('page-hook.js');
    (document.head || document.documentElement).appendChild(s);
    s.remove();
  } catch (e) {}

  function forward(url, via, extra) {
    try {
      chrome.runtime.sendMessage({
        type: 'captured',
        url: String(url),
        via: via,
        method: (extra && extra.method) || '',
        transferSize: (extra && extra.transferSize) || 0,
        initiator: location.href,
        referer: document.referrer || '',
        ua: navigator.userAgent
      });
    } catch (e) {}
  }

  window.addEventListener('message', function (ev) {
    if (ev.source !== window) return;
    var d = ev.data;
    if (d && d.source === 'STREAM_SNIFFER_HOOK' && d.url) {
      forward(d.url, (d.extra && d.extra.via) || 'hook', d.extra || {});
    }
  });

  function scanDom() {
    try {
      document.querySelectorAll('video').forEach(function (v) {
        if (v.currentSrc) forward(v.currentSrc, 'video');
        if (v.src) forward(v.src, 'video-src');
        v.querySelectorAll('source').forEach(function (src) {
          if (src.src) forward(src.src, 'source');
        });
      });
    } catch (e) {}
    try {
      var html = document.documentElement.innerHTML || '';
      var re = /https?:\/\/[^\s"'<>\\]+\.m3u8[^\s"'<>\\]*/g;
      var m;
      while ((m = re.exec(html)) !== null) {
        forward(m[0].replace(/&amp;/g, '&'), 'html');
      }
    } catch (e) {}
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', scanDom);
  } else {
    scanDom();
  }
  var n = 0;
  var iv = setInterval(function () {
    scanDom();
    if (++n >= 20) clearInterval(iv);
  }, 2000);
})();
