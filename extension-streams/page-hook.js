// Se ejecuta en el mundo MAIN de la página: engancha fetch/XHR y
// PerformanceObserver y avisa al content script de cada URL pedida,
// con método (fetch/XHR) y tamaño/duración (perf) cuando los hay.
(function () {
  try {
    var SRC = 'STREAM_SNIFFER_HOOK';
    function send(url, via, method, transferSize) {
      if (!url) return;
      try { window.postMessage({ source: SRC, url: String(url), extra: { via: via, method: method || '', transferSize: transferSize || 0 } }, '*'); } catch (e) {}
    }

    var origFetch = window.fetch;
    if (origFetch) {
      window.fetch = function (input, init) {
        try {
          var u = (typeof input === 'string') ? input : (input && input.url) || '';
          var m = 'GET';
          try {
            if (init && init.method) m = String(init.method).toUpperCase();
            else if (input && input.method) m = String(input.method).toUpperCase();
          } catch (e2) {}
          send(u, 'fetch', m);
        } catch (e) {}
        return origFetch.apply(this, arguments);
      };
    }

    var origOpen = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = function (method, url) {
      try { send(url, 'xhr', String(method || 'GET').toUpperCase()); } catch (e) {}
      return origOpen.apply(this, arguments);
    };

    if (window.PerformanceObserver) {
      try {
        var po = new PerformanceObserver(function (list) {
          list.getEntries().forEach(function (en) {
            if (en && en.name) send(en.name, 'perf', '', en.transferSize || 0);
          });
        });
        po.observe({ type: 'resource', buffered: true });
      } catch (e) {}
    }
  } catch (e) {}
})();
