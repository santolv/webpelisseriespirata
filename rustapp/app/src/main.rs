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
}

enum Resp {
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
        let st = State::new();
        for req in rx {
            let resp = match req {
                Req::Search(q) => Resp::Search(st.do_search_merged(&q)),
                Req::Listing(section, page) => Resp::Listing(st.listing(&section, page)),
                Req::Detail(path) => Resp::Detail(st.detail(&path)),
                Req::Episodes(show, season) => Resp::Episodes(st.episodes(&show, &season)),
                Req::Direct(url) => Resp::Direct(st.direct_media(&url)),
                Req::Report(typ, id, problem) => Resp::Report(st.report(&typ, &id, &problem)),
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

fn fetch_poster_image(url: &str) -> Option<Arc<egui::ColorImage>> {
    let bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let out = Command::new(bin)
        .args(["-sS", "-L", "--max-time", "20", "-A", UA, url])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    let img = image::load_from_memory(&out.stdout).ok()?;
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
}

impl App {
    fn new() -> Self {
        let (tx, rx) = spawn_worker();
        let (poster_tx, poster_rx) = mpsc::channel::<(String, Option<Arc<egui::ColorImage>>)>();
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
        let q = self.query.trim().to_string();
        if q.chars().count() < 2 {
            self.status_msg = "Escribe al menos 2 caracteres".to_string();
            return;
        }
        self.send(Req::Search(q), "Buscando en HDFull…");
    }

    fn open_detail(&mut self, path: &str) {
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
                        self.status_msg = "Reproduciendo con el reproductor del sistema…".to_string();
                        if !play_in_player(&url) {
                            open_external(&url);
                            self.status_msg = "Sin mpv/VLC: se abre en el navegador".to_string();
                        }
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

    fn show_poster(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, url: &str, width: f32, height: f32) {
        self.ensure_poster(url);
        let rect = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover()).0;
        if let Some(tex) = self.textures.get(url) {
            ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
            return;
        }
        if let Some(Some(img)) = self.posters.get(url) {
            let tex = ctx.load_texture(url.to_string(), (**img).clone(), egui::TextureOptions::default());
            self.textures.insert(url.to_string(), tex);
            if let Some(tex) = self.textures.get(url) {
                ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
                return;
            }
        }
        ui.painter().rect_filled(rect, 6.0, egui::Color32::from_rgb(32, 40, 52));
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(16.0), egui::Color32::GRAY);
    }

    fn play_link(&mut self, link: &backend::Link) {
        if link.requires_captcha {
            if let Some(url) = &link.embed_url {
                open_external(url);
                self.status_msg = format!("{} pide su «No soy un robot» en su web (se abre en el navegador)", link.provider_name);
            }
            return;
        }
        if let Some(url) = &link.embed_url {
            self.send(Req::Direct(url.clone()), "Preparando reproducción directa…");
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
                ui.label(egui::RichText::new(meta).color(egui::Color32::GRAY).small());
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
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        if self.pending {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("NuevaWeb").strong().size(18.0));
                let resp = ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(380.0).hint_text("Buscar películas y series…"));
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Buscar").clicked() || enter {
                    self.submit_search();
                }
                ui.separator();
                let inicio = ui.selectable_label(self.nav == Nav::Inicio, "Inicio");
                if inicio.clicked() {
                    self.nav = Nav::Inicio;
                    self.scope = Scope::All;
                    self.view = View::Home;
                }
                let pelis = ui.selectable_label(self.nav == Nav::Peliculas, "Películas");
                if pelis.clicked() {
                    self.nav = Nav::Peliculas;
                    self.scope = Scope::Movie;
                    self.listing_key = "peliculas".to_string();
                    self.listing_page = 1;
                    self.send(Req::Listing("peliculas".to_string(), 1), "Cargando Películas…");
                }
                let series = ui.selectable_label(self.nav == Nav::Series, "Series");
                if series.clicked() {
                    self.nav = Nav::Series;
                    self.scope = Scope::Serie;
                    self.listing_key = "series".to_string();
                    self.listing_page = 1;
                    self.send(Req::Listing("series".to_string(), 1), "Cargando Series…");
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
                ui.label(egui::RichText::new(&self.status_msg).color(egui::Color32::GRAY).small());
            }
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                match self.view {
                    View::Home => {
                        ui.add_space(48.0);
                        ui.vertical_centered(|ui| {
                            ui.label(egui::RichText::new("¿Qué quieres ver?").strong().size(28.0));
                            ui.label("Busca como en la web original: los resultados y los vídeos vienen en vivo de HDFull, sin navegador.");
                            ui.add_space(12.0);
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
                                ui.label(egui::RichText::new(&section.heading).strong().size(15.0));
                                ui.separator();
                                for item in &section.items {
                                    let item = item.clone();
                                    self.render_item_row(ui, ctx, &item);
                                }
                                ui.add_space(10.0);
                            }
                            if !any {
                                ui.label("Sin resultados. Prueba con otro título o cambia de apartado arriba.");
                            }
                        }
                    }
                    View::Listing => {
                        ui.label(egui::RichText::new(&self.listing_title.clone()).strong().size(17.0));
                        ui.separator();
                        let items = self.listing_items.clone();
                        for item in &items {
                            let item = item.clone();
                            self.render_item_row(ui, ctx, &item);
                        }
                        if items.is_empty() && !self.pending {
                            ui.label("Sin resultados en este apartado.");
                        }
                        if self.listing_has_next && ui.button("Ver más").clicked() {
                            self.listing_page += 1;
                            let key = self.listing_key.clone();
                            let page = self.listing_page;
                            self.send(Req::Listing(key, page), "Cargando más…");
                        }
                    }
                    View::Detail => {
                        if ui.button("← Volver").clicked() {
                            self.view = if self.last_view == View::Detail { View::Home } else { self.last_view };
                        }
                        if self.detail.is_none() {
                            ui.label("Cargando ficha…");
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

        ui.horizontal_top(|ui| {
            self.show_poster(ui, ctx, &poster, 170.0, 250.0);
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(&title).strong().size(22.0));
                if let Some(sub) = &subtitle {
                    ui.label(egui::RichText::new(sub).color(egui::Color32::GRAY));
                }
                if let Some(y) = year {
                    ui.label(format!("Año: {}", y));
                }
                if let Some(r) = imdb_rating {
                    let mut text = format!("IMDB: ★ {:.1}", r);
                    if let Some(id) = &imdb_id {
                        text.push_str(&format!(" (tt{})", id.trim_start_matches("tt")));
                    }
                    ui.label(text);
                }
                if !genres.is_empty() {
                    ui.label(format!("Género: {}", genres));
                }
                if !directors.is_empty() {
                    ui.label(format!("Director: {}", directors));
                }
                if let Some(s) = &status {
                    ui.label(format!("Estado: {}", s));
                }
                if !actors.is_empty() {
                    ui.add(egui::Label::new(format!("Elenco: {}", actors)).wrap_mode(egui::TextWrapMode::Wrap));
                }
                ui.add_space(4.0);
                ui.add(egui::Label::new(&description).wrap_mode(egui::TextWrapMode::Wrap));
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
                        ui.label(egui::RichText::new(meta).color(egui::Color32::GRAY).small());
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
            ui.horizontal(|ui| {
                ui.label(format!("[{}]", link.lang));
                ui.label(format!("{} · {}", link.lang_label, link.provider_name));
                ui.label(egui::RichText::new(&link.quality_label).color(egui::Color32::GRAY));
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
                    if ui.button(play_label).clicked() {
                        if type_key == "s" {
                            self.play_link(&link);
                        } else if let Some(url) = &link.watch_url {
                            open_external(url);
                        }
                    }
                });
            });
            ui.separator();
        }
    }
}

// ---------------------------------------------------------------------------
// Reproductor externo (mpv) y apertura en navegador (fallback)
// ---------------------------------------------------------------------------
fn find_player() -> Option<String> {
    let mut cands: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("tools").join("mpv").join("mpv.exe"));
            cands.push(dir.join("mpv.exe"));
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
        if Command::new(name).arg("--version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false) {
            return Some(name.to_string());
        }
    }
    None
}

