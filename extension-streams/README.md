# Stream Sniffer — extensión para Chrome/Edge

Captura **todo el tráfico** que hace cualquier página y lo deja
**exportar a un JSON** desde el popup. Además detecta los enlaces
jugables (`m3u8`/`mp4`/`mpd`) para copiar el directo de embeds tipo
Vidmoly/PowVideo/Streamplay sin abrir las herramientas de desarrollador.

## Instalación (sin comprimir)

1. Abre `chrome://extensions` (en Edge: `edge://extensions`).
2. Activa **Modo de desarrollador** (esquina superior derecha).
3. Pulsa **Cargar sin comprimir** y elige esta carpeta
   (`C:\Users\Santi\extension-streams`).
4. Fija el icono del puzzle con un pin para tenerla a mano en la barra.

También vale el zip `extension-streams.zip`: descomprímelo en una carpeta
y carga esa carpeta igual.

## Uso

1. Abre la página del vídeo (p. ej. el enlace de Vidmoly).
2. Deja que cargue/reproduzca unos segundos. Si hay captcha, resuélvelo
   tú en la página: el `m3u8` solo aparece cuando el reproductor lo pide.
3. Pulsa el icono de la extensión → **Copiar enlace** en el `m3u8`/`mp4`.
4. Ese enlace es el directo: sirve para pegarlo en tu app/mpv o abrirlo.

El contador sobre el icono muestra cuántos enlaces jugables ha cazado.
En el popup puedes ocultar los segmentos `.ts` (por defecto) y limpiar lo
capturado de la pestaña actual.

## Cómo captura (3 fuentes a la vez)

- `webRequest` en segundo plano: cada petición con URL/content-type de
  streaming, más `Referer` y `User-Agent`.
- Hook en la página (`page-hook.js`): envuelve `fetch` y `XHR` y observa
  `PerformanceObserver`, por si el `webRequest` observacional de MV3
  filtrara alguna petición.
- Escaneo del DOM/HTML (`content.js`): busca URLs `.m3u8` en el HTML
  (así sale el `sources:` de JW Player propio de Vidmoly) y el `src` de
  los elementos `<video>/<source>`.

## Notas

- Los enlaces suelen llevar token (`?t=...&e=...`): caducan (normalmente
  horas). Si da 403 al usarlo mucho después, vuelve a la página y copia
  uno nuevo.
- Los segmentos `.ts` ya no se guardan como jugables: el bueno es el
  `master.m3u8` (o el `index-*.m3u8`). Sí aparecen en la exportación completa.

## Exportar todo el tráfico a JSON (v2)

1. En el popup, los botones rojos **Exportar TODO a JSON** / **Solo jugables**
   descargan un `.json` con cada petición capturada: hora, método, URL,
   tipo, estado, duración, pestaña, iniciador y cabeceras de
   petición/respuesta; más `countsByType` y la lista `playable` con los
   enlaces directos detectados.
2. Guarda ese archivo y pásamelo aquí: lo leo y analizo contigo qué
   peticiones hace la página (qué pedir, con qué cabeceras, etc.).
3. Se guardan las últimas 2500 peticiones. Chrome no expone los cuerpos
   de las respuestas por `webRequest`: la exportación es de metadatos y
   cabeceras, no del contenido descargado.
- No resuelve captchas ni descarga nada: solo observa las peticiones que
  ya hace tu navegador.
