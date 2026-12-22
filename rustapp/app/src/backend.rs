#![allow(dead_code)]
// Backend Rust (equivalente a backend/node/server.mjs, sin dependencias).
// Copia adaptada para la app de escritorio: se reutiliza toda la lógica
// (curl + cookies + parseo) sin la capa de servidor HTTP.
//
// Sirve frontend/index.html por HTTP y hace de proxy con HDFull
// (https://hdfull.love) usando curl.exe igual que la versión Node, porque
// HDFull responde vacío/403 CSRF a la huella TLS/HTTP de los clientes
// `fetch`/`reqwest` pero funciona con curl como en Chrome.
//
// Credenciales SOLO por variables de entorno:
//   HDFULL_USER / HDFULL_PASSWORD   (obligatorias para consultar HDFull)
//   HOST (127.0.0.1) / PORT (8080)  (opcionales)
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const BASE: &str = "https://hdfull.love";
const CDN: &str = "https://hdfullcdn.cc";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";

// ---------------------------------------------------------------- estado --
struct Inner {
    logged_in: bool,
}
pub(crate) struct State {
    jar: PathBuf,
    pub(crate) username: String,
    pub(crate) password: String,
    inner: Mutex<Inner>,
    login_lock: Mutex<()>,
    http: reqwest::blocking::Client,
}
fn load_dotenv() {
    // Carga .env (raíz del repo) sin pisar variables ya definidas en el entorno.
    let mut cands = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.env"),
        PathBuf::from(".env"),
        PathBuf::from("../../.env"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.push(d.join(".env"));
            cands.push(d.join("../../../../.env"));
        }
    }
    for p in cands {
        if let Ok(txt) = std::fs::read_to_string(&p) {
            for line in txt.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    let k = k.trim();
                    let mut v = v.trim();
                    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
                        v = &v[1..v.len() - 1];
                    }
                    if !k.is_empty() && std::env::var(k).is_err() {
                        std::env::set_var(k, v);
                    }
                }
            }
            break;
        }
    }
}
pub(crate) fn decode_html_bytes(bytes: &[u8]) -> String {
    // HDFull puede servir ISO-8859-1: si no es UTF-8 válido, latin1 en vez de □.
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}
pub(crate) fn bundled_curl() -> Option<PathBuf> {
    // curl bundled (backend/tools, con HTTP/3): la ruta TCP/TLS a HDFull puede
    // ser reseteada (curl 35); QUIC/UDP (HTTP/3) la salta.
    let mut cands = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tools/curl.exe")];
    cands.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../backend/tools/curl.exe"));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.push(d.join("../../../tools/curl.exe"));
            cands.push(d.join("../backend/tools/curl.exe"));
            cands.push(d.join("../../../../backend/tools/curl.exe"));
        }
    }
    cands.push(PathBuf::from("../../tools/curl.exe"));
    cands.push(PathBuf::from("backend/tools/curl.exe"));
    cands.push(PathBuf::from("tools/curl.exe"));
    cands.into_iter().find(|p| p.exists())
}
fn curl_bin_and_ver() -> (String, &'static str) {
    if let Some(p) = bundled_curl() {
        (p.to_string_lossy().into_owned(), "--http3")
    } else if cfg!(windows) {
        ("curl.exe".into(), "--http1.1")
    } else {
        ("curl".into(), "--http1.1")
    }
}
impl State {
    pub(crate) fn new() -> Self {
        load_dotenv();
        let dir = std::env::temp_dir().join(format!("nueva-web-rust-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        State {
            jar: dir.join("cookies.txt"),
            username: std::env::var("HDFULL_USER").unwrap_or_default(),
            password: std::env::var("HDFULL_PASSWORD")
                .or_else(|_| std::env::var("HDFULL_PASS"))
                .unwrap_or_default(),
            inner: Mutex::new(Inner { logged_in: false }),
            login_lock: Mutex::new(()),
            http: reqwest::blocking::Client::builder()
                .user_agent(UA)
                .cookie_store(true)
                .timeout(std::time::Duration::from_secs(40))
                .build()
                .expect("reqwest client"),
        }
    }
    fn is_logged_in(&self) -> bool {
        self.inner.lock().map(|g| g.logged_in).unwrap_or(false)
    }
    fn set_logged_in(&self, v: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.logged_in = v;
        }
    }
    // Transporte HTTP interno (reqwest): mismo contrato que el antiguo
    // curl() por argumentos (-X, -H, --data-urlencode, URL), pero dentro del
    // proceso: sin subprocesos, sin ventanas de consola y con cookies en
    // memoria. Verificado contra HDFull (login/buscar/episodios OK con
    // native-tls/Schannel; a diferencia de fetch de Node, la huella pasa).
    fn http_bytes(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        http_bytes_with(&self.http, args, Some(&self.jar))
    }
    fn curl(&self, args: &[&str]) -> Result<String, String> {
        Ok(decode_html_bytes(&self.http_bytes(args)?))
    }
    fn ensure_login(&self, force: bool) -> Result<(), String> {
        if !force && self.is_logged_in() {
            return Ok(());
        }
        let _guard = self.login_lock.lock().map_err(|_| "login lock")?;
        if !force && self.is_logged_in() {
            return Ok(());
        }
        if self.username.is_empty() || self.password.is_empty() {
            return Err("Configura HDFULL_USER y HDFULL_PASSWORD".into());
        }
        let _ = self.curl(&[&format!("{BASE}/login")])?;
        let out = self.curl(&[
            "-X", "POST", &format!("{BASE}/a/login"),
            "-H", "Content-Type: application/x-www-form-urlencoded; charset=UTF-8",
            "-H", "X-Requested-With: XMLHttpRequest",
            "-H", &format!("Origin: {BASE}"),
            "-H", &format!("Referer: {BASE}/login"),
            "--data-urlencode", &format!("username={}", self.username),
            "--data-urlencode", &format!("password={}", self.password),
        ])?;
        if !(out.contains("\"status\":\"OK\"") || out.contains("\"status\": \"OK\"")) {
            self.set_logged_in(false);
            return Err(format!("Login rechazado: {}", out.chars().take(120).collect::<String>()));
        }
        self.set_logged_in(true);
        Ok(())
    }
    fn fetch_page(&self, pathname: &str) -> Result<String, String> {
        self.ensure_login(false)?;
        self.curl(&[&format!("{BASE}{pathname}")])
    }
    fn post_form(&self, pathname: &str, fields: &[(&str, &str)], referer_path: &str) -> Result<String, String> {
        self.ensure_login(false)?;
        let mut args: Vec<String> = vec![
            "-X".into(), "POST".into(), format!("{BASE}{pathname}"),
            "-H".into(), "Content-Type: application/x-www-form-urlencoded; charset=UTF-8".into(),
            "-H".into(), "X-Requested-With: XMLHttpRequest".into(),
            "-H".into(), "Accept: application/json, text/javascript, */*; q=0.01".into(),
            "-H".into(), format!("Origin: {BASE}"),
            "-H".into(), format!("Referer: {BASE}{referer_path}"),
        ];
        for (k, v) in fields {
            args.push("--data-urlencode".into());
            args.push(format!("{k}={v}"));
        }
        let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        self.curl(&refs)
    }
}
fn b64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        out.push(T[(b[0] >> 2) as usize] as char);
        out.push(T[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if c.len() > 1 { T[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char } else { '=' });
        out.push(if c.len() > 2 { T[(b[2] & 63) as usize] as char } else { '=' });
    }
    out
}
fn b64_decode(s: &str) -> Vec<u8> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut nbits = 0;
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        if let Some(v) = val(c) {
            acc = (acc << 6) | v;
            nbits += 6;
            if nbits >= 8 {
                nbits -= 8;
                out.push((acc >> nbits) as u8);
            }
        }
    }
    out
}
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(n) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(n);
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
fn js(s: &str) -> String {
    format!("\"{}\"", json_escape(s))
}
fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "nbsp" => ' ', "amp" => '&', "lt" => '<', "gt" => '>', "quot" => '"', "apos" => '\'',
        "iexcl" => '¡', "iquest" => '¿',
        "aacute" => 'á', "eacute" => 'é', "iacute" => 'í', "oacute" => 'ó', "uacute" => 'ú',
        "Aacute" => 'Á', "Eacute" => 'É', "Iacute" => 'Í', "Oacute" => 'Ó', "Uacute" => 'Ú',
        "ntilde" => 'ñ', "Ntilde" => 'Ñ', "hellip" => '…', "mdash" => '—', "ndash" => '–',
        "laquo" => '«', "raquo" => '»',
        _ => return None,
    })
}
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        let after = &rest[p + 1..];
        match after.find(';') {
            Some(e) if e <= 10 => {
                let body = &after[..e];
                if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
                    if let Ok(n) = u32::from_str_radix(hex, 16) {
                        out.push(char::from_u32(n).unwrap_or(' '));
                    } else {
                        out.push(' ');
                    }
                } else if let Some(dec) = body.strip_prefix('#') {
                    if let Ok(n) = dec.parse::<u32>() {
                        out.push(char::from_u32(n).unwrap_or(' '));
                    } else {
                        out.push(' ');
                    }
                } else {
                    out.push(named_entity(body).unwrap_or(' '));
                }
                rest = &after[e + 1..];
            }
            _ => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out)
}
fn attr_in(tag: &str, name: &str) -> String {
    for q in ['"', '\''] {
        let pat = format!("{name}={q}");
        let mut from = 0;
        while let Some(p) = tag[from..].find(&pat) {
            let idx = from + p;
            let boundary = idx == 0 || tag[..idx].ends_with(|c: char| c.is_whitespace());
            if boundary {
                let start = idx + pat.len();
                if let Some(e) = tag[start..].find(q) {
                    return tag[start..start + e].to_string();
                }
            }
            from = idx + pat.len();
        }
    }
    String::new()
}
fn tag_slice<'a>(s: &'a str, start: usize) -> &'a str {
    match s[start..].find('>') {
        Some(e) => &s[start..start + e + 1],
        None => &s[start..],
    }
}
fn extract_var(html: &str, name: &str) -> String {
    for pat in [format!("var {name}"), format!("var {name} "), name.to_string()] {
        if let Some(mut p) = html.find(&pat) {
            p += pat.len();
            if let Some(q1) = html[p..].find('\'') {
                let start = p + q1 + 1;
                if let Some(q2) = html[start..].find('\'') {
                    return html[start..start + q2].to_string();
                }
            }
            if pat == name {
                break;
            }
        }
    }
    String::new()
}
fn quoted_after(s: &str, marker: &str) -> String {
    if let Some(p) = s.find(marker) {
        let after = &s[p + marker.len()..];
        // Si el marker ya incluye la comilla de apertura (p. ej. `value="`),
        // el valor va hasta la siguiente comilla igual.
        if let Some(q) = marker.chars().last().filter(|c| *c == '"' || *c == '\'') {
            if let Some(e) = after.find(q) {
                return after[..e].to_string();
            }
            return String::new();
        }
        for q in ['"', '\''] {
            if let Some(i) = after.find(q) {
                let start = i + 1;
                if let Some(e) = after[start..].find(q) {
                    return after[start..start + e].to_string();
                }
            }
        }
    }
    String::new()
}
fn digits_after(s: &str, marker: &str) -> String {
    if let Some(p) = s.find(marker) {
        let mut out = String::new();
        for c in s[p + marker.len()..].chars() {
            if c.is_ascii_digit() {
                out.push(c);
            } else if !out.is_empty() {
                break;
            } else if c.is_whitespace() || c == '"' || c == '\'' || c == ':' || c == '=' {
                continue;
            } else {
                break;
            }
        }
        return out;
    }
    String::new()
}
fn kind_of(p: &str) -> &'static str {
    if p.starts_with("/pelicula/") {
        "movie"
    } else if p.ends_with(|c: char| c.is_ascii_digit())
        && p.rsplit("/episodio-").next().map(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())).unwrap_or(false)
        && p.contains("/episodio-")
    {
        "episode"
    } else {
        "serie"
    }
}
#[derive(Clone, Default)]
pub(crate) struct Item {
    pub(crate) path: String,
    pub(crate) title: String,
    pub(crate) poster: String,
    pub(crate) kind: String,
    pub(crate) rating: Option<String>,
    pub(crate) languages: Vec<String>,
    pub(crate) seen_id: Option<String>,
}
#[derive(Clone)]
pub(crate) struct Section {
    pub(crate) kind: String,
    pub(crate) heading: String,
    pub(crate) items: Vec<Item>,
}
fn block_slices(html: &str) -> Vec<String> {
    // Las tarjetas de series llevan doble espacio en la clase
    // ("span-6 inner-6 tt  view") y las de películas uno solo ("tt view"):
    // hay que aceptar cualquier whitespace entre "tt" y "view", o las
    // series no se encuentran nunca (bug: búsquedas de series vacías).
    let mut starts: Vec<usize> = Vec::new();
    let mut from = 0;
    while let Some(p) = html[from..].find("inner-6") {
        let idx = from + p;
        let after = &html[idx + "inner-6".len()..];
        let rest = after.trim_start();
        let ok = after.chars().next().is_some_and(|c| c.is_whitespace())
            && rest.starts_with("tt")
            && rest[2..].chars().next().is_some_and(|c| c.is_whitespace())
            && rest[2..].trim_start().starts_with("view");
        if ok {
            let start = html[..idx].rfind("<div").unwrap_or(idx);
            if starts.last() != Some(&start) {
                starts.push(start);
            }
        }
        from = idx + "inner-6".len();
    }
    let mut out = Vec::new();
    for (i, &s) in starts.iter().enumerate() {
        let e = starts.get(i + 1).copied().unwrap_or(html.len());
        out.push(html[s..e].to_string());
    }
    out
}
fn a_tags(block: &str) -> Vec<(String, String, usize)> {
    // (href, inner_html, tag_start)
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = block[from..].find("<a ") {
        let start = from + p;
        let tag = tag_slice(block, start).to_string();
        let href = attr_in(&tag, "href");
        let inner_start = start + tag.len();
        let inner = match block[inner_start..].find("</a>") {
            Some(e) => block[inner_start..inner_start + e].to_string(),
            None => String::new(),
        };
        out.push((href, inner, start));
        from = inner_start;
    }
    out
}
fn img_tags(block: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = block[from..].find("<img") {
        let start = from + p;
        out.push(tag_slice(block, start).to_string());
        from = start + 4;
    }
    out
}
fn parse_block(block: &str, kind_hint: &str) -> Option<Item> {
    let mut href = String::new();
    for (h, _, _) in a_tags(block) {
        if h.starts_with("/pelicula/") || h.starts_with("/serie/") {
            href = h;
            break;
        }
    }
    if href.is_empty() {
        return None;
    }
    let imgs = img_tags(block);
    let img = imgs.iter().find(|t| attr_in(t, "class").contains("img-preview")).cloned().unwrap_or_default();
    let mut poster = attr_in(&img, "src");
    if poster.starts_with('/') {
        poster = format!("{BASE}{poster}");
    }
    let alt = decode_entities(&attr_in(&img, "alt"));
    let mut title = String::new();
    for (h, _, start) in a_tags(block) {
        let _ = h;
        let tag = tag_slice(block, start);
        if attr_in(tag, "class").contains("link") {
            let t = attr_in(tag, "title");
            if !t.is_empty() {
                title = decode_entities(&t);
                break;
            }
        }
    }
    if title.is_empty() {
        title = alt.clone();
    }
    let rating = parse_rating(block);
    let mut languages: Vec<String> = Vec::new();
    for tag in &imgs {
        let src = attr_in(tag, "src").to_lowercase();
        for (file, lang) in [("spa.png", "ESP"), ("lat.png", "LAT"), ("sub.png", "ESPSUB"), ("eng.png", "ENG"), ("engsub.png", "ENGSUB")] {
            if src.contains(&format!("/images/{file}")) && !languages.iter().any(|l| l == lang) {
                languages.push(lang.to_string());
            }
        }
    }
    let seen_id = {
        let v = quoted_after(block, "data-seen=\"");
        if v.is_empty() { quoted_after(block, "data-seen='") } else { v }
    };
    let kind = if kind_hint.is_empty() { kind_of(&href).to_string() } else { kind_hint.to_string() };
    Some(Item {
        path: href,
        title,
        poster,
        kind,
        rating,
        languages,
        seen_id: if seen_id.is_empty() { None } else { Some(seen_id) },
    })
}
fn parse_rating(block: &str) -> Option<String> {
    let p = block.find("class=\"rating\"").or_else(|| block.find("class='rating'"))?;
    let after = &block[p..];
    let gt = after.find('>')? + 1;
    let seg = &after[gt..];
    let int_part: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
    if int_part.is_empty() {
        return None;
    }
    if let Some(dp) = seg.find("dec") {
        let s2 = &seg[dp..];
        if let Some(g) = s2.find('>') {
            let dec: String = s2[g + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
            if !dec.is_empty() {
                return Some(format!("{int_part}.{dec}"));
            }
        }
    }
    Some(int_part)
}
fn item_json(it: &Item, with_seen: bool) -> String {
    let rating = it.rating.as_ref().map(|r| js(r)).unwrap_or_else(|| "null".into());
    let seen = if with_seen {
        format!(",\"seenId\":{}", it.seen_id.as_ref().map(|s| js(s)).unwrap_or_else(|| "null".into()))
    } else {
        String::new()
    };
    let langs: Vec<String> = it.languages.iter().map(|l| js(l)).collect();
    format!(
        "{{\"path\":{},\"title\":{},\"poster\":{},\"kind\":{},\"rating\":{},\"languages\":[{}]{}}}",
        js(&it.path), js(&it.title), js(&it.poster), js(&it.kind), rating, langs.join(","), seen
    )
}
fn fresh_csrf(html: &str) -> String {
    let mut segments: Vec<&str> = vec![html];
    if let Some(p) = html.find("/buscar") {
        if let Some(e) = html[p..].find("</form>") {
            segments.insert(0, &html[p..p + e]);
        }
    }
    for seg in segments {
        if let Some(p) = seg.find("__csrf_magic") {
            let after = &seg[p..];
            let v = quoted_after(after, "value=\"");
            if !v.is_empty() {
                return v;
            }
            let v = quoted_after(after, "value='");
            if !v.is_empty() {
                return v;
            }
        }
    }
    String::new()
}
impl State {
    fn do_search(&self, query: &str) -> Result<String, String> {
        let home = self.fetch_page("/")?;
        let csrf = fresh_csrf(&home);
        if csrf.is_empty() {
            return Err("No se encontró el token CSRF en la home".into());
        }
        let attempt = |token: &str| -> Result<String, String> {
            self.curl(&[
                "-X", "POST", &format!("{BASE}/buscar"),
                "-H", "Content-Type: application/x-www-form-urlencoded",
                "-H", &format!("Origin: {BASE}"),
                "-H", &format!("Referer: {BASE}/"),
                "--data-urlencode", &format!("__csrf_magic={token}"),
                "--data-urlencode", "menu=search",
                "--data-urlencode", &format!("query={query}"),
            ])
        };
        let mut html = attempt(&csrf)?;
        if html.contains("CSRF check failed") {
            self.set_logged_in(false);
            self.ensure_login(true)?;
            let home2 = self.fetch_page("/")?;
            html = attempt(&fresh_csrf(&home2))?;
        }
        Ok(html)
    }

    // Con guion ("spider-man") HDFull normaliza pegando las palabras
    // ("spiderman") y solo casa títulos con esa palabra junta, devolviendo
    // casi nada. La variante con espacio ("spider man") devuelve la saga
    // completa. Se buscan ambas y se fusionan sin duplicados (primero la
    // variante con espacio).
    pub(crate) fn do_search_merged(&self, query: &str) -> Result<(Vec<Section>, Vec<Item>), String> {
        let spaced = query.split('-').collect::<Vec<_>>().join(" ");
        let spaced = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
        if spaced.is_empty() || spaced == query {
            let html = self.do_search(query)?;
            return Ok(parse_search_page(&html, query));
        }
        let mut merged_sections: Vec<Section> = Vec::new();
        let mut merged_items: Vec<Item> = Vec::new();
        for variant in [spaced.as_str(), query] {
            let html = self.do_search(variant)?;
            let (sections, items) = parse_search_page(&html, variant);
            for sec in sections {
                if let Some(existing) = merged_sections.iter_mut().find(|s| s.kind == sec.kind) {
                    for it in sec.items {
                        if !existing.items.iter().any(|x| x.path == it.path) {
                            existing.items.push(it);
                        }
                    }
                } else {
                    merged_sections.push(sec);
                }
            }
            for it in items {
                if !merged_items.iter().any(|x| x.path == it.path) {
                    merged_items.push(it);
                }
            }
        }
        for sec in merged_sections.iter_mut() {
            if sec.kind == "serie" {
                sec.heading = format!("Resultados en series para: \"{}\"", query);
            } else if sec.kind == "movie" {
                sec.heading = format!("Resultados en películas para: \"{}\"", query);
            }
        }
        Ok((merged_sections, merged_items))
    }
}
fn parse_tiles(html: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for block in block_slices(html) {
        if let Some(it) = parse_block(&block, "") {
            if !seen.contains(&it.path) {
                seen.push(it.path.clone());
                items.push(it);
            }
        }
    }
    items
}
fn h3_slices(html: &str) -> Vec<(String, String)> {
    // (heading_text, slice_html) para <h3 class="section-title">Resultados en ...>
    let mut heads: Vec<(usize, String)> = Vec::new();
    let mut from = 0;
    while let Some(p) = html[from..].find("section-title") {
        let idx = from + p;
        let start = html[..idx].rfind("<h3").unwrap_or(idx);
        if let Some(gt) = html[idx..].find('>') {
            let cstart = idx + gt + 1;
            if let Some(e) = html[cstart..].find("</h3>") {
                let heading = strip_tags(&html[cstart..cstart + e]);
                if heading.to_lowercase().starts_with("resultados en") {
                    heads.push((start, heading));
                }
            }
        }
        from = idx + 13;
    }
    let mut out = Vec::new();
    for (i, (start, heading)) in heads.iter().enumerate() {
        let end = heads.get(i + 1).map(|h| h.0).unwrap_or(html.len());
        out.push((heading.clone(), html[*start..end].to_string()));
    }
    out
}
fn parse_search_page(html: &str, query: &str) -> (Vec<Section>, Vec<Item>) {
    let mut sections: Vec<Section> = Vec::new();
    let mut all: Vec<Item> = Vec::new();
    for (heading, slice) in h3_slices(html) {
        let low = heading.to_lowercase();
        let kind = if low.contains("series") && !low.contains("películ") && !low.contains("pelicula") {
            "serie"
        } else {
            "movie"
        };
        let mut items: Vec<Item> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for block in block_slices(&slice) {
            if let Some(mut it) = parse_block(&block, kind) {
                if !seen.contains(&it.path) {
                    seen.push(it.path.clone());
                    it.kind = kind.to_string();
                    all.push(it.clone());
                    items.push(it);
                }
            }
        }
        if !items.is_empty() {
            sections.push(Section { kind: kind.to_string(), heading, items });
        }
    }
    if all.is_empty() {
        let mut seen: Vec<String> = Vec::new();
        for (href, inner, _) in a_tags(html) {
            if !(href.starts_with("/pelicula/") || href.starts_with("/serie/")) || seen.contains(&href) {
                continue;
            }
            let imgs = img_tags(&inner);
            let img = imgs.first().cloned().unwrap_or_default();
            let poster_raw = attr_in(&img, "src");
            let poster = if poster_raw.starts_with('/') { format!("{BASE}{poster_raw}") } else { poster_raw };
            let alt = decode_entities(&attr_in(&img, "alt"));
            if poster.is_empty() && alt.is_empty() {
                continue;
            }
            seen.push(href.clone());
            all.push(Item {
                title: if alt.is_empty() { href.clone() } else { alt },
                path: href.clone(),
                kind: kind_of(&href).to_string(),
                poster,
                ..Default::default()
            });
        }
        if !all.is_empty() {
            sections.push(Section {
                kind: "all".into(),
                heading: format!("Resultados para: \"{query}\""),
                items: all.clone(),
            });
        }
    }
    (sections, all)
}
fn search_json(query: &str, sections: &[Section], items: &[Item]) -> String {
    let secs: Vec<String> = sections
        .iter()
        .map(|s| {
            let its: Vec<String> = s.items.iter().map(|i| item_json(i, true)).collect();
            format!("{{\"kind\":{},\"heading\":{},\"items\":[{}]}}", js(&s.kind), js(&s.heading), its.join(","))
        })
        .collect();
    let its: Vec<String> = items.iter().map(|i| item_json(i, true)).collect();
    format!("{{\"query\":{},\"sections\":[{}],\"items\":[{}]}}", js(query), secs.join(","), its.join(","))
}
fn lang_label(l: &str) -> &str {
    match l {
        "ALL" => "Todos", "ENG" => "Audio Original", "ENGSUB" => "Subtítulo Ingles",
        "LAT" => "Audio Latino", "ESP" => "Audio Español", "ESPSUB" => "Subtítulo Español",
        _ => l,
    }
}
fn lang_flag(l: &str) -> Option<String> {
    let f = match l {
        "ENG" => "eng.png", "ENGSUB" => "engsub.png", "LAT" => "lat.png",
        "ESP" => "spa.png", "ESPSUB" => "sub.png", _ => return None,
    };
    Some(format!("{CDN}/templates/hdfull/images/{f}"))
}
fn quality_label(q: &str) -> &str {
    match q {
        "hd1080" => "HD1080", "hd720" => "HD720", "hdtv" => "HDTV", "rhdtv" => "HDRip",
        "dvdrip" => "DVDRip", "dvdscr" => "DVD/BR Screener", "ts" => "TS", "cam" => "Cam",
        _ => q,
    }
}
struct Prov {
    typ: &'static str,
    name: &'static str,
    embed: Option<String>,
    watch: Option<String>,
}
fn provider(id: &str, code: &str) -> Prov {
    let emb560 = |d: &str| format!("https://{d}/embed-{code}-920x560.html");
    match id {
        "1" => Prov { typ: "s", name: "powvideo.org", embed: Some(format!("https://powvideo.org/embed-{code}-920x560.html")), watch: Some(format!("https://powvideo.org/{code}")) },
        "2" => Prov { typ: "s", name: "streamplay.to", embed: Some(format!("https://streamplay.to/embed-{code}-920x560.html")), watch: Some(format!("https://streamplay.to/{code}")) },
        "4" => Prov { typ: "s", name: "upstream.to", embed: Some(emb560("upstream.to")), watch: Some(format!("https://upstream.to/{code}")) },
        "5" => Prov { typ: "s", name: "cloudvideo.tv", embed: Some(emb560("cloudvideo.tv")), watch: Some(format!("https://cloudvideo.tv/{code}")) },
        "6" => Prov { typ: "s", name: "streamtape.com", embed: Some(format!("https://streamtape.com/e/{code}")), watch: Some(format!("https://streamtape.com/v/{code}")) },
        "8" => Prov { typ: "d", name: "filefactory.com", embed: None, watch: Some(format!("https://www.filefactory.com/file/{code}")) },
        "10" => Prov { typ: "d", name: "rapidgator.net", embed: None, watch: Some(format!("https://rapidgator.net/file/{code}")) },
        "12" => Prov { typ: "s", name: "gamovideo.com", embed: Some(emb560("gamovideo.com")), watch: Some(format!("https://gamovideo.com/{code}")) },
        "15" => Prov { typ: "s", name: "mixdrop.bz", embed: Some(format!("https://mixdrop.bz/e/{code}")), watch: Some(format!("https://mixdrop.bz/f/{code}")) },
        "22" => Prov { typ: "d", name: "mexa.sh", embed: None, watch: Some(format!("https://mexa.sh/{code}")) },
        "23" => Prov { typ: "d", name: "1fichier.com", embed: None, watch: Some(format!("https://1fichier.com/?{code}")) },
        "24" => Prov { typ: "d", name: "katfile.co", embed: None, watch: Some(format!("https://katfile.co/{code}")) },
        "27" => Prov { typ: "d", name: "nitroflare.com", embed: None, watch: Some(format!("http://nitroflare.com/view/{code}")) },
        "31" => Prov { typ: "s", name: "vidoza.net", embed: Some(emb560("vidoza.net")), watch: Some(format!("https://vidoza.net/{code}")) },
        "35" => Prov { typ: "d", name: "uptobox.com", embed: None, watch: Some(format!("https://uptobox.com/{code}")) },
        "38" => Prov { typ: "d", name: "clicknupload.cc", embed: None, watch: Some(format!("https://clicknupload.cc/{code}")) },
        "40" => Prov { typ: "s", name: "vidmoly.me", embed: Some(format!("https://vidmoly.biz/embed-{code}-920x560.html")), watch: Some(format!("https://vidmoly.me/w/{code}")) },
        "45" => Prov { typ: "s", name: "waaw.tv", embed: Some(format!("https://hqq.tv/player/embed_player.php?vid={code}&autoplay=no")), watch: Some(format!("https://waaw.tv/f/{code}")) },
        _ => Prov { typ: "s", name: "", embed: None, watch: None },
    }
}
#[derive(Clone, Default)]
pub(crate) struct Link {
    pub(crate) id_raw: String,
    pub(crate) provider_raw: String,
    pub(crate) requires_captcha: bool,
    pub(crate) provider_name: String,
    pub(crate) typ: String,
    pub(crate) code: String,
    pub(crate) lang: String,
    pub(crate) lang_label: String,
    pub(crate) flag: Option<String>,
    pub(crate) quality: String,
    pub(crate) quality_label: String,
    pub(crate) embed_url: Option<String>,
    pub(crate) watch_url: Option<String>,
    pub(crate) ext_url: String,
    pub(crate) width: i64,
    pub(crate) height: i64,
}
fn json_field(seg: &str, key: &str) -> String {
    // valor tal cual (token sin comillas o string sin comillas)
    let pat = format!("\"{key}\"");
    if let Some(p) = seg.find(&pat) {
        let after = &seg[p + pat.len()..];
        if let Some(c) = after.find(':') {
            let v = after[c + 1..].trim_start();
            if v.starts_with('"') {
                let mut out = String::new();
                let mut esc = false;
                for ch in v[1..].chars() {
                    if esc {
                        out.push(ch);
                        esc = false;
                    } else if ch == '\\' {
                        esc = true;
                    } else if ch == '"' {
                        break;
                    } else {
                        out.push(ch);
                    }
                }
                return out;
            }
            let end = v.find([',', '}']).unwrap_or(v.len());
            return v[..end].trim().to_string();
        }
    }
    String::new()
}
fn decode_ad(ad: &str) -> String {
    let bytes = b64_decode(ad);
    let mapped: Vec<u8> = bytes
        .iter()
        .map(|&b| if b <= 126 { ((b as u16 + 112) % 126) as u8 } else { b })
        .collect();
    String::from_utf8_lossy(&mapped).into_owned()
}
fn raw_links(ad: &str) -> Vec<HashMap<String, String>> {
    let txt = decode_ad(ad);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = txt[from..].find('{') {
        let start = from + p;
        if let Some(e) = txt[start..].find('}') {
            let seg = &txt[start..start + e + 1];
            let mut m = HashMap::new();
            for k in ["id", "provider", "code", "lang", "quality"] {
                m.insert(k.to_string(), json_field(seg, k));
            }
            out.push(m);
            from = start + e + 1;
        } else {
            break;
        }
    }
    out
}
#[derive(Default)]
pub(crate) struct Season { pub(crate) season: i64, pub(crate) label: String, pub(crate) path: String }
#[derive(Default, Clone)]
pub(crate) struct Rec { pub(crate) path: String, pub(crate) title: String, pub(crate) poster: String, pub(crate) kind: String }
#[derive(Default)]
pub(crate) struct Detail {
    pub(crate) path: String, pub(crate) kind: String, pub(crate) title: String, pub(crate) subtitle: Option<String>, pub(crate) poster: String,
    pub(crate) description: String, pub(crate) year: Option<i64>, pub(crate) imdb_id: Option<String>, pub(crate) imdb_rating: Option<f64>,
    pub(crate) genres: Vec<String>, pub(crate) directors: Vec<String>, pub(crate) actors: Vec<String>, pub(crate) status: Option<String>,
    pub(crate) episode_number: Option<String>, pub(crate) season_number: Option<String>, pub(crate) date_published: Option<String>,
    pub(crate) prev_episode: Option<String>, pub(crate) next_episode: Option<String>, pub(crate) trailer: Option<String>,
    pub(crate) trailer_embed: Option<String>, pub(crate) mid: Option<String>, pub(crate) eid: Option<String>, pub(crate) perma: Option<String>,
    pub(crate) show_id: Option<String>, pub(crate) submit_id: Option<String>, pub(crate) seasons: Vec<Season>,
    pub(crate) links: Vec<Link>, pub(crate) recommendations: Vec<Rec>,
}
fn og_meta(html: &str, prop: &str) -> String {
    for pat in [format!("property=\"{prop}\""), format!("property='{prop}'")] {
        if let Some(p) = html.find(&pat) {
            let v = quoted_after(&html[p..], "content=\"");
            if !v.is_empty() {
                return decode_entities(&v);
            }
            let v = quoted_after(&html[p..], "content='");
            if !v.is_empty() {
                return decode_entities(&v);
            }
        }
    }
    String::new()
}
fn itemprop_content(html: &str, prop: &str) -> String {
    for pat in [format!("itemprop=\"{prop}\""), format!("itemprop='{prop}'")] {
        if let Some(p) = html.find(&pat) {
            let v = quoted_after(&html[p..], "content=\"");
            if !v.is_empty() {
                return decode_entities(&v);
            }
            let v = quoted_after(&html[p..], "content='");
            if !v.is_empty() {
                return decode_entities(&v);
            }
        }
    }
    String::new()
}
fn text_after_gt(s: &str, marker: &str, end: &str) -> String {
    if let Some(p) = s.find(marker) {
        let after = &s[p + marker.len()..];
        if let Some(gt) = after.find('>') {
            let seg = &after[gt + 1..];
            if let Some(e) = seg.find(end) {
                return strip_tags(&seg[..e]);
            }
        }
    }
    String::new()
}
fn people(html: &str, field: &str) -> Vec<String> {
    let mut out = Vec::new();
    let pat = format!("itemprop=\"{field}\"");
    let mut from = 0;
    while let Some(p) = html[from..].find(&pat) {
        let idx = from + p;
        let seg = &html[idx..(idx + 600).min(html.len())];
        let name = text_after_gt(seg, "<span itemprop=\"name\">", "</span>");
        let name = if name.is_empty() { text_after_gt(seg, "<span itemprop='name'>", "</span>") } else { name };
        if !name.is_empty() {
            out.push(name);
        }
        from = idx + pat.len();
    }
    out
}
fn form_value(html: &str, form_marker: &str, name: &str) -> String {
    if let Some(p) = html.find(form_marker) {
        let seg = &html[p..(p + 800).min(html.len())];
        for npat in [format!("name=\"{name}\""), format!("name='{name}'")] {
            if let Some(q) = seg.find(&npat) {
                let v = quoted_after(&seg[q..], "value=\"");
                if !v.is_empty() {
                    return v;
                }
                let v = quoted_after(&seg[q..], "value='");
                if !v.is_empty() {
                    return v;
                }
            }
        }
    }
    String::new()
}
fn opt_str(v: &str) -> Option<String> {
    if v.is_empty() { None } else { Some(v.to_string()) }
}
fn parse_detail(html: &str, pathname: &str) -> Detail {
    let kind = kind_of(pathname).to_string();
    let ad = extract_var(html, "ad");
    let type_param = if kind == "episode" { "episode" } else { "movie" };
    let mut links: Vec<Link> = Vec::new();
    for l in raw_links(&ad) {
        let id_raw = l.get("id").cloned().unwrap_or_default();
        let prov_raw = l.get("provider").cloned().unwrap_or_default();
        let code = l.get("code").cloned().unwrap_or_default();
        let lang = l.get("lang").cloned().unwrap_or_default();
        let quality = l.get("quality").cloned().unwrap_or_default();
        let prov = provider(&prov_raw, &code);
        let pname = if prov.name.is_empty() { format!("#{prov_raw}") } else { prov.name.to_string() };
        let height = if pname.contains("streamplay") || pname.contains("powvideo") { 560 } else { 360 };
        let width = 920;
        links.push(Link {
            requires_captcha: prov_raw == "1" || prov_raw == "2",
            ext_url: format!("{BASE}/ext/{}", b64_encode(format!("{type_param}|{id_raw}").as_bytes())),
            flag: lang_flag(&lang),
            lang_label: lang_label(&lang).to_string(),
            quality_label: quality_label(&quality).to_string(),
            provider_name: pname,
            typ: prov.typ.to_string(),
            embed_url: prov.embed,
            watch_url: prov.watch,
            id_raw, provider_raw: prov_raw, code, lang, quality, width, height,
        });
    }
    let summary_title = text_after_gt(html, "id=\"summary-title\"", "</div>");
    let subtitle = text_after_gt(html, "class=\"subtitle\"", "</span>");
    let year_raw = digits_after(html, "/buscar/year/");
    let year = year_raw.parse::<i64>().ok().filter(|&y| y > 0);
    let imdb_id = {
        let v = digits_after(html, "imdb.com/title/tt");
        if v.is_empty() { None } else { Some(format!("tt{v}")) }
    };
    let imdb_rating = itemprop_content(html, "ratingValue").parse::<f64>().ok().filter(|&r| r > 0.0);
    let mut genres = Vec::new();
    {
        let mut from = 0;
        while let Some(p) = html[from..].find("itemprop=\"genre\"") {
            let idx = from + p;
            let t = text_after_gt(&html[idx..], "itemprop=\"genre\"", "</");
            if !t.is_empty() {
                genres.push(t);
            }
            from = idx + 17;
        }
    }
    let mut actors = people(html, "actor");
    actors.truncate(12);
    let status_text = {
        let seg = html.find("Estado:").map(|p| &html[p..]).unwrap_or("");
        let after = seg.split("</span>").nth(1).unwrap_or("");
        text_after_gt(after, "<a", "</a>")
    };
    let trailer_raw = extract_var(html, "trailer");
    let trailer_embed = if trailer_raw.is_empty() {
        None
    } else {
        let mut t = trailer_raw.clone();
        if let Some(p) = t.find("watch?v=") {
            let idpart: String = t[p + 8..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(11).collect();
            if idpart.len() == 11 {
                t = format!("{}embed/{idpart}?rel=0&autohide=1", &t[..p]);
            }
        }
        if let Some(stripped) = t.strip_prefix("http://") {
            t = format!("https://{stripped}");
        }
        Some(t)
    };
    let submit_id = opt_str(&form_value(html, "id=\"submitForm\"", "id"));
    let submit_season = opt_str(&form_value(html, "id=\"submitForm\"", "season"));
    let submit_episode = opt_str(&form_value(html, "id=\"submitForm\"", "episode"));
    let sid = opt_str(&extract_var(html, "sid"));
    let (mut prev_episode, mut next_episode) = (None, None);
    for (href, inner, _) in a_tags(html) {
        if kind_of(&href) != "episode" {
            continue;
        }
        let label = strip_tags(&inner).to_lowercase();
        if label.contains("previo") || label.contains('«') {
            prev_episode = Some(href.clone());
        } else if label.contains("siguiente") || label.contains('»') {
            next_episode = Some(href);
        }
    }
    let mut seasons: Vec<Season> = Vec::new();
    for (href, inner, _) in a_tags(html) {
        if let Some(p) = href.find("/temporada-") {
            let num_raw: String = href[p + 11..].chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = num_raw.parse::<i64>() {
                if !seasons.iter().any(|s| s.path == href) {
                    let label = strip_tags(&inner);
                    seasons.push(Season { season: n, label: if label.is_empty() { n.to_string() } else { label }, path: href });
                }
            }
        }
    }
    seasons.sort_by_key(|s| s.season);
    let recommendations = parse_recommendations(html, pathname);
    let ep_num = {
        let v = itemprop_content(html, "episodeNumber");
        if v.is_empty() { submit_episode.clone() } else { Some(v) }
    };
    Detail {
        path: pathname.to_string(),
        title: if !summary_title.is_empty() { summary_title } else { og_meta(html, "og:title") },
        subtitle: opt_str(&subtitle),
        poster: og_meta(html, "og:image"),
        description: og_meta(html, "og:description"),
        year, imdb_id, imdb_rating, genres,
        directors: people(html, "director"), actors,
        status: opt_str(&status_text),
        episode_number: ep_num, season_number: submit_season,
        date_published: opt_str(&itemprop_content(html, "datePublished")),
        prev_episode, next_episode,
        trailer: opt_str(&trailer_raw), trailer_embed,
        mid: opt_str(&extract_var(html, "mid")), eid: opt_str(&extract_var(html, "eid")),
        perma: opt_str(&extract_var(html, "perma")),
        show_id: sid.or_else(|| submit_id.clone()), submit_id,
        seasons, links, recommendations, kind,
    }
}
fn parse_recommendations(html: &str, pathname: &str) -> Vec<Rec> {
    let mut out = Vec::new();
    if let Some(p) = html.find("recommendations-bar") {
        let mut end = (p + 8000).min(html.len());
        while end > p && !html.is_char_boundary(end) {
            end -= 1;
        }
        let slice = &html[p..end];
        for (href, inner, _) in a_tags(slice) {
            if !(href.starts_with("/pelicula/") || href.starts_with("/serie/")) || href == pathname || out.iter().any(|r: &Rec| r.path == href) {
                continue;
            }
            let imgs = img_tags(&inner);
            let img = imgs.first().cloned().unwrap_or_default();
            let mut title = attr_in(&img, "original-title");
            if title.is_empty() { title = attr_in(&img, "alt"); }
            if title.is_empty() { title = attr_in(&img, "title"); }
            out.push(Rec { kind: kind_of(&href).to_string(), poster: attr_in(&img, "src"), title: decode_entities(&title), path: href });
        }
    }
    out
}
fn opt_json(v: &Option<String>) -> String {
    v.as_ref().map(|s| js(s)).unwrap_or_else(|| "null".into())
}
fn counts_json(links: &[Link]) -> String {
    let mut parts = Vec::new();
    for typ in ["s", "d"] {
        let mut langs: Vec<String> = Vec::new();
        let mut total = 0i64;
        let mut counts: HashMap<String, i64> = HashMap::new();
        for l in links.iter().filter(|l| l.typ == typ) {
            total += 1;
            if !langs.contains(&l.lang) {
                langs.push(l.lang.clone());
            }
            *counts.entry(l.lang.clone()).or_insert(0) += 1;
        }
        let mut inner = format!("\"ALL\":{total}");
        for lang in &langs {
            inner.push_str(&format!(",{}:{}", js(lang), counts[lang]));
        }
        parts.push(format!("\"{typ}\":{{{inner}}}"));
    }
    format!("{{{}}}", parts.join(","))
}
fn detail_json(d: &Detail) -> String {
    let sarr = |v: &[String]| v.iter().map(|x| js(x)).collect::<Vec<_>>().join(",");
    let links: Vec<String> = d.links.iter().map(|l| {
        let id_json = if l.id_raw.chars().all(|c| c.is_ascii_digit()) && !l.id_raw.is_empty() {
            l.id_raw.clone()
        } else {
            js(&l.id_raw)
        };
        format!(
            "{{\"id\":{},\"provider\":{},\"requiresCaptcha\":{},\"providerName\":{},\"type\":{},\"code\":{},\"lang\":{},\"langLabel\":{},\"flag\":{},\"quality\":{},\"qualityLabel\":{},\"embedUrl\":{},\"watchUrl\":{},\"extUrl\":{},\"width\":{},\"height\":{}}}",
            id_json,
            if l.provider_raw.chars().all(|c| c.is_ascii_digit()) && !l.provider_raw.is_empty() { l.provider_raw.clone() } else { js(&l.provider_raw) },
            l.requires_captcha, js(&l.provider_name), js(&l.typ), js(&l.code), js(&l.lang), js(&l.lang_label),
            l.flag.as_ref().map(|f| js(f)).unwrap_or_else(|| "null".into()),
            js(&l.quality), js(&l.quality_label),
            l.embed_url.as_ref().map(|u| js(u)).unwrap_or_else(|| "null".into()),
            l.watch_url.as_ref().map(|u| js(u)).unwrap_or_else(|| "null".into()),
            js(&l.ext_url), l.width, l.height
        )
    }).collect();
    let seasons: Vec<String> = d.seasons.iter().map(|s| format!("{{\"season\":{},\"label\":{},\"path\":{}}}", s.season, js(&s.label), js(&s.path))).collect();
    let recs: Vec<String> = d.recommendations.iter().map(|r| format!("{{\"path\":{},\"title\":{},\"poster\":{},\"kind\":{}}}", js(&r.path), js(&r.title), js(&r.poster), js(&r.kind))).collect();
    format!(
        "{{\"path\":{},\"kind\":{},\"title\":{},\"subtitle\":{},\"poster\":{},\"description\":{},\"year\":{},\"imdbId\":{},\"imdbRating\":{},\"genres\":[{}],\"directors\":[{}],\"actors\":[{}],\"status\":{},\"episodeNumber\":{},\"seasonNumber\":{},\"datePublished\":{},\"prevEpisode\":{},\"nextEpisode\":{},\"trailer\":{},\"trailerEmbed\":{},\"ids\":{{\"mid\":{},\"eid\":{},\"perma\":{},\"showId\":{},\"submitId\":{}}},\"seasons\":[{}],\"links\":[{}],\"counts\":{},\"recommendations\":[{}]}}",
        js(&d.path), js(&d.kind), js(&d.title), opt_json(&d.subtitle), js(&d.poster), js(&d.description),
        d.year.map(|y| y.to_string()).unwrap_or_else(|| "null".into()),
        opt_json(&d.imdb_id),
        d.imdb_rating.map(|r| r.to_string()).unwrap_or_else(|| "null".into()),
        sarr(&d.genres), sarr(&d.directors), sarr(&d.actors),
        opt_json(&d.status), opt_json(&d.episode_number), opt_json(&d.season_number), opt_json(&d.date_published),
        opt_json(&d.prev_episode), opt_json(&d.next_episode), opt_json(&d.trailer), opt_json(&d.trailer_embed),
        opt_json(&d.mid), opt_json(&d.eid), opt_json(&d.perma), opt_json(&d.show_id), opt_json(&d.submit_id),
        seasons.join(","), links.join(","), counts_json(&d.links), recs.join(",")
    )
}
fn scan_media_plain(html: &str) -> (Option<String>, Option<String>) {
    let clean: String = html.chars().filter(|c| *c != '\u{0}').collect();
    let mut m3u8: Option<String> = None;
    let mut mp4: Option<String> = None;
    let mut from = 0;
    let bytes = clean.as_bytes();
    while from < bytes.len() {
        let rest = &clean[from..];
        let next_http = rest.find("http://");
        let next_https = rest.find("https://");
        let rel = match (next_http, next_https) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };
        let start = from + rel;
        let tail = &clean[start..];
        let end_rel = tail.find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<' || c == '>' || c == '\\').unwrap_or(tail.len());
        let mut tok = &tail[..end_rel];
        while tok.ends_with(')') || tok.ends_with(';') || tok.ends_with(',') {
            tok = &tok[..tok.len() - 1];
        }
        if m3u8.is_none() && tok.contains(".m3u8") {
            m3u8 = Some(tok.to_string());
        } else if mp4.is_none() && tok.contains(".mp4") {
            mp4 = Some(tok.to_string());
        }
        from = start + end_rel.max(1);
        if m3u8.is_some() && mp4.is_some() {
            break;
        }
    }
    (m3u8, mp4)
}
fn parse_js_string(s: &str, start: usize) -> Option<(String, usize)> {
    let b = s.as_bytes();
    if start >= b.len() {
        return None;
    }
    let q = b[start];
    if q != b'\'' && q != b'"' {
        return None;
    }
    let mut out: Vec<u8> = Vec::new();
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => {
                if i + 1 >= b.len() {
                    return None;
                }
                match b[i + 1] {
                    b'n' => { out.push(b'\n'); i += 2; }
                    b'r' => { out.push(b'\r'); i += 2; }
                    b't' => { out.push(b'\t'); i += 2; }
                    b'b' => { out.push(8); i += 2; }
                    b'f' => { out.push(12); i += 2; }
                    b'v' => { out.push(11); i += 2; }
                    b'0' => { i += 2; }
                    b'x' => {
                        if i + 3 >= b.len() { return None; }
                        if let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16) { out.push(v); }
                        i += 4;
                    }
                    b'u' => {
                        if i + 5 >= b.len() { return None; }
                        if let Ok(v) = u32::from_str_radix(&s[i + 2..i + 6], 16) {
                            if let Some(c) = char::from_u32(v) {
                                let mut buf = [0u8; 4];
                                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                            }
                        }
                        i += 6;
                    }
                    b'\n' => { i += 2; }
                    n => { out.push(n); i += 2; }
                }
            }
            c if c == q => return Some((String::from_utf8_lossy(&out).into_owned(), i + 1)),
            c => { out.push(c); i += 1; }
        }
    }
    None
}
fn pack_token(mut n: usize, radix: usize) -> String {
    if n == 0 {
        return "0".to_string();
    }
    let mut rev = String::new();
    while n > 0 {
        let d = n % radix;
        let c = if d < 10 {
            (b'0' + d as u8) as char
        } else if d <= 35 {
            (b'a' + (d - 10) as u8) as char
        } else {
            char::from_u32(d as u32 + 29).unwrap_or('?')
        };
        rev.push(c);
        n /= radix;
    }
    rev.chars().rev().collect()
}
fn replace_word(text: &str, token: &str, value: &str) -> String {
    if token.is_empty() || value.is_empty() {
        return text.to_string();
    }
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let tb = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(token)
            && (i == 0 || !is_word(tb[i - 1]))
            && (i + token.len() >= text.len() || !is_word(tb[i + token.len()]))
        {
            out.push_str(value);
            i += token.len();
        } else {
            let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            out.push_str(&text[i..i + ch_len]);
            i += ch_len;
        }
    }
    out
}
fn unpack_packer(html: &str, eval_start: usize) -> Option<String> {
    let call_rel = html[eval_start..].find("}(")?;
    let b = html.as_bytes();
    let mut pos = eval_start + call_rel + 2;
    while pos < b.len() && (b[pos] == b' ' || b[pos] == b'\t') {
        pos += 1;
    }
    let (mut payload, end) = parse_js_string(html, pos)?;
    pos = end;
    let parse_int = |s: &str, p: &mut usize| -> Option<usize> {
        while *p < s.len() && (s.as_bytes()[*p] == b' ' || s.as_bytes()[*p] == b',') {
            *p += 1;
        }
        let start = *p;
        while *p < s.len() && s.as_bytes()[*p].is_ascii_digit() {
            *p += 1;
        }
        s[start..*p].parse().ok()
    };
    let radix = parse_int(html, &mut pos)?;
    let count = parse_int(html, &mut pos)?;
    while pos < b.len() && (b[pos] == b' ' || b[pos] == b',') {
        pos += 1;
    }
    let (dict_str, _end2) = parse_js_string(html, pos)?;
    let dict: Vec<&str> = dict_str.split('|').collect();
    let mut idx = count;
    while idx > 0 {
        idx -= 1;
        let val = dict.get(idx).copied().unwrap_or("");
        if !val.is_empty() {
            payload = replace_word(&payload, &pack_token(idx, radix), val);
        }
    }
    Some(payload)
}
fn scan_media(html: &str) -> (Option<String>, Option<String>) {
    let direct = scan_media_plain(html);
    if direct.0.is_some() || direct.1.is_some() {
        return direct;
    }
    // Embeds empaquetados (p.a.c.k.e.r, p. ej. MixDrop): desempaquetar y escanear.
    let mut from = 0;
    while let Some(rel) = html[from..].find("eval(function(p,a,c,k,e,d)") {
        let start = from + rel;
        if let Some(unpacked) = unpack_packer(html, start) {
            let norm = unpacked
                .replace("\"//", "\"https://")
                .replace("'//", "'https://")
                .replace("(//", "(https://")
                .replace("=//", "=https://");
            let r = scan_media_plain(&norm);
            if r.0.is_some() || r.1.is_some() {
                return r;
            }
        }
        from = start + 14;
    }
    (None, None)
}
fn parse_params(query: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut it = pair.splitn(2, '=');
        let k = percent_decode(it.next().unwrap_or(""));
        let v = percent_decode(it.next().unwrap_or(""));
        m.insert(k, v);
    }
    m
}
fn json_body_field(body: &str, key: &str) -> String {
    let pat = format!("\"{key}\"");
    if let Some(p) = body.find(&pat) {
        let after = &body[p + pat.len()..];
        if let Some(c) = after.find(':') {
            let v = after[c + 1..].trim_start();
            if v.starts_with('"') {
                let mut out = String::new();
                let mut chars = v[1..].chars().peekable();
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('n') => out.push('\n'),
                            Some('r') => out.push('\r'),
                            Some('t') => out.push('\t'),
                            Some('u') => {
                                let hex: String = chars.by_ref().take(4).collect();
                                if let Ok(n) = u32::from_str_radix(&hex, 16) {
                                    out.push(char::from_u32(n).unwrap_or(' '));
                                }
                            }
                            Some(o) => out.push(o),
                            None => {}
                        },
                        _ => out.push(ch),
                    }
                }
                return out;
            }
            let end = v.find([',', '}']).unwrap_or(v.len());
            return v[..end].trim().to_string();
        }
    }
    String::new()
}
fn err_json(msg: &str) -> String {
    format!("{{\"error\":{}}}", js(msg))
}
fn frontend_path() -> PathBuf {
    let mut cands: Vec<PathBuf> = Vec::new();
    cands.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../frontend/index.html"));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("../../../../frontend/index.html"));
        }
    }
    cands.push(PathBuf::from("frontend/index.html"));
    cands.push(PathBuf::from("../frontend/index.html"));
    cands.push(PathBuf::from("../../frontend/index.html"));
    for c in &cands {
        if c.exists() {
            return c.clone();
        }
    }
    cands.into_iter().next().unwrap_or_else(|| PathBuf::from("frontend/index.html"))
}
fn handle(st: &State, method: &str, target: &str, body: &str) -> Result<(u16, String, String), String> {
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.to_string(), String::new()),
    };
    let params = parse_params(&query);
    let get = |k: &str| params.get(k).cloned().unwrap_or_default();
    match path.as_str() {
        "/" | "/index.html" => {
            let html = std::fs::read_to_string(frontend_path()).map_err(|e| e.to_string())?;
            Ok((200, "text/html; charset=utf-8".into(), html))
        }
        "/api/status" => Ok((200, "application/json; charset=utf-8".into(), format!(
            "{{\"loggedIn\":{},\"configured\":{}}}",
            st.is_logged_in(),
            !st.username.is_empty() && !st.password.is_empty()
        ))),
        "/api/search" => {
            let q = get("q").trim().to_string();
            if q.chars().count() < 2 {
                return Ok((400, "application/json; charset=utf-8".into(), err_json("Escribe al menos 2 caracteres")));
            }
            let (sections, items) = st.do_search_merged(&q)?;
            Ok((200, "application/json; charset=utf-8".into(), search_json(&q, &sections, &items)))
        }
        "/api/listing" => {
            let section = get("section");
            let allowed = ["peliculas", "peliculas-estreno", "peliculas-actualizadas", "series"];
            if !allowed.contains(&section.as_str()) {
                return Ok((400, "application/json; charset=utf-8".into(), err_json("Sección no válida")));
            }
            let page: i64 = get("page").parse().unwrap_or(1).clamp(1, 500);
            let p2 = if page > 1 { format!("/{section}/{page}") } else { format!("/{section}") };
            let html = st.fetch_page(&p2)?;
            let title_raw = between_tags(&html, "<title>", "</title>");
            let mut title = decode_entities(&title_raw);
            if let Some(i) = title.to_lowercase().rfind(" - hdfull") {
                title.truncate(i);
                title = title.trim().to_string();
            }
            if title.is_empty() {
                title = section.clone();
            }
            let items = parse_tiles(&html);
            let its: Vec<String> = items.iter().map(|i| item_json(i, false)).collect();
            Ok((200, "application/json; charset=utf-8".into(), format!(
                "{{\"section\":{},\"page\":{},\"title\":{},\"items\":[{}],\"hasNext\":{}}}",
                js(&section), page, js(&title), its.join(","), items.len() >= 40
            )))
        }
        "/api/detail" => {
            let p = get("path");
            if !valid_detail_path(&p) {
                return Ok((400, "application/json; charset=utf-8".into(), err_json("Ruta no válida")));
            }
            let html = st.fetch_page(&p)?;
            Ok((200, "application/json; charset=utf-8".into(), detail_json(&parse_detail(&html, &p))))
        }
        "/api/episodes" => {
            let show = get("show");
            let season = get("season");
            let action = {
                let a = get("action");
                if a.is_empty() { "season".to_string() } else { a }
            };
            let is_num = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
            if !is_num(&show) || (action == "season" && !is_num(&season)) {
                return Ok((400, "application/json; charset=utf-8".into(), err_json("show (y season en action=season) deben ser números")));
            }
            let limit = get("limit");
            let elang = get("elang");
            let mut fields: Vec<(String, String)> = vec![
                ("action".into(), action.clone()),
                ("start".into(), "0".into()),
                ("limit".into(), if limit.is_empty() { "0".into() } else { limit }),
                ("show".into(), show.clone()),
            ];
            if action == "season" {
                fields.push(("season".into(), season.clone()));
            }
            if !elang.is_empty() {
                fields.push(("elang".into(), elang.clone()));
            } else if action == "latest" {
                fields.push(("elang".into(), "ALL".into()));
            }
            let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let out = st.post_form("/a/episodes", &refs, "/serie/")?;
            let trimmed = out.trim();
            let episodes = if trimmed.starts_with('[') || trimmed.starts_with('{') { trimmed } else { "[]" };
            Ok((200, "application/json; charset=utf-8".into(), format!("{{\"episodes\":{episodes}}}")))
        }
        "/api/direct" => direct_route(st, &get("url")),
        "/api/report" if method == "POST" => {
            let typ = json_body_field(body, "type");
            let id = json_body_field(body, "id");
            let problem: String = json_body_field(body, "problem").chars().take(500).collect();
            if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) || problem.is_empty() {
                return Ok((400, "application/json; charset=utf-8".into(), err_json("Faltan id o problema")));
            }
            let (endpoint, field) = if typ == "episode" {
                ("/ajax/reportepisode.php", "episode")
            } else {
                ("/ajax/reportmovie.php", "movie")
            };
            st.post_form(endpoint, &[(field, &id), ("link", &id), ("problem", &problem)], "/")?;
            Ok((200, "application/json; charset=utf-8".into(), "{\"ok\":true}".into()))
        }
        _ => Ok((404, "application/json; charset=utf-8".into(), err_json("Ruta no encontrada"))),
    }
}
fn between_tags(s: &str, a: &str, b: &str) -> String {
    if let Some(p) = s.find(a) {
        let after = &s[p + a.len()..];
        if let Some(e) = after.find(b) {
            return after[..e].to_string();
        }
    }
    String::new()
}
fn valid_detail_path(p: &str) -> bool {
    if p.contains("..") {
        return false;
    }
    let rest = if let Some(r) = p.strip_prefix("/pelicula/") {
        Some(r)
    } else if let Some(r) = p.strip_prefix("/serie/") {
        Some(r)
    } else {
        None
    };
    match rest {
        Some(r) => !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '%')),
        None => false,
    }
}
fn scan_duration(html: &str) -> f64 {
    for key in ["\"duration\":", "duration:"] {
        let mut from = 0usize;
        while let Some(rel) = html[from..].find(key) {
            let pos = from + rel + key.len();
            let rest = &html[pos..];
            let num: String = rest.trim_start_matches(|c: char| c == ' ' || c == '"' || c == '\'' || c == '\t' || c == '\n' || c == '\r').chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            if let Ok(v) = num.parse::<f64>() {
                if v > 0.0 && v < 86400.0 {
                    return v;
                }
            }
            from = pos;
        }
    }
    0.0
}

