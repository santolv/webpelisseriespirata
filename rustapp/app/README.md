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

Necesitas `curl` en el sistema (Windows 10/11 ya lo trae como `curl.exe`):
la app hace las peticiones a HDFull con curl y cookies, igual que los
backends web, porque HDFull bloquea a otros clientes HTTP.

## Vídeo

- **Directo** (Vidmoly, Streamtape…): la app extrae el m3u8/mp4 y lo abre
  con el mpv incluido (`tools/mpv/mpv.exe` junto al exe; también busca
  `mpv`/`vlc` instalados). Sin popups ni captcha.
- **Captcha** (PowVideo/Streamplay): su embed exige el «No soy un robot» de
  Google en su propia web; se abre en el navegador por defecto.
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

Framework: **egui/eframe** (Rust puro, OpenGL, sin webview — por eso no
hay navegador de por medio ni consumo de navegador).
