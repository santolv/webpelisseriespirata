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
    extern "system" {
        pub fn CreateWindowExW(ex_style: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: *mut c_void, inst: *mut c_void, param: *mut c_void) -> HWND;
        pub fn DestroyWindow(hwnd: HWND) -> i32;
        pub fn SetWindowPos(hwnd: HWND, after: HWND, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    }
    pub const WS_CHILD: u32 = 0x4000_0000;
    pub const WS_VISIBLE: u32 = 0x1000_0000;
    pub const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
    pub const SWP_NOACTIVATE: u32 = 0x0010;
    pub const SWP_SHOWWINDOW: u32 = 0x0040;
}

/// Comando sin ventana de consola en Windows (CREATE_NO_WINDOW).
fn hidden_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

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

fn fetch_poster_image(url: &str) -> Option<Arc<egui::ColorImage>> {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(UA)
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("reqwest client")
    });
    let bytes = client.get(url).header("Referer", "https://hdfull.love/").send().ok()?.bytes().ok()?;
    if bytes.is_empty() {
        return None;
    }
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
    player_rect: Option<egui::Rect>,
    pending_embed: Option<String>,
    pending_webview: Option<(String, String)>, // (embed_url, referer)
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

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        let mut style = egui::Style::default();
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.visuals.dark_mode = true;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.weak_text_color = Some(MUTED);
        style.visuals.panel_fill = SURFACE;
        style.visuals.window_fill = BG;
        style.visuals.extreme_bg_color = BG;
        style.visuals.faint_bg_color = BG;
        style.visuals.text_edit_bg_color = Some(SURFACE);
        style.visuals.window_corner_radius = egui::CornerRadius::same(12);
        style.visuals.hyperlink_color = ACCENT;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke = egui::Stroke::new(1.0, WHITE);
        style.visuals.widgets.noninteractive.bg_fill = SURFACE;
        style.visuals.widgets.noninteractive.weak_bg_fill = egui::Color32::TRANSPARENT;
        style.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, LINE);
        style.visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.visuals.widgets.hovered.bg_fill = SURFACE;
        style.visuals.widgets.hovered.weak_bg_fill = egui::Color32::TRANSPARENT;
        style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, LINE);
        style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.visuals.widgets.active.bg_fill = SURFACE;
        style.visuals.widgets.active.weak_bg_fill = egui::Color32::TRANSPARENT;
        style.visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, LINE);
        style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.visuals.widgets.inactive.bg_fill = egui::Color32::TRANSPARENT;
        style.visuals.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
        style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, LINE);
        style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);
        style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(24.0));
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(15.0));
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
            player_rect: None,
            pending_embed: None,
            pending_webview: None,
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

    fn open_detail(&mut self, path: &str) {
        self.stop_player();
        if self.view != View::Detail {
            self.last_view = self.view;
        }
        self.view = View::Detail;
        self.detail = None;
        self.episodes.clear();
        self.episodes_season = None;
        self.report_for = None;
        self.send(Req::Detail(path.to_string()), "Cargando ficha…");
    }

    fn poll(&mut self) {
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
                    self.detail = Some(d);
                    self.status_msg = String::new();
                    if is_serie {
                        if let (Some(show), Some(season)) = (show_id, latest_season) {
                            self.episodes_season = Some(season);
                            self.pending = true;
                            let _ = self.tx.send(Req::Episodes(show, season.to_string()));
                        }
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
                        self.pending_embed = Some(url);
                        self.status_msg = "Cargando reproductor en la app…".to_string();
                    }
                    None => {
                        self.status_msg = "Este servidor no expone medio directo; se abre su reproductor web".to_string();
                    }
                },
                Resp::Direct(Err(e)) => {
                    self.status_msg = format!("No se pudo preparar el vídeo: {}", e);
                }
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
            self.posters.insert(url, img);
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
            ui.painter().rect_filled(rect, 8.0, egui::Color32::from_rgb(24, 24, 30));
        }
        // Oscurecer zona inferior y titular encima (estilo streaming)
        let mid_top = rect.min.y + height * 0.45;
        ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(rect.min.x, mid_top), rect.max), 0.0, egui::Color32::from_black_alpha(110));
        let low_top = rect.min.y + height * 0.72;
        ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(rect.min.x, low_top), rect.max), 0.0, egui::Color32::from_black_alpha(120));
        if let Some(sub) = subtitle {
            ui.painter().text(
                egui::pos2(rect.min.x + 18.0, rect.max.y - 52.0),
                egui::Align2::LEFT_BOTTOM,
                sub,
                egui::FontId::proportional(15.0),
                egui::Color32::from_rgb(200, 205, 215),
            );
        }
        ui.painter().text(
            egui::pos2(rect.min.x + 18.0, rect.max.y - 14.0),
            egui::Align2::LEFT_BOTTOM,
            title,
            egui::FontId::proportional(30.0),
            egui::Color32::WHITE,
        );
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
            let vh = img_aspect / rect_aspect;
            uv_min.y = (1.0 - vh) / 2.0;
            uv_max.y = 1.0 - (1.0 - vh) / 2.0;
        }
        ui.painter().image(tex_id, rect, egui::Rect::from_min_max(uv_min, uv_max), egui::Color32::WHITE);
    }

    fn show_poster(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, url: &str, width: f32, height: f32) -> egui::Response {
        self.ensure_poster(url);
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        if let Some(tex) = self.textures.get(url) {
            ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
            return resp;
        }
        if let Some(Some(img)) = self.posters.get(url) {
            let tex = ctx.load_texture(url.to_string(), (**img).clone(), egui::TextureOptions::default());
            self.textures.insert(url.to_string(), tex);
            if let Some(tex) = self.textures.get(url) {
                ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
                return resp;
            }
        }
        ui.painter().rect_filled(rect, 6.0, SURFACE);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(16.0), MUTED);
        resp
    }

    fn item_cell(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, item: &Item) {
        ui.vertical(|ui| {
            ui.set_width(150.0);
            let poster_url = item.poster.clone();
            let path = item.path.clone();
            // Póster 2:3 (150 x 225)
            let resp = self.show_poster(ui, ctx, &poster_url, 150.0, 225.0);
            let rect = resp.rect;
            let p = ui.painter();
            // Fondo sólido distinto por película
            let bg = poster_bg(&path);
            p.rect_filled(rect, 12.0, bg);
            // Título dentro, arriba a la izquierda
            let title_text = if item.title.chars().count() > 24 {
                format!("{}…", item.title.chars().take(24).collect::<String>())
            } else {
                item.title.clone()
            };
            p.text(egui::pos2(rect.left() + 12.0, rect.top() + 12.0), egui::Align2::LEFT_TOP, title_text, egui::FontId::proportional(17.0), TEXT);
            // Botón de play: círculo 36px, abajo a la izquierda 12px del borde
            let hover = resp.hovered();
            let play_fill = if hover { ACCENT } else { egui::Color32::WHITE };
            let play_tri = if hover { TEXT } else { egui::Color32::BLACK };
            let cx = rect.left() + 12.0 + 18.0;
            let cy = rect.bottom() - 12.0 - 18.0;
            p.circle_filled(egui::pos2(cx, cy), 18.0, play_fill);
            p.text(egui::pos2(cx, cy), egui::Align2::CENTER_CENTER, "▶", egui::FontId::proportional(14.0), play_tri);
            if resp.clicked() {
                let p = path.clone();
                self.open_detail(&p);
            }
            // Debajo del póster: estrella + nota (12px semibold) y idiomas en gris
            let mut below = String::new();
            if let Some(r) = &item.rating {
                below.push_str(&format!("★ {} ", r));
            }
            if !item.languages.is_empty() {
                if !below.is_empty() { below.push_str(" · "); }
                below.push_str(&item.languages.join(" · "));
            }
            if !below.is_empty() {
                p.text(egui::pos2(rect.left() + 12.0, rect.bottom() + 6.0), egui::Align2::LEFT_TOP, below, egui::FontId::proportional(12.0), TEXT);
            }
        });
    }

    fn item_grid(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, items: &[Item]) {
        let per_row = ((ui.available_width() / 170.0) as usize).clamp(2, 8);
        for chunk in items.chunks(per_row) {
            ui.horizontal(|ui| {
                for item in chunk {
                    let item = item.clone();
                    self.item_cell(ui, ctx, &item);
                    ui.add_space(20.0);
                }
            });
            ui.add_space(36.0);
        }
    }\n    fn play_link(&mut self, link: &backend::Link) {
        if link.requires_captcha {
            if let Some(url) = &link.embed_url {
                let referer = self
                    .detail
                    .as_ref()
                    .map(|d| format!("https://hdfull.love{}", d.path))
                    .unwrap_or_else(|| "https://hdfull.love/".to_string());
                self.pending_webview = Some((url.clone(), referer));
                self.status_msg = format!("Cargando {} en la app (resuelve su captcha ahí dentro)…", link.provider_name);
            }
            return;
        }
        if let Some(url) = &link.embed_url {
            self.send(Req::Direct(url.clone()), "Preparando reproducción directa…");
        }
    }

    fn player_active(&self) -> bool {
        self.player_child.is_some()
    }

    fn stop_player(&mut self) {
        if self.webview_fullscreen {
            self.webview_fullscreen = false;
            self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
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
                self.status_msg = "No se pudo incrustar el reproductor; se abre fuera".to_string();
                if !play_in_player(url) {
                    open_external(url);
                }
                return;
            }
            self.player_hwnd = hwnd as usize;
            let Some(player) = self.player_path.clone() else {
                unsafe {
                    w32::DestroyWindow(hwnd);
                }
                self.player_hwnd = 0;
                open_external(url);
                self.status_msg = "Sin mpv/VLC instalado: se abre en el navegador".to_string();
                return;
            };
            let spawned = hidden_command(&player)
                .arg(format!("--wid={}", hwnd as isize))
                .arg(url)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            match spawned {
                Ok(child) => {
                    self.player_child = Some(child);
                    self.status_msg = "Reproduciendo en la app…".to_string();
                }
                Err(_) => {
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
                    self.webview = Some(wv);
                    self.webview_rect = Some(r);
                    self.status_msg = "Reproduciendo en la app…".to_string();
                }
                Err(_) => {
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
        let effective = if self.webview_fullscreen { Some(self.screen_rect) } else { self.player_rect };
        #[cfg(windows)]
        if let (Some(wv), Some(r)) = (&self.webview, effective) {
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
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll();
        self.screen_rect = ctx.screen_rect();
        while let Ok(msg) = self.ipc_rx.try_recv() {
            if msg == "fs-enter" && !self.webview_fullscreen {
                self.webview_fullscreen = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            } else if msg == "fs-exit" && self.webview_fullscreen {
                self.webview_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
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

        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::default().fill(egui::Color32::from_rgb(8, 8, 10)).inner_margin(egui::Margin::same(12)))
            .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nueva").strong().size(20.0).color(egui::Color32::WHITE));
                ui.label(egui::RichText::new("Web").strong().size(20.0).color(ACCENT));
                let resp = ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(420.0).hint_text("Buscar películas y series…"));
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add(egui::Button::new(egui::RichText::new("Buscar").strong()).fill(ACCENT)).clicked() || enter {
                    self.submit_search();
                }
                ui.separator();
                let inicio = ui.selectable_label(self.nav == Nav::Inicio, "Inicio");
                if inicio.clicked() {
                    self.stop_player();
                    self.nav = Nav::Inicio;
                    self.scope = Scope::All;
                    self.view = View::Home;
                }
                let pelis = ui.selectable_label(self.nav == Nav::Peliculas, "Películas");
                if pelis.clicked() {
                    self.stop_player();
                    self.nav = Nav::Peliculas;
                    self.scope = Scope::Movie;
                    self.listing_key = "peliculas".to_string();
                    self.listing_page = 1;
                    self.send(Req::Listing("peliculas".to_string(), 1), "Cargando Películas…");
                }
                let series = ui.selectable_label(self.nav == Nav::Series, "Series");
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
                            if ui.add(egui::Button::new(egui::RichText::new("Entrar").strong()).fill(ACCENT)).clicked() || enter {
                                self.submit_login();
                            }
                            if self.configured && ui.button("Cancelar").clicked() {
                                self.view = View::Home;
                            }
                        });
                    }
                    View::Home => {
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
                        if self.listing_has_next && ui.add(egui::Button::new(egui::RichText::new("Ver más").strong()).fill(ACCENT)).clicked() {
                            self.listing_page += 1;
                            let key = self.listing_key.clone();
                            let page = self.listing_page;
                            self.send(Req::Listing(key, page), "Cargando más…");
                        }
                    }
                    View::Detail => {
                        if ui.button("← Volver").clicked() {
                            self.stop_player();
                            self.view = if self.last_view == View::Detail { View::Home } else { self.last_view };
                        }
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
        let genres = d.genres.join(", ");
        let directors = d.directors.join(", ");
        let actors = d.actors.join(", ");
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

        // Hero estilo streaming: backdrop (fanart) + título y botón reproducir
        if !poster.is_empty() {
            let fanart = fanart_url(&poster);
            let hero_url = if fanart.is_empty() { poster.clone() } else { fanart };
            let width = ui.available_width();
            let height = (width * 9.0 / 16.0).clamp(180.0, 340.0);
            self.show_backdrop(ui, ctx, &hero_url, width, height, &title, subtitle.as_deref());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if let Some(idx) = best_idx {
                    if ui.add(egui::Button::new(egui::RichText::new("▶ Reproducir").strong()).fill(ACCENT).min_size(egui::vec2(170.0, 38.0))).clicked() {
                        let link = self.detail.as_ref().unwrap().links[idx].clone();
                        self.play_link(&link);
                    }
                }
                if has_trailer && ui.button("Tráiler").clicked() {
                    self.tab = DetailTab::Trailer;
                }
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
                let (prect, _presp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                self.player_rect = Some(prect);
                self.sync_player_window();
                self.sync_webview_bounds();
            });
            ui.add_space(10.0);
        } else {
            self.player_rect = None;
        }

        ui.horizontal_top(|ui| {
            self.show_poster(ui, ctx, &poster, 170.0, 250.0);
            ui.vertical(|ui| {
                if poster.is_empty() {
                    ui.label(egui::RichText::new(&title).strong().size(27.0));
                    if let Some(sub) = &subtitle {
                        ui.label(egui::RichText::new(sub).color(MUTED).italics());
                    }
                }
                ui.add_space(4.0);
                let meta_row = |ui: &mut egui::Ui, label: &str, value: String| {
                    if value.is_empty() {
                        return;
                    }
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(label).color(MUTED));
                        ui.label(egui::RichText::new(value).strong());
                    });
                };
                if let Some(y) = year {
                    meta_row(ui, "Año:", y.to_string());
                }
                if let Some(r) = imdb_rating {
                    let mut text = format!("★ {:.1}", r);
                    if let Some(id) = &imdb_id {
                        text.push_str(&format!(" (tt{})", id.trim_start_matches("tt")));
                    }
                    meta_row(ui, "IMDB:", text);
                }
                if !genres.is_empty() {
                    meta_row(ui, "Género:", genres.clone());
                }
                if !directors.is_empty() {
                    meta_row(ui, "Director:", directors.clone());
                }
                if let Some(s) = &status {
                    meta_row(ui, "Estado:", s.clone());
                }
                if !actors.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(format!("Elenco: {}", actors)).color(egui::Color32::from_rgb(200, 210, 220))).wrap_mode(egui::TextWrapMode::Wrap));
                }
                ui.add_space(8.0);
                ui.group(|ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&description).color(egui::Color32::from_rgb(210, 218, 228))).wrap_mode(egui::TextWrapMode::Wrap));
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if let Some(id) = &imdb_id {
                        let url = format!("https://imdb.com/title/{}", id);
                        if ui.button("IMDb ↗").clicked() {
                            open_external(&url);
                        }
                    }
                    if let Some(prev) = &prev_episode {
                        let p = prev.clone();
                        if ui.button("« Previo").clicked() {
                            self.open_detail(&p);
                        }
                    }
                    if kind == "episode" && ui.button("Lista de episodios").clicked() {
                        self.open_detail(&format!("/serie/{}", perma));
                    }
                    if let Some(next) = &next_episode {
                        let n = next.clone();
                        if ui.button("Siguiente »").clicked() {
                            self.open_detail(&n);
                        }
                    }
                    if ui.button("Ver en HDFull ↗").clicked() {
                        open_external(&format!("https://hdfull.love{}", path));
                    }
                });
            });
        });

        // Temporadas / episodios (series)
        if kind == "serie" && !seasons.is_empty() && show_id.is_some() {
            ui.add_space(10.0);
            ui.label(egui::RichText::new("Temporadas").strong().size(16.0));
            ui.horizontal_wrapped(|ui| {
                for (n, label) in &seasons {
                    let selected = self.episodes_season == Some(*n);
                    let text = if label == "Especiales" { "Especiales".to_string() } else { format!("T{}", n) };
                    if ui.selectable_label(selected, text).clicked() {
                        self.episodes_season = Some(*n);
                        if let Some(show) = &show_id {
                            self.send(Req::Episodes(show.clone(), n.to_string()), "Cargando episodios…");
                        }
                    }
                }
            });
            let eps = self.episodes.clone();
            for ep in &eps {
                let ep_path = format!("/serie/{}/temporada-{}/episodio-{}", perma, ep.season, ep.episode);
                ui.horizontal(|ui| {
                    let thumb = if ep.thumbnail.is_empty() {
                        String::new()
                    } else {
                        format!("https://hdfullcdn.cc/tthumb/130x190/{}", ep.thumbnail)
                    };
                    self.show_poster(ui, ctx, &thumb, 46.0, 68.0);
                    ui.vertical(|ui| {
                        let t = format!("{}x{} — {}", ep.season, ep.episode, if ep.title_es.is_empty() { &ep.title_en } else { &ep.title_es });
                        if ui.add(egui::Button::new(egui::RichText::new(t).strong()).frame(false)).clicked() {
                            self.open_detail(&ep_path);
                        }
                        let mut meta = ep.languages.join(", ");
                        if !ep.date_aired.is_empty() {
                            if !meta.is_empty() { meta.push_str(" · "); }
                            meta.push_str(&ep.date_aired);
                        }
                        ui.label(egui::RichText::new(meta).color(MUTED).small());
                    });
                });
                ui.separator();
            }
        }

        // Pestañas Trailer / Online / Descargas
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if has_trailer && ui.selectable_label(self.tab == DetailTab::Trailer, "Trailer").clicked() {
                self.tab = DetailTab::Trailer;
            }
            if has_streams && ui.selectable_label(self.tab == DetailTab::Online, "Online").clicked() {
                self.tab = DetailTab::Online;
                self.fix_lang_for_tab();
            }
            if has_downloads && ui.selectable_label(self.tab == DetailTab::Downloads, "Descargas").clicked() {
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
                    if ui.button("▶ Ver tráiler").clicked() {
                        let url = embed.or(trailer).unwrap_or_default();
                        if !url.is_empty() {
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
            ui.group(|ui| {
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
                    if ui.button("⚠").on_hover_text("Reportar enlace").clicked() {
                        let typ = if self.detail.as_ref().map(|x| x.kind.as_str()) == Some("episode") { "episode" } else { "movie" };
                        self.report_for = Some((typ.to_string(), link.id_raw.clone(), format!("{} · {} · {}", link.provider_name, link.lang_label, link.quality_label)));
                    }
                    if ui.button("↗").on_hover_text("Abrir fuera (vía HDFull)").clicked() {
                        open_external(&link.ext_url);
                    }
                    let play_label = if type_key == "s" { "▶ Ver" } else { "Abrir" };
                    if ui.add(egui::Button::new(egui::RichText::new(play_label).strong()).fill(ACCENT)).clicked() {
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
                        "<!doctype html><html><head><meta charset=\"utf-8\"><style>html,body{{margin:0;height:100%;background:#000;overflow:hidden}}iframe{{width:100%;height:100%;border:0;display:block}}iframe:fullscreen{{width:100vw;height:100vh}}</style></head><body><iframe src=\"{}\" scrolling=\"no\" referrerpolicy=\"unsafe-url\" allowfullscreen allow=\"autoplay; encrypted-media; fullscreen; picture-in-picture\"></iframe><script>document.addEventListener('fullscreenchange',function(){{try{{window.ipc.postMessage(document.fullscreenElement?'fs-enter':'fs-exit');}}catch(e){{}}}});</script></body></html>",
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
            Ok(Some(src)) => log.push_str(&format!("direct: {}\n", &src[..src.len().min(90)])),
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

fn main() {
    if std::env::args().any(|a| a == "--selftest") {
        std::process::exit(selftest());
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
