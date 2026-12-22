#![windows_subsystem = "windows"]
// Nueva Web — app de escritorio Rust (egui, sin navegador ni servidor web).
//
// Una sola aplicación: la interfaz (egui) + la lógica de HDFull integrada
// (backend.rs: login por curl con cookies, buscador, apartados, ficha,
// episodios, extracción de vídeo directo y reportes).
//
// Vídeo:
//   - Servidores «Directo»: se extrae el m3u8/mp4 y se reproduce con mpv
//     (tools/mpv/mpv.exe junto al ejecutable, o mpv/vlc del sistema).
//   - Servidores «Captcha» (PowVideo/Streamplay): su embed exige resolver
//     el reCAPTCHA de Google en su web; se abre en el navegador por defecto.
//   - Si no hay reproductor instalado, los directos también van al navegador.
//
// Uso:  nueva-web-app.exe            (venta normal)
//       nueva-web-app.exe --selftest (prueba de backend sin ventana)
mod backend;
mod mpv_embed;

use backend::{Detail, Episode, Item, Section, State};
use eframe::egui;
use std::collections::HashMap;
use std::process::Command;
use std::sync::{mpsc, Arc};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Worker en segundo plano (las peticiones curl tardan; la GUI no se bloquea)
// ---------------------------------------------------------------------------
enum Req {
    Search(String),
    Listing(String, i64),
    Detail(String),
    Episodes(String, String),
    Direct(String),
    EmbedDuration(String),
    Report(String, String, String),
    SetCredentials(String, String),
}

enum Resp {
    Status(bool),
    Credentials(Result<(), String>),
    Search(Result<(Vec<Section>, Vec<Item>), String>),
    Listing(Result<(String, Vec<Item>, bool), String>),
    Detail(Result<Detail, String>),
    Episodes(Result<Vec<Episode>, String>),
    Direct(Result<Option<String>, String>),
    EmbedDuration(Option<f64>),
    Report(Result<(), String>),
}

fn spawn_worker() -> (mpsc::Sender<Req>, mpsc::Receiver<Resp>) {
    let (tx, rx) = mpsc::channel::<Req>();
    let (rtx, rrx) = mpsc::channel::<Resp>();
    std::thread::spawn(move || {
        let mut st = State::new();
        let _ = rtx.send(Resp::Status(!st.username.is_empty() && !st.password.is_empty()));
        for req in rx {
            let resp = match req {
                Req::Search(q) => Resp::Search(st.do_search_merged(&q)),
                Req::Listing(section, page) => Resp::Listing(st.listing(&section, page)),
                Req::Detail(path) => Resp::Detail(st.detail(&path)),
                Req::Episodes(show, season) => Resp::Episodes(st.episodes(&show, &season)),
                Req::Direct(url) => Resp::Direct(st.direct_media(&url)),
                Req::EmbedDuration(url) => Resp::EmbedDuration(st.embed_duration(&url)),
                Req::Report(typ, id, problem) => Resp::Report(st.report(&typ, &id, &problem)),
                Req::SetCredentials(user, pass) => Resp::Credentials(st.set_credentials(&user, &pass)),
            };
            if rtx.send(resp).is_err() {
                break;
            }
        }
    });
    (tx, rrx)
}

// ---------------------------------------------------------------------------
// Pósters (descarga en segundo plano + caché de texturas)
// ---------------------------------------------------------------------------
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";
// Paleta del diseño (noche oscuro, estilo Apple/Netflix, sin degradados ni cristal)
const BG: egui::Color32 = egui::Color32::from_rgb(0, 0, 0);
const SURFACE: egui::Color32 = egui::Color32::from_rgb(28, 28, 30);
const SURFACE2: egui::Color32 = egui::Color32::from_rgb(44, 44, 46);
const LINE: egui::Color32 = egui::Color32::from_rgb(28, 28, 30);
const TEXT: egui::Color32 = egui::Color32::from_rgb(245, 245, 247);
const MUTED: egui::Color32 = egui::Color32::from_rgb(142, 142, 147);
const MUTED2: egui::Color32 = egui::Color32::from_rgb(161, 161, 166);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(229, 9, 20);
const ACCENT_HOVER: egui::Color32 = egui::Color32::from_rgb(196, 8, 18);
const RED_SMALL: egui::Color32 = egui::Color32::from_rgb(255, 69, 58);
const CARD: egui::Color32 = egui::Color32::from_rgb(17, 17, 19);
const GHOST_BORDER: egui::Color32 = egui::Color32::from_rgb(58, 58, 60);
const DESC_TEXT: egui::Color32 = egui::Color32::from_rgb(209, 209, 214);
const WHITE: egui::Color32 = egui::Color32::WHITE;

// Botones idénticos al frontend (index.html): .btn píldora panel2, .btn.primary
// accent, .btn.small.primary, .navbtn transparente y .tab píldora con activa accent.
fn primary_btn(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).strong().size(14.0).color(WHITE))
        .fill(ACCENT)
        .corner_radius(egui::CornerRadius::same(18))
}
fn pill_btn(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).strong().size(14.0).color(TEXT))
        .corner_radius(egui::CornerRadius::same(18))
}
fn small_primary_btn(text: &str) -> egui::Button<'_> {
    egui::Button::new(egui::RichText::new(text).strong().size(12.5).color(WHITE))
        .fill(ACCENT)
        .corner_radius(egui::CornerRadius::same(16))
}
fn nav_btn(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    // .navbtn: transparente, muted2; activa en blanco y negrita.
    let txt = if selected {
        egui::RichText::new(text).strong().size(14.0).color(WHITE)
    } else {
        egui::RichText::new(text).size(14.0).color(MUTED2)
    };
    ui.add(egui::Button::new(txt).frame(false).corner_radius(egui::CornerRadius::same(8)))
}
fn tab_btn(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    // .tab dentro de .tabs (panel): activa accent/blanco, resto transparente muted2.
    let txt = if selected {
        egui::RichText::new(text).strong().size(14.0).color(WHITE)
    } else {
        egui::RichText::new(text).size(14.0).color(MUTED2)
    };
    let mut btn = egui::Button::new(txt).frame(false).corner_radius(egui::CornerRadius::same(18));
    if selected {
        btn = btn.fill(ACCENT);
    }
    ui.add(btn)
}
fn ghost_link_btn(text: &str) -> egui::Button<'_> {
    // .btn-hero.ghost del frontend: transparente, borde fino, texto subrayado.
    egui::Button::new(egui::RichText::new(text).size(15.0).color(TEXT).underline())
        .fill(egui::Color32::TRANSPARENT)
        .stroke(egui::Stroke::new(1.0, GHOST_BORDER))
        .corner_radius(egui::CornerRadius::same(24))
}
fn poster_bg(path: &str) -> egui::Color32 {
    let mut h: u64 = 0;
    for b in path.bytes() {
        h = h.wrapping_mul(31).wrapping_add(b as u64);
    }
    let n = (h % 8) as usize;
    let rgb: [(u8, u8, u8); 8] = [(43, 35, 32), (31, 39, 51), (35, 42, 31), (42, 31, 46), (51, 38, 26), (31, 42, 46), (46, 31, 38), (38, 38, 43)];
    egui::Color32::from_rgb(rgb[n].0, rgb[n].1, rgb[n].2)
}

#[cfg(windows)]
type WebViewBox = wry::WebView;
#[cfg(not(windows))]
type WebViewBox = ();

#[cfg(windows)]
mod w32 {
    use std::ffi::c_void;
    pub type HWND = *mut c_void;
    #[repr(C)]
    pub struct RECT {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }
    extern "system" {
        pub fn CreateWindowExW(ex_style: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: *mut c_void, inst: *mut c_void, param: *mut c_void) -> HWND;
        pub fn DestroyWindow(hwnd: HWND) -> i32;
        pub fn SetWindowPos(hwnd: HWND, after: HWND, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
        pub fn PostMessageW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> i32;
        pub fn ShowWindow(hwnd: HWND, cmd: i32) -> i32;
        pub fn EnumChildWindows(parent: HWND, lpfn: unsafe extern "system" fn(HWND, isize) -> i32, lparam: isize) -> i32;
        pub fn GetAsyncKeyState(vkey: i32) -> i16;
        pub fn GetForegroundWindow() -> HWND;
        pub fn IsChild(parent: HWND, child: HWND) -> i32;
        pub fn GetClassNameW(hwnd: HWND, buffer: *mut u16, max_count: i32) -> i32;
        pub fn GetWindowThreadProcessId(hwnd: HWND, pid: *mut u32) -> u32;
        pub fn GetWindowRect(hwnd: HWND, rect: *mut RECT) -> i32;
    }
    pub const WS_CHILD: u32 = 0x4000_0000;
    pub const WS_VISIBLE: u32 = 0x1000_0000;
    pub const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
    pub const SWP_NOACTIVATE: u32 = 0x0010;
    pub const SWP_SHOWWINDOW: u32 = 0x0040;
}

/// Comando sin ventana de consola en Windows (CREATE_NO_WINDOW).
fn log_dbg(msg: &str) {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let path = dir.join("nueva-web-app.log");
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                use std::io::Write;
                let _ = writeln!(f, "{} {}", secs, msg);
            }
        }
    }
}
/// Flujo directo capturado de la red del WebView (PowVideo/Streamplay tras el captcha).
#[derive(Clone)]
struct CapturedDirect {
    url: String,
    referer: String,
    ua: String,
    cookie: String,
    prio: u8,
}

#[cfg(windows)]
fn pwstr_string(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *p.0.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len))
    }
}

/// Registra un interceptor de recursos en el WebView2: cuando la pagina
/// (tras resolver el captcha) pide el .m3u8/.mp4, lo guarda para que poll()
/// cierre el WebView y reproduzca ese flujo en mpv con nuestros controles.
#[cfg(windows)]
fn register_powvideo_capture(wv: &wry::WebView, cap: &std::sync::Arc<std::sync::Mutex<Option<CapturedDirect>>>, dur: &std::sync::Arc<std::sync::Mutex<f64>>) {
    use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
    use windows::core::{BOOL, HSTRING, PWSTR};
    use wry::WebViewExtWindows;
    let webview = wv.webview();
    // Filtro amplio con _22 (incluye service workers, que el filtro clasico
    // no ve y por donde puede pedir PowVideo el playlist); se filtra dentro.
    use windows::core::Interface;
    if let Ok(w22) = webview.cast::<ICoreWebView2_22>() {
        for pat in ["https://*/*", "http://*/*"] {
            if let Err(e) = unsafe { w22.AddWebResourceRequestedFilterWithRequestSourceKinds(&HSTRING::from(pat), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL) } {
                log_dbg(&format!("powvideo filtro22 {} fallo: {:?}", pat, e));
            }
        }
        log_dbg("powvideo: filtro _22 (todas las fuentes) registrado");
    } else {
        for pat in ["https://*/*", "http://*/*"] {
            if let Err(e) = unsafe { webview.AddWebResourceRequestedFilter(&HSTRING::from(pat), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL) } {
                log_dbg(&format!("powvideo filtro {} fallo: {:?}", pat, e));
            }
        }
        log_dbg("powvideo: filtro clasico registrado (_22 no disponible)");
    }
    let cap2 = cap.clone();
    let dur2 = dur.clone();
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| unsafe {
        let Some(args) = args else { return Ok(()); };
        let request = args.Request()?;
        let mut uri_pw = PWSTR::null();
        request.Uri(&mut uri_pw)?;
        let uri = pwstr_string(uri_pw);
        // Duracion real desde los pings de JW (parametro vd=, en segundos).
        if uri.contains("vd=") {
            for part in uri.split('&') {
                if let Some(v) = part.strip_prefix("vd=") {
                    if let Ok(d) = v.parse::<f64>() {
                        if d > 0.0 {
                            if let Ok(mut g) = dur2.lock() { *g = d; }
                        }
                    }
                }
            }
        }
        let path = uri.split('?').next().unwrap_or("").split('#').next().unwrap_or("");
        let lp = path.to_lowercase();
        // Prioridad: manifiesto HLS (.m3u8) > manifiesto DASH (.mpd) >
        // .mp4 progresivo. Los segmentos-init de DASH (init-*.mp4) NO valen
        // solos: mpv los toca y sale al instante (visto en log).
        let base = lp.rsplit('/').next().unwrap_or("");
        let is_init = base.starts_with("init-") || base.starts_with("init.") || lp.contains("/init-") || lp.contains("/init_");
        let prio: u8 = if lp.ends_with(".m3u8") {
            3
        } else if lp.ends_with(".mpd") {
            2
        } else if lp.ends_with(".mp4") && !is_init {
            1
        } else {
            0
        };
        if prio == 0 {
            let low_uri = uri.to_lowercase();
            let host = uri.split('/').nth(2).unwrap_or("");
            let diag_host = host.contains("powvideo") || host.contains("streamplay");
            if low_uri.contains(".m3u8") || lp.contains("/hls/") || diag_host {
                static DIAG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                let n = DIAG.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n < 20 {
                    log_dbg(&format!("powvideo red no capturada (revisar patron): {:.180}", uri));
                }
            }
            return Ok(());
        }
        let (mut referer, mut ua, mut cookie) = (String::new(), String::new(), String::new());
        if let Ok(headers) = request.Headers() {
            if let Ok(iter) = headers.GetIterator() {
                let mut has = BOOL::default();
                if iter.HasCurrentHeader(&mut has).is_ok() {
                    while has.as_bool() {
                        let mut k = PWSTR::null();
                        let mut v = PWSTR::null();
                        if iter.GetCurrentHeader(&mut k, &mut v).is_err() { break; }
                        let (k2, v2) = (pwstr_string(k), pwstr_string(v));
                        match k2.to_lowercase().as_str() {
                            "referer" => referer = v2,
                            "user-agent" => ua = v2,
                            "cookie" => cookie = v2,
                            _ => {}
                        }
                        if iter.MoveNext(&mut has).is_err() { break; }
                    }
                }
            }
        }
        if let Ok(mut g) = cap2.lock() {
            let replace = match &*g {
                None => true,
                Some(old) => prio > old.prio,
            };
            if replace {
                *g = Some(CapturedDirect { url: uri, referer, ua, cookie, prio });
            }
        }
        Ok(())
    }));
    let mut token: i64 = 0;
    match unsafe { webview.add_WebResourceRequested(&handler, &mut token) } {
        Ok(_) => log_dbg("powvideo: interceptor de red WebView2 registrado"),
        Err(e) => log_dbg(&format!("powvideo: add_WebResourceRequested fallo: {:?}", e)),
    }
}

fn spawn_mpv_ipc(pipe_path: String, cmd_rx: mpsc::Receiver<String>, evt_tx: mpsc::Sender<(String, f64)>) {
    std::thread::spawn(move || {
        let mut file = None;
        for _ in 0..600 {
            if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&pipe_path) {
                file = Some(f);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let Some(mut file) = file else {
            log_dbg("ipc connect fallo tras reintentos");
            return;
        };
        log_dbg("ipc conectado");
        let ready = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        match file.try_clone() {
            Err(e) => log_dbg(&format!("ipc try_clone fallo: {}", e)),
            Ok(read_file) => {
            let etx = evt_tx.clone();
            let ready_r = ready.clone();
            std::thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                let reader = BufReader::new(read_file);
                for line in reader.lines() {
                    let Ok(line) = line else { log_dbg("ipc reader EOF"); break };
                    let Some(pos) = line.find("\"data\":") else { continue };
                    let rest = line[pos + 7..].trim_start();
                    let kv: Option<(&str, f64)> = if line.contains("\"property-change\"") {
                        // Evento push de observe_property:
                        // {"event":"property-change","name":"time-pos","data":123.4}
                        let name = line.find("\"name\":\"").map(|p| { let s = &line[p + 8..]; &s[..s.find('"').unwrap_or(s.len())] }).unwrap_or("");
                        match name {
                            "time-pos" => rest.split(|c: char| c == ',' || c == '}').next().and_then(|t| t.trim().parse::<f64>().ok()).map(|v| ("time", v)),
                            "duration" => rest.split(|c: char| c == ',' || c == '}').next().and_then(|t| t.trim().parse::<f64>().ok()).map(|v| ("duration", v)),
                            "pause" => if rest.starts_with("true") { Some(("pause", 1.0)) } else if rest.starts_with("false") { Some(("pause", 0.0)) } else { None },
                            "volume" => rest.split(|c: char| c == ',' || c == '}').next().and_then(|t| t.trim().parse::<f64>().ok()).map(|v| ("volume", v)),
                            "fullscreen" => if rest.starts_with("true") { Some(("fullscreen", 1.0)) } else if rest.starts_with("false") { Some(("fullscreen", 0.0)) } else { None },
                            _ => None,
                        }
                    } else if line.contains("\"request_id\":1") {
                        rest.split(|c: char| c == ',' || c == '}').next().and_then(|t| t.trim().parse::<f64>().ok()).map(|v| ("time", v))
                    } else if line.contains("\"request_id\":2") {
                        rest.split(|c: char| c == ',' || c == '}').next().and_then(|t| t.trim().parse::<f64>().ok()).map(|v| ("duration", v))
                    } else if line.contains("\"request_id\":3") {
                        if rest.starts_with("true") { Some(("pause", 1.0)) } else if rest.starts_with("false") { Some(("pause", 0.0)) } else { None }
                    } else if line.contains("\"request_id\":4") {
                        rest.split(|c: char| c == ',' || c == '}').next().and_then(|t| t.trim().parse::<f64>().ok()).map(|v| ("volume", v))
                    } else { None };
                    if let Some((k, v)) = kv {
                        if k == "time" && !ready_r.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            log_dbg("ipc listo (primer time-pos)");
                        }
                        let _ = etx.send((k.to_string(), v));
                    }
                }
            });
            }
        }
        use std::io::Write;
        // Estado por eventos push (observe_property): mpv empuja
        // time-pos/duration/pause/volume. Sin polls cada 500ms: esas
        // escrituras periodicas acaban bloqueando este hilo y los
        // comandos de la barra nunca llegan a mpv.
        for (id, prop) in [(1, "time-pos"), (2, "duration"), (3, "pause"), (4, "volume"), (5, "fullscreen")] {
            let mut line = format!("{{\"command\":[\"observe_property\",{},\"{}\"]}}", id, prop);
            line.push('\n');
            let _ = file.write_all(line.as_bytes());
        }
        log_dbg("ipc observe registrados");
        let mut pending_cmds: Vec<String> = Vec::new();
        let mut was_ready = false;
        let mut pending_since: Option<std::time::Instant> = None;
        loop {
            match cmd_rx.recv_timeout(Duration::from_millis(500)) {
                Ok(cmd) => { if pending_cmds.is_empty() { pending_since = Some(std::time::Instant::now()); } pending_cmds.push(cmd) },
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            // No enviar comandos de usuario hasta que mpv tenga el medio
            // cargado (time-pos disponible): antes responde "error running
            // command" y se pierden (pausa/seek en los primeros segundos).
            let is_ready = ready.load(std::sync::atomic::Ordering::SeqCst);
            let flush_due = is_ready || pending_since.map(|t| t.elapsed() >= Duration::from_secs(3)).unwrap_or(false);
            if flush_due && !was_ready && !pending_cmds.is_empty() {
                log_dbg(&format!("ipc listo: liberando {} comandos en espera (ready={})", pending_cmds.len(), is_ready));
            }
            was_ready = is_ready;
            if flush_due {
                pending_since = None;
                let mut failed = false;
                for cmd in pending_cmds.drain(..) {
                    // Una sola escritura por linea (JSON+LF): en modo mensaje
                    // trocear en dos WriteFile, mas flush(), puede bloquear el hilo.
                    let mut line = cmd;
                    line.push('\n');
                    if file.write_all(line.as_bytes()).is_err() {
                        log_dbg("ipc write fallo");
                        failed = true;
                        break;
                    }
                }
                if failed {
                    break;
                }
            }
            // Sin polls: el estado llega por observe_property (arriba).
        }
    });
}
fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".to_string();
    }
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
fn hidden_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// Envía una tecla (WM_KEYDOWN/WM_KEYUP) a la ventana de mpv incrustado:
/// espacio = pausa, flechas = seek/volumen (bindings por defecto de mpv).
#[cfg(windows)]
fn find_mpv_child(container: usize) -> usize {
    static FOUND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    unsafe extern "system" fn cb(hwnd: w32::HWND, _lparam: isize) -> i32 {
        FOUND.store(hwnd as usize, std::sync::atomic::Ordering::SeqCst);
        0
    }
    FOUND.store(0, std::sync::atomic::Ordering::SeqCst);
    unsafe {
        w32::EnumChildWindows(container as *mut std::ffi::c_void, cb, 0);
    }
    FOUND.load(std::sync::atomic::Ordering::SeqCst)
}
#[cfg(not(windows))]
fn find_mpv_child(_container: usize) -> usize { 0 }

