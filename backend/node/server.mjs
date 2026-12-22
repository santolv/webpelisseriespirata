// Servidor de la nueva web (sin dependencias).
//
// Sirve index.html por HTTP (imprescindible: PowVideo responde 403 Forbidden
// si el iframe no lleva Referer, y al abrir el HTML como file:// el navegador
// no envía Referer) y hace de proxy con HDFull (https://hdfull.love):
//
//   GET  /api/status      -> { loggedIn, configured }
//   GET  /api/search?q=   -> POST /buscar (con el token CSRF fresco de la home)
//                            devuelve las mismas secciones que la web original
//                            ("Resultados en películas/series para ...")
//   GET  /api/detail?path=/pelicula/... | /serie/...
//                         -> ficha completa: metadatos (año, IMDB, géneros,
//                            director, elenco), tráiler, enlaces decodificados
//                            de la variable `ad` (todos los proveedores:
//                            streaming con embed y descargas), temporadas,
//                            idioma/cantidad, recomendaciones, anterior/siguiente
//   GET  /api/episodes?show=23&season=17&action=season|latest
//                         -> POST /a/episodes
//   POST /api/report      -> {type:'movie'|'episode', id, problem}
//                         -> /ajax/reportmovie.php | reportepisode.php
//
// Por qué curl y no fetch: HDFull responde vacío a /a/episodes y 403 CSRF a
// /buscar cuando la petición no parece de navegador (huella TLS/HTTP). Con
// curl.exe el mismo flujo funciona igual que en Chrome.
//
// Credenciales SOLO por variables de entorno (nunca en el código):
//   $env:HDFULL_USER = "..."
//   $env:HDFULL_PASSWORD = "..."
//   node server.mjs            (PORT/HOST opcionales; defecto 8080 / 127.0.0.1)

import http from 'node:http';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const BASE = 'https://hdfull.love';
const CDN = 'https://hdfullcdn.cc';
const HERE = path.dirname(fileURLToPath(import.meta.url));
// frontend/ está en la raíz del repo: backend/node/../../frontend/index.html
// (fallback a ./index.html por compatibilidad si se copia el servidor suelto).
const FRONTEND_FILE =
  [path.join(HERE, '..', '..', 'frontend', 'index.html'), path.join(HERE, 'index.html')].find((p) =>
    fs.existsSync(p),
  ) || path.join(HERE, '..', '..', 'frontend', 'index.html');
// Carga .env (raíz del repo) sin pisar variables ya definidas en el entorno.
for (const p of [path.join(HERE, '..', '..', '.env'), path.join(process.cwd(), '.env')]) {
  try {
    for (const line of fs.readFileSync(p, 'utf8').split(/\r?\n/)) {
      const m = line.match(/^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=(.*)$/);
      if (m && process.env[m[1]] === undefined) {
        let v = m[2].trim();
        if ((v.startsWith('"') && v.endsWith('"')) || (v.startsWith("'") && v.endsWith("'"))) v = v.slice(1, -1);
        process.env[m[1]] = v;
      }
    }
    break;
  } catch {}
}
const PORT = Number(process.env.PORT || 8080);
const HOST = process.env.HOST || '127.0.0.1';
const USERNAME = process.env.HDFULL_USER || '';
const PASSWORD = process.env.HDFULL_PASSWORD || process.env.HDFULL_PASS || '';
const UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36';
// curl bundled (backend/tools, con HTTP/3): la ruta TCP/TLS a HDFull puede
// ser reseteada (curl 35); QUIC/UDP (HTTP/3) la salta. Fallback: curl del sistema.
const BUNDLED_CURL = path.join(HERE, '..', 'tools', 'curl.exe');
const USE_BUNDLED_CURL = process.platform === 'win32' && fs.existsSync(BUNDLED_CURL);
const CURL_BIN = USE_BUNDLED_CURL ? BUNDLED_CURL : process.platform === 'win32' ? 'curl.exe' : 'curl';
const CURL_HTTP_ARGS = USE_BUNDLED_CURL ? ['--http3'] : ['--http1.1'];
const JAR_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'nueva-web-'));
const JAR = path.join(JAR_DIR, 'cookies.txt');

let loggedIn = false;
let loginPromise = null;

// ---------------------------------------------------------------------------
// curl con jar de cookies compartido (una sola sesión para el proxy)
// ---------------------------------------------------------------------------
function decodeHtmlBytes(buf) {
  // HDFull puede servir ISO-8859-1: si no es UTF-8 válido, windows-1252
  // en vez de perder caracteres (□).
  try { return new TextDecoder('utf-8', { fatal: true }).decode(buf); }
  catch { return new TextDecoder('windows-1252').decode(buf); }
}
function curl(args) {
  const res = spawnSync(CURL_BIN, ['-sS', '-L', '--compressed', ...CURL_HTTP_ARGS, '--max-time', '40', '-A', UA, '-c', JAR, '-b', JAR, ...args], { maxBuffer: 12 * 1024 * 1024, windowsHide: true });
  if (res.status !== 0) throw new Error('curl falló: ' + (res.stderr?.toString('utf8') || res.status));
  return decodeHtmlBytes(res.stdout);
}
function curlBuffer(args) {
  const res = spawnSync(CURL_BIN, ['-sS', '-L', '--compressed', ...CURL_HTTP_ARGS, '--max-time', '40', '-A', UA, ...args], { maxBuffer: 8 * 1024 * 1024, windowsHide: true });
  if (res.status !== 0) throw new Error('curl falló: ' + (res.stderr?.toString('utf8') || res.status));
  return res.stdout;
}