fn play_in_player(url: &str) -> bool {
    let Some(player) = find_player() else { return false };
    let _ = Command::new(&player)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    true
}

fn open_external(url: &str) {
    if cfg!(windows) {
        let _ = Command::new("rundll32")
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
    let st = State::new();
    if st.username.is_empty() || st.password.is_empty() {
        println!("SELFTEST FAIL: faltan HDFULL_USER/HDFULL_PASSWORD");
        return 1;
    }
    match st.do_search_merged("Greyhound") {
        Ok((sections, items)) => {
            println!("search Greyhound: secciones={} items={}", sections.len(), items.len());
            if items.is_empty() {
                println!("SELFTEST FAIL: sin resultados");
                return 1;
            }
        }
        Err(e) => {
            println!("SELFTEST FAIL search: {}", e);
            return 1;
        }
    }
    match st.detail("/pelicula/greyhound") {
        Ok(d) => println!("detail: {} enlaces={} proveedores={}", d.title, d.links.len(), d.links.iter().map(|l| l.provider_name.as_str()).collect::<Vec<_>>().join(",")),
        Err(e) => {
            println!("SELFTEST FAIL detail: {}", e);
            return 1;
        }
    }
    match st.direct_media("https://vidmoly.biz/embed-gmklghlqc4rd-920x560.html") {
        Ok(Some(src)) => println!("direct: {}", &src[..src.len().min(90)]),
        Ok(None) => println!("direct: sin medio (captcha o sin fuente)"),
        Err(e) => println!("direct error: {}", e),
    }
    println!("SELFTEST OK");
    0
}

fn main() {
    if std::env::args().any(|a| a == "--selftest") {
        std::process::exit(selftest());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1180.0, 800.0]).with_title("Nueva Web"),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Nueva Web",
        options,
        Box::new(|_cc| Ok(Box::new(App::new()))),
    );
}