#[cfg(windows)]
fn send_key_to_player(hwnd: usize, vk: u16) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        w32::PostMessageW(hwnd as *mut std::ffi::c_void, 0x0100, vk as usize, 0);
        w32::PostMessageW(hwnd as *mut std::ffi::c_void, 0x0101, vk as usize, 0);
    }
}
#[cfg(not(windows))]
fn send_key_to_player(_hwnd: usize, _vk: u16) {}

#[cfg(windows)]
fn key_down(vk: i32) -> bool {
    unsafe { w32::GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}
#[cfg(not(windows))]
fn key_down(_vk: i32) -> bool { false }

#[cfg(windows)]
fn foreground_is_ours(top_hwnd: usize, mpv_pid: u32) -> bool {
    unsafe {
        let fg = w32::GetForegroundWindow();
        if fg.is_null() {
            return false;
        }
        if top_hwnd != 0 && (fg as usize == top_hwnd || w32::IsChild(top_hwnd as *mut std::ffi::c_void, fg) != 0) {
            return true;
        }
        if mpv_pid != 0 {
            let mut pid: u32 = 0;
            w32::GetWindowThreadProcessId(fg, &mut pid);
            return pid == mpv_pid;
        }
        false
    }
}
#[cfg(not(windows))]
fn foreground_is_ours(_top_hwnd: usize, _mpv_pid: u32) -> bool { false }

/// Ventana del WebView2 (Chrome_WidgetWin_1) dentro de nuestra ventana top:
/// destino de las teclas de transporte en la fase WebView (PowVideo).
#[cfg(windows)]
fn find_webview_widget(top_hwnd: usize) -> usize {
    static FOUND1: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static FOUND0: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    unsafe extern "system" fn cb(hwnd: w32::HWND, _lparam: isize) -> i32 {
        let mut buf = [0u16; 64];
        let n = w32::GetClassNameW(hwnd, buf.as_mut_ptr(), 64);
        if n > 0 {
            let cls = String::from_utf16_lossy(&buf[..n as usize]);
            if let Ok(mut g) = NAMES.lock() {
                if g.len() < 24 {
                    g.push(cls.clone());
                }
            }
            if (cls == "Chrome_WidgetWin_1" || cls == "WRY_WEBVIEW") && FOUND1.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                FOUND1.store(hwnd as usize, std::sync::atomic::Ordering::SeqCst);
            } else if cls == "Chrome_WidgetWin_0" && FOUND0.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                FOUND0.store(hwnd as usize, std::sync::atomic::Ordering::SeqCst);
            }
        }
        0
    }
    FOUND1.store(0, std::sync::atomic::Ordering::SeqCst);
    FOUND0.store(0, std::sync::atomic::Ordering::SeqCst);
    if let Ok(mut g) = NAMES.lock() {
        g.clear();
    }
    unsafe {
        w32::EnumChildWindows(top_hwnd as *mut std::ffi::c_void, cb, 0);
    }
    let w1 = FOUND1.load(std::sync::atomic::Ordering::SeqCst);
    let found = if w1 != 0 { w1 } else { FOUND0.load(std::sync::atomic::Ordering::SeqCst) };
    if found == 0 {
        static DIAGW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if DIAGW.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 3 {
            if let Ok(g) = NAMES.lock() {
                log_dbg(&format!("webview widgets hijos (sin Chrome_WidgetWin): {}", g.join(",")));
            }
        }
    }
    found
}
#[cfg(not(windows))]
fn find_webview_widget(_top_hwnd: usize) -> usize { 0 }

/// Rect (logico) de la franja inferior del contenedor del reproductor,
/// para situar encima la ventana overlay de controles (beta).
#[cfg(windows)]
fn player_strip_logical_rect(container_hwnd: usize, ppp: f32) -> Option<(f32, f32, f32, f32)> {
    if container_hwnd == 0 || ppp <= 0.0 {
        return None;
    }
    let mut r = w32::RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe { w32::GetWindowRect(container_hwnd as *mut std::ffi::c_void, &mut r) };
    if ok == 0 {
        return None;
    }
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 0 || h <= 140 {
        return None;
    }
    let strip_h = (96.0 * ppp).round() as i32;
    Some((
        r.left as f32 / ppp,
        (r.bottom - strip_h) as f32 / ppp,
        w as f32 / ppp,
        96.0,
    ))
}
#[cfg(not(windows))]
fn player_strip_logical_rect(_container_hwnd: usize, _ppp: f32) -> Option<(f32, f32, f32, f32)> { None }

fn fanart_url(poster: &str) -> String {
    if let Some(pos) = poster.find("/tthumb/") {
        let after = &poster[pos + "/tthumb/".len()..];
        if let Some(slash) = after.find('/') {
            return format!("{}fanart/{}", &poster[..pos + 1], &after[slash + 1..]);
        }
    }
    String::new()
}

fn get_top_hwnd(frame: &eframe::Frame) -> usize {
    #[cfg(windows)]
    {
        use winit::raw_window_handle::HasWindowHandle;
        if let Ok(handle) = frame.window_handle() {
            if let winit::raw_window_handle::RawWindowHandle::Win32(w) = handle.as_raw() {
                return w.hwnd.get() as usize;
            }
        }
    }
    0
}

fn poster_bytes(url: &str) -> Option<Vec<u8>> {
    // 1) reqwest directo (sin subprocesos), como hasta ahora.
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(UA)
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("reqwest client")
    });
    if let Ok(resp) = client.get(url).header("Referer", "https://hdfull.love/").send() {
        if let Ok(b) = resp.bytes() {
            if !b.is_empty() {
                return Some(b.to_vec());
            }
        }
    }
    // 2) Fallback: curl bundled con HTTP/3 (en redes donde el TCP/TLS directo
    //    se resetea, igual que en los backends web). Sin ventana de consola.
    let bin = backend::bundled_curl()?;
    let out = hidden_command(bin)
        .args(["-sS", "-L", "--compressed", "--http3", "--max-time", "20", "-A", UA, "-H", "Referer: https://hdfull.love/", url])
        .output()
        .ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

fn fetch_poster_image(url: &str) -> Option<Arc<egui::ColorImage>> {
    let bytes = poster_bytes(url)?;
    let img = image::load_from_memory(&bytes).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    Some(Arc::new(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba.into_raw())))
}