fn direct_route(st: &State, embed_url: &str) -> Result<(u16, String, String), String> {
    let host = embed_url
        .strip_prefix("https://")
        .or_else(|| embed_url.strip_prefix("http://"))
        .map(|rest| rest.split('/').next().unwrap_or(""))
        .unwrap_or("");
    const ALLOWED: &[&str] = &["powvideo.org", "powwideo.org", "streamplay.to", "upstream.to", "cloudvideo.tv", "gamovideo.com", "vidoza.net", "vidmoly.biz", "vidmoly.me", "mixdrop.bz", "streamtape.com", "hqq.tv", "waaw.tv"];
    if host.is_empty() || !ALLOWED.contains(&host) {
        return Ok((400, "application/json; charset=utf-8".into(), err_json("Proveedor no permitido")));
    }
    let html = st.curl(&[
        "-H", "Referer: https://hdfull.love/",
        embed_url,
    ])?;
    let clean = html.replace("&amp;", "&");
    let (m3u8, mp4) = scan_media(&clean);
    let low = clean.to_lowercase();
    let needs = (low.contains("recaptcha") || low.contains("hcaptcha") || low.contains("turnstile")) && m3u8.is_none() && mp4.is_none();
    let duration = scan_duration(&clean);
    let value = if let Some(src) = m3u8 {
        format!("{{\"src\":{},\"type\":\"hls\",\"requiresCaptcha\":false,\"duration\":{}}}", js(&src), duration)
    } else if let Some(src) = mp4 {
        format!("{{\"src\":{},\"type\":\"mp4\",\"requiresCaptcha\":false,\"duration\":{}}}", js(&src), duration)
    } else {
        format!("{{\"src\":null,\"type\":null,\"requiresCaptcha\":{needs},\"duration\":{}}}", duration)
    };
    Ok((200, "application/json; charset=utf-8".into(), value))
}
fn read_request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = p + 4;
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > 1_000_000 {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body_bytes: Vec<u8> = buf[header_end..].to_vec();
    while body_bytes.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => body_bytes.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    body_bytes.truncate(content_length.min(body_bytes.len()));
    Some((method, target, String::from_utf8_lossy(&body_bytes).into_owned()))
}
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        502 => "Bad Gateway",
        _ => "Error",
    }
}
fn main() {
    let port: u16 = std::env::var("PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(8080);
    let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let state = Arc::new(State::new());
    let listener = TcpListener::bind((host.as_str(), port)).expect("bind");
    println!("Nueva Web (Rust) en http://{host}:{port}  (la página debe servirse por HTTP, no como file://, o PowVideo da 403)");
    println!("HDFull: {}", if state.username.is_empty() { "SIN configurar: pon HDFULL_USER/HDFULL_PASSWORD" } else { "configurado" });
    println!("frontend: {}", frontend_path().display());
    for conn in listener.incoming() {
        let stream = match conn {
            Ok(s) => s,
            Err(_) => continue,
        };
        let st = Arc::clone(&state);
        std::thread::spawn(move || {
            let mut stream = stream;
            let Some((method, target, body)) = read_request(&mut stream) else { return };
            let (status, ctype, payload) = match handle(&st, &method, &target, &body) {
                Ok(r) => r,
                Err(e) => (502, "application/json; charset=utf-8".to_string(), err_json(&e)),
            };
            let cache = if ctype.contains("application/json") { "Cache-Control: no-store\r\n" } else { "" };
            let resp = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n{}",
                status, reason(status), ctype, payload.len(), cache, payload
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        });
    }
}

// ---------------------------------------------------------------------------
// API para la GUI de la app de escritorio (sin capa HTTP)
// ---------------------------------------------------------------------------
#[derive(Clone, Default)]
pub(crate) struct Episode {
    pub(crate) episode: String,
    pub(crate) season: String,
    pub(crate) title_es: String,
    pub(crate) title_en: String,
    pub(crate) thumbnail: String,
    pub(crate) date_aired: String,
    pub(crate) languages: Vec<String>,
}

fn json_objects(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    let mut in_str = false;
    let mut esc = false;
    for (i, c) in raw.char_indices() {
        if in_str {
            if esc { esc = false; }
            else if c == '\\' { esc = true; }
            else if c == '"' { in_str = false; }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => {
                if depth == 0 { start = Some(i); }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    if let Some(s) = start {
                        out.push(raw[s..=i].to_string());
                    }
                    start = None;
                }
            }
            _ => {}
        }
    }
    out
}