function ensureLogin(force = false) {
  if (loggedIn && !force) return Promise.resolve();
  if (loginPromise && !force) return loginPromise;
  loginPromise = (async () => {
    if (!USERNAME || !PASSWORD) throw new Error('Configura HDFULL_USER y HDFULL_PASSWORD');
    curl([BASE + '/login']);
    const out = curl([
      '-X', 'POST', BASE + '/a/login',
      '-H', 'Content-Type: application/x-www-form-urlencoded; charset=UTF-8',
      '-H', 'X-Requested-With: XMLHttpRequest',
      '-H', 'Origin: ' + BASE,
      '-H', 'Referer: ' + BASE + '/login',
      '--data-urlencode', 'username=' + USERNAME,
      '--data-urlencode', 'password=' + PASSWORD,
    ]);
    if (!out.includes('"status":"OK"')) throw new Error('Login rechazado: ' + out.slice(0, 120));
    loggedIn = true;
  })().finally(() => { loginPromise = null; });
  return loginPromise;
}

async function fetchPage(pathname) {
  await ensureLogin();
  return curl([BASE + pathname]);
}

async function postForm(pathname, fields, refererPath = '/') {
  await ensureLogin();
  const args = [
    '-X', 'POST', BASE + pathname,
    '-H', 'Content-Type: application/x-www-form-urlencoded; charset=UTF-8',
    '-H', 'X-Requested-With: XMLHttpRequest',
    '-H', 'Accept: application/json, text/javascript, */*; q=0.01',
    '-H', 'Origin: ' + BASE,
    '-H', 'Referer: ' + BASE + refererPath,
  ];
  for (const [k, v] of Object.entries(fields)) args.push('--data-urlencode', k + '=' + v);
  return curl(args);
}

async function doSearch(query) {
  const home = await fetchPage('/');
  const csrf = freshCsrf(home);
  if (!csrf) throw new Error('No se encontró el token CSRF en la home');
  const attempt = (token) => curl([
    '-X', 'POST', BASE + '/buscar',
    '-H', 'Content-Type: application/x-www-form-urlencoded',
    '-H', 'Origin: ' + BASE,
    '-H', 'Referer: ' + BASE + '/',
    '--data-urlencode', '__csrf_magic=' + token,
    '--data-urlencode', 'menu=search',
    '--data-urlencode', 'query=' + query,
  ]);
  let html = attempt(csrf);
  if (html.includes('CSRF check failed')) {
    loggedIn = false;
    await ensureLogin(true);
    html = attempt(freshCsrf(await fetchPage('/')));
  }
  return html;
}