#[derive(Clone, PartialEq)]
enum Scope {
    All,
    Movie,
    Serie,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Nav {
    Inicio,
    Peliculas,
    Series,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Results,
    Listing,
    Detail,
    Login,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailTab {
    Trailer,
    Online,
    Downloads,
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------
struct App {
    tx: mpsc::Sender<Req>,
    rx: mpsc::Receiver<Resp>,
    poster_tx: mpsc::Sender<(String, Option<Arc<egui::ColorImage>>)>,
    poster_rx: mpsc::Receiver<(String, Option<Arc<egui::ColorImage>>)>,
    posters: HashMap<String, Option<Arc<egui::ColorImage>>>,
    poster_retry_after: HashMap<String, std::time::Instant>,
    textures: HashMap<String, egui::TextureHandle>,

    query: String,
    scope: Scope,
    nav: Nav,
    view: View,
    last_view: View,
    pending: bool,
    status_msg: String,

    results: Option<(String, Vec<Section>, Vec<Item>)>,
    listing_key: String,
    listing_title: String,
    listing_items: Vec<Item>,
    listing_page: i64,
    listing_has_next: bool,

    detail: Option<Detail>,
    tab: DetailTab,
    lang: String,
    lang_pref: String,
    episodes: Vec<Episode>,
    episodes_season: Option<i64>,
    report_for: Option<(String, String, String)>, // (tipo, id, etiqueta)
    report_text: String,
    configured: bool,
    player_path: Option<String>,
    player_hwnd: usize,
    player_child: Option<std::process::Child>,
    mpv: Option<mpv_embed::MpvPlayer>,
    player_paused: bool,
    player_fullscreen: bool,
    prev_f11: bool,
    prev_esc: bool,
    last_fs_toggle_ms: i64,
    webview_paused: bool,
    webview_time_pos: f64,
    webview_duration: f64,
    webview_drag_pos: Option<f64>,
    webview_tick: Option<std::time::Instant>,
    webview_last_push: Option<std::time::Instant>,
    overlay_last_rect: Option<(i32, i32, u32, u32)>,
    show_episode_info: bool,
    autoplay_pending: bool,
    scroll_to_links: bool,
    links_rect: Option<egui::Rect>,
    player_scroll_pending: bool,
    player_cmd_tx: Option<mpsc::Sender<String>>,
    player_evt_rx: Option<mpsc::Receiver<(String, f64)>>,
    mpv_time_pos: f64,
    mpv_duration: f64,
    mpv_volume: f64,
    mpv_drag_pos: Option<f64>,
    player_rect: Option<egui::Rect>,
    pending_embed: Option<String>,
    pending_webview: Option<(String, String)>, // (embed_url, referer)
    webview_capture: Option<std::sync::Arc<std::sync::Mutex<Option<CapturedDirect>>>>,
    webview_duration_shared: Option<std::sync::Arc<std::sync::Mutex<f64>>>,
    pending_direct_headers: Option<(String, String, String)>, // (referer, user-agent, cookie) del directo capturado
    webview_fullscreen: bool,
    egui_ctx: egui::Context,
    ipc_tx: mpsc::Sender<String>,
    ipc_rx: mpsc::Receiver<String>,
    screen_rect: egui::Rect,
    player_port: u16,
    player_nonce: u64,
    webview: Option<WebViewBox>,
    webview_rect: Option<egui::Rect>,
    top_hwnd: usize,
    top_ppp: f32,
    login_user: String,
    login_pass: String,
    remember_creds: bool,
}

/// Boton circular/icono del overlay del reproductor: interactua y dibuja.
fn overlay_btn(
    ui: &egui::Ui,
    rect: egui::Rect,
    salt: &str,
    draw: impl FnOnce(&egui::Painter, egui::Rect),
) -> bool {
    let resp = ui
        .interact(rect, ui.id().with(salt), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if resp.hovered() {
        p.circle_filled(
            rect.center(),
            (rect.height() * 0.48).min(rect.width() * 0.5),
            egui::Color32::from_white_alpha(40),
        );
    }
    draw(p, rect);
    resp.clicked()
}

/// Icono de salto de 10 s: arco circular con flecha y "10" centrado.
fn draw_skip_icon(p: &egui::Painter, r: egui::Rect, forward: bool, col: egui::Color32) {
    let c = r.center();
    let rad = r.height() * 0.30;
    let stroke = egui::Stroke::new(1.8, col);
    let a0: f32 = -0.5;
    let a1: f32 = 4.25;
    let n = 26;
    let sx = if forward { 1.0_f32 } else { -1.0_f32 };
    let mut pts: Vec<egui::Pos2> = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let a = a0 + (a1 - a0) * t;
        pts.push(egui::pos2(c.x + sx * rad * a.cos(), c.y + rad * a.sin()));
    }
    if pts.len() >= 3 {
        let end = pts[pts.len() - 1];
        let prev = pts[pts.len() - 3];
        let mut dir = end - prev;
        let len = dir.length().max(0.001);
        dir /= len;
        let nrm = egui::vec2(-dir.y, dir.x);
        let s = r.height() * 0.16;
        let tip = end + dir * s;
        let b1 = end - dir * (s * 0.35) + nrm * s;
        let b2 = end - dir * (s * 0.35) - nrm * s;
        p.add(egui::Shape::line(pts, stroke));
        p.add(egui::Shape::convex_polygon(
            vec![tip, b1, b2],
            col,
            egui::Stroke::NONE,
        ));
    }
    p.text(
        c,
        egui::Align2::CENTER_CENTER,
        "10",
        egui::FontId::proportional(r.height() * 0.40),
        col,
    );
}

/// Icono de altavoz con signo - o +.
fn draw_volume_icon(p: &egui::Painter, r: egui::Rect, plus: bool, col: egui::Color32) {
    let c = r.center();
    let s = r.height() * 0.40;
    let body = vec![
        egui::pos2(c.x - s * 0.95, c.y - s * 0.32),
        egui::pos2(c.x - s * 0.55, c.y - s * 0.32),
        egui::pos2(c.x - s * 0.05, c.y - s * 0.80),
        egui::pos2(c.x - s * 0.05, c.y + s * 0.80),
        egui::pos2(c.x - s * 0.55, c.y + s * 0.32),
        egui::pos2(c.x - s * 0.95, c.y + s * 0.32),
    ];
    p.add(egui::Shape::convex_polygon(body, col, egui::Stroke::NONE));
    let stroke = egui::Stroke::new(2.0, col);
    let x0 = c.x + s * 0.28;
    let x1 = c.x + s * 0.95;
    p.line_segment([egui::pos2(x0, c.y), egui::pos2(x1, c.y)], stroke);
    if plus {
        let xm = (x0 + x1) * 0.5;
        p.line_segment(
            [egui::pos2(xm, c.y - s * 0.33), egui::pos2(xm, c.y + s * 0.33)],
            stroke,
        );
    }
}

/// Icono de pantalla completa (4 esquinas) o salir (esquinas hacia dentro).
fn draw_fullscreen_icon(p: &egui::Painter, r: egui::Rect, exit: bool, col: egui::Color32) {
    let c = r.center();
    let s = r.height() * 0.34;
    let l = r.height() * 0.20;
    let stroke = egui::Stroke::new(2.0, col);
    for (dx, dy) in [
        (-1.0_f32, -1.0_f32),
        (1.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
    ] {
        let (px, py) = if exit {
            (c.x + dx * (s - l), c.y + dy * (s - l))
        } else {
            (c.x + dx * s, c.y + dy * s)
        };
        let (ax, ay) = if exit { (px + dx * l, py) } else { (px - dx * l, py) };
        let (bx, by) = if exit { (px, py + dy * l) } else { (px, py - dy * l) };
        p.line_segment([egui::pos2(px, py), egui::pos2(ax, ay)], stroke);
        p.line_segment([egui::pos2(px, py), egui::pos2(bx, by)], stroke);
    }
}

/// Solo para --rendertest: replica la composicion visual del overlay usando
/// los mismos helpers de iconos que mpv_surface_ui, sobre el video real.
fn draw_overlay_preview(ui: &egui::Ui, rect: egui::Rect) {
    let grad_h = 118.0_f32.min(rect.height() * 0.50);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(egui::pos2(rect.left(), rect.bottom() - grad_h), egui::Color32::from_black_alpha(0));
    mesh.colored_vertex(egui::pos2(rect.right(), rect.bottom() - grad_h), egui::Color32::from_black_alpha(0));
    mesh.colored_vertex(egui::pos2(rect.right(), rect.bottom()), egui::Color32::from_black_alpha(215));
    mesh.colored_vertex(egui::pos2(rect.left(), rect.bottom()), egui::Color32::from_black_alpha(215));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    {
        let p = ui.painter();
        p.add(egui::Shape::mesh(mesh));
        p.text(
            egui::pos2(rect.left() + 14.0, rect.top() + 10.0),
            egui::Align2::LEFT_TOP,
            "Reproduciendo en la app…",
            egui::FontId::proportional(13.0),
            egui::Color32::from_white_alpha(225),
        );
        let pad = 14.0_f32.min(rect.width() * 0.04);
        let cy = rect.bottom() - 48.0;
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.left() + pad, cy - 2.0),
            egui::pos2(rect.right() - pad, cy + 2.0),
        );
        p.rect_filled(track, 2.0, egui::Color32::from_white_alpha(70));
        let fw = track.width() * 0.34;
        p.rect_filled(
            egui::Rect::from_min_size(track.min, egui::vec2(fw, track.height())),
            2.0,
            ACCENT,
        );
        p.circle_filled(egui::pos2(track.left() + fw, cy), 4.5, egui::Color32::WHITE);
    }
    let by = rect.bottom() - 20.0;
    let bh = 34.0_f32;
    let pad = 14.0_f32.min(rect.width() * 0.04);
    let mut bx = rect.left() + pad;
    let btn = |bx: f32| egui::Rect::from_center_size(egui::pos2(bx + bh * 0.5, by), egui::vec2(bh, bh));
    let _ = overlay_btn(ui, btn(bx), "pv-pause", |p, r| {
        p.circle_filled(r.center(), r.height() * 0.5, egui::Color32::WHITE);
        let c = r.center();
        let dark = egui::Color32::from_rgb(14, 14, 14);
        let w = r.height() * 0.115;
        let h = r.height() * 0.42;
        let g = r.height() * 0.10;
        p.rect_filled(egui::Rect::from_min_size(egui::pos2(c.x - g - w, c.y - h * 0.5), egui::vec2(w, h)), 1.5, dark);
        p.rect_filled(egui::Rect::from_min_size(egui::pos2(c.x + g, c.y - h * 0.5), egui::vec2(w, h)), 1.5, dark);
    });
    bx += bh + 4.0;
    let _ = overlay_btn(ui, btn(bx), "pv-b10", |p, r| draw_skip_icon(p, r, false, egui::Color32::WHITE));
    bx += bh + 4.0;
    let _ = overlay_btn(ui, btn(bx), "pv-f10", |p, r| draw_skip_icon(p, r, true, egui::Color32::WHITE));
    bx += bh + 4.0;
    let _ = overlay_btn(ui, btn(bx), "pv-vd", |p, r| draw_volume_icon(p, r, false, egui::Color32::WHITE));
    bx += bh + 4.0;
    let _ = overlay_btn(ui, btn(bx), "pv-vu", |p, r| draw_volume_icon(p, r, true, egui::Color32::WHITE));
    bx += bh + 2.0;
    {
        let p = ui.painter();
        p.text(
            egui::pos2(bx + 4.0, by),
            egui::Align2::LEFT_CENTER,
            "0:17 / 51:48",
            egui::FontId::proportional(13.5),
            egui::Color32::from_white_alpha(240),
        );
    }
    let r_fs = egui::Rect::from_center_size(egui::pos2(rect.right() - pad - bh * 0.5, by), egui::vec2(bh, bh));
    let _ = overlay_btn(ui, r_fs, "pv-fs", |p, r| draw_fullscreen_icon(p, r, false, egui::Color32::WHITE));
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        let mut style = egui::Style::default();
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(18.0, 9.0);
        style.visuals.dark_mode = true;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.weak_text_color = Some(MUTED2);
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = SURFACE;
        style.visuals.extreme_bg_color = BG;
        style.visuals.faint_bg_color = SURFACE;
        style.visuals.text_edit_bg_color = Some(SURFACE);
        style.visuals.window_corner_radius = egui::CornerRadius::same(12);
        style.visuals.hyperlink_color = RED_SMALL;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke = egui::Stroke::new(1.0, WHITE);
        // Botones .btn del frontend: fondo panel2, hover #3a3a3c, activo accent.
        style.visuals.widgets.noninteractive.bg_fill = SURFACE;
        style.visuals.widgets.noninteractive.weak_bg_fill = egui::Color32::TRANSPARENT;
        style.visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(12);
        style.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, LINE);
        style.visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.visuals.widgets.inactive.bg_fill = SURFACE2;
        style.visuals.widgets.inactive.weak_bg_fill = SURFACE2;
        style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(12);
        style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, LINE);
        style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(58, 58, 60);
        style.visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(58, 58, 60);
        style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(12);
        style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, GHOST_BORDER);
        style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.visuals.widgets.active.bg_fill = ACCENT;
        style.visuals.widgets.active.weak_bg_fill = ACCENT;
        style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(12);
        style.visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, ACCENT);
        style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, WHITE);
        style.visuals.widgets.open.bg_fill = SURFACE2;
        style.visuals.widgets.open.weak_bg_fill = SURFACE2;
        style.visuals.widgets.open.corner_radius = egui::CornerRadius::same(12);
        style.visuals.widgets.open.bg_stroke = egui::Stroke::new(1.0, LINE);
        style.visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(20.0));
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
        style.text_styles.insert(egui::TextStyle::Monospace, egui::FontId::monospace(12.5));
        ctx.set_style(style);
        let (tx, rx) = spawn_worker();
        let (poster_tx, poster_rx) = mpsc::channel::<(String, Option<Arc<egui::ColorImage>>)>();
        let (ipc_tx, ipc_rx) = mpsc::channel::<String>();
        App {
            tx,
            rx,
            poster_tx,
            poster_rx,
            posters: HashMap::new(),
            poster_retry_after: HashMap::new(),
            textures: HashMap::new(),
            query: String::new(),
            scope: Scope::All,
            nav: Nav::Inicio,
            view: View::Home,
            last_view: View::Home,
            pending: false,
            status_msg: String::new(),
            results: None,
            listing_key: "peliculas".to_string(),
            listing_title: String::new(),
            listing_items: Vec::new(),
            listing_page: 1,
            listing_has_next: false,
            detail: None,
            tab: DetailTab::Online,
            lang: "ALL".to_string(),
            lang_pref: "ALL".to_string(),
            episodes: Vec::new(),
            episodes_season: None,
            report_for: None,
            report_text: String::new(),
            configured: false,
            player_path: find_player(),
            player_hwnd: 0,
            player_child: None,
            mpv: None,
            player_paused: false,
            player_fullscreen: false,
            prev_f11: false,
            prev_esc: false,
            last_fs_toggle_ms: 0,
            webview_paused: false,
            webview_time_pos: 0.0,
            webview_duration: 0.0,
            webview_drag_pos: None,
            webview_tick: None,
            webview_last_push: None,
            overlay_last_rect: None,
            show_episode_info: false,
            autoplay_pending: false,
            scroll_to_links: false,
            links_rect: None,
            player_scroll_pending: false,
            player_cmd_tx: None,
            player_evt_rx: None,
            mpv_time_pos: 0.0,
            mpv_duration: 0.0,
            mpv_volume: 100.0,
            mpv_drag_pos: None,
            player_rect: None,
            pending_embed: None,
            pending_webview: None,
            webview_capture: None,
            webview_duration_shared: None,
            pending_direct_headers: None,
            webview_fullscreen: false,
            egui_ctx: ctx.clone(),
            ipc_tx,
            ipc_rx,
            screen_rect: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0)),
            player_port: start_player_server(),
            player_nonce: 0,
            webview: None,
            webview_rect: None,
            top_hwnd: 0,
            top_ppp: 1.0,
            login_user: String::new(),
            login_pass: String::new(),
            remember_creds: false,
        }
    }

    fn send(&mut self, req: Req, label: &str) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.status_msg = label.to_string();
        let _ = self.tx.send(req);
    }

    fn submit_search(&mut self) {
        self.stop_player();
        let q = self.query.trim().to_string();
        if q.chars().count() < 2 {
            self.status_msg = "Escribe al menos 2 caracteres".to_string();
            return;
        }
        self.send(Req::Search(q), "Buscando en HDFull…");
    }

    fn submit_login(&mut self) {
        let user = self.login_user.trim().to_string();
        let pass = self.login_pass.clone();
        if user.is_empty() || pass.is_empty() {
            self.status_msg = "Escribe usuario y contraseña".to_string();
            return;
        }
        self.send(Req::SetCredentials(user, pass), "Iniciando sesión…");
    }

    /// Mejor enlace directo para reproducir de un clic: sin captcha antes
    /// que con captcha, luego por proveedorpreferido y calidad.
    fn best_link_of(links: &[backend::Link]) -> Option<backend::Link> {
        links.iter()
            .filter(|l| l.typ == "s")
            .min_by_key(|l| {
                let prio = match l.provider_name.as_str() {
                    "vidmoly.me" => 0, "streamtape.com" => 1, "mixdrop.bz" => 2, "vidoza.net" => 3,
                    "upstream.to" => 4, "cloudvideo.tv" => 5, "gamovideo.com" => 6, "waaw.tv" => 7,
                    "powvideo.org" => 8, "streamplay.to" => 9, _ => 5,
                };
                let qrank = match l.quality.as_str() { "hd1080" => 0, "hd720" => 1, "rhdtv" => 2, _ => 3 };
                (l.requires_captcha, prio, qrank)
            })
            .cloned()
    }

    fn open_detail(&mut self, path: &str) {
        self.stop_player();
        if self.view != View::Detail {
            self.last_view = self.view;
        }
        self.view = View::Detail;
        self.detail = None;
        self.autoplay_pending = false;
        self.show_episode_info = false;
        self.scroll_to_links = false;
        self.links_rect = None;
        self.episodes.clear();
        self.episodes_season = None;
        self.report_for = None;
        self.send(Req::Detail(path.to_string()), "Cargando ficha…");
    }

    fn handle_overlay_cmd(&mut self, cmd: &str) {
        if self.mpv_active() {
            match cmd {
                "pause" => {
                    let target = !self.player_paused;
                    self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"pause\",{}]}}", target));
                    self.player_paused = target;
                }
                "seek:-10" => self.mpv_cmd("{\"command\":[\"seek\",-10,\"relative\"]}".to_string()),
                "seek:+10" => self.mpv_cmd("{\"command\":[\"seek\",10,\"relative\"]}".to_string()),
                "vol:-" => { let v = (self.mpv_volume - 10.0).clamp(0.0, 130.0); self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"volume\",{}]}}", v)); self.mpv_volume = v; }
                "vol:+" => { let v = (self.mpv_volume + 10.0).clamp(0.0, 130.0); self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"volume\",{}]}}", v)); self.mpv_volume = v; }
                "fullscreen" => { let enter = !self.player_fullscreen; self.set_fullscreen(enter); }
                "back" => {
                    self.stop_player();
                    self.view = if self.last_view == View::Detail { View::Home } else { self.last_view };
                }
                _ => {}
            }
        } else if self.webview.is_some() {
            let w = find_webview_widget(self.top_hwnd);
            if let Some(t) = cmd.strip_prefix("seekabs:") {
                if let Ok(tv) = t.parse::<f64>() {
                    let steps = (((tv - self.webview_time_pos) / 10.0).round() as i32).clamp(-360, 360);
                    if w != 0 {
                        let vk = if steps >= 0 { 0x27 } else { 0x25 };
                        for _ in 0..steps.abs() {
                            send_key_to_player(w, vk);
                        }
                    }
                    log_dbg(&format!("overlay cmd seekabs -> {:.0} (pasos10 {})", tv, steps));
                    self.webview_time_pos = tv;
                    self.webview_drag_pos = None;
                }
                return;
            }
            match cmd {
                "pause" => { self.webview_paused = !self.webview_paused; if w != 0 { send_key_to_player(w, 0x20); } }
                "seek:-10" => { if w != 0 { send_key_to_player(w, 0x25); send_key_to_player(w, 0x25); } self.webview_time_pos = (self.webview_time_pos - 10.0).max(0.0); }
                "seek:+10" => { if w != 0 { send_key_to_player(w, 0x27); send_key_to_player(w, 0x27); } self.webview_time_pos += 10.0; if self.webview_duration > 0.0 && self.webview_time_pos > self.webview_duration { self.webview_time_pos = self.webview_duration; } }
                "vol:-" => { if w != 0 { for _ in 0..5 { send_key_to_player(w, 0x28); } } }
                "vol:+" => { if w != 0 { for _ in 0..5 { send_key_to_player(w, 0x26); } } }
                "fullscreen" => { let enter = !self.webview_fullscreen; self.set_fullscreen(enter); }
                "back" => {
                    self.stop_player();
                    self.view = if self.last_view == View::Detail { View::Home } else { self.last_view };
                }
                _ => {}
            }
            log_dbg(&format!("overlay cmd {} widget={}", cmd, w));
        }
    }

    fn mpv_active(&self) -> bool {
        self.mpv.is_some() || self.player_child.is_some()
    }

    fn set_fullscreen(&mut self, enter: bool) {
        if self.mpv.is_some() {
            // libmpv pinta dentro de la ventana egui: la pantalla completa es
            // la de la propia app (el layout fullscreen dibuja solo el video
            // con los controles superpuestos dentro de sus limites).
            self.player_fullscreen = enter;
            self.webview_fullscreen = false;
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enter));
        } else if self.player_child.is_some() {
            // Pantalla completa REAL del reproductor: la pone mpv sobre su
            // propia ventana (no la ventana de la app con toda la UI).
            self.player_fullscreen = enter;
            self.webview_fullscreen = false;
            self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"fullscreen\",{}]}}", enter));
            // mpv incrustado solo puede llenar su contenedor: la ventana de
            // la app tambien va a pantalla completa para que el contenedor
            // sea todo el monitor (el layout de fullscreen solo dibuja el
            // reproductor + controles, sin cabecera ni ficha).
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enter));
        } else if self.webview.is_some() {
            self.webview_fullscreen = enter;
            self.player_fullscreen = false;
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enter));
        } else {
            self.player_fullscreen = false;
            self.webview_fullscreen = false;
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    /// Superficie del reproductor libmpv: el video se pinta con el callback de
    /// render OpenGL (FBO -> textura) DENTRO del rectangulo del reproductor y
    /// encima se dibujan los controles egui (gradiente, barra de progreso,
    /// pausa, -10 s, +10 s, volumen, tiempo, pantalla completa). Todo queda
    /// dentro de los limites del video, tambien en pantalla completa.
    fn mpv_surface_ui(&mut self, ui: &mut egui::Ui, rect: egui::Rect, _ctx: &egui::Context) {
        let Some(player) = &self.mpv else { return };
        if rect.width() < 60.0 || rect.height() < 48.0 {
            return;
        }
        let shared = player.shared();
        let cb = egui::PaintCallback {
            rect,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |info, painter| {
                mpv_embed::paint_mpv(&shared, info, painter.gl());
            })),
        };
        ui.painter().add(cb);

        // Gradiente transparente -> negro en la franja inferior del video.
        let grad_h = 118.0_f32.min(rect.height() * 0.50);
        let mut mesh = egui::Mesh::default();
        let top_c = egui::Color32::from_black_alpha(0);
        let bot_c = egui::Color32::from_black_alpha(215);
        mesh.colored_vertex(egui::pos2(rect.left(), rect.bottom() - grad_h), top_c);
        mesh.colored_vertex(egui::pos2(rect.right(), rect.bottom() - grad_h), top_c);
        mesh.colored_vertex(egui::pos2(rect.right(), rect.bottom()), bot_c);
        mesh.colored_vertex(egui::pos2(rect.left(), rect.bottom()), bot_c);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        {
            let p = ui.painter();
            p.add(egui::Shape::mesh(mesh));
            // Etiqueta superior sobre el video
            p.text(
                egui::pos2(rect.left() + 15.0, rect.top() + 11.0),
                egui::Align2::LEFT_TOP,
                "Reproduciendo en la app…",
                egui::FontId::proportional(13.0),
                egui::Color32::from_black_alpha(170),
            );
            p.text(
                egui::pos2(rect.left() + 14.0, rect.top() + 10.0),
                egui::Align2::LEFT_TOP,
                "Reproduciendo en la app…",
                egui::FontId::proportional(13.0),
                egui::Color32::from_white_alpha(235),
            );
        }

        // --- Barra de progreso fina, ancho completo, con arrastre ---
        let pad = 14.0_f32.min(rect.width() * 0.04);
        let bar_hit = egui::Rect::from_min_max(
            egui::pos2(rect.left() + pad, rect.bottom() - 58.0),
            egui::pos2(rect.right() - pad, rect.bottom() - 38.0),
        );
        let dur = self.mpv_duration.max(0.0);
        let bar_resp = ui
            .interact(
                bar_hit,
                ui.id().with("mpv-seekbar"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let mut dragged_to: Option<f64> = None;
        if (bar_resp.dragged() || bar_resp.clicked()) && dur > 0.05 {
            if let Some(pos) = bar_resp.interact_pointer_pos() {
                let f = ((pos.x - bar_hit.left()) / bar_hit.width().max(1.0)).clamp(0.0, 1.0) as f64;
                dragged_to = Some((f * dur).clamp(0.0, dur));
            }
        }
        if let Some(t) = dragged_to {
            if bar_resp.drag_stopped() || bar_resp.clicked() {
                let cur = self.mpv_time_pos.max(0.0);
                let delta = t - cur;
                if delta.abs() > 1e-6 {
                    self.mpv_cmd(format!("{{\"command\":[\"seek\",{:.3},\"relative\"]}}", delta));
                }
                self.mpv_time_pos = t;
                self.mpv_drag_pos = None;
                log_dbg(&format!("seek bar -> {:.1}s", t));
            } else {
                self.mpv_drag_pos = Some(t);
            }
        }
        let show_cur = self.mpv_drag_pos.unwrap_or(self.mpv_time_pos).max(0.0);
        let frac = if dur > 0.05 {
            (show_cur / dur).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        {
            let p = ui.painter();
            let cy = bar_hit.center().y;
            let track = egui::Rect::from_min_max(
                egui::pos2(bar_hit.left(), cy - 2.0),
                egui::pos2(bar_hit.right(), cy + 2.0),
            );
            p.rect_filled(track, 2.0, egui::Color32::from_white_alpha(70));
            let fw = track.width() * frac;
            if fw > 0.5 {
                p.rect_filled(
                    egui::Rect::from_min_size(track.min, egui::vec2(fw, track.height())),
                    2.0,
                    ACCENT,
                );
            }
            let active_bar = bar_resp.hovered() || bar_resp.dragged();
            let hx = (track.left() + fw).min(track.right());
            p.circle_filled(
                egui::pos2(hx, cy),
                if active_bar { 6.5 } else { 4.5 },
                egui::Color32::WHITE,
            );
        }

        // --- Fila de botones: pausa | -10 | +10 | vol- | vol+ | tiempo ... fullscreen ---
        let by = rect.bottom() - 20.0;
        let bh = 34.0_f32;
        let mut bx = rect.left() + pad;
        let btn = |bx: f32| egui::Rect::from_center_size(egui::pos2(bx + bh * 0.5, by), egui::vec2(bh, bh));

        let paused = self.player_paused;
        let r_pause = btn(bx);
        if overlay_btn(ui, r_pause, "mpv-pause", |p, r| {
            p.circle_filled(r.center(), r.height() * 0.5, egui::Color32::WHITE);
            let c = r.center();
            let dark = egui::Color32::from_rgb(14, 14, 14);
            if paused {
                let s = r.height() * 0.40;
                p.add(egui::Shape::convex_polygon(
                    vec![
                        egui::pos2(c.x - s * 0.34, c.y - s * 0.52),
                        egui::pos2(c.x + s * 0.56, c.y),
                        egui::pos2(c.x - s * 0.34, c.y + s * 0.52),
                    ],
                    dark,
                    egui::Stroke::NONE,
                ));
            } else {
                let w = r.height() * 0.115;
                let h = r.height() * 0.42;
                let g = r.height() * 0.10;
                p.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(c.x - g - w, c.y - h * 0.5), egui::vec2(w, h)),
                    1.5,
                    dark,
                );
                p.rect_filled(
                    egui::Rect::from_min_size(egui::pos2(c.x + g, c.y - h * 0.5), egui::vec2(w, h)),
                    1.5,
                    dark,
                );
            }
        }) {
            let target = !paused;
            self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"pause\",{}]}}", target));
            self.player_paused = target;
        }
        bx += bh + 4.0;

        let r_back = btn(bx);
        if overlay_btn(ui, r_back, "mpv-back10", |p, r| {
            draw_skip_icon(p, r, false, egui::Color32::WHITE)
        }) {
            self.mpv_cmd("{\"command\":[\"seek\",-10,\"relative\"]}".to_string());
        }
        bx += bh + 4.0;

        let r_fwd = btn(bx);
        if overlay_btn(ui, r_fwd, "mpv-fwd10", |p, r| {
            draw_skip_icon(p, r, true, egui::Color32::WHITE)
        }) {
            self.mpv_cmd("{\"command\":[\"seek\",10,\"relative\"]}".to_string());
        }
        bx += bh + 4.0;

        let r_vold = btn(bx);
        if overlay_btn(ui, r_vold, "mpv-voldown", |p, r| {
            draw_volume_icon(p, r, false, egui::Color32::WHITE)
        }) {
            let v = (self.mpv_volume - 10.0).clamp(0.0, 130.0);
            self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"volume\",{}]}}", v));
            self.mpv_volume = v;
        }
        bx += bh + 4.0;

        let r_volu = btn(bx);
        if overlay_btn(ui, r_volu, "mpv-volup", |p, r| {
            draw_volume_icon(p, r, true, egui::Color32::WHITE)
        }) {
            let v = (self.mpv_volume + 10.0).clamp(0.0, 130.0);
            self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"volume\",{}]}}", v));
            self.mpv_volume = v;
        }
        bx += bh + 2.0;

        let time_txt = if dur > 0.05 {
            format!("{} / {}", fmt_time(show_cur), fmt_time(dur))
        } else {
            format!("{} / --:--", fmt_time(show_cur))
        };
        {
            let p = ui.painter();
            p.text(
                egui::pos2(bx + 4.0, by),
                egui::Align2::LEFT_CENTER,
                time_txt,
                egui::FontId::proportional(13.5),
                egui::Color32::from_white_alpha(240),
            );
        }

        let r_fs = egui::Rect::from_center_size(
            egui::pos2(rect.right() - pad - bh * 0.5, by),
            egui::vec2(bh, bh),
        );
        let is_fs = self.player_fullscreen;
        if overlay_btn(ui, r_fs, "mpv-fullscreen", |p, r| {
            draw_fullscreen_icon(p, r, is_fs, egui::Color32::WHITE)
        }) {
            let enter = !is_fs;
            self.set_fullscreen(enter);
        }
    }

    /// Controles del reproductor justo debajo del video (mpv y WebView):
    /// linea de tiempo + transporte, en el flujo de la ficha.
    fn player_controls_ui(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        if self.player_child.is_some() || self.webview.is_some() {
            egui::Frame::default().fill(egui::Color32::from_black_alpha(165)).corner_radius(egui::CornerRadius::same(10)).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.style_mut().spacing.button_padding = egui::vec2(10.0, 4.0);
            ui.horizontal_wrapped(|ui| {
                if self.webview.is_some() {
                    ui.label(egui::RichText::new(fmt_time(self.webview_drag_pos.unwrap_or(self.webview_time_pos))).color(MUTED2).size(12.5));
                    let mut tv = self.webview_drag_pos.unwrap_or(self.webview_time_pos);
                    let wdur = self.webview_duration;
                    let sresp = ui.add_sized([(ui.available_width() - 150.0).max(140.0), 20.0], egui::Slider::new(&mut tv, 0.0..=wdur).show_value(false));
                    if sresp.dragged() {
                        self.webview_drag_pos = Some(tv);
                    }
                    if sresp.drag_stopped() {
                        let widget = find_webview_widget(self.top_hwnd);
                        let steps = (((tv - self.webview_time_pos) / 10.0).round() as i32).clamp(-360, 360);
                        if widget != 0 {
                            let vk = if steps >= 0 { 0x27 } else { 0x25 };
                            for _ in 0..steps.abs() {
                                send_key_to_player(widget, vk);
                            }
                        }
                        log_dbg(&format!("webview teclas seek abs -> {:.0} (pasos10 {})", tv, steps));
                        self.webview_time_pos = tv;
                        self.webview_drag_pos = None;
                    }
                    ui.label(egui::RichText::new(if wdur > 0.0 { fmt_time(wdur) } else { "--:--".to_string() }).color(MUTED2).size(12.5));
                }
                if self.player_child.is_some() {
                    ui.label(egui::RichText::new(fmt_time(self.mpv_drag_pos.unwrap_or(self.mpv_time_pos))).color(MUTED2).size(12.5));
                    let mut tv = self.mpv_drag_pos.unwrap_or(self.mpv_time_pos);
                    let sresp = ui.add_sized([(ui.available_width() - 150.0).max(140.0), 20.0], egui::Slider::new(&mut tv, 0.0..=self.mpv_duration.max(0.0)).show_value(false));
                    if sresp.dragged() {
                        self.mpv_drag_pos = Some(tv);
                    }
                    if sresp.drag_stopped() {
                        self.mpv_cmd(format!("{{\"command\":[\"seek\",{},\"absolute\"]}}", tv));
                        self.mpv_time_pos = tv;
                        self.mpv_drag_pos = None;
                    }
                    ui.label(egui::RichText::new(fmt_time(self.mpv_duration)).color(MUTED2).size(12.5));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if self.player_child.is_some() {
                    let pause_label = if self.player_paused { "Reanudar" } else { "Pausar" };
                    if ui.add(pill_btn(pause_label)).clicked() {
                        let target = !self.player_paused;
                        self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"pause\",{}]}}", target));
                        self.player_paused = target;
                    }
                    if ui.add(pill_btn("-10 s")).clicked() {
                        self.mpv_cmd("{\"command\":[\"seek\",-10,\"relative\"]}".to_string());
                    }
                    if ui.add(pill_btn("+10 s")).clicked() {
                        self.mpv_cmd("{\"command\":[\"seek\",10,\"relative\"]}".to_string());
                    }
                    if ui.add(pill_btn("Vol -")).clicked() {
                        let v = (self.mpv_volume - 10.0).clamp(0.0, 130.0);
                        self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"volume\",{}]}}", v));
                        self.mpv_volume = v;
                    }
                    if ui.add(pill_btn("Vol +")).clicked() {
                        let v = (self.mpv_volume + 10.0).clamp(0.0, 130.0);
                        self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"volume\",{}]}}", v));
                        self.mpv_volume = v;
                    }
                    let fs_label = if self.player_fullscreen { "Salir de pantalla completa" } else { "Pantalla completa" };
                    if ui.add(pill_btn(fs_label)).clicked() {
                        let enter = !self.player_fullscreen;
                        self.set_fullscreen(enter);
                    }
                }
                if self.webview.is_some() {
                    let wv_hwnd = find_webview_widget(self.top_hwnd);
                    let wpause_label = if self.webview_paused { "Reanudar" } else { "Pausar" };
                    if ui.add(pill_btn(wpause_label)).clicked() {
                        self.webview_paused = !self.webview_paused;
                        if wv_hwnd != 0 { send_key_to_player(wv_hwnd, 0x20); }
                        log_dbg(&format!("webview tecla PAUSAR widget={}", wv_hwnd));
                    }
                    if ui.add(pill_btn("-10 s")).clicked() {
                        if wv_hwnd != 0 { send_key_to_player(wv_hwnd, 0x25); send_key_to_player(wv_hwnd, 0x25); }
                        self.webview_time_pos = (self.webview_time_pos - 10.0).max(0.0);
                        log_dbg(&format!("webview tecla -10 widget={}", wv_hwnd));
                    }
                    if ui.add(pill_btn("+10 s")).clicked() {
                        if wv_hwnd != 0 { send_key_to_player(wv_hwnd, 0x27); send_key_to_player(wv_hwnd, 0x27); }
                        self.webview_time_pos += 10.0;
                        if self.webview_duration > 0.0 && self.webview_time_pos > self.webview_duration { self.webview_time_pos = self.webview_duration; }
                        log_dbg(&format!("webview tecla +10 widget={}", wv_hwnd));
                    }
                    let fs_label = if self.webview_fullscreen { "Salir de pantalla completa" } else { "Pantalla completa" };
                    if ui.add(pill_btn(fs_label)).clicked() {
                        let enter = !self.webview_fullscreen;
                        self.set_fullscreen(enter);
                    }
                    ui.label(egui::RichText::new("F11 = pantalla completa · Tras el captcha, el directo pasa a mpv con estos controles").color(MUTED).small());
                }
            });
            });
        }
    }

    fn poll(&mut self) {
        // F11/ESC por estado de tecla (GetAsyncKeyState): funciona aunque el
        // foco este en la ventana hija de mpv o en el WebView2, donde egui
        // no recibe la tecla. Guarda anti-doble-disparo con el handler de egui.
        if self.mpv_active() || self.webview.is_some() {
            let f11_now = key_down(0x7A); // VK_F11
            let esc_now = key_down(0x1B); // VK_ESCAPE
            let f11_edge = f11_now && !self.prev_f11;
            let esc_edge = esc_now && !self.prev_esc;
            self.prev_f11 = f11_now;
            self.prev_esc = esc_now;
            let mpv_pid = self.player_child.as_ref().map(|c| c.id()).unwrap_or(0);
            if (f11_edge || esc_edge) && foreground_is_ours(self.top_hwnd, mpv_pid) {
                let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
                if now_ms - self.last_fs_toggle_ms > 800 {
                    self.last_fs_toggle_ms = now_ms;
                    let any_fs = self.player_fullscreen || self.webview_fullscreen;
                    let enter = f11_edge && !any_fs;
                    self.set_fullscreen(enter);
                    log_dbg(&format!("fullscreen por teclado (poll) -> enter={}", enter));
                }
            }
        }
        let mpv_exited = match &mut self.player_child {
            Some(child) => matches!(child.try_wait(), Ok(Some(_))),
            None => false,
        };
        if mpv_exited {
            log_dbg("mpv salio (try_wait Some)");
            self.stop_player();
            self.status_msg = "El reproductor (mpv) se cerró".to_string();
        }
        if let Some(arc) = &self.webview_duration_shared {
            if let Ok(v) = arc.lock() {
                if *v > 0.0 && *v != self.webview_duration {
                    self.webview_duration = *v;
                    log_dbg(&format!("webview duracion por ping vd = {:.0}s", v));
                }
            }
        }
        // Cronometro propio para la linea de tiempo en fase WebView
        // (estimacion: suma mientras no este pausado por nuestros botones).
        if self.webview.is_some() {
            let now = std::time::Instant::now();
            if let Some(last) = self.webview_tick {
                if !self.webview_paused {
                    self.webview_time_pos += (now - last).as_secs_f64();
                    if self.webview_duration > 0.0 && self.webview_time_pos > self.webview_duration {
                        self.webview_time_pos = self.webview_duration;
                    }
                }
            }
            self.webview_tick = Some(now);
            let push_due = match self.webview_last_push {
                None => true,
                Some(t) => t.elapsed() >= Duration::from_millis(500),
            };
            if push_due {
                self.webview_last_push = Some(now);
                if let Some(wv) = &self.webview {
                    let _ = wv.evaluate_script(&format!("__setProgress({:.0}, {:.0})", self.webview_time_pos, self.webview_duration));
                }
            }
        }
        // PowVideo/Streamplay: si el WebView ya pidio el flujo (tras el
        // captcha), dejar su reproductor y seguir en mpv con los controles
        // propios, reenviando Referer/User-Agent/Cookie capturados.
        if self.webview.is_some() {
            let captured = self.webview_capture.as_ref().and_then(|arc| arc.lock().ok().and_then(|g| g.clone()));
            if let Some(cap) = captured {
                log_dbg(&format!("powvideo directo capturado -> mpv url={:.140}", cap.url));
                self.stop_player();
                self.pending_direct_headers = Some((cap.referer, cap.ua, cap.cookie));
                self.pending_embed = Some(cap.url);
                self.status_msg = "Reproduciendo en la app (controles propios)…".to_string();
            }
        }
        let mut mpv_events: Vec<(String, f64)> = Vec::new();
        if let Some(rx) = &self.player_evt_rx {
            while let Ok(ev) = rx.try_recv() {
                mpv_events.push(ev);
            }
        }
        if let Some(player) = &self.mpv {
            let mut logs: Vec<String> = Vec::new();
            mpv_events.extend(player.poll_events(&mut logs));
            for l in logs {
                if l.contains("[error]") || l.contains("[fatal]") || l.starts_with("end-file") {
                    log_dbg(&format!("mpv: {}", &l[..l.len().min(220)]));
                }
            }
        }
        let mut playback_ended: Option<f64> = None;
        for (kind, val) in mpv_events {
            match kind.as_str() {
                "time" => self.mpv_time_pos = val,
                "duration" => self.mpv_duration = val,
                "pause" => self.player_paused = val > 0.5,
                "volume" => self.mpv_volume = val,
                "fullscreen" => {
                    let was = self.player_fullscreen;
                    self.player_fullscreen = val > 0.5;
                    if was && !self.player_fullscreen {
                        self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                    }
                }
                "end" => playback_ended = Some(val),
                _ => {}
            }
        }
        if let Some(reason) = playback_ended {
            self.stop_player();
            if reason == 4.0 {
                self.status_msg = "Error al reproducir el vídeo".to_string();
            } else {
                self.status_msg = "Reproducción finalizada".to_string();
            }
        }
        while let Ok(resp) = self.rx.try_recv() {
            self.pending = false;
            match resp {
                Resp::Status(configured) => {
                    self.configured = configured;
                    if !configured && self.view == View::Home {
                        self.view = View::Login;
                    }
                }
                Resp::Credentials(Ok(())) => {
                    self.configured = true;
                    if self.remember_creds {
                        if let Ok(exe) = std::env::current_exe() {
                            if let Some(dir) = exe.parent() {
                                let _ = std::fs::write(
                                    dir.join(".env"),
                                    format!("HDFULL_USER={}\nHDFULL_PASSWORD={}\n", self.login_user, self.login_pass),
                                );
                            }
                        }
                    }
                    self.login_pass.clear();
                    self.view = View::Home;
                    self.last_view = View::Home;
                    self.status_msg = "Sesión iniciada".to_string();
                }
                Resp::Credentials(Err(e)) => {
                    self.status_msg = format!("No se pudo iniciar sesión: {}", e);
                }
                Resp::Search(Ok((sections, items))) => {
                    let q = self.query.trim().to_string();
                    self.results = Some((q, sections, items));
                    self.view = View::Results;
                    self.last_view = View::Results;
                    self.status_msg = String::new();
                }
                Resp::Search(Err(e)) => {
                    self.status_msg = format!("Error buscando: {}", e);
                }
                Resp::Listing(Ok((title, items, has_next))) => {
                    self.listing_title = title;
                    if self.listing_page == 1 {
                        self.listing_items = items;
                    } else {
                        self.listing_items.extend(items);
                    }
                    self.listing_has_next = has_next;
                    self.view = View::Listing;
                    self.last_view = View::Listing;
                    self.status_msg = String::new();
                }
                Resp::Listing(Err(e)) => {
                    self.status_msg = format!("Error en el apartado: {}", e);
                }
                Resp::Detail(Ok(d)) => {
                    let has_streams = d.links.iter().any(|l| l.typ == "s");
                    let has_downloads = d.links.iter().any(|l| l.typ == "d");
                    self.tab = if has_streams {
                        DetailTab::Online
                    } else if d.trailer_embed.is_some() {
                        DetailTab::Trailer
                    } else {
                        DetailTab::Downloads
                    };
                    let counts = self.tab_counts(&d);
                    self.lang = if self.lang_pref != "ALL" && counts.contains_key(&self.lang_pref) {
                        self.lang_pref.clone()
                    } else {
                        "ALL".to_string()
                    };
                    let is_serie = d.kind == "serie";
                    let show_id = d.show_id.clone();
                    let latest_season = d.seasons.iter().filter(|s| s.season >= 1).map(|s| s.season).max();
                    let autoplay_link = if self.autoplay_pending { Self::best_link_of(&d.links) } else { None };
                    self.autoplay_pending = false;
                    self.detail = Some(d);
                    self.status_msg = String::new();
                    if is_serie {
                        if let (Some(show), Some(season)) = (show_id, latest_season) {
                            self.episodes_season = Some(season);
                            self.pending = true;
                            let _ = self.tx.send(Req::Episodes(show, season.to_string()));
                        }
                    }
                    if let Some(link) = autoplay_link {
                        self.play_link(&link);
                    }
                }
                Resp::Detail(Err(e)) => {
                    self.status_msg = format!("No se pudo cargar la ficha: {}", e);
                }
                Resp::Episodes(Ok(eps)) => {
                    self.episodes = eps;
                }
                Resp::Episodes(Err(e)) => {
                    self.status_msg = format!("Error cargando episodios: {}", e);
                }
                Resp::Direct(Ok(src)) => match src {
                    Some(url) => {
                        log_dbg(&format!("direct OK src={}", &url[..url.len().min(90)]));
                        self.player_scroll_pending = true; self.pending_embed = Some(url);
                        self.status_msg = "Cargando reproductor en la app…".to_string();
                    }
                    None => {
                        log_dbg("direct None: sin medio directo extraíble");
                        self.status_msg = "Este servidor no expone medio directo; se abre su reproductor web".to_string();
                    }
                },
                Resp::Direct(Err(e)) => {
                    log_dbg(&format!("direct Err {}", e));
                    self.status_msg = format!("No se pudo preparar el vídeo: {}", e);
                }
                Resp::EmbedDuration(Some(d)) => {
                    self.webview_duration = d;
                    log_dbg(&format!("webview duracion embed = {:.0}s", d));
                }
                Resp::EmbedDuration(None) => {}
                Resp::Report(Ok(())) => {
                    self.report_for = None;
                    self.report_text.clear();
                    self.status_msg = "Gracias por contactarnos. Revisaremos el enlace.".to_string();
                }
                Resp::Report(Err(e)) => {
                    self.status_msg = format!("No se pudo enviar el reporte: {}", e);
                }
            }
        }
        while let Ok((url, img)) = self.poster_rx.try_recv() {
            if img.is_some() {
                self.posters.insert(url, img);
            } else {
                // Fallo: no cachear el None para siempre; reintentar en 10 s.
                self.posters.remove(&url);
                self.poster_retry_after.insert(url, std::time::Instant::now() + Duration::from_secs(10));
            }
        }
    }

    fn tab_counts(&self, d: &Detail) -> HashMap<String, i64> {
        let type_key = if self.tab == DetailTab::Downloads { "d" } else { "s" };
        let mut counts: HashMap<String, i64> = HashMap::new();
        counts.insert("ALL".to_string(), 0);
        for l in &d.links {
            if l.typ == type_key {
                *counts.entry("ALL".to_string()).or_insert(0) += 1;
                *counts.entry(l.lang.clone()).or_insert(0) += 1;
            }
        }
        counts
    }

    fn ensure_poster(&mut self, url: &str) {
        if url.is_empty() || self.posters.contains_key(url) {
            return;
        }
        if let Some(t) = self.poster_retry_after.get(url) {
            if *t > std::time::Instant::now() {
                return;
            }
        }
        self.poster_retry_after.remove(url);
        self.posters.insert(url.to_string(), None);
        let tx = self.poster_tx.clone();
        let url_owned = url.to_string();
        std::thread::spawn(move || {
            let img = fetch_poster_image(&url_owned);
            let _ = tx.send((url_owned, img));
        });
    }

    fn show_backdrop(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, url: &str, width: f32, height: f32, title: &str, subtitle: Option<&str>) {
        self.ensure_poster(url);
        let (rect, _resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let mut painted = false;
        if let Some(tex) = self.textures.get(url) {
            self.paint_cover(ui, tex.id(), egui::vec2(tex.size()[0] as f32, tex.size()[1] as f32), rect);
            painted = true;
        } else if let Some(Some(img)) = self.posters.get(url) {
            let tex = ctx.load_texture(url.to_string(), (**img).clone(), egui::TextureOptions::default());
            self.textures.insert(url.to_string(), tex);
            if let Some(tex) = self.textures.get(url) {
                self.paint_cover(ui, tex.id(), egui::vec2(tex.size()[0] as f32, tex.size()[1] as f32), rect);
                painted = true;
            }
        }
        if !painted {
            ui.painter().rect_filled(rect, 24.0, egui::Color32::from_rgb(24, 24, 30));
        }
        // Esquinas redondeadas (24px): recortes con el fondo del panel.
        {
            let r = 24.0f32;
            let corners = [
                (egui::pos2(rect.min.x, rect.min.y), egui::pos2(rect.min.x + r, rect.min.y + r), -90.0f32, -180.0f32),
                (egui::pos2(rect.max.x, rect.min.y), egui::pos2(rect.max.x - r, rect.min.y + r), -90.0f32, 0.0f32),
                (egui::pos2(rect.max.x, rect.max.y), egui::pos2(rect.max.x - r, rect.max.y - r), 0.0f32, 90.0f32),
                (egui::pos2(rect.min.x, rect.max.y), egui::pos2(rect.min.x + r, rect.max.y - r), 90.0f32, 180.0f32),
            ];
            for (corner, center, a0, a1) in corners {
                let mut pts = vec![corner];
                let steps = 8;
                for i in 0..=steps {
                    let a = (a0 + (a1 - a0) * (i as f32 / steps as f32)).to_radians();
                    pts.push(egui::pos2(center.x + r * a.cos(), center.y + r * a.sin()));
                }
                ui.painter().add(egui::Shape::Path(egui::epaint::PathShape::convex_polygon(pts, BG, egui::Stroke::NONE)));
            }
        }
        let _ = (title, subtitle); // título/subtítulo ya no se pintan sobre el banner
    }

    fn paint_cover(&self, ui: &egui::Ui, tex_id: egui::TextureId, tsize: egui::Vec2, rect: egui::Rect) {
        let img_aspect = tsize.x / tsize.y.max(1.0);
        let rect_aspect = rect.width() / rect.height().max(1.0);
        let mut uv_min = egui::Pos2::ZERO;
        let mut uv_max = egui::Pos2::new(1.0, 1.0);
        if img_aspect > rect_aspect {
            let vw = rect_aspect / img_aspect;
            uv_min.x = (1.0 - vw) / 2.0;
            uv_max.x = 1.0 - (1.0 - vw) / 2.0;
        } else {
            // Recorte desde arriba (object-position: top center): no cortar cabezas.
            let vh = img_aspect / rect_aspect;
            uv_min.y = 0.0;
            uv_max.y = vh;
        }
        ui.painter().image(tex_id, rect, egui::Rect::from_min_max(uv_min, uv_max), egui::Color32::WHITE);
    }

    fn show_poster(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, url: &str, width: f32, height: f32) -> egui::Response {
        self.ensure_poster(url);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        if let Some(tex) = self.textures.get(url) {
            self.paint_cover(ui, tex.id(), egui::vec2(tex.size()[0] as f32, tex.size()[1] as f32), rect);
            return resp;
        }
        if let Some(Some(img)) = self.posters.get(url) {
            let tex = ctx.load_texture(url.to_string(), (**img).clone(), egui::TextureOptions::default());
            self.textures.insert(url.to_string(), tex);
            if let Some(tex) = self.textures.get(url) {
                self.paint_cover(ui, tex.id(), egui::vec2(tex.size()[0] as f32, tex.size()[1] as f32), rect);
                return resp;
            }
        }
        ui.painter().rect_filled(rect, 6.0, SURFACE);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(16.0), MUTED);
        resp
    }

    fn item_cell(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, item: &Item, cell_w: f32) {
        ui.vertical(|ui| {
            ui.set_width(cell_w);
            let poster_url = item.poster.clone();
            let path = item.path.clone();
            // Póster 2:3 al ancho de la celda (responsive según la ventana)
            let resp = self.show_poster(ui, ctx, &poster_url, cell_w, cell_w * 1.5);
            let rect = resp.rect;
            let p = ui.painter();
            // Fondo sólido por película SOLO si aún no hay portada cargada
            // (pintarlo siempre tapaba la imagen ya descargada).
            if !self.textures.contains_key(&poster_url) {
                let bg = poster_bg(&path);
                p.rect_filled(rect, 12.0, bg);
            }
            // Sin título ni degradado sobre la portada: solo el botón de play.
            // Botón de play SOLO al pasar el ratón por encima de la tarjeta.
            if resp.hovered() {
                let play_r = (cell_w * 0.14).clamp(18.0, 30.0);
                let cx = rect.left() + 12.0 + play_r;
                let cy = rect.bottom() - 12.0 - play_r;
                p.circle_filled(egui::pos2(cx, cy), play_r, ACCENT);
                p.text(egui::pos2(cx, cy), egui::Align2::CENTER_CENTER, "▶", egui::FontId::proportional(play_r * 0.8), WHITE);
            }
            if resp.clicked() {
                let p = path.clone();
                self.open_detail(&p);
            }
            // Sin texto debajo del póster.
        });
    }

    fn item_grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, items: &[Item]) {
        // Rejilla responsive con márgenes laterales fijos (24px): las columnas
        // se recalculan con el ancho disponible al redimensionar la ventana y
        // ninguna celda se parte a la derecha: si no cabe entera, baja de fila
        // (horizontal_wrapped) ocupando su fila completa.
        let side = 24.0f32;
        let avail = (ui.available_width() - 2.0 * side).max(200.0);
        let gap = 20.0f32;
        let min_cell = 190.0f32;
        let cols = (((avail + gap) / (min_cell + gap)) as usize).clamp(2, 10);
        let cell_w = ((avail - gap * (cols - 1) as f32) / cols as f32).max(120.0);
        for chunk in items.chunks(cols) {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(side);
                for (i, item) in chunk.iter().enumerate() {
                    let item = item.clone();
                    self.item_cell(ui, ctx, &item, cell_w);
                    if i + 1 < chunk.len() {
                        ui.add_space(gap);
                    }
                }
            });
            ui.add_space(20.0);
        }
    }
    fn mpv_cmd(&self, json: String) {
        log_dbg(&format!("mpv_cmd {}", &json[..json.len().min(90)]));
        if let Some(player) = &self.mpv {
            player.exec_json(&json);
            return;
        }
        if self.player_fullscreen {
            // Pantalla completa real de mpv: IPC directo (sin teclas a la
            // ventana hija, que ya no esta dentro de nuestro contenedor).
            if let Some(tx) = &self.player_cmd_tx {
                let _ = tx.send(json);
            }
            return;
        }
        // Teclas directas a la ventana hija de mpv (PostMessage nunca bloquea):
        // ESPACIO pausa, LEFT/RIGHT seek 5s, UP/DOWN volumen ±2. El IPC puede
        // quedar bloqueado en escrituras (pipe modo mensaje); las teclas no.
        #[cfg(windows)]
        let child = find_mpv_child(self.player_hwnd);
        #[cfg(not(windows))]
        let child = 0usize;
        let has_ipc = self.player_cmd_tx.is_some();
        if child != 0 {
            if json.contains("\"pause\"") {
                // Toggle inmediato por tecla + absoluto por IPC mas abajo
                // (si el IPC llega, fija el estado deseado exacto).
                send_key_to_player(child, 0x20);
            } else if json.contains("absolute") && !has_ipc {
                // Slider: delta por teclas desde la posicion conocida
                // (observe_property); el seek absoluto por IPC de abajo
                // corrige exacto si llega a mpv.
                if let Some(target) = json.split("\"seek\",").nth(1).and_then(|r| r.split(',').next()).and_then(|t| t.trim().parse::<f64>().ok()) {
                    let steps = (((target - self.mpv_time_pos) / 5.0).round() as i32).clamp(-200, 200);
                    let vk = if steps >= 0 { 0x27 } else { 0x25 };
                    log_dbg(&format!("mpv_cmd teclas seek abs -> {:.0} (pasos {})", target, steps));
                    for _ in 0..steps.abs() {
                        send_key_to_player(child, vk);
                    }
                }
            } else if json.contains("\"seek\",-10") && !has_ipc {
                send_key_to_player(child, 0x25);
                send_key_to_player(child, 0x25);
                return;
            } else if json.contains("\"seek\",10") && !has_ipc {
                send_key_to_player(child, 0x27);
                send_key_to_player(child, 0x27);
                return;
            } else if json.contains("\"volume\"") && !has_ipc {
                let v: f64 = json
                    .split("\"volume\",")
                    .nth(1)
                    .and_then(|r| r.trim_start_matches(|c: char| !(c.is_ascii_digit() || c == '-')).split(',').next())
                    .and_then(|t| t.trim().trim_end_matches(|c| c == '}' || c == ']').trim().parse().ok())
                    .unwrap_or(self.mpv_volume);
                let diff = v - self.mpv_volume;
                let vk = if diff >= 0.0 { 0x26 } else { 0x28 };
                let presses = ((diff.abs() / 2.0).round() as i32).clamp(0, 10);
                log_dbg(&format!("mpv_cmd teclas volumen -> {:.0} (teclas {})", v, presses));
                for _ in 0..presses {
                    send_key_to_player(child, vk);
                }
                return;
            }
        }
        if let Some(tx) = &self.player_cmd_tx {
            let _ = tx.send(json);
            return;
        }
        log_dbg("mpv_cmd SIN PIPE y sin efecto por teclas");
    }
    fn play_link(&mut self, link: &backend::Link) {
        log_dbg(&format!("play_link {} captcha={} embed={:?}", link.provider_name, link.requires_captcha, link.embed_url.as_deref().unwrap_or("")));
        self.stop_player();
        if link.requires_captcha {
            if let Some(url) = &link.embed_url {
                let referer = self
                    .detail
                    .as_ref()
                    .map(|d| format!("https://hdfull.love{}", d.path))
                    .unwrap_or_else(|| "https://hdfull.love/".to_string());
                self.player_scroll_pending = true;
                self.pending_webview = Some((url.clone(), referer));
                self.send(Req::EmbedDuration(url.clone()), "");
                self.status_msg = format!("Cargando {} en la app (resuelve su captcha ahí dentro)…", link.provider_name);
            }
            return;
        }
        if let Some(url) = &link.embed_url {
            self.send(Req::Direct(url.clone()), "Preparando reproducción directa…");
        }
    }

    fn player_active(&self) -> bool {
        self.mpv.is_some() || self.player_child.is_some()
    }

    fn stop_player(&mut self) {
        if let Some(player) = self.mpv.take() {
            player.release_gl();
            drop(player);
        }
        if self.webview_fullscreen {
            self.webview_fullscreen = false;
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        self.player_paused = false;
        if self.player_fullscreen {
            self.player_fullscreen = false;
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        // Limpiar canales IPC: sin esto el hilo anterior queda vivo sondeando
        // un pipe muerto y mpv_cmd enviaba a un canal sin reproductor.
        self.player_cmd_tx = None;
        self.player_evt_rx = None;
        self.mpv_time_pos = 0.0;
        self.mpv_duration = 0.0;
        self.mpv_volume = 100.0;
        self.mpv_drag_pos = None;
        self.webview_capture = None;
        self.webview_duration_shared = None;
        self.pending_direct_headers = None;
        self.webview_paused = false;
        self.webview_time_pos = 0.0;
        self.webview_duration = 0.0;
        self.webview_drag_pos = None;
        self.webview_tick = None;
        self.webview_last_push = None;
        if let Some(mut child) = self.player_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(windows)]
        if self.player_hwnd != 0 {
            unsafe {
                w32::DestroyWindow(self.player_hwnd as *mut std::ffi::c_void);
            }
        }
        self.player_hwnd = 0;
        self.pending_embed = None;
        self.pending_webview = None;
        self.webview = None;
        self.webview_rect = None;
        self.player_rect = None;
    }

    fn start_embedded(&mut self, url: &str) {
        self.pending_embed = None;
        // 1) Camino principal: libmpv con la API de render OpenGL dentro de
        // egui (el video es una textura de nuestra ventana y los controles se
        // pintan encima con egui). Si libmpv no esta disponible, se cae al
        // mpv.exe externo con --wid de siempre.
        let headers = self.pending_direct_headers.take().unwrap_or_default();
        let (referer, ua, cookie) = headers;
        let opts = mpv_embed::MpvOptions {
            referer: referer.clone(),
            user_agent: ua.clone(),
            cookie: cookie.clone(),
        };
        match mpv_embed::MpvPlayer::new(self.egui_ctx.clone(), opts, url) {
            Ok(player) => {
                log_dbg(&format!(
                    "start_embedded: libmpv OK (render OpenGL) url={}",
                    &url[..url.len().min(110)]
                ));
                self.mpv = Some(player);
                self.player_child = None;
                self.player_hwnd = 0;
                self.player_paused = false;
                self.mpv_time_pos = 0.0;
                self.mpv_duration = 0.0;
                self.mpv_drag_pos = None;
                self.status_msg = "Reproduciendo en la app…".to_string();
                return;
            }
            Err(e) => {
                log_dbg(&format!(
                    "start_embedded: libmpv no disponible ({}); fallback mpv.exe externo",
                    e
                ));
                self.pending_direct_headers = Some((referer, ua, cookie));
            }
        }
        #[cfg(windows)]
        {
            use std::ffi::c_void;
            if self.top_hwnd == 0 {
                return;
            }
            let (x, y, w, h) = self
                .player_rect
                .map(|r| {
                    (
                        (r.min.x * self.top_ppp) as i32,
                        (r.min.y * self.top_ppp) as i32,
                        (r.width() * self.top_ppp) as i32,
                        (r.height() * self.top_ppp) as i32,
                    )
                })
                .unwrap_or((24, 200, 900, 506));
            let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
            let name: Vec<u16> = "".encode_utf16().chain(std::iter::once(0)).collect();
            let hwnd = unsafe {
                w32::CreateWindowExW(
                    0,
                    class.as_ptr(),
                    name.as_ptr(),
                    w32::WS_CHILD | w32::WS_VISIBLE | w32::WS_CLIPSIBLINGS,
                    x, y, w, h,
                    self.top_hwnd as *mut c_void,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if hwnd.is_null() {
                log_dbg("start_embedded: hwnd null");
                self.status_msg = "No se pudo incrustar el reproductor; se abre fuera".to_string();
                if !play_in_player(url) {
                    open_external(url);
                }
                return;
            }
            self.player_hwnd = hwnd as usize;
            let Some(player) = self.player_path.clone() else {
                log_dbg("start_embedded: sin player_path (mpv no encontrado)");
                unsafe {
                    w32::DestroyWindow(hwnd);
                }
                self.player_hwnd = 0;
                open_external(url);
                self.status_msg = "Sin mpv/VLC instalado: se abre en el navegador".to_string();
                return;
            };
            let pipe_path = format!(r"\\.\pipe\nueva-web-mpv-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
            let mut cmd = hidden_command(&player);
            cmd.arg(format!("--wid={}", hwnd as isize))
                .arg("--osc=yes")
                .arg("--script-opts=osc-hidetimeout=2500")
                .arg("--input-vo-keyboard=yes")
                .arg(format!("--input-ipc-server={}", pipe_path));
            // F11/ESC los gestiona la app (poll por GetAsyncKeyState): que mpv no los consuma.
            let conf_path = std::env::temp_dir().join("nueva-web-mpv-input.conf");
            let _ = std::fs::write(&conf_path, "F11 ignore\nEscape ignore\n");
            cmd.arg(format!("--input-conf={}", conf_path.display()));
            if let Some((referer, ua, cookie)) = self.pending_direct_headers.take() {
                if !referer.is_empty() {
                    cmd.arg(format!("--referrer={}", referer));
                }
                if !ua.is_empty() {
                    cmd.arg(format!("--user-agent={}", ua));
                }
                if !cookie.is_empty() {
                    cmd.arg(format!("--http-header-fields=Cookie: {}", cookie));
                }
                log_dbg("mpv directo con cabeceras capturadas (referer/ua/cookie)");
            }
            let spawned = cmd
                .arg(url)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            match spawned {
                Ok(child) => {
                    log_dbg(&format!("start_embedded: mpv pid={} player={} rect={:?}", child.id(), player, self.player_rect));
                    self.player_child = Some(child);
                    self.player_paused = false;
                    let (cmd_tx, cmd_rx) = mpsc::channel::<String>();
                    let (evt_tx, evt_rx) = mpsc::channel::<(String, f64)>();
                    spawn_mpv_ipc(pipe_path, cmd_rx, evt_tx);
                    self.player_cmd_tx = Some(cmd_tx);
                    self.player_evt_rx = Some(evt_rx);
                    self.status_msg = "Reproduciendo en la app…".to_string();
                }
                Err(_) => {
                    log_dbg("start_embedded: spawn mpv falló");
                    unsafe {
                        w32::DestroyWindow(hwnd);
                    }
                    self.player_hwnd = 0;
                    open_external(url);
                }
            }
        }
        #[cfg(not(windows))]
        {
            if !play_in_player(url) {
                open_external(url);
            }
        }
    }

    fn sync_player_window(&mut self) {
        #[cfg(windows)]
        if self.player_hwnd != 0 {
            if let Some(r) = self.player_rect {
                if r.bottom() < 10.0 || r.top() > self.screen_rect.height() - 10.0 {
                    unsafe {
                        w32::ShowWindow(self.player_hwnd as *mut std::ffi::c_void, 0);
                    }
                    return;
                }
                unsafe {
                    w32::SetWindowPos(
                        self.player_hwnd as *mut std::ffi::c_void,
                        std::ptr::null_mut(),
                        (r.min.x * self.top_ppp) as i32,
                        (r.min.y * self.top_ppp) as i32,
                        (r.width() * self.top_ppp) as i32,
                        (r.height() * self.top_ppp) as i32,
                        w32::SWP_NOACTIVATE | w32::SWP_SHOWWINDOW,
                    );
                }
            }
        }
    }

    fn start_embedded_webview(&mut self, frame: &eframe::Frame, url: &str, referer: &str) {
        self.pending_webview = None;
        #[cfg(windows)]
        {
            // PowVideo responde 403 Forbidden sin Referer, y la navegación
            // top-level del WebView2 no lo propaga (WebResourceRequest lo
            // ignora/recalcula). Se carga una página local servida por la
            // propia app con el embed en un iframe: así el Referer del iframe
            // sí viaja (igual que en la web, donde funciona).
            let _ = referer;
            self.player_nonce += 1;
            // La página de PowVideo se genera al tamaño que lleva la URL del
            // embed (…-920x560.html por defecto): si se pide tal cual, queda
            // pequeña en el hueco. Se pide exactamente al tamaño del área
            // reservada para que el reproductor nazca a ese tamaño (su
            // stream 1080p se muestra a esa resolución, sin reescalar CSS).
            let (target_w, target_h) = self
                .player_rect
                .map(|r| ((r.width().round() as i64).clamp(320, 2560), (r.height().round() as i64).clamp(180, 1440)))
                .unwrap_or((1280, 720));
            let sized_url = resize_embed(url, target_w, target_h);
            let page_url = format!(
                "http://127.0.0.1:{}/player?src={}&n={}",
                self.player_port,
                percent_encode(&sized_url),
                self.player_nonce
            );
            if let Some(wv) = &self.webview {
                let _ = wv.load_url(&page_url);
                self.status_msg = "Cargando reproductor en la app…".to_string();
                return;
            }
            let r = self
                .player_rect
                .unwrap_or_else(|| egui::Rect::from_min_size(egui::pos2(24.0, 200.0), egui::vec2(900.0, 506.0)));
            let bounds = wry::Rect {
                position: wry::dpi::LogicalPosition::new(r.min.x as i32, r.min.y as i32).into(),
                size: wry::dpi::LogicalSize::new(r.width().max(1.0) as u32, r.height().max(1.0) as u32).into(),
            };
            let capture_arc = std::sync::Arc::new(std::sync::Mutex::new(None::<CapturedDirect>));
            self.webview_capture = Some(capture_arc.clone());
            let dur_arc = std::sync::Arc::new(std::sync::Mutex::new(0.0f64));
            self.webview_duration_shared = Some(dur_arc.clone());
            match wry::WebViewBuilder::new()
                .with_url(page_url.clone())
                .with_autoplay(true)
                .with_new_window_req_handler(|_url, _features| wry::NewWindowResponse::Deny)
                .with_ipc_handler({
                    let tx = self.ipc_tx.clone();
                    move |req| {
                        let _ = tx.send(req.body().clone());
                    }
                })
                .with_bounds(bounds)
                .build_as_child(frame)
            {
                Ok(wv) => {
                    register_powvideo_capture(&wv, &capture_arc, &dur_arc);
                    log_dbg(&format!("webview creado OK bounds={:?}", r));
                    self.webview = Some(wv);
                    self.webview_rect = Some(r);
                    self.status_msg = "Reproduciendo en la app…".to_string();
                }
                Err(_) => {
                    log_dbg("webview crear falló");
                    open_external(url);
                    self.status_msg = "WebView2 no disponible; se abre en el navegador".to_string();
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = frame;
            open_external(url);
        }
    }

    fn sync_webview_bounds(&mut self) {
        #[cfg(windows)]
        let effective = self.player_rect;
        #[cfg(windows)]
        if let (Some(wv), Some(r)) = (&self.webview, effective) {
            if r.bottom() < 10.0 || r.top() > self.screen_rect.height() - 10.0 {
                // Fuera de la zona visible: encoger a 1x1 (oculto) sin tocar la caché.
                let _ = wv.set_bounds(wry::Rect {
                    position: wry::dpi::LogicalPosition::new(0, 0).into(),
                    size: wry::dpi::LogicalSize::new(1, 1).into(),
                });
                return;
            }
            if self.webview_rect != Some(r) {
                let _ = wv.set_bounds(wry::Rect {
                    position: wry::dpi::LogicalPosition::new(r.min.x as i32, r.min.y as i32).into(),
                    size: wry::dpi::LogicalSize::new(r.width().max(1.0) as u32, r.height().max(1.0) as u32).into(),
                });
                self.webview_rect = Some(r);
            }
        }
    }

    fn render_item_row(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, item: &Item) {
        ui.horizontal(|ui| {
            let poster_url = item.poster.clone();
            let path = item.path.clone();
            if ui.allocate_ui(egui::vec2(56.0, 82.0), |ui| {
                self.show_poster(ui, ctx, &poster_url, 56.0, 82.0);
            }).response.clicked() {
                self.open_detail(&path);
            }
            ui.vertical(|ui| {
                let title_btn = ui.add(egui::Button::new(egui::RichText::new(&item.title).strong()).frame(false));
                if title_btn.clicked() {
                    self.open_detail(&path);
                }
                let mut meta = String::new();
                if let Some(r) = &item.rating {
                    meta.push_str(&format!("★ {}  ", r));
                }
                if !item.languages.is_empty() {
                    meta.push_str(&item.languages.join(" · "));
                }
                ui.label(egui::RichText::new(meta).color(MUTED).small());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Ver").clicked() {
                    self.open_detail(&path);
                }
            });
        });
        ui.separator();
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // El contexto GL sigue activo aqui: liberar libmpv/FBO con seguridad.
        self.stop_player();
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll();
        self.screen_rect = ctx.screen_rect();
        while let Ok(msg) = self.ipc_rx.try_recv() {
            if msg == "fs-enter" && !self.webview_fullscreen {
                self.set_fullscreen(true);
            } else if msg == "fs-exit" && self.webview_fullscreen {
                self.set_fullscreen(false);
            } else if msg.starts_with("cmd:") {
                self.handle_overlay_cmd(&msg[4..]);
            }
        }
        // F11 siempre (via egui si la ventana tiene el foco; si no, poll()
        // por GetAsyncKeyState). ESC siempre sale. Guarda anti-doble-disparo.
        {
            let f11 = ctx.input(|i| i.key_pressed(egui::Key::F11));
            let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            if f11 || esc {
                let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
                if now_ms - self.last_fs_toggle_ms > 800 {
                    self.last_fs_toggle_ms = now_ms;
                    let any_fs = self.player_fullscreen || self.webview_fullscreen;
                    let enter = f11 && !any_fs && (self.mpv_active() || self.webview.is_some());
                    self.set_fullscreen(enter);
                    if f11 || any_fs {
                        log_dbg(&format!("fullscreen por teclado -> enter={}", enter));
                    }
                }
            }
        }
        // Teclado del reproductor (sobre nuestros botones): ESPACIO pausa,
        // ←/→ ∓10 s, ↑/↓ volumen. Si hay un campo de texto con foco, no interferir.
        if self.mpv_active() || self.webview.is_some() {
            let typing = ctx.memory(|m| m.focused().is_some());
            if !typing {
                if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                    if self.mpv_active() {
                        let target = !self.player_paused;
                        self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"pause\",{}]}}", target));
                        self.player_paused = target;
                    } else if self.webview.is_some() {
                        self.webview_paused = !self.webview_paused;
                        let w = find_webview_widget(self.top_hwnd);
                        if w != 0 { send_key_to_player(w, 0x20); }
                        log_dbg(&format!("webview tecla ESPACIO widget={}", w));
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                    if self.mpv_active() {
                        self.mpv_cmd("{\"command\":[\"seek\",10,\"relative\"]}".to_string());
                    } else if self.webview.is_some() {
                        let w = find_webview_widget(self.top_hwnd);
                        if w != 0 { send_key_to_player(w, 0x27); send_key_to_player(w, 0x27); }
                        self.webview_time_pos += 10.0;
                        if self.webview_duration > 0.0 && self.webview_time_pos > self.webview_duration { self.webview_time_pos = self.webview_duration; }
                        log_dbg(&format!("webview tecla → widget={}", w));
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                    if self.mpv_active() {
                        self.mpv_cmd("{\"command\":[\"seek\",-10,\"relative\"]}".to_string());
                    } else if self.webview.is_some() {
                        let w = find_webview_widget(self.top_hwnd);
                        if w != 0 { send_key_to_player(w, 0x25); send_key_to_player(w, 0x25); }
                        self.webview_time_pos = (self.webview_time_pos - 10.0).max(0.0);
                        log_dbg(&format!("webview tecla ← widget={}", w));
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) || ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    let up = ctx.input(|i| i.key_pressed(egui::Key::ArrowUp));
                    if self.mpv_active() {
                        let v = if up { (self.mpv_volume + 10.0).clamp(0.0, 130.0) } else { (self.mpv_volume - 10.0).clamp(0.0, 130.0) };
                        self.mpv_cmd(format!("{{\"command\":[\"set_property\",\"volume\",{}]}}", v));
                        self.mpv_volume = v;
                    } else if self.webview.is_some() {
                        let w = find_webview_widget(self.top_hwnd);
                        let vk = if up { 0x26 } else { 0x28 };
                        if w != 0 { for _ in 0..5 { send_key_to_player(w, vk); } }
                        log_dbg(&format!("webview tecla volumen {} widget={}", if up { "+" } else { "-" }, w));
                    }
                }
            }
        }
        self.top_hwnd = get_top_hwnd(frame);
        self.top_ppp = ctx.pixels_per_point();
        if self.pending_embed.is_some() {
            let url = self.pending_embed.clone().unwrap();
            self.start_embedded(&url);
        }
        if self.pending_webview.is_some() && (self.player_rect.is_some() || self.webview.is_some()) {
            let (url, referer) = self.pending_webview.clone().unwrap();
            self.start_embedded_webview(frame, &url, &referer);
        }
        if self.pending || self.player_active() || self.webview.is_some() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        // Pantalla completa con libmpv: el video y sus controles ocupan TODO el
        // monitor, sin cabecera encima ni franja inferior reservada (el aspecto
        // 16:9 lo ajusta libmpv dentro del rectangulo). Antes se reservaban
        // 140 px para la botonera antigua y el video quedaba con un borde
        // inferior enorme y barras laterales.
        if self.player_fullscreen && self.mpv.is_some() {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::default()
                        .fill(egui::Color32::BLACK)
                        .inner_margin(egui::Margin::ZERO),
                )
                .show(ctx, |ui| {
                    let full = ui.available_rect_before_wrap();
                    ui.painter().rect_filled(full, 0.0, egui::Color32::BLACK);
                    // Rect 16:9 centrado: en un monitor 16:9 coincide con toda
                    // la pantalla; en otros aspectos deja margenes iguales
                    // arriba/abajo (o lados) y los controles quedan dentro del video.
                    let (w, h) = contain_16_9(full.width(), full.height());
                    let prect = egui::Rect::from_center_size(full.center(), egui::vec2(w, h));
                    self.player_rect = Some(prect);
                    self.mpv_surface_ui(ui, prect, ctx);
                });
            self.sync_player_window();
            self.sync_webview_bounds();
            return;
        }

        // Pantalla completa real del reproductor: solo video + controles
        // (sin cabecera ni ficha alrededor).
        if (self.player_fullscreen && self.mpv_active()) || (self.webview_fullscreen && self.webview.is_some()) {
            egui::CentralPanel::default().show(ctx, |ui| {
                let avail = ui.available_rect_before_wrap();
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(egui::RichText::new("← Volver").strong().size(15.0).color(WHITE)).fill(egui::Color32::from_black_alpha(140)).corner_radius(egui::CornerRadius::same(20))).clicked() {
                        self.set_fullscreen(false);
                    }
                    if let Some(d) = &self.detail {
                        ui.label(egui::RichText::new(&d.title).size(16.0).color(MUTED));
                    }
                });
                ui.add_space(6.0);
                let vh = (avail.height() - 140.0).max(120.0);
                let (prect, _resp) = ui.allocate_exact_size(egui::vec2(avail.width(), vh), egui::Sense::hover());
                self.player_rect = Some(prect);
                if self.mpv.is_some() {
                    self.mpv_surface_ui(ui, prect, ctx);
                }
                self.sync_player_window();
                self.sync_webview_bounds();
                self.player_controls_ui(ui, ctx);
            });
            return;
        }

        // BETA: overlay de controles sobre la franja inferior del video (mpv).
        #[cfg(windows)]
        if self.player_child.is_some() && !self.player_fullscreen {
            if let Some((sx, sy, sw, sh)) = player_strip_logical_rect(self.player_hwnd, self.top_ppp) {
                let vp_id = egui::ViewportId::from_hash_of("overlay-controls-beta");
                let builder = egui::ViewportBuilder::default()
                    .with_title("overlay")
                    .with_decorations(false)
                    .with_resizable(false)
                    .with_window_level(egui::WindowLevel::AlwaysOnTop)
                    .with_position(egui::pos2(sx, sy))
                    .with_inner_size(egui::vec2(sw, sh));
                let key = (sx.round() as i32, sy.round() as i32, sw.round() as u32, sh.round() as u32);
                if self.overlay_last_rect != Some(key) {
                    self.overlay_last_rect = Some(key);
                    log_dbg(&format!("beta overlay strip x={} y={} w={} h={}", key.0, key.1, key.2, key.3));
                }
                ctx.show_viewport_immediate(vp_id, builder, |octx, _class| {
                    octx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(sx, sy)));
                    octx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(sw, sh)));
                    let mut visuals = egui::Visuals::dark();
                    visuals.panel_fill = egui::Color32::from_rgb(10, 10, 10);
                    visuals.window_fill = egui::Color32::from_rgb(10, 10, 10);
                    visuals.extreme_bg_color = egui::Color32::from_rgb(10, 10, 10);
                    octx.set_visuals(visuals);
                    egui::CentralPanel::default()
                        .frame(egui::Frame::default().fill(egui::Color32::from_rgb(10, 10, 10)).inner_margin(egui::Margin::ZERO))
                        .show(octx, |ui| {
                            self.player_controls_ui(ui, octx);
                        });
                });
            }
        }

        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::default().fill(BG).inner_margin(egui::Margin::symmetric(20, 10)))
            .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("NUEVA WEB").strong().size(24.0).color(ACCENT));
                let resp = ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(420.0).hint_text("Buscar películas y series…"));
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add(primary_btn("Buscar")).clicked() || enter {
                    self.submit_search();
                }
                ui.separator();
                let inicio = nav_btn(ui, "Inicio", self.nav == Nav::Inicio);
                if inicio.clicked() {
                    self.stop_player();
                    self.nav = Nav::Inicio;
                    self.scope = Scope::All;
                    self.view = View::Home;
                }
                let pelis = nav_btn(ui, "Películas", self.nav == Nav::Peliculas);
                if pelis.clicked() {
                    self.stop_player();
                    self.nav = Nav::Peliculas;
                    self.scope = Scope::Movie;
                    self.listing_key = "peliculas".to_string();
                    self.listing_page = 1;
                    self.send(Req::Listing("peliculas".to_string(), 1), "Cargando Películas…");
                }
                let series = nav_btn(ui, "Series", self.nav == Nav::Series);
                if series.clicked() {
                    self.stop_player();
                    self.nav = Nav::Series;
                    self.scope = Scope::Serie;
                    self.listing_key = "series".to_string();
                    self.listing_page = 1;
                    self.send(Req::Listing("series".to_string(), 1), "Cargando Series…");
                }
                let cuenta_label = if self.configured { "Cuenta" } else { "⚠ Cuenta" };
                if ui.button(cuenta_label).clicked() {
                    self.view = View::Login;
                }
                if self.pending {
                    ui.spinner();
                }
            });
            if self.nav == Nav::Peliculas {
                ui.horizontal(|ui| {
                    for (label, key) in [("Todas", "peliculas"), ("Estreno", "peliculas-estreno"), ("Actualizadas", "peliculas-actualizadas")] {
                        let selected = self.listing_key == key;
                        if ui.selectable_label(selected, label).clicked() {
                            self.listing_key = key.to_string();
                            self.listing_page = 1;
                            self.send(Req::Listing(key.to_string(), 1), "Cargando apartado…");
                        }
                    }
                });
            }
            if !self.status_msg.is_empty() {
                let is_error = self.status_msg.contains("Error") || self.status_msg.contains("No se pudo");
                let color = if is_error { egui::Color32::from_rgb(255, 138, 131) } else { MUTED };
                ui.label(egui::RichText::new(&self.status_msg).color(color).small());
            }
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                match self.view {
                    View::Login => {
                        ui.add_space(56.0);
                        ui.vertical_centered(|ui| {
                            ui.label(egui::RichText::new("Iniciar sesión en HDFull").strong().size(24.0));
                            ui.add_space(6.0);
                            ui.add(egui::Label::new(egui::RichText::new("Introduce tu usuario y contraseña. Quedan en memoria en esta sesión (o en .env si marcas guardar). También puedes definir HDFULL_USER/HDFULL_PASSWORD o un .env junto a la app.").color(MUTED)).wrap_mode(egui::TextWrapMode::Wrap));
                            ui.add_space(14.0);
                            ui.label("Usuario");
                            let _r_user = ui.add(egui::TextEdit::singleline(&mut self.login_user).desired_width(320.0));
                            ui.label("Contraseña");
                            let r_pass = ui.add(egui::TextEdit::singleline(&mut self.login_pass).password(true).desired_width(320.0));
                            let enter = r_pass.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            ui.add_space(8.0);
                            ui.checkbox(&mut self.remember_creds, "Guardar en .env junto a la app (texto plano)");
                            ui.add_space(6.0);
                            if ui.add(primary_btn("Entrar")).clicked() || enter {
                                self.submit_login();
                            }
                            if self.configured && ui.add(pill_btn("Cancelar")).clicked() {
                                self.view = View::Home;
                            }
                        });
                    }
                    View::Home => {
                        if let Some(first) = self.listing_items.first().cloned() {
                            let hero_url = { let f = fanart_url(&first.poster); if f.is_empty() { first.poster.clone() } else { f } };
                            let hw = ui.available_width();
                            let hh = (hw * 9.0 / 16.0).clamp(200.0, 380.0);
                            self.show_backdrop(ui, ctx, &hero_url, hw, hh, &first.title, None);
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&first.title).strong().size(28.0).color(WHITE));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.add(egui::Button::new(egui::RichText::new("▶ Ver ahora").strong().size(16.0).color(WHITE)).fill(ACCENT).corner_radius(egui::CornerRadius::same(24)).min_size(egui::vec2(170.0, 48.0))).clicked() {
                                        let p = first.path.clone();
                                        self.open_detail(&p);
                                        self.autoplay_pending = true;
                                    }
                                });
                            });
                            ui.add_space(18.0);
                            ui.label(egui::RichText::new("Seguir explorando").strong().size(20.0).color(WHITE));
                            ui.add_space(8.0);
                        }
                        ui.add_space(72.0);
                        ui.vertical_centered(|ui| {
                            ui.label(egui::RichText::new("¿Qué quieres ver?").strong().size(34.0));
                            ui.add_space(6.0);
                            ui.add(egui::Label::new(egui::RichText::new("Busca como en la web original: los resultados y los vídeos vienen en vivo de HDFull, sin navegador.").color(MUTED)).wrap_mode(egui::TextWrapMode::Wrap));
                            ui.add_space(18.0);
                            ui.horizontal(|ui| {
                                for q in ["Greyhound", "spider-man", "La que se avecina"] {
                                    if ui.button(q).clicked() {
                                        self.scope = Scope::All;
                                        self.nav = Nav::Inicio;
                                        self.query = q.to_string();
                                        self.submit_search();
                                    }
                                }
                            });
                            ui.add_space(20.0);
                            ui.label(egui::RichText::new("🔎 Búsqueda en vivo · 🎬 Películas y Series · ▶ Vídeo directo sin captcha cuando el servidor lo permite").color(MUTED).small());
                        });
                    }
                    View::Results => {
                        let scope_label = match self.scope {
                            Scope::Movie => " en películas",
                            Scope::Serie => " en series",
                            Scope::All => "",
                        };
                        if let Some((q, _sections, _items)) = &self.results {
                            ui.label(egui::RichText::new(format!("Resultados{} para: \"{}\"", scope_label, q)).strong().size(17.0));
                        }
                        if let Some((_q, sections, _items)) = self.results.clone() {
                            let mut any = false;
                            for section in &sections {
                                if self.scope != Scope::All && section.kind != "all" {
                                    let want = match self.scope { Scope::Movie => "movie", Scope::Serie => "serie", Scope::All => "" };
                                    if section.kind != want {
                                        continue;
                                    }
                                }
                                any = true;
                                ui.label(egui::RichText::new(&section.heading).strong().size(17.0));
                                ui.separator();
                                let items = section.items.clone();
                                self.item_grid(ui, ctx, &items);
                                ui.add_space(10.0);
                            }
                            if !any {
                                ui.label("Sin resultados. Prueba con otro título o cambia de apartado arriba.");
                            }
                        }
                    }
                    View::Listing => {
                        ui.label(egui::RichText::new(&self.listing_title.clone()).strong().size(32.0));
                        ui.separator();
                        let items = self.listing_items.clone();
                        self.item_grid(ui, ctx, &items);
                        if items.is_empty() && !self.pending {
                            ui.vertical_centered(|ui| {
                                ui.label(egui::RichText::new("Sin resultados en este apartado.").color(MUTED));
                            });
                        }
                        if self.listing_has_next && ui.add(primary_btn("Ver más")).clicked() {
                            self.listing_page += 1;
                            let key = self.listing_key.clone();
                            let page = self.listing_page;
                            self.send(Req::Listing(key, page), "Cargando más…");
                        }
                    }
                    View::Detail => {
                        let back_label = if self.detail.as_ref().map(|d| d.kind.as_str()) == Some("movie") { "← Películas" } else { "← Series" };
                        if nav_btn(ui, back_label, false).clicked() {
                            self.stop_player();
                            self.view = if self.last_view == View::Detail { View::Home } else { self.last_view };
                        }
                        ui.add_space(10.0);
                        if self.detail.is_none() {
                            ui.add_space(48.0);
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(10.0);
                                ui.label(egui::RichText::new("Cargando ficha…").color(MUTED));
                            });
                        } else {
                            self.render_detail(ui, ctx);
                        }
                    }
                }
            });
        });
    }
}

