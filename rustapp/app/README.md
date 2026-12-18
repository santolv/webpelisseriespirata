# Nueva Web — app de escritorio (Rust + egui)

Aplicación nativa **en un solo ejecutable**: interfaz egui + toda la lógica
(login, buscador, apartados, ficha, episodios, directo, reportes) integrada
en el mismo binario. **Sin navegador, sin servidor web y sin Node.**

```
nueva-web-rust/
  nueva-web-app.exe          <- la app (16,7 MB) ¡esto es lo que ejecutas!
  tools/mpv/mpv.exe          <- reproductor incluido (118 MB)
  frontend/ + backend/       <- la versión web (repo), intacta
  app/                       <- código de esta app (Cargo.toml + src/)
```

## Uso

1. Pon tus credenciales en un `.env` junto al ejecutable (o en variables de entorno):
   ```
   HDFULL_USER=tu_usuario
   HDFULL_PASSWORD=tu_password
   ```
2. Doble clic en `nueva-web-app.exe`.

La app hace las peticiones a HDFull **desde dentro** con reqwest (cookies en
memoria, sin procesos externos ni ventanas de consola). Verificado que
reqwest con TLS de Windows pasa el filtro de HDFull que bloqueaba a `fetch`
de Node.

## Vídeo

- **Directo** (Vidmoly, Streamtape…): la app extrae el m3u8/mp4 y lo abre
  con el mpv incluido (`tools/mpv/mpv.exe` junto al exe; también busca
  `mpv`/`vlc` instalados). Sin popups ni captcha.
- **Captcha** (PowVideo/Streamplay): su embed exige resolver el «No soy un
  robot» de Google (lo verifica su servidor; no hay ruta directa al medio sin
  token válido — verificado). Se reproduce **incrustado en la propia app** con
  WebView2 (`WebView2Loader.dll` x64 junto al exe; requiere el runtime
  Evergreen de WebView2, presente en Windows 11): resuelves el captcha dentro
  de la ventana y el vídeo carga ahí mismo, sin salir al navegador.
- **Tráiler**: se abre con el reproductor si puede (YouTube necesita
  yt-dlp; si no, el navegador).

## Compilar desde el código

```powershell
cargo build --release --manifest-path app/Cargo.toml
# o con el toolchain GNU si no tienes Visual Studio:
#   rustup toolchain install stable-x86_64-pc-windows-gnu  (+ MinGW-w64 en el PATH)
#   cargo +stable-x86_64-pc-windows-gnu build --release --manifest-path app/Cargo.toml
```

Solo compila aquí: `nueva-web-app.exe --selftest` (prueba el backend sin
abrir la ventana: login, buscador, ficha y extracción directa).

Framework: **egui/eframe** (Rust puro, OpenGL), con WebView2 incrustado solo
para los embeds con captcha. Sin servidor web, sin Node y sin procesos
externos para las peticiones (solo mpv para el vídeo directo).
