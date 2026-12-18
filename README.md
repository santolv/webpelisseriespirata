# Nueva Web — buscador en vivo (como la original)

Sistema **sin catálogo precargado**: buscador en vivo, resultados tal cual
los devuelve HDFull, apartados **Películas/Series** como en la web original
y ficha con **Trailer / Online / Descargas**.

## Arranque (importante: por HTTP, no `file://`)

Elige **un** backend (Node o Rust); ambos sirven el mismo `frontend/`:

```powershell
$env:HDFULL_USER = "tu_usuario"
$env:HDFULL_PASSWORD = "tu_password"
# Opción Node:
node backend/node/server.mjs
# Opción Rust (sin dependencias externas):
cargo run --manifest-path backend/rust/Cargo.toml
# entra en http://127.0.0.1:8080
```

Requisitos: Node 18+ y `curl` (en Windows viene como `curl.exe`).

> **Por qué por HTTP:** PowVideo responde **`403 Forbidden`** si el iframe
> llega sin cabecera `Referer`. Al abrir el HTML como `file://` el navegador
> no envía Referer → error. Sirviendo la página desde
> `http://127.0.0.1:8080`, el Referer sí viaja (`referrerpolicy="unsafe-url"`,
> igual que el `buildIframeEmbed` de la propia HDFull) y el embed responde 200.

## Apartados Películas / Series

La cabecera tiene **Inicio | Películas | Series** (como el menú de la
original):

- **Películas** carga en vivo `/peliculas` (con subapartados
  *Todas / Estreno / Actualizadas* → `/peliculas-estreno`,
  `/peliculas-actualizadas`) y **Series** carga `/series`, con botón
  «Ver más» que pagina igual que la original (`/peliculas/<n>`, `/series/<n>`).
- Mientras estás en un apartado, el **buscador se limita a ese tipo**:
  en Series solo salen resultados de series; en Películas, solo películas.
  En Inicio busca en ambos (las dos secciones, como la página de búsqueda
  original).
- Endpoint: `GET /api/listing?section=peliculas|peliculas-estreno|peliculas-actualizadas|series&page=N`.

## Vídeo: sin popups y reproducción directa cuando se puede

- El reproductor va en un iframe con
  **`sandbox="allow-scripts allow-same-origin allow-forms allow-presentation"`**
  (sin `allow-popups`): los popups/popunders publicitarios del host no pueden
  abrirse. Verificado con clic real de ratón: sin sandbox el clic en PowVideo
  abría una pestaña de publicidad; con sandbox no se abre ninguna.
  `allow-forms` es imprescindible: tras resolver el captcha de PowVideo, su
  página envía el token con un formulario POST a `/video-<code>.html`; sin
  ese permiso Chrome lo bloquea en silencio («Blocked form submission…
  el 'allow-forms' permission is not set») y el captcha se pone en verde
  pero el vídeo nunca carga.
- Servidores **«Directo»** (Vidmoly, Streamtape, Mixdrop…): el servidor
  extrae el **m3u8/mp4** de su página de embed (`GET /api/direct?url=...`,
  con Referer de HDFull) y el vídeo se reproduce en un **`<video>` propio
  con HLS.js**. Sin iframe de terceros → sin popups, sin captcha, y arranca
  solo al elegir el servidor. Estos servidores van etiquetados **Directo**
  y se ordenan primero.
- Servidores **«Captcha»** (PowVideo y Streamplay): su embed exige resolver
  el «No soy un robot» de Google antes de servir el vídeo. Ese token lo
  verifica **PowVideo en su servidor** (con token falso responde
  «Retry later»), así que **no se puede quitar desde fuera**: por eso van
  etiquetados *Captcha* y se usa su iframe aislado (con popups bloqueados).
  Si el título tiene un servidor Directo, se selecciona solo.

## Flujo (el de la web original, replicado)

1. **Login** — `POST /a/login` (`username`, `password`) → `{"status":"OK"}` + cookie `guid`.
2. **Buscar** — token `__csrf_magic` recién leído de la home +
   `POST /buscar` (`menu=search&query=...`). Se parsean las secciones
   «Resultados en películas/series» con póster, nota y banderas de idioma.
3. **Apartados** — `GET /peliculas[/<n>]`, `/series[/<n>]` parseando los
   mismos bloques de tarjetas.
4. **Ficha** — resumen (año, IMDB, géneros, director, elenco, sinopsis;
   en episodios: `17x07`, Previo/Siguiente), temporadas/episodios
   (`POST /a/episodes`), pestañas **Trailer** (YouTube) / **Online** /
   **Descargas**, filtro de idioma con contadores (guarda la preferencia
   en `localStorage`, como la cookie original), reportar enlace
   (`POST /api/report` → `/ajax/report*.php`) y recomendaciones.
   Los enlaces vienen de decodificar `var ad` igual que su JS:
   `JSON.parse(atob(ad).substrings(14))` → `{id, provider, code, lang, quality}`.
5. **Directo** — `GET /api/direct?url=<embed>` extrae el medio del embed
   (solo hosts de proveedores conocidos) y lo reproduce en `<video>`.

### Proveedores

Streaming con embed: `1 powvideo.org` (captcha), `2 streamplay.to`
(captcha), `4 upstream.to`, `5 cloudvideo.tv`, `6 streamtape.com`,
`12 gamovideo.com`, `15 mixdrop.bz`, `31 vidoza.net`, `40 vidmoly.me`
(embed bloqueado fuera de dominios de confianza → se reproduce directo
por m3u8), `45 waaw.tv`. Descargas (sin embed): filefactory, rapidgator,
mexa, 1fichier, katfile, nitroflare, uptobox, clicknupload.

## Archivos

| Archivo | Qué es |
|---|---|
| `frontend/index.html` | Buscador + apartados + resultados + ficha. Sin datos precargados. |
| `backend/node/server.mjs` | Backend Node (sin dependencias): proxy con HDFull. Sirve por HTTP en `127.0.0.1:8080`. |
| `backend/rust/` (`Cargo.toml` + `src/main.rs`) | Backend Rust equivalente, sin dependencias externas; usa `curl.exe` igual que Node. Intercambiable con el de Node. |
| `rustapp/` | Todo lo demás en Rust: `rustapp/backend/` (copia del servidor Rust) y `rustapp/app/` — app de escritorio egui en un solo ejecutable (`rustapp/nueva-web-app.exe`), sin navegador ni servidor web. Ver `rustapp/README.md`. |

## Notas

- El servidor usa `curl.exe` a propósito: con `fetch` de Node, HDFull
  responde vacío a `/a/episodes` y `403 CSRF` a `/buscar` (filtra por huella
  de cliente HTTP). Con curl funciona igual que en Chrome (verificado).
- Seguridad: credenciales **solo** en variables de entorno. Tu captura JSON
  contiene la contraseña en claro y cookies de sesión: cambia esa contraseña
  y no compartas el archivo.
- No se replican cuenta/favoritos/vistos/listas/comentarios de HDFull.