impl App {
    fn render_detail(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let d = match &self.detail {
            Some(d) => d,
            None => return,
        };
        let title = d.title.clone();
        let subtitle = d.subtitle.clone();
        let poster = d.poster.clone();
        let description = d.description.clone();
        let year = d.year;
        let imdb_rating = d.imdb_rating;
        let imdb_id = d.imdb_id.clone();
        let clean_list = |v: &Vec<String>| v.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let genres_list = clean_list(&d.genres);
        let directors = clean_list(&d.directors).join(", ");
        let actors = clean_list(&d.actors).join(", ");
        let status = d.status.clone();
        let kind = d.kind.clone();
        let path = d.path.clone();
        let prev_episode = d.prev_episode.clone();
        let next_episode = d.next_episode.clone();
        let perma = d.perma.clone().unwrap_or_else(|| path.split('/').nth(2).unwrap_or("").to_string());
        let show_id = d.show_id.clone();
        let seasons: Vec<(i64, String)> = d.seasons.iter().map(|s| (s.season, s.label.clone())).collect();
        let recommendations = d.recommendations.clone();
        let has_trailer = d.trailer_embed.is_some();
        let has_streams = d.links.iter().any(|l| l.typ == "s");
        let has_downloads = d.links.iter().any(|l| l.typ == "d");
        let best_idx: Option<usize> = d.links.iter().enumerate()
            .filter(|(_, l)| l.typ == "s")
            .min_by_key(|(_, l)| {
                let prio = match l.provider_name.as_str() {
                    "vidmoly.me" => 0, "streamtape.com" => 1, "mixdrop.bz" => 2, "vidoza.net" => 3,
                    "upstream.to" => 4, "cloudvideo.tv" => 5, "gamovideo.com" => 6, "waaw.tv" => 7,
                    "powvideo.org" => 8, "streamplay.to" => 9, _ => 5,
                };
                (l.requires_captcha, prio)
            })
            .map(|(i, _)| i);

        // Contenedor centrado (máx. 980px) con márgenes amplios, sobre negro puro.
        let container_w = if kind == "episode" || kind == "serie" { (ui.available_width() - 48.0).max(320.0) } else { 980.0 };
        let center_margin = ((ui.available_width() - container_w) / 2.0).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(center_margin);
            ui.vertical(|ui| {
                ui.set_width(container_w);
        if kind == "episode" {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("EPISODIO").strong().size(12.0).color(RED_SMALL));
                ui.label(egui::RichText::new(&title).strong().size(19.0).color(WHITE));
                if let Some(sub) = &subtitle {
                    if !sub.is_empty() {
                        ui.label(egui::RichText::new(sub).size(14.0).color(MUTED2));
                    }
                }
                if let Some(idx) = best_idx {
                    if ui.add(pill_btn("▶ Reproducir")).clicked() {
                        let link = self.detail.as_ref().unwrap().links[idx].clone();
                        self.play_link(&link);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let lbl = if self.show_episode_info { "Ocultar información" } else { "ℹ Información" };
                    if ui.add(pill_btn(lbl)).clicked() {
                        self.show_episode_info = !self.show_episode_info;
                    }
                });
            });
            ui.add_space(10.0);
        }
        // Banner limpio (sin degradados ni texto encima), metadatos, título y acciones
        if !poster.is_empty() && kind != "episode" {
            let fanart = fanart_url(&poster);
            let hero_url = if fanart.is_empty() { poster.clone() } else { fanart };
            let width = ui.available_width();
            let height = (width * 9.0 / 16.0).clamp(200.0, 420.0);
            self.show_backdrop(ui, ctx, &hero_url, width, height, &title, subtitle.as_deref());
        }
        if kind != "episode" {
        ui.add_space(16.0);
        {
            let kind_label = if kind == "movie" { "ESTRENO" } else if kind == "episode" { "EPISODIO" } else { "SERIE" };
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(kind_label).strong().size(13.0).color(RED_SMALL));
                if let Some(y) = year {
                    ui.label(egui::RichText::new("·").color(MUTED));
                    ui.label(egui::RichText::new(y.to_string()).size(15.0));
                }
                if let Some(r) = imdb_rating {
                    ui.label(egui::RichText::new("·").color(MUTED));
                    ui.label(egui::RichText::new(format!("★ {:.1}", r)).size(15.0));
                }
                if !genres_list.is_empty() {
                    ui.label(egui::RichText::new("·").color(MUTED));
                    ui.label(egui::RichText::new(genres_list.join(", ")).size(15.0).color(DESC_TEXT));
                }
            });
        }
        ui.add_space(6.0);
        ui.label(egui::RichText::new(&title).strong().size(40.0).color(WHITE));
        if let Some(sub) = &subtitle {
            if !sub.is_empty() {
                ui.label(egui::RichText::new(sub).strong().size(20.0).color(MUTED2));
            }
        }
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(idx) = best_idx {
                if ui.add(egui::Button::new(egui::RichText::new("▶ Reproducir").strong().size(17.0).color(WHITE)).fill(ACCENT).corner_radius(egui::CornerRadius::same(10)).min_size(egui::vec2(190.0, 52.0))).clicked() {
                    let link = self.detail.as_ref().unwrap().links[idx].clone();
                    self.play_link(&link);
                }
            }
            if has_streams && ui.add(pill_btn("Servidores ▾")).clicked() {
                self.tab = DetailTab::Online;
                self.fix_lang_for_tab();
                self.scroll_to_links = true;
            }
            if has_trailer && ui.add(pill_btn("Tráiler")).clicked() {
                self.tab = DetailTab::Trailer;
                self.scroll_to_links = true;
            }
            if let Some(prev) = &prev_episode {
                let p = prev.clone();
                if ui.add(pill_btn("« Previo")).clicked() {
                    self.open_detail(&p);
                    self.autoplay_pending = true;
                }
            }
            if kind == "episode" && ui.add(pill_btn("Episodios")).clicked() {
                self.open_detail(&format!("/serie/{}", perma));
            }
            if let Some(next) = &next_episode {
                let n = next.clone();
                if ui.add(pill_btn("Siguiente »")).clicked() {
                    self.open_detail(&n);
                    self.autoplay_pending = true;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(ghost_link_btn("Ver en HDFull ↗")).clicked() {
                    open_external(&format!("https://hdfull.love{}", path));
                }
                if let Some(id) = &imdb_id {
                    let url = format!("https://imdb.com/title/{}", id);
                    if ui.add(ghost_link_btn("IMDb ↗")).clicked() {
                        open_external(&url);
                    }
                }
            });
        });
        ui.add_space(10.0);
        }

        // Área del reproductor incrustado (mpv con --wid / WebView2): ajuste
        // contain al ancho Y alto visibles de la ventana, sin desbordar ni
        // recortar, centrado horizontalmente y en 16:9.
        if self.player_active() || self.pending_embed.is_some() || self.pending_webview.is_some() || self.webview.is_some() {
            let avail_w = ui.available_width();
            let avail_h = (self.screen_rect.height() - 170.0).max(180.0);
            let (width, height) = contain_16_9(avail_w, avail_h);
            ui.horizontal(|ui| {
                let leftover = (avail_w - width).max(0.0);
                if leftover > 2.0 {
                    ui.add_space(leftover / 2.0);
                }
                let vh = height;
                let (prect, _presp) = ui.allocate_exact_size(egui::vec2(width, vh), egui::Sense::hover());
                self.player_rect = Some(prect);
                if self.mpv.is_some() {
                    self.mpv_surface_ui(ui, prect, ctx);
                }
                if self.player_scroll_pending {
                    self.player_scroll_pending = false;
                    ui.scroll_to_rect(prect, Some(egui::Align::Center));
                }
                self.sync_player_window();
                self.sync_webview_bounds();
            });
            // BETA: en ventana normal los controles mpv van en la ventana
            // overlay sobre el video (ver update); aqui no se dibuja franja.
            if kind == "episode" && self.show_episode_info {
                ui.add_space(10.0);
                if !poster.is_empty() {
                    let fanart = fanart_url(&poster);
                    let hero_url = if fanart.is_empty() { poster.clone() } else { fanart };
                    let width = ui.available_width();
                    let height = (width * 9.0 / 16.0).clamp(200.0, 420.0);
                    self.show_backdrop(ui, ctx, &hero_url, width, height, &title, subtitle.as_deref());
                }
                ui.add_space(16.0);
                {
                    let kind_label = if kind == "movie" { "ESTRENO" } else if kind == "episode" { "EPISODIO" } else { "SERIE" };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(kind_label).strong().size(13.0).color(RED_SMALL));
                        if let Some(y) = year {
                            ui.label(egui::RichText::new("·").color(MUTED));
                            ui.label(egui::RichText::new(y.to_string()).size(15.0));
                        }
                        if let Some(r) = imdb_rating {
                            ui.label(egui::RichText::new("·").color(MUTED));
                            ui.label(egui::RichText::new(format!("★ {:.1}", r)).size(15.0));
                        }
                        if !genres_list.is_empty() {
                            ui.label(egui::RichText::new("·").color(MUTED));
                            ui.label(egui::RichText::new(genres_list.join(", ")).size(15.0).color(DESC_TEXT));
                        }
                    });
                }
                ui.add_space(6.0);
                ui.label(egui::RichText::new(&title).strong().size(40.0).color(WHITE));
                if let Some(sub) = &subtitle {
                    if !sub.is_empty() {
                        ui.label(egui::RichText::new(sub).strong().size(20.0).color(MUTED2));
                    }
                }
                ui.add_space(14.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(idx) = best_idx {
                        if ui.add(egui::Button::new(egui::RichText::new("▶ Reproducir").strong().size(17.0).color(WHITE)).fill(ACCENT).corner_radius(egui::CornerRadius::same(10)).min_size(egui::vec2(190.0, 52.0))).clicked() {
                            let link = self.detail.as_ref().unwrap().links[idx].clone();
                            self.play_link(&link);
                        }
                    }
                    if has_streams && ui.add(pill_btn("Servidores ▾")).clicked() {
                        self.tab = DetailTab::Online;
                        self.fix_lang_for_tab();
                        self.scroll_to_links = true;
                    }
                    if has_trailer && ui.add(pill_btn("Tráiler")).clicked() {
                        self.tab = DetailTab::Trailer;
                        self.scroll_to_links = true;
                    }
                    if let Some(prev) = &prev_episode {
                        let p = prev.clone();
                        if ui.add(pill_btn("« Previo")).clicked() {
                            self.open_detail(&p);
                            self.autoplay_pending = true;
                        }
                    }
                    if kind == "episode" && ui.add(pill_btn("Episodios")).clicked() {
                        self.open_detail(&format!("/serie/{}", perma));
                    }
                    if let Some(next) = &next_episode {
                        let n = next.clone();
                        if ui.add(pill_btn("Siguiente »")).clicked() {
                            self.open_detail(&n);
                            self.autoplay_pending = true;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(ghost_link_btn("Ver en HDFull ↗")).clicked() {
                            open_external(&format!("https://hdfull.love{}", path));
                        }
                        if let Some(id) = &imdb_id {
                            let url = format!("https://imdb.com/title/{}", id);
                            if ui.add(ghost_link_btn("IMDb ↗")).clicked() {
                                open_external(&url);
                            }
                        }
                    });
                });
            }
            ui.add_space(10.0);
        } else {
            self.player_rect = None;
        }

        // Si hay un reproductor activo, no mostrar más información:
        // solo el vídeo y sus controles sobre él.
        if self.player_active() || self.webview.is_some() || self.pending_embed.is_some() || self.pending_webview.is_some() {
            return;
        }

        // Series: indice estilo Netflix (temporadas a la izquierda,
        // episodios a la derecha). Solo en fichas de serie.
        if kind == "serie" && !seasons.is_empty() && show_id.is_some() {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(300.0);
                    ui.label(egui::RichText::new("SERIE").strong().size(12.0).color(RED_SMALL));
                    ui.add_space(8.0);
                    let eps_count = self.episodes.len();
                    for (n, label) in &seasons {
                        let selected = self.episodes_season == Some(*n);
                        let count_txt = if selected && eps_count > 0 { format!("{} episodios", eps_count) } else { String::new() };
                        let (rect, rr) = ui.allocate_exact_size(egui::vec2(300.0, 38.0), egui::Sense::click());
                        let p = ui.painter();
                        if selected {
                            p.rect_filled(rect, 8.0, SURFACE);
                            p.rect_stroke(rect, egui::CornerRadius::same(8), egui::Stroke::new(1.5_f32, WHITE), egui::StrokeKind::Inside);
                        } else if rr.hovered() {
                            p.rect_filled(rect, 8.0, SURFACE);
                        }
                        let season_txt = if label == "Especiales" { "Especiales".to_string() } else { format!("Temporada {}", n) };
                        p.text(egui::pos2(rect.left() + 12.0, rect.center().y), egui::Align2::LEFT_CENTER, season_txt, egui::FontId::proportional(17.0), if selected { WHITE } else { MUTED2 });
                        if !count_txt.is_empty() {
                            p.text(egui::pos2(rect.right() - 12.0, rect.center().y), egui::Align2::RIGHT_CENTER, &count_txt, egui::FontId::proportional(13.0), MUTED2);
                        }
                        if rr.clicked() {
                            self.episodes_season = Some(*n);
                            if let Some(show) = &show_id {
                                self.pending = true;
                                let _ = self.tx.send(Req::Episodes(show.clone(), n.to_string()));
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    let sel = self.episodes_season.unwrap_or(0);
                    ui.label(egui::RichText::new(format!("Temporada {}", sel)).strong().size(20.0).color(WHITE));
                    ui.add_space(8.0);
                    let eps = self.episodes.clone();
                    if eps.is_empty() {
                        ui.label(egui::RichText::new("Cargando episodios…").color(MUTED));
                    }
                    for ep in &eps {
                        let ep_path = format!("/serie/{}/temporada-{}/episodio-{}", perma, ep.season, ep.episode);
                        let thumb = if ep.thumbnail.is_empty() { String::new() } else { format!("https://hdfullcdn.cc/tthumb/130x190/{}", ep.thumbnail) };
                        let t = format!("{}x{} — {}", ep.season, ep.episode, if ep.title_es.is_empty() { &ep.title_en } else { &ep.title_es });
                        let mut meta = ep.languages.join(", ");
                        if !ep.date_aired.is_empty() {
                            if !meta.is_empty() { meta.push_str(" · "); }
                            meta.push_str(&ep.date_aired);
                        }
                        let mut ep_clicked = false;
                        let row = ui.horizontal(|ui| {
                            let thumb_resp = self.show_poster(ui, ctx, &thumb, 320.0, 180.0);
                            if thumb_resp.clicked() {
                                ep_clicked = true;
                            }
                            ui.vertical(|ui| {
                                if ui.add(egui::Button::new(egui::RichText::new(&t).strong().size(17.0).color(WHITE)).frame(false)).clicked() {
                                    ep_clicked = true;
                                }
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new(&meta).color(MUTED).size(13.0));
                            });
                        });
                        let rr = row.response;
                        if rr.hovered() {
                            ui.painter().rect_stroke(rr.rect.expand(2.0), egui::CornerRadius::same(10), egui::Stroke::new(1.5_f32, WHITE), egui::StrokeKind::Inside);
                        }
                        if ep_clicked || rr.clicked() {
                            self.open_detail(&ep_path);
                            self.autoplay_pending = true;
                        }
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);
                    }
                });
            });
            ui.add_space(14.0);
        }

        if kind != "episode" || self.show_episode_info {
        ui.horizontal_top(|ui| {
            self.show_poster(ui, ctx, &poster, 240.0, 360.0);
            ui.vertical(|ui| {
                ui.label(egui::RichText::new("Sinopsis").strong().size(22.0).color(WHITE));
                ui.add_space(6.0);
                ui.add(egui::Label::new(egui::RichText::new(&description).color(DESC_TEXT).size(17.0)).wrap_mode(egui::TextWrapMode::Wrap));
                if !directors.is_empty() {
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Director:").color(MUTED).size(15.0));
                        ui.label(egui::RichText::new(&directors).size(15.0));
                    });
                }
                if let Some(s) = &status {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("Estado:").color(MUTED).size(15.0));
                        ui.label(egui::RichText::new(s.clone()).size(15.0));
                    });
                }
                if !actors.is_empty() {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(egui::RichText::new(format!("Elenco: {}", actors)).color(DESC_TEXT).size(15.0)).wrap_mode(egui::TextWrapMode::Wrap));
                }

            });
        });
        }

            });
        });


        if kind != "episode" || self.show_episode_info {
        // Pestañas Trailer / Online / Descargas
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if has_trailer && tab_btn(ui, "Trailer", self.tab == DetailTab::Trailer).clicked() {
                self.tab = DetailTab::Trailer;
            }
            if has_streams && tab_btn(ui, "Servidores", self.tab == DetailTab::Online).clicked() {
                self.tab = DetailTab::Online;
                self.fix_lang_for_tab();
            }
            if has_downloads && tab_btn(ui, "Descargas", self.tab == DetailTab::Downloads).clicked() {
                self.tab = DetailTab::Downloads;
                self.fix_lang_for_tab();
            }
        });
        ui.separator();

        match self.tab {
            DetailTab::Trailer => {
                let (trailer, embed) = {
                    let d = self.detail.as_ref().unwrap();
                    (d.trailer.clone(), d.trailer_embed.clone())
                };
                ui.label("Tráiler oficial (YouTube)");
                ui.horizontal(|ui| {
                    if ui.add(pill_btn("▶ Ver tráiler")).clicked() {
                        let url = embed.or(trailer).unwrap_or_default();
                        if !url.is_empty() {
                            self.stop_player();
                            if !play_in_player(&url) {
                                open_external(&url);
                            }
                        }
                    }
                });
            }
            DetailTab::Online | DetailTab::Downloads => {
                self.render_links(ui, ctx);
            }
        }

        // Reportar (formulario inline)
        if let Some((typ, id, label)) = self.report_for.clone() {
            ui.add_space(8.0);
            ui.label(format!("Reportar enlace: {}", label));
            ui.add(egui::TextEdit::multiline(&mut self.report_text).desired_width(520.0).hint_text("Explica el problema en pocas palabras…"));
            ui.horizontal(|ui| {
                if ui.button("Enviar reporte").clicked() {
                    let problem = self.report_text.trim().to_string();
                    if problem.is_empty() {
                        self.status_msg = "Escribe el problema".to_string();
                    } else {
                        self.send(Req::Report(typ.clone(), id.clone(), problem), "Enviando reporte…");
                    }
                }
                if ui.button("Cancelar").clicked() {
                    self.report_for = None;
                    self.report_text.clear();
                }
            });
        }

        // Recomendaciones
        if !recommendations.is_empty() {
            ui.add_space(16.0);
            ui.label(egui::RichText::new(format!("Si te gustó {}, también te recomendamos…", title)).strong().size(16.0));
            ui.horizontal_wrapped(|ui| {
                for rec in &recommendations {
                    let rec_path = rec.path.clone();
                    ui.vertical(|ui| {
                        self.show_poster(ui, ctx, &rec.poster, 84.0, 126.0);
                        if ui.add(egui::Button::new(&rec.title).frame(false)).clicked() {
                            self.open_detail(&rec_path);
                        }
                    });
                }
            });
        }
        }
    }

    fn fix_lang_for_tab(&mut self) {
        if let Some(d) = &self.detail {
            let counts = self.tab_counts(d);
            if self.lang != "ALL" && !counts.contains_key(&self.lang) {
                self.lang = "ALL".to_string();
            }
        }
    }

    fn render_links(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let d = match &self.detail {
            Some(d) => d,
            None => return,
        };
        let type_key = if self.tab == DetailTab::Downloads { "d" } else { "s" };
        let counts = self.tab_counts(d);
        let head_resp = ui.label(egui::RichText::new(if type_key == "d" { "Descargas disponibles" } else { "Servidores disponibles" }).strong().size(17.0));
        self.links_rect = Some(head_resp.rect);
        if self.scroll_to_links {
            self.scroll_to_links = false;
            ui.scroll_to_rect(head_resp.rect, Some(egui::Align::Center));
        }
        ui.add_space(6.0);

        // Barra de idiomas (como la original)
        ui.horizontal_wrapped(|ui| {
            let order = ["ESP", "LAT", "ESPSUB", "ENG", "ENGSUB"];
            let mut codes: Vec<String> = counts.keys().filter(|k| *k != "ALL").cloned().collect();
            codes.sort_by_key(|c| order.iter().position(|o| *o == c.as_str()).unwrap_or(99));
            let all_label = format!("Todos ({})", counts.get("ALL").copied().unwrap_or(0));
            if ui.selectable_label(self.lang == "ALL", all_label).clicked() {
                self.lang = "ALL".to_string();
                self.lang_pref = "ALL".to_string();
            }
            for code in codes {
                let n = counts.get(&code).copied().unwrap_or(0);
                if ui.selectable_label(self.lang == code, format!("{} ({})", code, n)).clicked() {
                    self.lang = code.clone();
                    self.lang_pref = code;
                }
            }
        });

        let mut links: Vec<backend::Link> = d.links.iter()
            .filter(|l| l.typ == type_key && (self.lang == "ALL" || l.lang == self.lang))
            .map(|l| backend::Link {
                id_raw: l.id_raw.clone(),
                provider_raw: l.provider_raw.clone(),
                requires_captcha: l.requires_captcha,
                provider_name: l.provider_name.clone(),
                typ: l.typ.clone(),
                code: l.code.clone(),
                lang: l.lang.clone(),
                lang_label: l.lang_label.clone(),
                flag: l.flag.clone(),
                quality: l.quality.clone(),
                quality_label: l.quality_label.clone(),
                embed_url: l.embed_url.clone(),
                watch_url: l.watch_url.clone(),
                ext_url: l.ext_url.clone(),
                width: l.width,
                height: l.height,
            })
            .collect();
        if type_key == "s" {
            let prio = |name: &str| match name {
                "vidmoly.me" => 0, "streamtape.com" => 1, "mixdrop.bz" => 2, "vidoza.net" => 3,
                "upstream.to" => 4, "cloudvideo.tv" => 5, "gamovideo.com" => 6, "waaw.tv" => 7,
                "powvideo.org" => 8, "streamplay.to" => 9, _ => 5,
            };
            let qrank = |q: &str| match q { "hd1080" => 0, "hd720" => 1, "rhdtv" => 2, _ => 3 };
            links.sort_by(|a, b| {
                a.requires_captcha.cmp(&b.requires_captcha)
                    .then(prio(&a.provider_name).cmp(&prio(&b.provider_name)))
                    .then(qrank(&a.quality).cmp(&qrank(&b.quality)))
            });
        }

        if links.is_empty() {
            ui.label("Sin enlaces para este filtro.");
            return;
        }
        for link in &links {
            let link = link.clone();
            egui::Frame::default().fill(SURFACE).stroke(egui::Stroke::new(1.0, LINE)).corner_radius(egui::CornerRadius::same(12)).inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("[{}]", link.lang));
                ui.label(format!("{} · {}", link.lang_label, link.provider_name));
                ui.label(egui::RichText::new(&link.quality_label).color(MUTED));
                if type_key == "s" {
                    if link.requires_captcha {
                        ui.label(egui::RichText::new("Captcha").color(egui::Color32::from_rgb(231, 182, 74)));
                    } else {
                        ui.label(egui::RichText::new("Directo").color(egui::Color32::from_rgb(126, 231, 135)));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(pill_btn("⚠")).on_hover_text("Reportar enlace").clicked() {
                        let typ = if self.detail.as_ref().map(|x| x.kind.as_str()) == Some("episode") { "episode" } else { "movie" };
                        self.report_for = Some((typ.to_string(), link.id_raw.clone(), format!("{} · {} · {}", link.provider_name, link.lang_label, link.quality_label)));
                    }
                    if ui.add(pill_btn("↗")).on_hover_text("Abrir fuera (vía HDFull)").clicked() {
                        open_external(&link.ext_url);
                    }
                    let play_label = if type_key == "s" { "▶ Ver" } else { "Abrir" };
                    if ui.add(small_primary_btn(play_label)).clicked() {
                        if type_key == "s" {
                            self.play_link(&link);
                        } else if let Some(url) = &link.watch_url {
                            open_external(url);
                        }
                    }
                });
            });
            });
            ui.add_space(6.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Reproductor externo (mpv) y apertura en navegador (fallback)
// ---------------------------------------------------------------------------
/// Ajuste contain 16:9 dentro del espacio disponible (ancho y alto):
/// devuelve el mayor rect 16:9 que cabe sin desbordar ni recortar.
fn contain_16_9(avail_w: f32, avail_h: f32) -> (f32, f32) {
    let mut w = avail_w.max(1.0);
    let mut h = w * 9.0 / 16.0;
    if h > avail_h && avail_h > 0.0 {
        h = avail_h;
        w = h * 16.0 / 9.0;
    }
    (w.min(avail_w.max(1.0)), h)
}

fn resize_embed(url: &str, w: i64, h: i64) -> String {
    // Sustituye el segmento -<W>x<H>.html final (p. ej. -920x560.html) por el
    // tamaño destino; si la URL no trae ese patrón se devuelve intacta.
    if let Some(stem) = url.strip_suffix(".html") {
        if let Some(dash) = stem.rfind('-') {
            let seg = &stem[dash + 1..];
            let mut parts = seg.splitn(2, 'x');
            let a = parts.next().unwrap_or("");
            let b = parts.next().unwrap_or("");
            if !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.bytes().all(|c| c.is_ascii_digit()) {
                return format!("{}-{}x{}.html", &stem[..dash], w, h);
            }
        }
    }
    url.to_string()
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Mini servidor loopback de la propia app: sirve la página con el embed en
/// un iframe para que la petición a PowVideo lleve Referer (sin él, 403).
fn start_player_server() -> u16 {
    let listener = match std::net::TcpListener::bind(("127.0.0.1", 0)) {
        Ok(l) => l,
        Err(_) => return 0,
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                let (status, body) = if path.starts_with("/player") {
                    let src = path
                        .split("src=")
                        .nth(1)
                        .map(|rest| rest.split('&').next().unwrap_or(""))
                        .map(|v| percent_decode(v))
                        .unwrap_or_default();
                    let esc = src.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
                    let page = format!(
                        "<!doctype html><html><head><meta charset=\"utf-8\"><style>html,body{{margin:0;height:100%;background:#000;overflow:hidden}}#wrap{{position:relative;width:100%;height:100%}}iframe{{width:100%;height:calc(100% - 44px);border:0;display:block}}iframe:fullscreen{{width:100vw;height:100vh}}#tag{{position:absolute;top:10px;left:14px;color:#fff;font-size:13px;text-shadow:0 1px 4px rgba(0,0,0,.8);pointer-events:none}}#bar{{position:absolute;left:0;right:0;bottom:44px;padding:8px 12px 10px;background:linear-gradient(transparent,rgba(0,0,0,.65));opacity:.25;transition:opacity .25s}}#bar:hover{{opacity:1}}#track{{height:3px;background:rgba(255,255,255,.25);border-radius:2px;cursor:pointer;margin:0 2px 8px}}#fill{{height:100%;width:0%;background:#fff;border-radius:2px}}#row{{display:flex;gap:6px;align-items:center}}#bar button{{background:rgba(20,20,20,.55);color:#fff;border:1px solid rgba(255,255,255,.25);border-radius:20px;padding:4px 9px;cursor:pointer;font-size:12px}}#bar button:hover{{background:rgba(212,0,0,.75)}}#tlab{{color:#fff;font-size:12px;margin-left:4px;text-shadow:0 1px 3px rgba(0,0,0,.8)}}</style></head><body><div id=\"wrap\"><iframe src=\"{}\" scrolling=\"no\" referrerpolicy=\"unsafe-url\" allowfullscreen allow=\"autoplay; encrypted-media; fullscreen; picture-in-picture\"></iframe><div id=\"tag\">Reproduciendo en la app…</div><div id=\"bar\"><div id=\"track\"><div id=\"fill\"></div></div><div id=\"row\"><button onclick=\"ipc('cmd:back')\">←</button><button onclick=\"ipc('cmd:seek:-10')\">-10 s</button><button onclick=\"ipc('cmd:pause')\">▶/⏸</button><button onclick=\"ipc('cmd:seek:+10')\">+10 s</button><button onclick=\"ipc('cmd:vol:-')\">Vol -</button><button onclick=\"ipc('cmd:vol:+')\">Vol +</button><span id=\"tlab\">0:00 / --:--</span><span style=\"flex:1\"></span><button onclick=\"ipc('cmd:fullscreen')\">Pantalla completa</button></div></div></div><script>function ipc(m){{try{{window.ipc.postMessage(m);}}catch(e){{}}}}var __dur=0;function fmt(s){{s=Math.max(0,Math.floor(s));var m=Math.floor(s/60);var r=s%60;return m+':'+('0'+r).slice(-2);}}function __setProgress(cur,dur){{__dur=dur||__dur;var f=document.getElementById('fill');var t=document.getElementById('tlab');if(f&&__dur>0){{f.style.width=Math.min(100,Math.max(0,cur/__dur*100))+'%';}}if(t){{t.textContent=fmt(cur)+' / '+(__dur>0?fmt(__dur):'--:--');}}}}document.getElementById('track').addEventListener('click',function(e){{var r=e.currentTarget.getBoundingClientRect();if(r.width>0&&__dur>0){{ipc('cmd:seekabs:'+Math.round((e.clientX-r.left)/r.width*__dur));}}}});document.addEventListener('fullscreenchange',function(){{try{{window.ipc.postMessage(document.fullscreenElement?'fs-enter':'fs-exit');}}catch(e){{}}}});</script></body></html>",
                        esc
                    );
                    ("200 OK", page)
                } else if path.starts_with("/favicon") {
                    ("204 No Content", String::new())
                } else {
                    ("404 Not Found", "not found".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
                    status,
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });
    port
}

fn find_player() -> Option<String> {
    let mut cands: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("tools").join("mpv").join("mpv.exe"));
            cands.push(dir.join("mpv.exe"));
            cands.push(dir.join("../../../tools/mpv/mpv.exe"));
        }
    }
    for p in [std::path::PathBuf::from("tools/mpv/mpv.exe"), std::path::PathBuf::from("mpv")] {
        cands.push(p);
    }
    for c in &cands {
        if c.exists() {
            return Some(c.to_string_lossy().to_string());
        }
    }
    for name in ["mpv", "vlc"] {
        if hidden_command(name).arg("--version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false) {
            return Some(name.to_string());
        }
    }
    None
}