pub(crate) fn parse_episodes(raw: &str) -> Vec<Episode> {
    let mut out = Vec::new();
    for obj in json_objects(raw) {
        let title_seg = obj.find("\"title\"").map(|p| &obj[p..]).unwrap_or("");
        let languages: Vec<String> = obj.find("\"languages\":[")
            .and_then(|p| obj[p..].find(']').map(|e| &obj[p..p + e]))
            .map(|seg| seg.split('"').enumerate().filter(|(i, _)| i % 2 == 1).map(|(_, s)| s.to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        out.push(Episode {
            episode: json_field(&obj, "episode"),
            season: json_field(&obj, "season"),
            title_es: json_field(title_seg, "es"),
            title_en: json_field(title_seg, "en"),
            thumbnail: json_field(&obj, "thumbnail"),
            date_aired: json_field(&obj, "date_aired"),
            languages,
        });
    }
    out
}

fn run_bundled_curl(
    bin: &std::path::Path,
    method: reqwest::Method,
    headers: &[(String, String)],
    fields: &[(String, String)],
    url: &str,
    jar: Option<&std::path::Path>,
) -> Result<Vec<u8>, String> {
    let mut a: Vec<String> = vec![
        "-sS".into(), "-L".into(), "--compressed".into(), "--http3".into(),
        "--max-time".into(), "40".into(), "-A".into(), UA.into(),
    ];
    if let Some(jar) = jar {
        a.push("-c".into());
        a.push(jar.to_string_lossy().into_owned());
        a.push("-b".into());
        a.push(jar.to_string_lossy().into_owned());
    }
    if method != reqwest::Method::GET {
        a.push("-X".into());
        a.push(method.as_str().to_string());
    }
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-type") && !fields.is_empty() {
            continue;
        }
        a.push("-H".into());
        a.push(format!("{k}: {v}"));
    }
    for (k, v) in fields {
        a.push("--data-urlencode".into());
        a.push(format!("{k}={v}"));
    }
    a.push(url.to_string());
    let mut cmd = std::process::Command::new(bin);
    cmd.args(&a);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: curl es de consola; sin esto, Windows abre una
        // ventana de consola visible en cada petición del proceso GUI.
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("curl falló: {e}"))?;
    if !out.status.success() {
        return Err(format!("curl falló: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}
fn http_bytes_with(client: &reqwest::blocking::Client, args: &[&str], jar: Option<&std::path::Path>) -> Result<Vec<u8>, String> {
    let mut method = reqwest::Method::GET;
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut url: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-X" => {
                if let Some(m) = args.get(i + 1) {
                    method = match *m {
                        "POST" => reqwest::Method::POST,
                        "HEAD" => reqwest::Method::HEAD,
                        _ => reqwest::Method::GET,
                    };
                }
                i += 2;
            }
            "-H" => {
                if let Some(h) = args.get(i + 1) {
                    if let Some((k, v)) = h.split_once(':') {
                        headers.push((k.trim().to_string(), v.trim().to_string()));
                    }
                }
                i += 2;
            }
            "--data-urlencode" => {
                if let Some(f) = args.get(i + 1) {
                    if let Some((k, v)) = f.split_once('=') {
                        fields.push((k.to_string(), v.to_string()));
                    }
                }
                i += 2;
            }
            "-A" | "--max-time" => {
                i += 2;
            }
            other if other.starts_with("http") => {
                url = Some(other.to_string());
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    let url = url.ok_or_else(|| "sin URL".to_string())?;
    if let Some(bin) = bundled_curl() {
        return run_bundled_curl(&bin, method, &headers, &fields, &url, jar);
    }
    let mut req = client.request(method, &url);
    for (k, v) in &headers {
        if k.eq_ignore_ascii_case("content-type") && !fields.is_empty() {
            continue;
        }
        req = req.header(k.as_str(), v.as_str());
    }
    if !fields.is_empty() {
        req = req.form(&fields);
    }
    let resp = req.send().map_err(|e| format!("petición falló: {e}"))?;
    Ok(resp.bytes().map_err(|e| e.to_string())?.to_vec())
}

fn curl_plain_bytes(args: &[&str]) -> Option<Vec<u8>> {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(UA)
            .timeout(std::time::Duration::from_secs(40))
            .build()
            .expect("reqwest client")
    });
    http_bytes_with(client, args, None).ok()
}

impl State {
    pub(crate) fn listing(&self, section: &str, page: i64) -> Result<(String, Vec<Item>, bool), String> {
        let allowed = ["peliculas", "peliculas-estreno", "peliculas-actualizadas", "series"];
        if !allowed.contains(&section) {
            return Err("Sección no válida".to_string());
        }
        let page = page.clamp(1, 500);
        let pathname = if page > 1 { format!("/{}/{}", section, page) } else { format!("/{}", section) };
        let html = self.fetch_page(&pathname)?;
        let title_raw = between_tags(&html, "<title>", "</title>");
        let mut title = decode_entities(&title_raw);
        if let Some(i) = title.to_lowercase().rfind(" - hdfull") {
            title.truncate(i);
            title = title.trim().to_string();
        }
        if title.is_empty() {
            title = section.to_string();
        }
        let items = parse_tiles(&html);
        let has_next = items.len() >= 40;
        Ok((title, items, has_next))
    }

    pub(crate) fn detail(&self, path: &str) -> Result<Detail, String> {
        if !valid_detail_path(path) {
            return Err("Ruta no válida".to_string());
        }
        let html = self.fetch_page(path)?;
        Ok(parse_detail(&html, path))
    }

    pub(crate) fn episodes(&self, show: &str, season: &str) -> Result<Vec<Episode>, String> {
        let out = self.post_form(
            "/a/episodes",
            &[("action", "season"), ("start", "0"), ("limit", "0"), ("show", show), ("season", season)],
            "/serie/",
        )?;
        Ok(parse_episodes(&out))
    }

    pub(crate) fn embed_duration(&self, embed_url: &str) -> Option<f64> {
        let (_status, _ctype, body) = direct_route(self, embed_url).ok()?;
        let d = json_field(&body, "duration");
        d.parse::<f64>().ok().filter(|v| *v > 0.0)
    }

    pub(crate) fn direct_media(&self, embed_url: &str) -> Result<Option<String>, String> {
        let (_status, _ctype, body) = direct_route(self, embed_url)?;
        let src = json_field(&body, "src");
        if src.is_empty() || src == "null" {
            Ok(None)
        } else {
            Ok(Some(src))
        }
    }

    pub(crate) fn report(&self, typ: &str, id: &str, problem: &str) -> Result<(), String> {
        let problem = problem.chars().take(500).collect::<String>();
        if typ == "episode" {
            self.post_form("/ajax/reportepisode.php", &[("episode", id), ("link", id), ("problem", &problem)], "/")?;
        } else {
            self.post_form("/ajax/reportmovie.php", &[("movie", id), ("link", id), ("problem", &problem)], "/")?;
        }
        Ok(())
    }

    pub(crate) fn set_credentials(&mut self, user: &str, pass: &str) -> Result<(), String> {
        // El State vive solo en el hilo worker de la GUI (acceso exclusivo).
        self.username = user.to_string();
        self.password = pass.to_string();
        self.set_logged_in(false);
        self.ensure_login(true)
    }

    pub(crate) fn fetch_bytes(&self, url: &str) -> Option<Vec<u8>> {
        curl_plain_bytes(&["-H", "Referer: https://hdfull.love/", url])
    }
}
