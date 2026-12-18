# rustapp — todo el Rust en una carpeta

Dentro de `rustapp/` vive todo lo relativo a Rust, dividido en dos:

| Carpeta | Qué es |
|---|---|
| `backend/` | El **servidor web en Rust** (equivalente a `backend/node/server.mjs`): sirve `../frontend/index.html` por HTTP y hace de proxy con HDFull vía curl. `cargo run --manifest-path backend/Cargo.toml` |
| `app/` | La **app de escritorio** (egui): ventana nativa con buscador, apartados, ficha y reproducción con mpv. Sin navegador ni servidor. Ver `app/README.md`. |

En la raíz de `rustapp/` quedan además los ejecutables ya compilados:

- `nueva-web-app.exe` — la app de escritorio (usa `tools/mpv/mpv.exe` si está).
- `webpelisseriespirata-backend.exe` — el servidor web en Rust listo para ejecutar.
- `tools/mpv/` — reproductor mpv portable incluido (118 MB, no se sube al repo).

Credenciales (las tres variantes): variables `HDFULL_USER`/`HDFULL_PASSWORD`
o un archivo `.env` en la raíz del repo.