fn play_in_player(url: &str) -> bool {
    let Some(player) = find_player() else { return false };
    let _ = hidden_command(&player)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    true
}

fn open_external(url: &str) {
    if cfg!(windows) {
        let _ = hidden_command("rundll32")
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    } else if cfg!(target_os = "macos") {
        let _ = Command::new("open").arg(url).spawn();
    } else {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------
fn selftest() -> i32 {
    // Sin subsistema de consola (windows): adjuntarse a la consola del padre
    // solo para este modo y dejar copia en selftest.log junto al ejecutable.
    #[cfg(windows)]
    unsafe {
        extern "system" {
            fn AttachConsole(pid: u32) -> i32;
        }
        AttachConsole(u32::MAX);
    }
    let mut log = String::new();
    let st = State::new();
    let mut code = 0;
    if st.username.is_empty() || st.password.is_empty() {
        log.push_str("SELFTEST FAIL: faltan HDFULL_USER/HDFULL_PASSWORD\n");
        code = 1;
    }
    if code == 0 {
        match st.do_search_merged("Greyhound") {
            Ok((sections, items)) => {
                log.push_str(&format!("search Greyhound: secciones={} items={}\n", sections.len(), items.len()));
                if items.is_empty() {
                    log.push_str("SELFTEST FAIL: sin resultados\n");
                    code = 1;
                }
            }
            Err(e) => {
                log.push_str(&format!("SELFTEST FAIL search: {}\n", e));
                code = 1;
            }
        }
    }
    if code == 0 {
        match st.detail("/pelicula/greyhound") {
            Ok(d) => log.push_str(&format!("detail: {} enlaces={} proveedores={}\n", d.title, d.links.len(), d.links.iter().map(|l| l.provider_name.as_str()).collect::<Vec<_>>().join(","))),
            Err(e) => {
                log.push_str(&format!("SELFTEST FAIL detail: {}\n", e));
                code = 1;
            }
        }
    }
    if code == 0 {
        match st.direct_media("https://vidmoly.biz/embed-gmklghlqc4rd-920x560.html") {
            Ok(Some(src)) => log.push_str(&format!("direct: {}\n", src)),
            Ok(None) => log.push_str("direct: sin medio (captcha o sin fuente)\n"),
            Err(e) => log.push_str(&format!("direct error: {}\n", e)),
        }
    }
    log.push_str(if code == 0 { "SELFTEST OK\n" } else { "SELFTEST FAIL\n" });
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let _ = std::fs::write(dir.join("selftest.log"), &log);
        }
    }
    print!("{}", log);
    code
}