// ---------------------------------------------------------------------------
// Parseo HTML (sin dependencias)
// ---------------------------------------------------------------------------
const NAMED_ENTITIES = {
  nbsp: ' ', amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", iexcl: '¡', iquest: '¿',
  aacute: 'á', eacute: 'é', iacute: 'í', oacute: 'ó', uacute: 'ú',
  Aacute: 'Á', Eacute: 'É', Iacute: 'Í', Oacute: 'Ó', Uacute: 'Ú',
  ntilde: 'ñ', Ntilde: 'Ñ', hellip: '…', mdash: '—', ndash: '–', laquo: '«', raquo: '»',
};
function decodeEntities(s) {
  return String(s || '')
    .replace(/&#x([0-9a-fA-F]+);/g, (_, h) => String.fromCodePoint(parseInt(h, 16)))
    .replace(/&#(\d+);/g, (_, n) => String.fromCodePoint(Number(n)))
    .replace(/&([a-zA-Z]+);/g, (m0, name) => (NAMED_ENTITIES[name] || ' '))
    .replace(/\s+/g, ' ').trim();
}
function stripTags(s) {
  return decodeEntities(String(s || '').replace(/<[^>]+>/g, ' '));
}
function og(html, prop) {
  const m = html.match(new RegExp('<meta[^>]+property=["\']' + prop + '["\'][^>]+content=["\']([^"\']*)["\']', 'i'));
  return m ? decodeEntities(m[1]) : '';
}
function kindOf(p) {
  if (p.startsWith('/pelicula/')) return 'movie';
  if (/\/episodio-\d+$/.test(p)) return 'episode';
  return 'serie';
}
function freshCsrf(html) {
  const form = html.match(/<form[^>]*action=["']\/buscar["'][\s\S]*?<\/form>/i)?.[0] || html;
  return (form.match(/name=["']__csrf_magic["'][^>]*value=["']([^"']*)["']/i) || [])[1] || '';
}

// --- Resultados de /buscar: mismas secciones y datos que pinta la original ---
// Bloque por ítem: poster + rating-pod (banderas spa/lat/sub/eng + nota) + título.
const FLAG_BY_FILE = { 'spa.png': 'ESP', 'lat.png': 'LAT', 'sub.png': 'ESPSUB', 'eng.png': 'ENG', 'engsub.png': 'ENGSUB' };

function parseSearchPage(html, query) {
  const text = decodeEntities(html.replace(/<[^>]+>/g, ' '));
  const sections = [];
  const headings = [
    { kind: 'movie', mark: 'Resultados en películas' },
    { kind: 'serie', mark: 'Resultados en series' },
  ];
  const positions = headings
    .map((h) => ({ ...h, idx: text.indexOf(h.mark) }))
    .filter((h) => h.idx >= 0)
    .sort((a, b) => a.idx - b.idx);

  // Posiciones en el HTML crudo: buscamos los <h3 class="section-title"> equivalentes
  const h3s = [...html.matchAll(/<h3 class="section-title">([\s\S]*?)<\/h3>/gi)]
    .map((m) => ({ text: stripTags(m[1]), idx: m.index }))
    .filter((h) => /Resultados en/i.test(h.text));

  const slices = [];
  if (h3s.length >= 1) {
    h3s.forEach((h, i) => {
      const end = i + 1 < h3s.length ? h3s[i + 1].idx : html.length;
      const kind = /series/i.test(h.text) && !/películ/i.test(h.text) ? 'serie' : 'movie';
      slices.push({ kind, heading: h.text, html: html.slice(h.idx, end) });
    });
  } else if (positions.length) {
    slices.push({ kind: positions[0].kind, heading: positions[0].mark + ' para: "' + query + '"', html });
  }

  const allItems = [];
  for (const slice of slices) {
    const items = [];
    const seen = new Set();
    const blocks = slice.html.match(/<div class="span-6\s+inner-6\s+tt\s+view">[\s\S]*?(?=<div class="span-6\s+inner-6\s+tt\s+view">|$)/g) || [];
    for (const block of blocks) {
      const href = (block.match(/<a href=["'](\/(?:pelicula|serie)\/[^"']+)["']/i) || [])[1] || '';
      if (!href || seen.has(href)) continue;
      seen.add(href);
      const imgTag = block.match(/<img class="img-preview[^>]*>/i)?.[0] || '';
      const poster = (imgTag.match(/src=["']([^"']+)["']/i) || [])[1] || '';
      const alt = decodeEntities((imgTag.match(/alt=["']([^"']*)["']/i) || [])[1] || '');
      const titleFull = decodeEntities((block.match(/<a class="link"[^>]*title=["']([^"']*)["']/i) || [])[1] || alt);
      const ratingM = block.match(/<div class="rating">\s*(\d+)<b class="dec">(\d+)<\/b>\s*<\/div>/i);
      const rating = ratingM ? ratingM[1] + '.' + ratingM[2] : null;
      const languages = [];
      for (const fm of block.matchAll(/<img src="[^"]*\/images\/(spa|lat|sub|eng|engsub)\.png"/gi)) {
        const lang = FLAG_BY_FILE[fm[1].toLowerCase() + '.png'];
        if (lang && !languages.includes(lang)) languages.push(lang);
      }
      const seenId = (block.match(/data-seen="(\d+)"/) || [])[1] || null;
      const item = { path: href, title: titleFull || alt, poster: poster.startsWith('/') ? BASE + poster : poster, kind: kindOf(href), rating, languages, seenId };
      items.push(item);
      allItems.push(item);
    }
    if (items.length) sections.push({ kind: slice.kind, heading: slice.heading, items });
  }

  // Fallback simple si la página no trae los bloques conocidos
  if (!allItems.length) {
    const seen = new Set();
    for (const m of html.matchAll(/<a[^>]+href=["'](\/(?:pelicula|serie)\/[^"']+)["'][^>]*>([\s\S]*?)<\/a>/gi)) {
      if (seen.has(m[1])) continue;
      const img = (m[2].match(/<img[^>]+src=["']([^"']+)["']/i) || [])[1] || '';
      const alt = decodeEntities((m[2].match(/alt=["']([^"']*)["']/i) || [])[1] || '');
      if (!img && !alt) continue;
      seen.add(m[1]);
      allItems.push({ path: m[1], title: alt || m[1], poster: img, kind: kindOf(m[1]), rating: null, languages: [] });
    }
    if (allItems.length) sections.push({ kind: 'all', heading: 'Resultados para: "' + query + '"', items: allItems });
  }

  return { query, sections, items: allItems };
}

// Búsqueda con variantes: con guion ("spider-man") HDFull normaliza pegando las
// palabras ("spiderman") y solo casa títulos con esa palabra junta, devolviendo
// casi nada. La variante con espacio ("spider man") devuelve la saga completa.
// Se buscan ambas y se fusionan sin duplicados (primero la variante con espacio).
async function doSearchMerged(query) {
  const spaced = query.replace(/-/g, ' ').replace(/\s+/g, ' ').trim();
  if (!spaced || spaced === query) {
    return parseSearchPage(await doSearch(query), query);
  }
  let merged = null;
  for (const variant of [spaced, query]) {
    const parsed = parseSearchPage(await doSearch(variant), variant);
    if (!merged) { merged = parsed; continue; }
    const byKind = new Map(merged.sections.map((s) => [s.kind, s]));
    for (const sec of parsed.sections) {
      const existing = byKind.get(sec.kind);
      if (!existing) { merged.sections.push(sec); byKind.set(sec.kind, sec); continue; }
      const seen = new Set(existing.items.map((i) => i.path));
      for (const it of sec.items) {
        if (!seen.has(it.path)) { existing.items.push(it); seen.add(it.path); }
      }
    }
    const seenAll = new Set(merged.items.map((i) => i.path));
    for (const it of parsed.items) {
      if (!seenAll.has(it.path)) { merged.items.push(it); seenAll.add(it.path); }
    }
  }
  merged.query = query;
  for (const sec of merged.sections) {
    if (sec.kind === 'serie') sec.heading = `Resultados en series para: "${query}"`;
    else if (sec.kind === 'movie') sec.heading = `Resultados en películas para: "${query}"`;
  }
  return merged;
}

// --- Listados de sección (/peliculas, /series...): mismos bloques "tt view" ---
function parseTiles(html) {
  const items = [];
  const seen = new Set();
  const blocks = html.match(/<div class="span-6\s+inner-6\s+tt\s+view">[\s\S]*?(?=<div class="span-6\s+inner-6\s+tt\s+view">|$)/g) || [];
  for (const block of blocks) {
    const href = (block.match(/<a href=["'](\/(?:pelicula|serie)\/[^"']+)["']/i) || [])[1] || '';
    if (!href || seen.has(href)) continue;
    seen.add(href);
    const imgTag = block.match(/<img class="img-preview[^>]*>/i)?.[0] || '';
    let poster = (imgTag.match(/src=["']([^"']+)["']/i) || [])[1] || '';
    if (poster.startsWith('/')) poster = BASE + poster;
    const alt = decodeEntities((imgTag.match(/alt=["']([^"']*)["']/i) || [])[1] || '');
    const titleFull = decodeEntities((block.match(/<a class="link"[^>]*title=["']([^"']*)["']/i) || [])[1] || alt);
    const ratingM = block.match(/<div class="rating">\s*(\d+)<b class="dec">(\d+)<\/b>\s*<\/div>/i);
    const languages = [];
    for (const fm of block.matchAll(/<img src="[^"]*\/images\/(spa|lat|sub|eng|engsub)\.png"/gi)) {
      const lang = FLAG_BY_FILE[fm[1].toLowerCase() + '.png'];
      if (lang && !languages.includes(lang)) languages.push(lang);
    }
    items.push({
      path: href,
      title: titleFull || alt || href,
      poster,
      kind: kindOf(href),
      rating: ratingM ? ratingM[1] + '.' + ratingM[2] : null,
      languages,
    });
  }
  return items;
}

// --- Ficha (película / serie / episodio) ---
function obfs(str, key, n = 126) {
  if (!(typeof key === 'number' && key % 1 === 0)) return str;
  const chars = str.split('');
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i].charCodeAt(0);
    if (c <= n) chars[i] = String.fromCharCode((c + key) % n);
  }
  return chars.join('');
}
function decodeAd(ad) {
  return JSON.parse(obfs(Buffer.from(ad, 'base64').toString('binary'), 126 - 14));
}

const LANG_LABELS = { ALL: 'Todos', ENG: 'Audio Original', ENGSUB: 'Subtítulo Ingles', LAT: 'Audio Latino', ESP: 'Audio Español', ESPSUB: 'Subtítulo Español' };
const LANG_FLAGS = {
  ENG: CDN + '/templates/hdfull/images/eng.png',
  ENGSUB: CDN + '/templates/hdfull/images/engsub.png',
  LAT: CDN + '/templates/hdfull/images/lat.png',
  ESP: CDN + '/templates/hdfull/images/spa.png',
  ESPSUB: CDN + '/templates/hdfull/images/sub.png',
};
const QUALITY_LABELS = { hd1080: 'HD1080', hd720: 'HD720', hdtv: 'HDTV', rhdtv: 'HDRip', dvdrip: 'DVDRip', dvdscr: 'DVD/BR Screener', ts: 'TS', cam: 'Cam' };

// Proveedores según providers.js de HDFull. t: 's' = streaming (con embed),
// 'd' = descarga (sin embed, solo enlace externo). Altura del embed igual que
// la original: 560 si el dominio casa con streamplay|powvideo, si no 360.
const PROVIDERS = {
  1: { type: 's', name: 'powvideo.org', domain: 'https://powvideo.org', embed: (c) => `https://powvideo.org/embed-${c}-920x560.html`, watch: (c) => 'https://powvideo.org/' + c },
  2: { type: 's', name: 'streamplay.to', domain: 'https://streamplay.to', embed: (c) => `https://streamplay.to/embed-${c}-920x560.html`, watch: (c) => 'https://streamplay.to/' + c },
  4: { type: 's', name: 'upstream.to', domain: 'https://upstream.to', embed: (c) => `https://upstream.to/embed-${c}-920x560.html`, watch: (c) => 'https://upstream.to/' + c },
  5: { type: 's', name: 'cloudvideo.tv', domain: 'https://cloudvideo.tv', embed: (c) => `https://cloudvideo.tv/embed-${c}-920x560.html`, watch: (c) => 'https://cloudvideo.tv/' + c },
  6: { type: 's', name: 'streamtape.com', domain: 'https://streamtape.com', embed: (c) => 'https://streamtape.com/e/' + c, watch: (c) => 'https://streamtape.com/v/' + c },
  8: { type: 'd', name: 'filefactory.com', domain: 'https://www.filefactory.com', embed: null, watch: (c) => 'https://www.filefactory.com/file/' + c },
  10: { type: 'd', name: 'rapidgator.net', domain: 'https://rapidgator.net', embed: null, watch: (c) => 'https://rapidgator.net/file/' + c },
  12: { type: 's', name: 'gamovideo.com', domain: 'https://gamovideo.com', embed: (c) => `https://gamovideo.com/embed-${c}-920x560.html`, watch: (c) => 'https://gamovideo.com/' + c },
  15: { type: 's', name: 'mixdrop.bz', domain: 'https://mixdrop.bz', embed: (c) => 'https://mixdrop.bz/e/' + c, watch: (c) => 'https://mixdrop.bz/f/' + c },
  22: { type: 'd', name: 'mexa.sh', domain: 'https://mexa.sh', embed: null, watch: (c) => 'https://mexa.sh/' + c },
  23: { type: 'd', name: '1fichier.com', domain: 'https://1fichier.com', embed: null, watch: (c) => 'https://1fichier.com/?' + c },
  24: { type: 'd', name: 'katfile.co', domain: 'https://katfile.co', embed: null, watch: (c) => 'https://katfile.co/' + c },
  27: { type: 'd', name: 'nitroflare.com', domain: 'http://nitroflare.com', embed: null, watch: (c) => 'http://nitroflare.com/view/' + c },
  31: { type: 's', name: 'vidoza.net', domain: 'https://vidoza.net', embed: (c) => `https://vidoza.net/embed-${c}-920x560.html`, watch: (c) => 'https://vidoza.net/' + c },
  35: { type: 'd', name: 'uptobox.com', domain: 'https://uptobox.com', embed: null, watch: (c) => 'https://uptobox.com/' + c },
  38: { type: 'd', name: 'clicknupload.cc', domain: 'https://clicknupload.cc', embed: null, watch: (c) => 'https://clicknupload.cc/' + c },
  40: { type: 's', name: 'vidmoly.me', domain: 'https://vidmoly.me', embed: (c) => `https://vidmoly.biz/embed-${c}-920x560.html`, watch: (c) => 'https://vidmoly.me/w/' + c },
  45: { type: 's', name: 'waaw.tv', domain: 'https://waaw.tv', embed: (c) => 'https://hqq.tv/player/embed_player.php?vid=' + c + '&autoplay=no', watch: (c) => 'https://waaw.tv/f/' + c },
};

function parseDetail(html, pathname) {
  const kind = kindOf(pathname);
  const ad = (html.match(/var ad\s*=\s*'([^']+)'/) || [])[1] || '';
  let rawLinks = [];
  try { rawLinks = ad ? decodeAd(ad) : []; } catch { rawLinks = []; }

  const typeParam = kind === 'episode' ? 'episode' : 'movie';
  // PowVideo (1) y Streamplay (2) son clon del mismo sistema: su embed pide
  // resolver un reCAPTCHA de Google antes de servir el vídeo (token verificado
  // en su servidor; con token falso responden "Retry later"). El resto de
  // proveedores de streaming reproducen directo al pulsar play.
  const CAPTCHA_PROVIDERS = new Set(['1', '2']);
  const links = rawLinks.map((l) => {
    const prov = PROVIDERS[l.provider];
    const height = prov && /streamplay|powvideo/.test(prov.domain) ? 560 : 360;
    return {
      id: l.id,
      provider: l.provider,
      requiresCaptcha: CAPTCHA_PROVIDERS.has(String(l.provider)),
      providerName: prov ? prov.name : '#' + l.provider,
      type: prov ? prov.type : 's',
      code: l.code,
      lang: l.lang,
      langLabel: LANG_LABELS[l.lang] || l.lang,
      flag: LANG_FLAGS[l.lang] || null,
      quality: l.quality,
      qualityLabel: QUALITY_LABELS[l.quality] || l.quality,
      embedUrl: prov && prov.embed ? prov.embed(l.code) : null,
      watchUrl: prov ? prov.watch(l.code) : null,
      extUrl: BASE + '/ext/' + Buffer.from(typeParam + '|' + l.id).toString('base64'),
      width: prov && /streamplay|powvideo/.test(prov.domain) ? 920 : 920,
      height,
    };
  });

  const counts = { s: { ALL: 0 }, d: { ALL: 0 } };
  for (const l of links) {
    if (!counts[l.type]) counts[l.type] = { ALL: 0 };
    counts[l.type][l.lang] = (counts[l.type][l.lang] || 0) + 1;
    counts[l.type].ALL++;
  }

  // Resumen (show-details)
  const summaryTitle = stripTags((html.match(/<div id="summary-title"[^>]*>([\s\S]*?)<\/div>/) || [])[1] || '');
  const subtitle = stripTags((html.match(/<span class="subtitle">([\s\S]*?)<\/span>/) || [])[1] || '');
  const year = Number((html.match(/\/buscar\/year\/(\d{4})/) || [])[1] || 0) || null;
  const imdbId = (html.match(/imdb\.com\/title\/(tt\d+)/) || html.match(/imdb\.com\/title\/(tt\d+)/) || [])[1] || (html.match(/href="https:\/\/imdb\.com\/title\/(tt\d+)"/i) || [])[1] || null;
  const imdbRating = Number((html.match(/itemprop="ratingValue" content="([^"]+)"/) || [])[1] || 0) || null;
  const genres = [...html.matchAll(/itemprop="genre"[^>]*>([^<]+)</g)].map((m) => stripTags(m[1])).filter(Boolean);
  const directors = [...html.matchAll(/itemprop="director"[\s\S]*?<span itemprop="name">\s*([^<]+?)\s*<\/span>/g)].map((m) => stripTags(m[1]));
  const actors = [...html.matchAll(/itemprop="actor"[\s\S]*?<span itemprop="name">\s*([^<]+?)\s*<\/span>/g)].map((m) => stripTags(m[1])).slice(0, 12);
  const statusText = stripTags((html.match(/Estado:\s*<\/span>\s*<a[^>]*>([^<]+)</) || [])[1] || '');

  const trailer = (html.match(/var trailer\s*=\s*'([^']+)'/) || [])[1] || '';
  const trailerEmbed = trailer
    ? trailer.replace(/watch\?v=([A-Za-z0-9_-]{11})/, 'embed/$1?rel=0&autohide=1').replace(/http:\/\//, 'https://')
    : null;

  const mid = (html.match(/var mid\s*=\s*'([^']+)'/) || [])[1] || null;
  const eid = (html.match(/var eid\s*=\s*'([^']+)'/) || [])[1] || null;
  const perma = (html.match(/var perma\s*=\s*'([^']+)'/) || [])[1] || null;
  const sid = (html.match(/var sid\s*=\s*'(\d+)'/) || [])[1] || null;
  const submitId = (html.match(/id="submitForm"[\s\S]*?name="id" value="(\d+)"/) || [])[1] || null;
  const submitSeason = (html.match(/id="submitForm"[\s\S]*?name="season" value="(\d+)"/) || [])[1] || null;
  const submitEpisode = (html.match(/id="submitForm"[\s\S]*?name="episode" value="(\d+)"/) || [])[1] || null;

  // Anterior / siguiente (episodios)
  let prevEpisode = null, nextEpisode = null;
  for (const m of html.matchAll(/<a href="(\/serie\/[^"]+\/episodio-\d+)"[^>]*>([\s\S]*?)<\/a>/g)) {
    const label = stripTags(m[2]);
    if (/previo|«/i.test(label)) prevEpisode = m[1];
    if (/siguiente|»/i.test(label)) nextEpisode = m[1];
  }

  // Temporadas (página de serie): season-list
  const seasons = [];
  {
    const seen = new Set();
    for (const m of html.matchAll(/<a href=['"](\/serie\/[^'"]+\/temporada-(\d+))['"][^>]*>([^<]*)</g)) {
      if (seen.has(m[1])) continue;
      seen.add(m[1]);
      seasons.push({ season: Number(m[2]), label: stripTags(m[3]) || String(m[2]), path: m[1] });
    }
    seasons.sort((a, b) => a.season - b.season);
  }

  // Recomendaciones
  const recommendations = [];
  {
    const recStart = html.indexOf('recommendations-bar');
    const recHtml = recStart >= 0 ? html.slice(recStart, recStart + 8000) : '';
    const seen = new Set();
    for (const m of recHtml.matchAll(/<a href="(\/(?:pelicula|serie)\/[^"]+)"[^>]*>([\s\S]*?)<\/a>/g)) {
      if (seen.has(m[1]) || m[1] === pathname) continue;
      seen.add(m[1]);
      const img = (m[2].match(/<img[^>]+(?:original-title|alt|title)=["']([^"']*)["'][^>]*(?:src)=["']([^"']+)["']|<img[^>]+src=["']([^"']+)["'][^>]*(?:original-title|alt|title)=["']([^"']*)["']/i) || []);
      const title = decodeEntities(img[1] || img[4] || '');
      const poster = img[2] || img[3] || '';
      recommendations.push({ path: m[1], title, poster, kind: kindOf(m[1]) });
    }
  }

  return {
    path: pathname,
    kind,
    title: summaryTitle || og(html, 'og:title'),
    subtitle: subtitle || null,
    poster: og(html, 'og:image'),
    description: og(html, 'og:description'),
    year,
    imdbId,
    imdbRating,
    genres,
    directors,
    actors,
    status: statusText || null,
    episodeNumber: (html.match(/itemprop="episodeNumber" content="(\d+)"/) || [])[1] || submitEpisode,
    seasonNumber: submitSeason,
    datePublished: (html.match(/itemprop="datePublished" content="([^"]+)"/) || [])[1] || null,
    prevEpisode,
    nextEpisode,
    trailer: trailer || null,
    trailerEmbed,
    ids: { mid, eid, perma, showId: sid || submitId, submitId },
    seasons,
    links,
    counts,
    recommendations,
  };
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------
function sendJson(res, obj, status = 200) {
  res.writeHead(status, { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store' });
  res.end(JSON.stringify(obj));
}

function readJsonBody(req) {
  return new Promise((resolve) => {
    let data = '';
    req.on('data', (c) => { data += c; if (data.length > 100000) req.destroy(); });
    req.on('end', () => { try { resolve(JSON.parse(data || '{}')); } catch { resolve({}); } });
    req.on('error', () => resolve({}));
  });
}

function scanMediaText(text) {
  const clean = String(text || '')
    .replace(/&amp;/g, '&')
    .replace(/(["'(=])\/\//g, '$1https://');
  const m3u8 = (clean.match(/https?:\/\/[^\s"'<>\\]+\.m3u8(?:\?[^\s"'<>\\]*)?/i) || [])[0] || null;
  const mp4 = (clean.match(/https?:\/\/[^\s"'<>\\]+\.mp4(?:\?[^\s"'<>\\]*)?/i) || [])[0] || null;
  return { m3u8, mp4 };
}
function parseJsString(s, start) {
  const q = s[start];
  if (q !== "'" && q !== '"') return null;
  let out = '';
  let i = start + 1;
  while (i < s.length) {
    const c = s[i];
    if (c === '\\') {
      const n = s[i + 1];
      if (n === undefined) return null;
      if (n === 'n') { out += '\n'; i += 2; }
      else if (n === 'r') { out += '\r'; i += 2; }
      else if (n === 't') { out += '\t'; i += 2; }
      else if (n === 'b') { out += '\b'; i += 2; }
      else if (n === 'f') { out += '\f'; i += 2; }
      else if (n === 'v') { out += '\v'; i += 2; }
      else if (n === 'x') { out += String.fromCharCode(parseInt(s.slice(i + 2, i + 4), 16) || 0); i += 4; }
      else if (n === 'u') { out += String.fromCharCode(parseInt(s.slice(i + 2, i + 6), 16) || 0); i += 6; }
      else if (n === '\n') { i += 2; }
      else { out += n; i += 2; }
    } else if (c === q) {
      return [out, i + 1];
    } else { out += c; i++; }
  }
  return null;
}
function packToken(n, radix) {
  if (n === 0) return '0';
  let out = '';
  while (n > 0) {
    const d = n % radix;
    out = (d < 10 ? String(d) : d <= 35 ? String.fromCharCode(97 + d - 10) : String.fromCharCode(d + 29)) + out;
    n = Math.floor(n / radix);
  }
  return out;
}
function unpackPackers(html) {
  const out = [];
  let idx = 0;
  while (true) {
    const i = html.indexOf('eval(function(p,a,c,k,e,d)', idx);
    if (i < 0) break;
    idx = i + 14;
    const call = html.indexOf('}(', i);
    if (call < 0) continue;
    let pos = call + 2;
    while (pos < html.length && (html[pos] === ' ' || html[pos] === '\t')) pos++;
    const p1 = parseJsString(html, pos);
    if (!p1) continue;
    let payload = p1[0];
    pos = p1[1];
    const ints = [];
    for (let k = 0; k < 2; k++) {
      while (pos < html.length && (html[pos] === ' ' || html[pos] === ',')) pos++;
      const st = pos;
      while (pos < html.length && html[pos] >= '0' && html[pos] <= '9') pos++;
      ints.push(parseInt(html.slice(st, pos), 10));
    }
    while (pos < html.length && (html[pos] === ' ' || html[pos] === ',')) pos++;
    const p2 = parseJsString(html, pos);
    if (!p2 || !ints[0] || !ints[1]) continue;
    const dict = p2[0].split('|');
    for (let c = ints[1] - 1; c >= 0; c--) {
      const v = dict[c] || '';
      if (v) payload = payload.replace(new RegExp('\\b' + packToken(c, ints[0]).replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '\\b', 'g'), () => v);
    }
    out.push(payload);
  }
  return out;
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url, 'http://localhost');
    const pathname = url.pathname;

    if (pathname === '/' || pathname === '/index.html') {
      const html = fs.readFileSync(FRONTEND_FILE, 'utf8');
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
      res.end(html);
      return;
    }

    if (pathname === '/api/status') {
      sendJson(res, { loggedIn, configured: !!(USERNAME && PASSWORD) });
      return;
    }

    if (pathname === '/api/search') {
      const q = (url.searchParams.get('q') || '').trim();
      if (q.length < 2) { sendJson(res, { error: 'Escribe al menos 2 caracteres' }, 400); return; }
      sendJson(res, await doSearchMerged(q));
      return;
    }

    if (pathname === '/api/listing') {
      const section = url.searchParams.get('section') || '';
      const page = Math.min(500, Math.max(1, Number(url.searchParams.get('page') || 1) || 1));
      const ALLOWED = { peliculas: 'Todas las Películas Online', 'peliculas-estreno': 'Películas Estreno', 'peliculas-actualizadas': 'Películas Actualizadas', series: 'Ver Series Online' };
      if (!ALLOWED[section]) { sendJson(res, { error: 'Sección no válida' }, 400); return; }
      const pathname2 = page > 1 ? '/' + section + '/' + page : '/' + section;
      const html = await fetchPage(pathname2);
      const title = decodeEntities((html.match(/<title>(.*?)<\/title>/s) || [])[1] || ALLOWED[section]).replace(/\s*-\s*HDFull\s*$/i, '').trim();
      const items = parseTiles(html);
      sendJson(res, { section, page, title, items, hasNext: items.length >= 40 });
      return;
    }

    if (pathname === '/api/detail') {
      const p = url.searchParams.get('path') || '';
      if (!/^\/(pelicula|serie)\/[\w\-\/%]+$/.test(p) || p.includes('..')) {
        sendJson(res, { error: 'Ruta no válida' }, 400);
        return;
      }
      const html = await fetchPage(p);
      sendJson(res, parseDetail(html, p));
      return;
    }

    if (pathname === '/api/episodes') {
      const show = url.searchParams.get('show') || '';
      const season = url.searchParams.get('season') || '';
      const action = url.searchParams.get('action') || 'season';
      if (!/^\d+$/.test(show) || (action === 'season' && !/^\d+$/.test(season))) {
        sendJson(res, { error: 'show (y season en action=season) deben ser números' }, 400);
        return;
      }
      const fields = { action, start: '0', limit: url.searchParams.get('limit') || '0', show };
      if (action === 'season') fields.season = season;
      if (url.searchParams.get('elang')) fields.elang = url.searchParams.get('elang');
      if (action === 'latest' && !fields.elang) fields.elang = 'ALL';
      const out = await postForm('/a/episodes', fields, '/serie/');
      let episodes = [];
      try { episodes = JSON.parse(out); } catch { episodes = []; }
      sendJson(res, { episodes });
      return;
    }

    if (pathname === '/api/poster') {
      // Proxy de miniaturas del CDN a través del propio servidor: el navegador
      // las carga desde el mismo origen (sin hotlink ni bloqueos de terceros).
      const posterUrl = url.searchParams.get('url') || '';
      let parsedPoster;
      try { parsedPoster = new URL(posterUrl); } catch { sendJson(res, { error: 'URL no válida' }, 400); return; }
      if (parsedPoster.hostname !== 'hdfullcdn.cc') { sendJson(res, { error: 'Proveedor de imagen no permitido' }, 400); return; }
      try {
        const buf = curlBuffer(['-H', 'Referer: https://hdfull.love/', posterUrl]);
        const ctype = posterUrl.includes('.png') ? 'image/png' : posterUrl.includes('.webp') ? 'image/webp' : posterUrl.includes('.gif') ? 'image/gif' : 'image/jpeg';
        res.writeHead(200, { 'Content-Type': ctype, 'Content-Length': buf.length, 'Cache-Control': 'public, max-age=86400' });
        res.end(buf);
      } catch (e) {
        sendJson(res, { error: String(e.message || e) }, 502);
      }
      return;
    }

    if (pathname === '/api/direct') {
      // Reproductor directo: se pide la página del embed (con Referer de
      // HDFull, como hace el navegador en la web original) y se extrae el
      // .m3u8/.mp4 que trae el reproductor. Si el embed exige captcha
      // (PowVideo/Streamplay) no hay medio directo: src=null.
      const embedUrl = url.searchParams.get('url') || '';
      let parsed;
      try { parsed = new URL(embedUrl); } catch { sendJson(res, { error: 'URL no válida' }, 400); return; }
      const ALLOWED_HOSTS = new Set(['powvideo.org', 'powwideo.org', 'streamplay.to', 'upstream.to', 'cloudvideo.tv', 'gamovideo.com', 'vidoza.net', 'vidmoly.biz', 'vidmoly.me', 'mixdrop.bz', 'streamtape.com', 'hqq.tv', 'waaw.tv']);
      if (!ALLOWED_HOSTS.has(parsed.hostname)) { sendJson(res, { error: 'Proveedor no permitido' }, 400); return; }
      const html = curl(['-sS', '-L', '--max-time', '40', '-A', UA, '-H', 'Referer: https://hdfull.love/', embedUrl]);
      const clean = html.replace(/&amp;/g, '&');
      let { m3u8, mp4 } = scanMediaText(clean);
      if (!m3u8 && !mp4) {
        for (const unpacked of unpackPackers(clean)) {
          const r = scanMediaText(unpacked);
          if (r.m3u8 || r.mp4) { m3u8 = r.m3u8; mp4 = r.mp4; break; }
        }
      }
      const needsCaptcha = /recaptcha|hcaptcha|turnstile/i.test(clean) && !m3u8 && !mp4;
      const value = m3u8
        ? { src: m3u8, type: 'hls', requiresCaptcha: false }
        : mp4
          ? { src: mp4, type: 'mp4', requiresCaptcha: false }
          : { src: null, type: null, requiresCaptcha: needsCaptcha };
      sendJson(res, value);
      return;
    }

    if (pathname === '/api/report' && req.method === 'POST') {
      const body = await readJsonBody(req);
      const type = body.type === 'episode' ? 'episode' : 'movie';
      const id = String(body.id || '');
      const problem = String(body.problem || '').slice(0, 500);
      if (!/^\d+$/.test(id) || !problem) { sendJson(res, { error: 'Faltan id o problema' }, 400); return; }
      const endpoint = type === 'episode' ? '/ajax/reportepisode.php' : '/ajax/reportmovie.php';
      const field = type === 'episode' ? 'episode' : 'movie';
      await postForm(endpoint, { [field]: id, link: id, problem }, '/');
      sendJson(res, { ok: true });
      return;
    }

    sendJson(res, { error: 'Ruta no encontrada' }, 404);
  } catch (e) {
    sendJson(res, { error: String(e.message || e) }, 502);
  }
});

server.listen(PORT, HOST, () => {
  console.log('Nueva Web en http://' + HOST + ':' + PORT + '  (la página debe servirse por HTTP, no como file://, o PowVideo da 403)');
  console.log('HDFull: ' + (USERNAME ? 'configurado' : 'SIN configurar: pon HDFULL_USER/HDFULL_PASSWORD'));
});
process.on('exit', () => { try { fs.rmSync(JAR_DIR, { recursive: true, force: true }); } catch {} });