// Prueba automatica del pipeline libmpv + render OpenGL dentro de egui:
// crea una ventana oculta, reproduce una URL 12 s y comprueba que se pintan
// frames y avanzan time-pos/duration. Uso: --rendertest [url]
struct RenderTestApp {
    url: String,
    player: Option<mpv_embed::MpvPlayer>,
    frames: Arc<std::sync::atomic::AtomicUsize>,
    start: std::time::Instant,
    time: f64,
    dur: f64,
    log_path: String,
    shot_path: String,
    shot_requested: bool,
    shot_saved: bool,
    seek_to: Option<f64>,
    seek_sent: bool,
    finished: bool,
}

impl eframe::App for RenderTestApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = shot {
            if !self.shot_saved {
                self.shot_saved = true;
                let [w, h] = image.size;
                let raw = image.as_raw();
                let saved = image::save_buffer(
                    &self.shot_path,
                    raw,
                    w as u32,
                    h as u32,
                    image::ExtendedColorType::Rgba8,
                );
                log_dbg(&format!(
                    "rendertest screenshot {}x{} -> {:?}",
                    w, h, saved
                ));
            }
        }
        if self.player.is_none() {
            let opts = mpv_embed::MpvOptions {
                referer: String::new(),
                user_agent: String::new(),
                cookie: String::new(),
            };
            match mpv_embed::MpvPlayer::new(ctx.clone(), opts, &self.url) {
                Ok(p) => {
                    log_dbg("rendertest: MpvPlayer creado");
                    self.player = Some(p);
                }
                Err(e) => {
                    log_dbg(&format!("rendertest FAIL crear: {}", e));
                    println!("RENDERTEST FAIL crear: {}", e);
                    std::process::exit(2);
                }
            }
        }
        if let Some(p) = &self.player {
            let mut logs = Vec::new();
            let evs = p.poll_events(&mut logs);
            if !logs.is_empty() {
                let dbg_path = std::path::Path::new(&self.log_path).with_file_name("mpv-rendertest.log");
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&dbg_path) {
                    use std::io::Write as _;
                    for l in &logs {
                        let _ = writeln!(f, "{}", l);
                    }
                }
            }
            for l in logs {
                if l.contains("[error]") || l.contains("[fatal]") {
                    log_dbg(&format!("rendertest mpv: {}", &l[..l.len().min(200)]));
                }
            }
            for (k, v) in evs {
                match k.as_str() {
                    "time" => self.time = v,
                    "duration" => self.dur = v,
                    _ => {}
                }
            }
        }
        if let Some(p) = &self.player {
            if !self.seek_sent && self.seek_to.is_some() && self.time >= 2.0 {
                let t = self.seek_to.unwrap();
                p.exec_json(&format!("{{\"command\":[\"seek\",{:.3},\"absolute\"]}}", t));
                self.seek_sent = true;
            }
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(egui::Color32::BLACK))
            .show(ctx, |ui| {
                let rect = ui.available_rect_before_wrap();
                if let Some(p) = &self.player {
                    let shared = p.shared();
                    let frames = self.frames.clone();
                    let cb = egui::PaintCallback {
                        rect,
                        callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |info, painter| {
                            mpv_embed::paint_mpv(&shared, info, painter.gl());
                            frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        })),
                    };
                    ui.painter().add(cb);
                    draw_overlay_preview(ui, rect);
                }
                ui.allocate_rect(rect, egui::Sense::hover());
            });
        ctx.request_repaint_after(Duration::from_millis(16));
        if !self.shot_requested && self.start.elapsed() >= Duration::from_secs(7) {
            self.shot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        if !self.finished && self.start.elapsed() >= Duration::from_secs(70) {
            self.finished = true;
            let frames = self.frames.load(std::sync::atomic::Ordering::Relaxed);
            let msg = format!(
                "RENDERTEST frames={} time={:.2} dur={:.2}",
                frames, self.time, self.dur
            );
            log_dbg(&msg);
            println!("{}", msg);
            let _ = std::fs::write(&self.log_path, &msg);
            let ok = frames > 0 && self.time > 0.5;
            std::process::exit(if ok { 0 } else { 3 });
        }
    }
}

fn rendertest(url: &str, seek_to: Option<f64>) -> ! {
    let log_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("rendertest.log").to_string_lossy().to_string()))
        .unwrap_or_else(|| "rendertest.log".to_string());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([480.0, 270.0])
            .with_title("RenderTest")
            .with_visible(false),
        ..Default::default()
    };
    let shot_path = std::path::Path::new(&log_path)
        .with_file_name("rendertest.png")
        .to_string_lossy()
        .to_string();
    let url = url.to_string();
    let _ = eframe::run_native(
        "RenderTest",
        options,
        Box::new(move |cc| {
            Ok(Box::new(RenderTestApp {
                url,
                player: None,
                frames: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                start: std::time::Instant::now(),
                time: 0.0,
                dur: 0.0,
                log_path,
                shot_path,
                shot_requested: false,
                shot_saved: false,
                seek_to,
                seek_sent: false,
                finished: false,
            }))
        }),
    );
    std::process::exit(4);
}

fn main() {
    if std::env::args().any(|a| a == "--selftest") {
        std::process::exit(selftest());
    }
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--rendertest") {
        let url = args
            .get(pos + 1)
            .cloned()
            .unwrap_or_else(|| "https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8".to_string());
        let mut seek_to: Option<f64> = None;
        if let Some(i) = args.iter().position(|a| a == "--seek") {
            if let Some(s) = args.get(i + 1) {
                if let Ok(v) = s.parse::<f64>() {
                    seek_to = Some(v);
                }
            }
        }
        rendertest(&url, seek_to);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 850.0]).with_min_inner_size([900.0, 600.0]).with_title("Nueva Web"),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Nueva Web",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    );
}
