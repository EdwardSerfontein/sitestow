//! The reading list: single articles saved to read later, cleaned of everything but the
//! text and pictures, with highlights, notes, tags, search, import, e-book export and
//! reading aloud.
//!
//! The list is `reading.db` in the app's data folder; each article's files (its text as
//! `article.json`, a standalone `index.html`, the page as fetched and its pictures) are in
//! its own folder under `<copies folder>\Reading list`.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::header;
use rusqlite::{params, Connection, OptionalExtension};
use url::Url;

use super::browser::{self, SignIn};
use super::reader::{self, SavedArticle};
use super::util::{folder_name, now_secs};
use crate::api::types::*;

pub mod feeds;

type Listener = Arc<dyn Fn(ReadingEvent) + Send + Sync>;

const WORKERS: usize = 3;
const MAX_PAGE: u64 = 25 * 1024 * 1024;
const MAX_IMAGE: u64 = 15 * 1024 * 1024;
const MAX_IMAGES: usize = 80;
/// Fewer words than this and the page probably needs its scripts run (or isn't an article).
const THIN: u32 = 150;
const WORDS_PER_MINUTE: u32 = 230;

pub struct Reading {
    conn: Mutex<Connection>,
    queue: Mutex<VecDeque<(i64, bool)>>,
    busy: AtomicUsize,
    listener: Mutex<Option<Listener>>,
    sign_in: Mutex<Option<SignIn>>,
    speech: Mutex<Option<Child>>,
}

static READING: OnceLock<Reading> = OnceLock::new();

pub fn get() -> Result<&'static Reading> {
    if let Some(r) = READING.get() {
        return Ok(r);
    }
    let dir = super::registry::data_dir();
    std::fs::create_dir_all(&dir)?;
    let conn = open_db(&dir.join("reading.db"))?;
    let _ = READING.set(Reading {
        conn: Mutex::new(conn),
        queue: Mutex::new(VecDeque::new()),
        busy: AtomicUsize::new(0),
        listener: Mutex::new(None),
        sign_in: Mutex::new(None),
        speech: Mutex::new(None),
    });
    let r = READING.get().unwrap();
    // Articles that were being saved when Sitestow closed.
    let pending: Vec<i64> = {
        let c = r.conn.lock().unwrap();
        let mut st = c.prepare("SELECT id FROM articles WHERE state='saving' ORDER BY id")?;
        let ids = st.query_map([], |row| row.get(0))?.filter_map(|x| x.ok()).collect();
        ids
    };
    for id in pending {
        r.enqueue(id, false);
    }
    Ok(r)
}

fn open_db(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(10))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE IF NOT EXISTS articles (
            id INTEGER PRIMARY KEY,
            url TEXT NOT NULL UNIQUE,
            title TEXT NOT NULL DEFAULT '',
            site TEXT NOT NULL DEFAULT '',
            byline TEXT,
            excerpt TEXT NOT NULL DEFAULT '',
            published TEXT,
            folder TEXT NOT NULL DEFAULT '',
            cover TEXT,
            file TEXT,
            words INTEGER NOT NULL DEFAULT 0,
            added_at INTEGER NOT NULL,
            state TEXT NOT NULL DEFAULT 'saving',
            message TEXT NOT NULL DEFAULT '',
            archived INTEGER NOT NULL DEFAULT 0,
            favourite INTEGER NOT NULL DEFAULT 0,
            progress REAL NOT NULL DEFAULT 0,
            opened_at INTEGER,
            tags TEXT NOT NULL DEFAULT '[]'
         );
         CREATE TABLE IF NOT EXISTS highlights (
            id INTEGER PRIMARY KEY,
            article_id INTEGER NOT NULL,
            start_block INTEGER NOT NULL,
            start_offset INTEGER NOT NULL,
            end_block INTEGER NOT NULL,
            end_offset INTEGER NOT NULL,
            text TEXT NOT NULL,
            note TEXT NOT NULL DEFAULT '',
            color INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS highlights_article ON highlights(article_id);
         CREATE VIRTUAL TABLE IF NOT EXISTS article_fts USING fts5(
            title, site, body, notes, tokenize = 'unicode61 remove_diacritics 2'
         );
         CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    conn.execute_batch(feeds::SCHEMA)?;
    Ok(conn)
}

/// Remove what marks a link as shared from somewhere (`utm_source`…) and the `#part`.
pub fn clean_url(text: &str) -> Result<Url> {
    let raw = text.trim();
    let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
    let mut url = Url::parse(&with_scheme).map_err(|_| anyhow!("“{raw}” isn't a web address"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(|h| !h.contains('.') && h != "localhost") {
        bail!("“{raw}” isn't a web address");
    }
    url.set_fragment(None);
    let tracking = |k: &str| {
        k.starts_with("utm_")
            || matches!(k, "fbclid" | "gclid" | "dclid" | "msclkid" | "mc_cid" | "mc_eid" | "igshid" | "ref_src" | "ref_url" | "_hsenc" | "_hsmi" | "mkt_tok" | "smid" | "cmpid")
    };
    let pairs: Vec<(String, String)> = url.query_pairs().filter(|(k, _)| !tracking(k)).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    if pairs.is_empty() {
        url.set_query(None);
    } else if url.query_pairs().count() != pairs.len() {
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    Ok(url)
}

fn host_of(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
        .unwrap_or_default()
}

fn state_from(s: &str) -> ArticleState {
    match s {
        "ready" => ArticleState::Ready,
        "failed" => ArticleState::Failed,
        _ => ArticleState::Saving,
    }
}

const COLUMNS: &str = "a.id, a.url, a.title, a.site, a.byline, a.excerpt, a.published, a.folder, a.cover, a.file, a.words,
    a.added_at, a.state, a.message, a.archived, a.favourite, a.progress, a.tags,
    (SELECT COUNT(*) FROM highlights h WHERE h.article_id = a.id)";

fn article_row(r: &rusqlite::Row) -> rusqlite::Result<Article> {
    let folder: String = r.get(7)?;
    let join = |rel: Option<String>| -> Option<String> {
        rel.filter(|x| !x.is_empty()).map(|x| Path::new(&folder).join(x).to_string_lossy().into_owned())
    };
    let words = r.get::<_, i64>(10)? as u32;
    let tags: String = r.get(17)?;
    Ok(Article {
        id: r.get(0)?,
        url: r.get(1)?,
        title: r.get(2)?,
        site: r.get(3)?,
        byline: r.get(4)?,
        excerpt: r.get(5)?,
        published: r.get(6)?,
        cover_path: join(r.get(8)?),
        file_path: join(r.get(9)?),
        folder: folder.clone(),
        words,
        minutes: if words == 0 { 0 } else { words.div_ceil(WORDS_PER_MINUTE) },
        added_at: r.get(11)?,
        state: state_from(&r.get::<_, String>(12)?),
        message: r.get(13)?,
        archived: r.get::<_, i64>(14)? != 0,
        favourite: r.get::<_, i64>(15)? != 0,
        progress: r.get(16)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        highlights: r.get::<_, i64>(18)? as u32,
        snippet: String::new(),
    })
}

fn highlight_row(r: &rusqlite::Row) -> rusqlite::Result<Highlight> {
    Ok(Highlight {
        id: r.get(0)?,
        article_id: r.get(1)?,
        start_block: r.get::<_, i64>(2)? as u32,
        start_offset: r.get::<_, i64>(3)? as u32,
        end_block: r.get::<_, i64>(4)? as u32,
        end_offset: r.get::<_, i64>(5)? as u32,
        text: r.get(6)?,
        note: r.get(7)?,
        color: r.get(8)?,
        created_at: r.get(9)?,
    })
}

const HIGHLIGHT_COLUMNS: &str = "id, article_id, start_block, start_offset, end_block, end_offset, text, note, color, created_at";

fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = reader::squash(t.trim().trim_start_matches('#'));
        if !t.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&t)) {
            out.push(t.chars().take(40).collect());
        }
    }
    out
}

pub fn random_token() -> String {
    let a = std::collections::hash_map::RandomState::new().build_hasher().finish();
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(a ^ (now_secs() as u64).rotate_left(17) ^ std::process::id() as u64);
    format!("{a:016x}{:016x}", h.finish())
}

/// `honest`: say it is Sitestow instead of a browser (some sites, like Wikipedia, turn
/// away programs that pretend to be browsers).
fn client(cookies: &[browser::Cookie], honest: bool) -> Result<Client> {
    let mut headers = header::HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        header::HeaderValue::from_static("text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"),
    );
    headers.insert(header::ACCEPT_LANGUAGE, header::HeaderValue::from_static("en-US,en;q=0.9"));
    let jar = Arc::new(reqwest::cookie::Jar::default());
    for c in cookies {
        let (cookie, url) = c.for_jar();
        if let Ok(u) = Url::parse(&url) {
            jar.add_cookie_str(&cookie, &u);
        }
    }
    Ok(Client::builder()
        .user_agent(if honest {
            super::crawler::user_agent(&CopySettings { browser_identity: false, ..Default::default() })
        } else {
            super::crawler::BROWSER_UA.to_string()
        })
        .default_headers(headers)
        .cookie_provider(jar)
        .redirect(reqwest::redirect::Policy::limited(10))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90))
        .build()?)
}

fn read_limited(resp: reqwest::blocking::Response, max: u64) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    resp.take(max + 1).read_to_end(&mut body)?;
    if body.len() as u64 > max {
        bail!("it is larger than {}", super::util::human_size(max));
    }
    Ok(body)
}

fn image_ext(ctype: &str, url: &str) -> Option<&'static str> {
    let c = ctype.to_ascii_lowercase();
    let by_type = if c.contains("jpeg") || c.contains("jpg") {
        Some("jpg")
    } else if c.contains("png") {
        Some("png")
    } else if c.contains("gif") {
        Some("gif")
    } else if c.contains("webp") {
        Some("webp")
    } else if c.contains("svg") {
        Some("svg")
    } else if c.contains("avif") {
        Some("avif")
    } else {
        None
    };
    by_type.or_else(|| {
        let path = Url::parse(url).ok()?.path().to_ascii_lowercase();
        ["jpg", "jpeg", "png", "gif", "webp", "svg"].into_iter().find(|e| path.ends_with(&format!(".{e}"))).map(|e| match e {
            "jpeg" => "jpg",
            "jpg" => "jpg",
            "png" => "png",
            "gif" => "gif",
            "webp" => "webp",
            _ => "svg",
        })
    })
}

fn fetch_image(c: &Client, url: &str, referer: &str, dest_stem: &Path) -> Option<PathBuf> {
    let resp = c.get(url).header(header::REFERER, referer).header(header::ACCEPT, "image/avif,image/webp,image/*,*/*;q=0.8").send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let ctype = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if !ctype.is_empty() && !ctype.starts_with("image/") && !ctype.contains("octet-stream") {
        return None;
    }
    let ext = image_ext(&ctype, url)?;
    let body = read_limited(resp, MAX_IMAGE).ok()?;
    // Spacers and tracking pixels.
    if body.len() < 700 {
        return None;
    }
    let path = dest_stem.with_extension(ext);
    std::fs::write(&path, body).ok()?;
    Some(path)
}

/// Seconds since 1970 from a number, a string of digits or an ISO date.
fn parse_time(v: &serde_json::Value) -> Option<i64> {
    let from_num = |n: f64| -> i64 { if n > 1e12 { (n / 1000.0) as i64 } else { n as i64 } };
    if let Some(n) = v.as_f64() {
        return Some(from_num(n)).filter(|t| *t > 0);
    }
    let s = v.as_str()?.trim();
    if let Ok(n) = s.parse::<f64>() {
        return Some(from_num(n)).filter(|t| *t > 0);
    }
    iso_to_secs(s)
}

fn iso_to_secs(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    let (hh, mm, ss) = if b.len() >= 19 && (b[10] == b'T' || b[10] == b' ') {
        (s[11..13].parse().unwrap_or(0), s[14..16].parse().unwrap_or(0), s[17..19].parse().unwrap_or(0))
    } else {
        (0i64, 0i64, 0i64)
    };
    // Days from civil (Howard Hinnant).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// One link found in an export file.
#[derive(Debug, Default, Clone)]
pub struct Imported {
    pub url: String,
    pub title: String,
    pub tags: Vec<String>,
    pub archived: bool,
    pub favourite: bool,
    pub added: Option<i64>,
}

fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\r' => {}
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn split_tags(v: &str) -> Vec<String> {
    let v = v.trim();
    if v.starts_with('[') {
        if let Ok(list) = serde_json::from_str::<Vec<String>>(v) {
            return list;
        }
    }
    v.split(['|', ',']).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
}

/// Pocket, Instapaper and other CSV exports (any CSV with a URL column).
pub fn parse_csv(text: &str) -> Vec<Imported> {
    let rows = csv_rows(text.trim_start_matches('\u{feff}'));
    let Some(head) = rows.first() else { return Vec::new() };
    let col = |names: &[&str]| head.iter().position(|h| names.iter().any(|n| h.trim().eq_ignore_ascii_case(n)));
    let Some(url_col) = col(&["url", "link", "href", "address"]) else {
        return parse_text(text);
    };
    let title_col = col(&["title", "name"]);
    let tags_col = col(&["tags", "labels"]);
    let status_col = col(&["status", "folder", "state"]);
    let time_col = col(&["time_added", "timestamp", "added", "created", "saved_at", "date"]);
    let fav_col = col(&["favorite", "favourite", "starred"]);
    rows.iter()
        .skip(1)
        .filter_map(|r| {
            let url = r.get(url_col)?.trim().to_string();
            if !url.starts_with("http") {
                return None;
            }
            let status = status_col.and_then(|c| r.get(c)).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
            Some(Imported {
                url,
                title: title_col.and_then(|c| r.get(c)).cloned().unwrap_or_default(),
                tags: tags_col.and_then(|c| r.get(c)).map(|t| split_tags(t)).unwrap_or_default(),
                archived: status.contains("archive") || status == "read",
                favourite: status.contains("starred")
                    || fav_col.and_then(|c| r.get(c)).is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes")),
                added: time_col.and_then(|c| r.get(c)).and_then(|t| parse_time(&serde_json::Value::String(t.clone()))),
            })
        })
        .collect()
}

/// Browser bookmarks and Pocket's older HTML export.
pub fn parse_html(text: &str) -> Vec<Imported> {
    static A: OnceLock<Regex> = OnceLock::new();
    static ATTR: OnceLock<Regex> = OnceLock::new();
    let a = A.get_or_init(|| Regex::new(r"(?is)<a\s([^>]*)>(.*?)</a>").unwrap());
    let attr = ATTR.get_or_init(|| Regex::new(r#"(?is)([a-z_]+)\s*=\s*"([^"]*)""#).unwrap());
    // Pocket put read articles under a "Read Archive" heading.
    let archive_from = text.to_ascii_lowercase().find("read archive").unwrap_or(usize::MAX);
    a.captures_iter(text)
        .filter_map(|c| {
            let whole = c.get(0)?;
            let mut it = Imported::default();
            for kv in attr.captures_iter(&c[1]) {
                let v = super::search::decode_entities(&kv[2]);
                match kv[1].to_ascii_lowercase().as_str() {
                    "href" => it.url = v,
                    "tags" => it.tags = split_tags(&v),
                    "add_date" | "time_added" => it.added = parse_time(&serde_json::Value::String(v)),
                    _ => {}
                }
            }
            if !it.url.starts_with("http") {
                return None;
            }
            it.title = reader::squash(&super::search::decode_entities(&Regex::new(r"<[^>]+>").unwrap().replace_all(&c[2], "")));
            it.archived = whole.start() > archive_from;
            Some(it)
        })
        .collect()
}

fn json_str(v: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_str()).map(|s| s.to_string()).filter(|s| !s.is_empty()))
}

fn json_true(v: &serde_json::Value, keys: &[&str]) -> bool {
    keys.iter().any(|k| match v.get(*k) {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_i64() == Some(1),
        Some(serde_json::Value::String(s)) => matches!(s.as_str(), "1" | "true"),
        _ => false,
    })
}

/// Omnivore, Wallabag, Pocket and similar JSON exports.
pub fn parse_json(text: &str) -> Vec<Imported> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { return Vec::new() };
    let items: Vec<serde_json::Value> = match &v {
        serde_json::Value::Array(a) => a.clone(),
        serde_json::Value::Object(o) => {
            let inner = ["list", "items", "articles", "bookmarks", "entries", "data"].iter().find_map(|k| o.get(*k));
            match inner {
                Some(serde_json::Value::Array(a)) => a.clone(),
                Some(serde_json::Value::Object(m)) => m.values().cloned().collect(),
                _ => vec![v.clone()],
            }
        }
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|it| {
            let url = json_str(it, &["url", "originalUrl", "resolved_url", "given_url", "link", "href"])?;
            if !url.starts_with("http") {
                return None;
            }
            let tags = ["tags", "labels"]
                .iter()
                .find_map(|k| it.get(*k))
                .map(|t| match t {
                    serde_json::Value::Array(a) => a
                        .iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()).or_else(|| json_str(x, &["label", "name", "tag", "slug"])))
                        .collect(),
                    serde_json::Value::Object(m) => m.keys().cloned().collect(),
                    serde_json::Value::String(s) => split_tags(s),
                    _ => Vec::new(),
                })
                .unwrap_or_default();
            let state = json_str(it, &["state", "status"]).unwrap_or_default().to_ascii_lowercase();
            Some(Imported {
                url,
                title: json_str(it, &["title", "resolved_title", "given_title"]).unwrap_or_default(),
                tags,
                archived: json_true(it, &["is_archived", "archived", "isArchived"]) || state == "archived" || state == "1",
                favourite: json_true(it, &["is_starred", "starred", "favorite", "favourite"]),
                added: ["savedAt", "created_at", "time_added", "added", "createdAt"]
                    .iter()
                    .find_map(|k| it.get(*k).and_then(parse_time)),
            })
        })
        .collect()
}

/// Any other file: every web address in it.
pub fn parse_text(text: &str) -> Vec<Imported> {
    static URL: OnceLock<Regex> = OnceLock::new();
    let re = URL.get_or_init(|| Regex::new(r#"https?://[^\s"'<>\]\)]+"#).unwrap());
    re.find_iter(text).map(|m| Imported { url: m.as_str().trim_end_matches(['.', ',', ';']).to_string(), ..Default::default() }).collect()
}

pub fn parse_export(path: &Path) -> Result<Vec<Imported>> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "zip" {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?)?;
        let mut all = Vec::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i)?;
            let name = f.name().to_ascii_lowercase();
            if f.size() > 200 * 1024 * 1024 {
                continue;
            }
            let mut text = String::new();
            if f.read_to_string(&mut text).is_err() {
                continue;
            }
            if name.ends_with(".json") {
                all.extend(parse_json(&text));
            } else if name.ends_with(".csv") {
                all.extend(parse_csv(&text));
            } else if name.ends_with(".html") || name.ends_with(".htm") {
                all.extend(parse_html(&text));
            }
        }
        return Ok(all);
    }
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(match ext.as_str() {
        "csv" => parse_csv(&text),
        "json" => parse_json(&text),
        "html" | "htm" => parse_html(&text),
        _ => parse_text(&text),
    })
}

impl Reading {
    pub fn set_listener(&self, l: Listener) {
        *self.listener.lock().unwrap() = Some(l);
    }

    fn emit(&self, id: i64) {
        let l = self.listener.lock().unwrap().clone();
        let Some(l) = l else { return };
        if let Ok(a) = self.article(id) {
            l(ReadingEvent { article_id: id, state: a.state, title: a.title, message: a.message });
        }
    }

    fn setting(&self, key: &str) -> Option<String> {
        self.conn
            .lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    fn put(&self, key: &str, value: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------ the list

    pub fn article(&self, id: i64) -> Result<Article> {
        self.conn
            .lock()
            .unwrap()
            .query_row(&format!("SELECT {COLUMNS} FROM articles a WHERE a.id=?1"), [id], article_row)
            .optional()?
            .ok_or_else(|| anyhow!("That article is no longer in the reading list"))
    }

    pub fn list(&self, view: ReadingView, tag: Option<&str>, query: &str, sort: ArticleSort) -> Result<Vec<Article>> {
        let c = self.conn.lock().unwrap();
        if let Some(fts) = super::search::fts_query(query) {
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS}, snippet(article_fts, -1, char(57344), char(57345), '…', 16)
                 FROM article_fts JOIN articles a ON a.id = article_fts.rowid
                 WHERE article_fts MATCH ?1 ORDER BY bm25(article_fts, 8.0, 2.0, 1.0, 4.0) LIMIT 300"
            ))?;
            let rows = st.query_map([fts], |r| {
                let mut a = article_row(r)?;
                a.snippet = r.get::<_, String>(19)?.replace('\n', " ");
                Ok(a)
            })?;
            return Ok(rows.filter_map(|r| r.ok()).collect());
        }
        let filter = match view {
            ReadingView::Unread => "a.archived=0",
            ReadingView::Favourites => "a.favourite=1",
            ReadingView::Archive => "a.archived=1",
            ReadingView::All => "1=1",
        };
        let order = match sort {
            ArticleSort::Newest => "a.added_at DESC, a.id DESC",
            ArticleSort::Oldest => "a.added_at ASC, a.id ASC",
            ArticleSort::Shortest => "CASE WHEN a.words=0 THEN 1 ELSE 0 END, a.words ASC",
            ArticleSort::Longest => "a.words DESC",
        };
        let mut st = c.prepare(&format!("SELECT {COLUMNS} FROM articles a WHERE {filter} ORDER BY {order}"))?;
        let rows = st.query_map([], article_row)?;
        let mut list: Vec<Article> = rows.filter_map(|r| r.ok()).collect();
        if let Some(tag) = tag.filter(|t| !t.is_empty()) {
            list.retain(|a| a.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)));
        }
        Ok(list)
    }

    pub fn counts(&self) -> Result<ReadingCounts> {
        let c = self.conn.lock().unwrap();
        let n = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0) as u32;
        let mut tags: HashMap<String, (String, u32)> = HashMap::new();
        let mut st = c.prepare("SELECT tags FROM articles WHERE tags <> '[]'")?;
        for t in st.query_map([], |r| r.get::<_, String>(0))?.filter_map(|x| x.ok()) {
            for tag in serde_json::from_str::<Vec<String>>(&t).unwrap_or_default() {
                tags.entry(tag.to_lowercase()).or_insert_with(|| (tag.clone(), 0)).1 += 1;
            }
        }
        let mut tags: Vec<TagCount> = tags.into_values().map(|(tag, count)| TagCount { tag, count }).collect();
        tags.sort_by(|a, b| a.tag.to_lowercase().cmp(&b.tag.to_lowercase()));
        Ok(ReadingCounts {
            unread: n("SELECT COUNT(*) FROM articles WHERE archived=0"),
            favourites: n("SELECT COUNT(*) FROM articles WHERE favourite=1"),
            archived: n("SELECT COUNT(*) FROM articles WHERE archived=1"),
            all: n("SELECT COUNT(*) FROM articles"),
            highlights: n("SELECT COUNT(*) FROM highlights"),
            saving: n("SELECT COUNT(*) FROM articles WHERE state='saving'"),
            tags,
        })
    }

    /// Add an address to the list and save it in the background. Returns the article and
    /// whether it is new (an address already in the list comes back to Unread).
    pub fn add(&'static self, url_text: &str, tags: &[String]) -> Result<(Article, bool)> {
        let url = clean_url(url_text)?;
        let existing: Option<i64> = self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT id FROM articles WHERE url=?1", [url.as_str()], |r| r.get(0))
            .optional()?;
        if let Some(id) = existing {
            {
                let c = self.conn.lock().unwrap();
                c.execute("UPDATE articles SET archived=0 WHERE id=?1", [id])?;
            }
            if !tags.is_empty() {
                let mut all = self.article(id)?.tags;
                all.extend(tags.iter().cloned());
                self.set_tags(id, &all)?;
            }
            let a = self.article(id)?;
            if a.state == ArticleState::Failed {
                self.resave(id, false)?;
            }
            return Ok((self.article(id)?, false));
        }
        let host = host_of(url.as_str());
        let id = {
            let c = self.conn.lock().unwrap();
            c.execute(
                "INSERT INTO articles(url, title, site, added_at, tags) VALUES(?1, ?2, ?3, ?4, ?5)",
                params![url.as_str(), url.as_str(), host, now_secs(), serde_json::to_string(&clean_tags(tags))?],
            )?;
            c.last_insert_rowid()
        };
        self.enqueue(id, false);
        Ok((self.article(id)?, true))
    }

    /// Add many links at once (an import). Nothing is fetched twice.
    pub fn add_many(&'static self, items: &[Imported]) -> Result<ImportSummary> {
        let mut summary = ImportSummary { found: items.len() as u32, added: 0, already_saved: 0 };
        let mut new_ids = Vec::new();
        {
            let mut c = self.conn.lock().unwrap();
            let tx = c.transaction()?;
            for it in items {
                let Ok(url) = clean_url(&it.url) else { continue };
                let exists: bool = tx.query_row("SELECT 1 FROM articles WHERE url=?1", [url.as_str()], |_| Ok(true)).optional()?.unwrap_or(false);
                if exists {
                    summary.already_saved += 1;
                    continue;
                }
                let title = if it.title.trim().is_empty() { url.to_string() } else { reader::squash(&it.title) };
                tx.execute(
                    "INSERT INTO articles(url, title, site, added_at, tags, archived, favourite) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        url.as_str(),
                        title,
                        host_of(url.as_str()),
                        it.added.unwrap_or_else(now_secs),
                        serde_json::to_string(&clean_tags(&it.tags))?,
                        it.archived as i64,
                        it.favourite as i64
                    ],
                )?;
                new_ids.push(tx.last_insert_rowid());
                summary.added += 1;
            }
            tx.commit()?;
        }
        for id in new_ids {
            self.enqueue(id, false);
        }
        Ok(summary)
    }

    pub fn resave(&'static self, id: i64, use_browser: bool) -> Result<()> {
        self.conn.lock().unwrap().execute("UPDATE articles SET state='saving', message='' WHERE id=?1", [id])?;
        self.enqueue(id, use_browser);
        self.emit(id);
        Ok(())
    }

    fn enqueue(&'static self, id: i64, use_browser: bool) {
        {
            let mut q = self.queue.lock().unwrap();
            if q.iter().any(|(x, _)| *x == id) {
                return;
            }
            q.push_back((id, use_browser));
        }
        if self.busy.load(Ordering::SeqCst) < WORKERS {
            self.busy.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                loop {
                    let next = self.queue.lock().unwrap().pop_front();
                    let Some((id, browser)) = next else { break };
                    if let Err(e) = self.save(id, browser) {
                        let message = format!("{e:#}");
                        let _ = self.conn.lock().unwrap().execute(
                            "UPDATE articles SET state='failed', message=?1 WHERE id=?2",
                            params![message, id],
                        );
                    }
                    self.emit(id);
                }
                self.busy.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }

    fn base_folder(&self) -> PathBuf {
        let base = super::manager::get().map(|m| m.settings().base_folder).unwrap_or_default();
        let base = if base.is_empty() { super::registry::data_dir() } else { PathBuf::from(base) };
        base.join("Reading list")
    }

    /// Fetch an article, find its text, save its pictures and record it.
    fn save(&self, id: i64, use_browser: bool) -> Result<()> {
        let (url, old_folder): (String, String) = self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT url, folder FROM articles WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| anyhow!("removed"))?;
        let cookies = self.cookies();
        let mut c = client(&cookies, false)?;
        let mut resp = c.get(&url).send().map_err(|e| anyhow!("Couldn't open the page: {}", short_error(&e)))?;
        let turned_away = |code: u16| matches!(code, 401 | 403 | 429 | 503);
        if turned_away(resp.status().as_u16()) {
            let honest = client(&cookies, true)?;
            if let Ok(r2) = honest.get(&url).send() {
                if r2.status().is_success() {
                    resp = r2;
                    c = honest;
                }
            }
        }
        let status = resp.status();
        let final_url = resp.url().to_string();
        let ctype = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let disposition = resp.headers().get(header::CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let body = read_limited(resp, MAX_PAGE).map_err(|e| anyhow!("The page is too big: {e}"))?;
        // Turned away: a real browser may still get in.
        let html_ok = status.is_success() || (turned_away(status.as_u16()) && browser::name().is_some());
        if !html_ok {
            bail!("The site answered “{}”", super::crawler::http_reason(status.as_u16()));
        }

        // A folder of its own, named after the article once its title is known.
        let folder = if !old_folder.is_empty() && Path::new(&old_folder).is_dir() {
            let f = PathBuf::from(&old_folder);
            for entry in std::fs::read_dir(&f)?.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let _ = std::fs::remove_dir_all(&p);
                } else {
                    let _ = std::fs::remove_file(&p);
                }
            }
            f
        } else {
            PathBuf::new()
        };

        let is_html = ctype.is_empty() || ctype.contains("html") || ctype.contains("xml") && body.windows(5).any(|w| w.eq_ignore_ascii_case(b"<html"));
        if !is_html {
            return self.save_file(id, &final_url, &ctype, &disposition, &body, folder);
        }

        let encoding = super::links::html_encoding(&ctype, &body);
        let (text, _, _) = encoding.decode(&body);
        let mut html = text.into_owned();
        let mut found = if status.is_success() { reader::extract(&html, &final_url) } else { None };
        let thin = found.as_ref().is_none_or(|f| f.words() < THIN);
        let mut note = String::new();
        if (use_browser || thin) && browser::name().is_some() {
            match render_with_browser(&final_url, &cookies) {
                Ok(rendered) => {
                    let again = reader::extract(&rendered, &final_url);
                    let better = match (&found, &again) {
                        (_, None) => false,
                        (None, Some(_)) => true,
                        (Some(a), Some(b)) => b.words() > a.words() + 20 || use_browser,
                    };
                    if better {
                        found = again;
                        html = rendered;
                    }
                }
                Err(e) if found.is_none() => bail!("Couldn't open the page in the browser: {e:#}"),
                Err(_) => {}
            }
        }
        if !status.is_success() && found.is_none() {
            bail!("The site answered “{}”", super::crawler::http_reason(status.as_u16()));
        }
        let mut ex = match found {
            Some(f) => f,
            None => {
                note = "Sitestow couldn't find an article on this page. Open the original to read it.".into();
                reader::Extracted {
                    title: reader::page_title(&html).unwrap_or_else(|| host_of(&final_url)),
                    ..Default::default()
                }
            }
        };
        if ex.words() > 0 && ex.words() < 60 && note.is_empty() {
            note = "Only a little text was found. If the article is longer, open the original or save it again with the browser.".into();
        }

        let folder = if folder.as_os_str().is_empty() { self.new_folder(id, &ex.title)? } else { folder };
        std::fs::create_dir_all(folder.join("img"))?;
        std::fs::write(folder.join("original.html"), html.as_bytes())?;

        // Pictures.
        let mut saved: HashMap<String, String> = HashMap::new();
        let mut n = 0usize;
        for b in ex.blocks.iter_mut().filter(|b| b.kind == BlockKind::Image) {
            let Some(src) = b.image.clone() else { continue };
            if let Some(local) = saved.get(&src) {
                b.image = Some(local.clone());
                continue;
            }
            if n >= MAX_IMAGES {
                continue;
            }
            n += 1;
            if let Some(p) = fetch_image(&c, &src, &final_url, &folder.join("img").join(n.to_string())) {
                let rel = format!("img/{}", p.file_name().unwrap().to_string_lossy());
                saved.insert(src, rel.clone());
                b.image = Some(rel);
            }
        }
        // Pictures that couldn't be saved (or were icons and spacers) aren't kept.
        ex.blocks.retain(|b| b.kind != BlockKind::Image || b.image.as_deref().is_some_and(|i| !i.starts_with("http")));
        let cover = ex.lead_image.as_ref().and_then(|src| {
            saved.get(src).cloned().or_else(|| {
                fetch_image(&c, src, &final_url, &folder.join("cover")).map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            })
        });
        let cover = cover.or_else(|| ex.blocks.iter().find_map(|b| b.image.clone().filter(|i| !i.starts_with("http"))));

        let saved_article = SavedArticle {
            url: final_url.clone(),
            title: ex.title.clone(),
            byline: ex.byline.clone(),
            site_name: ex.site_name.clone(),
            excerpt: ex.excerpt.clone(),
            published: ex.published.clone(),
            cover: cover.clone(),
            blocks: ex.blocks.iter().map(reader::to_saved).collect(),
        };
        std::fs::write(folder.join("article.json"), serde_json::to_vec(&saved_article)?)?;
        std::fs::write(folder.join("index.html"), reader::standalone_html(&saved_article, &ex.blocks))?;

        let words = ex.words();
        let site = ex.site_name.clone().unwrap_or_else(|| host_of(&final_url));
        let body_text: String = ex.blocks.iter().map(reader::block_text).collect::<Vec<_>>().join("\n");
        {
            let c = self.conn.lock().unwrap();
            c.execute(
                "UPDATE articles SET title=?1, site=?2, byline=?3, excerpt=?4, published=?5, folder=?6, cover=?7, file=NULL,
                    words=?8, state='ready', message=?9 WHERE id=?10",
                params![
                    ex.title,
                    site,
                    ex.byline,
                    ex.excerpt,
                    ex.published,
                    folder.to_string_lossy(),
                    cover,
                    words,
                    note,
                    id
                ],
            )?;
        }
        self.index(id, &ex.title, &site, &body_text)?;
        Ok(())
    }

    fn new_folder(&self, id: i64, title: &str) -> Result<PathBuf> {
        let base = self.base_folder();
        std::fs::create_dir_all(&base)?;
        let short: String = reader::cut(title, 60).trim_end_matches('…').to_string();
        let folder = base.join(folder_name(&format!("{id} {short}")));
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    }

    /// A PDF or other file: kept as it is, opened with its own program.
    fn save_file(&self, id: i64, url: &str, ctype: &str, disposition: &str, body: &[u8], folder: PathBuf) -> Result<()> {
        let from_header = disposition
            .split(';')
            .find_map(|p| p.trim().strip_prefix("filename=").map(|f| f.trim_matches('"').to_string()))
            .filter(|f| !f.is_empty());
        let from_url = Url::parse(url).ok().and_then(|u| u.path_segments()?.rev().find(|s| !s.is_empty()).map(|s| s.to_string()));
        let mut name = folder_name(&from_header.or(from_url).unwrap_or_else(|| "document".into()));
        if !name.contains('.') {
            name.push_str(if ctype.contains("pdf") { ".pdf" } else { ".bin" });
        }
        let title = name.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or(name.clone()).replace(['_', '-'], " ");
        let folder = if folder.as_os_str().is_empty() { self.new_folder(id, &title)? } else { folder };
        std::fs::write(folder.join(&name), body)?;
        let kind = if ctype.contains("pdf") { "PDF" } else { "file" };
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE articles SET title=?1, site=?2, folder=?3, file=?4, cover=NULL, words=0, state='ready', message=?5 WHERE id=?6",
            params![title, host_of(url), folder.to_string_lossy(), name, format!("This is a {kind}, saved as it is."), id],
        )?;
        drop(c);
        self.index(id, &title, &host_of(url), "")?;
        Ok(())
    }

    fn index(&self, id: i64, title: &str, site: &str, body: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        let notes: String = c
            .query_row(
                "SELECT COALESCE(group_concat(text || ' ' || note, ' '), '') FROM highlights WHERE article_id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        c.execute("DELETE FROM article_fts WHERE rowid=?1", [id])?;
        c.execute(
            "INSERT INTO article_fts(rowid, title, site, body, notes) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![id, title, site, body, notes],
        )?;
        Ok(())
    }

    fn reindex_notes(&self, article_id: i64) {
        let c = self.conn.lock().unwrap();
        let notes: String = c
            .query_row(
                "SELECT COALESCE(group_concat(text || ' ' || note, ' '), '') FROM highlights WHERE article_id=?1",
                [article_id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        let _ = c.execute("UPDATE article_fts SET notes=?1 WHERE rowid=?2", params![notes, article_id]);
    }

    /// The article's text, for the reader. Picture paths are full paths (or online addresses).
    pub fn content(&self, id: i64) -> Result<ArticleContent> {
        let article = self.article(id)?;
        let folder = PathBuf::from(&article.folder);
        let blocks = if article.state == ArticleState::Ready && article.file_path.is_none() {
            let saved: SavedArticle = std::fs::read(folder.join("article.json"))
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .ok_or_else(|| anyhow!("The article's files are missing. Save it again."))?;
            saved
                .blocks
                .iter()
                .map(|b| {
                    let mut blk = reader::from_saved(b);
                    if let Some(img) = &blk.image {
                        if !img.starts_with("http") {
                            blk.image = Some(folder.join(img).to_string_lossy().into_owned());
                        }
                    }
                    blk
                })
                .collect()
        } else {
            Vec::new()
        };
        let highlights = self.highlights_of(id)?;
        let _ = self.conn.lock().unwrap().execute("UPDATE articles SET opened_at=?1 WHERE id=?2", params![now_secs(), id]);
        Ok(ArticleContent { article, blocks, highlights })
    }

    pub fn set_archived(&self, id: i64, archived: bool) -> Result<()> {
        self.conn.lock().unwrap().execute("UPDATE articles SET archived=?1 WHERE id=?2", params![archived as i64, id])?;
        Ok(())
    }

    pub fn set_favourite(&self, id: i64, favourite: bool) -> Result<()> {
        self.conn.lock().unwrap().execute("UPDATE articles SET favourite=?1 WHERE id=?2", params![favourite as i64, id])?;
        Ok(())
    }

    pub fn set_tags(&self, id: i64, tags: &[String]) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute("UPDATE articles SET tags=?1 WHERE id=?2", params![serde_json::to_string(&clean_tags(tags))?, id])?;
        Ok(())
    }

    pub fn set_progress(&self, id: i64, progress: f64) -> Result<()> {
        self.conn
            .lock()
            .unwrap()
            .execute("UPDATE articles SET progress=?1 WHERE id=?2", params![progress.clamp(0.0, 1.0), id])?;
        Ok(())
    }

    pub fn rename_tag(&self, from: &str, to: &str) -> Result<()> {
        let list = self.list(ReadingView::All, Some(from), "", ArticleSort::Newest)?;
        for a in list {
            let tags: Vec<String> = a.tags.iter().map(|t| if t.eq_ignore_ascii_case(from) { to.to_string() } else { t.clone() }).filter(|t| !t.trim().is_empty()).collect();
            self.set_tags(a.id, &tags)?;
        }
        Ok(())
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        let a = self.article(id)?;
        if !a.folder.is_empty() {
            let f = PathBuf::from(&a.folder);
            // Only ever a folder Sitestow made for this article.
            if f.join("article.json").is_file() || f.join("original.html").is_file() || a.file_path.is_some() {
                let _ = std::fs::remove_dir_all(&f);
            }
        }
        let c = self.conn.lock().unwrap();
        c.execute("DELETE FROM highlights WHERE article_id=?1", [id])?;
        c.execute("DELETE FROM article_fts WHERE rowid=?1", [id])?;
        c.execute("DELETE FROM articles WHERE id=?1", [id])?;
        Ok(())
    }

    // ------------------------------------------------------------------ highlights

    fn highlights_of(&self, article_id: i64) -> Result<Vec<Highlight>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!(
            "SELECT {HIGHLIGHT_COLUMNS} FROM highlights WHERE article_id=?1 ORDER BY start_block, start_offset"
        ))?;
        let rows = st.query_map([article_id], highlight_row)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_highlight(&self, article_id: i64, sb: u32, so: u32, eb: u32, eo: u32, text: &str, color: i32, note: &str) -> Result<Highlight> {
        let id = {
            let c = self.conn.lock().unwrap();
            c.execute(
                "INSERT INTO highlights(article_id, start_block, start_offset, end_block, end_offset, text, note, color, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![article_id, sb, so, eb, eo, text.trim(), note.trim(), color, now_secs()],
            )?;
            c.last_insert_rowid()
        };
        self.reindex_notes(article_id);
        self.highlight(id)
    }

    fn highlight(&self, id: i64) -> Result<Highlight> {
        self.conn
            .lock()
            .unwrap()
            .query_row(&format!("SELECT {HIGHLIGHT_COLUMNS} FROM highlights WHERE id=?1"), [id], highlight_row)
            .optional()?
            .ok_or_else(|| anyhow!("That highlight was removed"))
    }

    pub fn update_highlight(&self, id: i64, note: &str, color: i32) -> Result<Highlight> {
        self.conn.lock().unwrap().execute("UPDATE highlights SET note=?1, color=?2 WHERE id=?3", params![note.trim(), color, id])?;
        let h = self.highlight(id)?;
        self.reindex_notes(h.article_id);
        Ok(h)
    }

    pub fn delete_highlight(&self, id: i64) -> Result<()> {
        let h = self.highlight(id)?;
        self.conn.lock().unwrap().execute("DELETE FROM highlights WHERE id=?1", [id])?;
        self.reindex_notes(h.article_id);
        Ok(())
    }

    /// Every highlight, newest first; a search matches the highlight, its note or the title.
    pub fn all_highlights(&self, query: &str) -> Result<Vec<HighlightEntry>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(&format!(
            "SELECT h.id, h.article_id, h.start_block, h.start_offset, h.end_block, h.end_offset, h.text, h.note, h.color, h.created_at,
                    a.title, a.site
             FROM highlights h JOIN articles a ON a.id = h.article_id ORDER BY h.created_at DESC, h.id DESC"
        ))?;
        let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
        let rows = st.query_map([], |r| {
            Ok(HighlightEntry { highlight: highlight_row(r)?, article_title: r.get(10)?, article_site: r.get(11)? })
        })?;
        Ok(rows
            .filter_map(|r| r.ok())
            .filter(|e| {
                let hay = format!("{} {} {}", e.highlight.text, e.highlight.note, e.article_title).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .collect())
    }

    /// Highlights and notes as Markdown, grouped by article.
    pub fn highlights_markdown(&self, article: Option<i64>) -> Result<String> {
        let entries = self.all_highlights("")?;
        let mut by_article: Vec<(i64, Vec<&HighlightEntry>)> = Vec::new();
        for e in entries.iter().filter(|e| article.is_none_or(|a| a == e.highlight.article_id)) {
            match by_article.iter_mut().find(|(id, _)| *id == e.highlight.article_id) {
                Some((_, v)) => v.push(e),
                None => by_article.push((e.highlight.article_id, vec![e])),
            }
        }
        let mut out = String::from("# Highlights\n\n");
        for (id, mut list) in by_article {
            let a = self.article(id)?;
            list.sort_by_key(|e| (e.highlight.start_block, e.highlight.start_offset));
            out.push_str(&format!("## {}\n\n[{}]({})", a.title, if a.site.is_empty() { "Original" } else { &a.site }, a.url));
            if let Some(b) = &a.byline {
                out.push_str(&format!(" · {b}"));
            }
            out.push_str("\n\n");
            for e in list {
                for line in e.highlight.text.lines() {
                    out.push_str(&format!("> {line}\n"));
                }
                if !e.highlight.note.is_empty() {
                    out.push_str(&format!("\n{}\n", e.highlight.note));
                }
                out.push('\n');
            }
        }
        Ok(out)
    }

    // ------------------------------------------------------------------ e-books

    /// Put articles in one EPUB book, in the order given.
    pub fn export_epub(&self, ids: &[i64], dest: &Path, book_title: &str) -> Result<u32> {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(dest)?);
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("mimetype", stored)?;
        zip.write_all(b"application/epub+zip")?;
        zip.start_file("META-INF/container.xml", deflated)?;
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
        )?;
        zip.start_file("OEBPS/style.css", deflated)?;
        zip.write_all(
            b"body{font-family:serif;line-height:1.5}h1{font-size:1.6em;margin-bottom:.2em}.meta{color:#666;font-size:.85em;margin-bottom:1.5em}\
              img{max-width:100%}p.img{text-align:center;text-indent:0}.cap{color:#555;font-size:.85em;text-align:center}\
              blockquote{margin-left:1em;padding-left:.8em;border-left:2px solid #999}pre{white-space:pre-wrap;font-size:.8em}\
              ul.l{list-style:none;padding-left:0}.m{display:inline-block;min-width:1.4em}",
        )?;
        let mut manifest = String::new();
        let mut spine = String::new();
        let mut nav = String::new();
        let mut ncx = String::new();
        let mut count = 0u32;
        for (i, id) in ids.iter().enumerate() {
            let Ok(content) = self.content(*id) else { continue };
            if content.blocks.is_empty() {
                continue;
            }
            let a = &content.article;
            let folder = PathBuf::from(&a.folder);
            let mut images: Vec<(String, PathBuf)> = Vec::new();
            let img_src = |src: &str| -> Option<String> {
                let p = Path::new(src);
                if src.starts_with("http") || !p.is_file() {
                    return None;
                }
                let name = format!("images/a{}-{}", i + 1, p.file_name()?.to_string_lossy());
                Some(name)
            };
            for b in content.blocks.iter().filter(|b| b.kind == BlockKind::Image) {
                if let Some(src) = &b.image {
                    if let Some(name) = img_src(src) {
                        if !images.iter().any(|(n, _)| *n == name) {
                            images.push((name, PathBuf::from(src)));
                        }
                    }
                }
            }
            let mut meta = Vec::new();
            if !a.site.is_empty() {
                meta.push(reader::xml_escape(&a.site));
            }
            if let Some(b) = &a.byline {
                meta.push(reader::xml_escape(b));
            }
            let chapter = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\
                 <head><meta charset=\"UTF-8\"/><title>{t}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\
                 <body><h1>{t}</h1><p class=\"meta\">{m}</p>\n{body}</body></html>",
                t = reader::xml_escape(&a.title),
                m = meta.join(" · "),
                body = reader::body_html(&content.blocks, &img_src),
            );
            let file = format!("a{}.xhtml", i + 1);
            zip.start_file(format!("OEBPS/{file}"), deflated)?;
            zip.write_all(chapter.as_bytes())?;
            for (name, path) in &images {
                if let Ok(bytes) = std::fs::read(path) {
                    zip.start_file(format!("OEBPS/{name}"), deflated)?;
                    zip.write_all(&bytes)?;
                    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                    let mt = match ext.as_str() {
                        "png" => "image/png",
                        "gif" => "image/gif",
                        "webp" => "image/webp",
                        "svg" => "image/svg+xml",
                        "avif" => "image/avif",
                        _ => "image/jpeg",
                    };
                    let item_id = name.replace(['/', '.', '-'], "_");
                    manifest.push_str(&format!("<item id=\"{item_id}\" href=\"{}\" media-type=\"{mt}\"/>\n", reader::xml_escape(name)));
                }
            }
            let _ = folder;
            manifest.push_str(&format!("<item id=\"c{}\" href=\"{file}\" media-type=\"application/xhtml+xml\"/>\n", i + 1));
            spine.push_str(&format!("<itemref idref=\"c{}\"/>\n", i + 1));
            nav.push_str(&format!("<li><a href=\"{file}\">{}</a></li>\n", reader::xml_escape(&a.title)));
            ncx.push_str(&format!(
                "<navPoint id=\"n{n}\" playOrder=\"{n}\"><navLabel><text>{}</text></navLabel><content src=\"{file}\"/></navPoint>\n",
                reader::xml_escape(&a.title),
                n = i + 1
            ));
            count += 1;
        }
        if count == 0 {
            drop(zip);
            let _ = std::fs::remove_file(dest);
            bail!("None of these articles has text to put in a book");
        }
        let uid = format!("urn:sitestow:{}", random_token());
        let title = reader::xml_escape(book_title);
        zip.start_file("OEBPS/nav.xhtml", deflated)?;
        zip.write_all(
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\
                 <head><title>{title}</title></head><body><nav epub:type=\"toc\" id=\"toc\"><h1>Contents</h1><ol>\n{nav}</ol></nav></body></html>"
            )
            .as_bytes(),
        )?;
        zip.start_file("OEBPS/toc.ncx", deflated)?;
        zip.write_all(
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\
                 <head><meta name=\"dtb:uid\" content=\"{uid}\"/></head><docTitle><text>{title}</text></docTitle><navMap>\n{ncx}</navMap></ncx>"
            )
            .as_bytes(),
        )?;
        zip.start_file("OEBPS/content.opf", deflated)?;
        zip.write_all(
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"uid\">\
                 <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:identifier id=\"uid\">{uid}</dc:identifier>\
                 <dc:title>{title}</dc:title><dc:language>en</dc:language><dc:creator>Sitestow reading list</dc:creator>\
                 <meta property=\"dcterms:modified\">{modified}</meta></metadata>\
                 <manifest><item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\
                 <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\
                 <item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>\n{manifest}</manifest>\
                 <spine toc=\"ncx\">\n{spine}</spine></package>",
                modified = super::archive::iso_date(now_secs()),
            )
            .as_bytes(),
        )?;
        zip.finish()?;
        Ok(count)
    }

    // ------------------------------------------------------------------ sign-in

    fn cookies_folder(&self) -> PathBuf {
        super::registry::data_dir().join("reading")
    }

    pub fn cookies(&self) -> Vec<browser::Cookie> {
        browser::saved_cookies(&self.cookies_folder())
    }

    pub fn sign_in_start(&self, url_text: &str) -> Result<()> {
        let url = clean_url(url_text)?;
        let mut slot = self.sign_in.lock().unwrap();
        if let Some(old) = slot.take() {
            let _ = old.finish();
        }
        *slot = Some(SignIn::start(0, url.as_str())?);
        self.put("signin_host", url.host_str().unwrap_or(""))?;
        Ok(())
    }

    /// Keep the sign-in from the window (for that site only) and close it.
    pub fn sign_in_finish(&self) -> Result<u32> {
        let session = self.sign_in.lock().unwrap().take().ok_or_else(|| anyhow!("No sign-in window is open"))?;
        let host = self.setting("signin_host").unwrap_or_default();
        let cookies: Vec<browser::Cookie> = session.finish().into_iter().filter(|c| c.belongs_to(std::slice::from_ref(&host))).collect();
        if cookies.is_empty() {
            bail!("The site didn't keep a sign-in. Sign in again and click Done while the window is still open.");
        }
        let n = cookies.len() as u32;
        let mut all: Vec<browser::Cookie> = self.cookies().into_iter().filter(|c| !c.belongs_to(std::slice::from_ref(&host))).collect();
        all.extend(cookies);
        browser::save_cookies(&self.cookies_folder(), &all)?;
        Ok(n)
    }

    pub fn sign_in_cancel(&self) {
        if let Some(s) = self.sign_in.lock().unwrap().take() {
            let _ = s.finish();
        }
    }

    /// The sites a sign-in is kept for.
    pub fn signed_in_sites(&self) -> Vec<String> {
        let mut sites: Vec<String> = self.cookies().iter().map(|c| base_site(&c.domain)).collect();
        sites.sort();
        sites.dedup();
        sites
    }

    pub fn forget_sign_in(&self, site: &str) -> Result<()> {
        let keep: Vec<browser::Cookie> = self.cookies().into_iter().filter(|c| base_site(&c.domain) != site).collect();
        if keep.is_empty() {
            browser::forget_cookies(&self.cookies_folder());
        } else {
            browser::save_cookies(&self.cookies_folder(), &keep)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ settings

    pub fn prefs(&self) -> ReaderPrefs {
        let f = |k: &str, d: f64| self.setting(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        ReaderPrefs {
            font_size: f("font_size", 19.0),
            serif: self.setting("serif").map(|v| v == "1").unwrap_or(true),
            width: f("width", 720.0),
            theme: f("theme", 0.0) as i32,
            line_height: f("line_height", 1.6),
            speech_rate: f("speech_rate", 0.0) as i32,
        }
    }

    pub fn save_prefs(&self, p: &ReaderPrefs) -> Result<()> {
        self.put("font_size", &p.font_size.to_string())?;
        self.put("serif", if p.serif { "1" } else { "0" })?;
        self.put("width", &p.width.to_string())?;
        self.put("theme", &p.theme.to_string())?;
        self.put("line_height", &p.line_height.to_string())?;
        self.put("speech_rate", &p.speech_rate.clamp(-10, 10).to_string())?;
        Ok(())
    }

    /// The secret in the browser bookmark, so only it can add to the list.
    pub fn token(&self) -> String {
        if let Some(t) = self.setting("token").filter(|t| t.len() >= 16) {
            return t;
        }
        let t = random_token();
        let _ = self.put("token", &t);
        t
    }

    // ------------------------------------------------------------------ reading aloud

    /// Read the article aloud with Windows' voice, from a block on.
    pub fn speak(&self, id: i64, from_block: u32) -> Result<()> {
        self.stop_speaking();
        let content = self.content(id)?;
        let mut text = String::new();
        if from_block == 0 {
            text.push_str(&content.article.title);
            text.push_str(".\n\n");
        }
        for b in content.blocks.iter().skip(from_block as usize) {
            match b.kind {
                BlockKind::Image | BlockKind::Rule | BlockKind::Code => {}
                _ => {
                    text.push_str(&reader::block_text(b));
                    text.push_str("\n\n");
                }
            }
        }
        if text.trim().is_empty() {
            bail!("This article has no text to read aloud");
        }
        let file = super::registry::data_dir().join("speech.txt");
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(text.as_bytes());
        std::fs::write(&file, bytes)?;
        let rate = self.prefs().speech_rate.clamp(-10, 10);
        let path = file.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             $s.Rate = {rate}; $s.Speak([IO.File]::ReadAllText('{path}'))"
        );
        let child = super::util::hidden_command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .spawn()
            .map_err(|e| anyhow!("Couldn't start reading aloud: {e}"))?;
        *self.speech.lock().unwrap() = Some(child);
        Ok(())
    }

    pub fn stop_speaking(&self) {
        if let Some(mut c) = self.speech.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn speaking(&self) -> bool {
        let mut slot = self.speech.lock().unwrap();
        match slot.as_mut() {
            Some(c) => match c.try_wait() {
                Ok(None) => true,
                _ => {
                    *slot = None;
                    false
                }
            },
            None => false,
        }
    }
}

fn base_site(domain: &str) -> String {
    let d = domain.trim_start_matches('.').to_ascii_lowercase();
    let parts: Vec<&str> = d.split('.').collect();
    if parts.len() <= 2 {
        return d;
    }
    let second = parts[parts.len() - 2];
    let take = if second.len() <= 3 && parts[parts.len() - 1].len() == 2 { 3 } else { 2 };
    parts[parts.len() - take..].join(".")
}

fn short_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "the site took too long to answer".into()
    } else if e.is_connect() {
        "couldn't connect to the site".into()
    } else {
        let s = e.to_string();
        reader::cut(&s, 160)
    }
}

fn render_with_browser(url: &str, cookies: &[browser::Cookie]) -> Result<String> {
    let b = browser::Browser::launch(true, None)?;
    let _ = b.set_cookies(cookies);
    let stop = AtomicBool::new(false);
    let r = b.render(url, Some(super::crawler::BROWSER_UA), &stop);
    b.close();
    r
}

// ------------------------------------------------------------------------------ the local server

fn html_page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><title>{t}</title>\
         <body style=\"font-family:system-ui,sans-serif;margin:2em;line-height:1.5;color:#222\">{body}</body>",
        t = reader::xml_escape(title)
    )
}

/// `/read/…` on the local server: saving from the browser bookmark and serving articles.
/// Returns (status, content type, body), or a file to send.
pub fn serve(path_and_query: &str) -> Result<Result<(u16, &'static str, String), PathBuf>> {
    let r = get()?;
    let u = Url::parse(&format!("http://local/{path_and_query}"))?;
    let path = u.path().trim_start_matches('/').to_string();
    let q: HashMap<String, String> = u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    let token_ok = q.get("t").is_some_and(|t| *t == r.token());
    match path.as_str() {
        "save" => {
            if !token_ok {
                return Ok(Ok((403, "text/html; charset=utf-8", html_page("Not allowed", "<h2>This bookmark is out of date</h2><p>Open Sitestow's reading list and set up saving from the browser again.</p>"))));
            }
            let target = q.get("u").cloned().unwrap_or_default();
            let body = match r.add(&target, &[]) {
                Ok((a, new)) => {
                    r.emit(a.id);
                    let what = if new { "Saved to your reading list" } else { "Already in your reading list" };
                    format!(
                        "<h2 style=\"color:#0b6e57\">✓ {what}</h2><p style=\"color:#555;word-break:break-all\">{}</p>\
                         <script>setTimeout(function(){{window.close()}},1400)</script>",
                        reader::xml_escape(&a.url)
                    )
                }
                Err(e) => format!("<h2>Couldn't save this page</h2><p>{}</p>", reader::xml_escape(&e.to_string())),
            };
            Ok(Ok((200, "text/html; charset=utf-8", html_page("Sitestow", &body))))
        }
        "setup" => {
            if !token_ok {
                return Ok(Ok((403, "text/html; charset=utf-8", html_page("Not allowed", "<h2>Open this page from Sitestow</h2>"))));
            }
            let port = super::server::port().unwrap_or(0);
            let js = bookmarklet_code(port, &r.token());
            let body = format!(
                "<h1>Save to Sitestow from your browser</h1>\
                 <p>Drag this button to your bookmarks bar (press <b>Ctrl+Shift+B</b> if the bar is hidden):</p>\
                 <p><a href=\"{}\" style=\"display:inline-block;padding:.6em 1.2em;border-radius:2em;background:#0f9d7a;color:#fff;\
                 text-decoration:none;font-weight:600\" onclick=\"alert('Drag me to the bookmarks bar instead of clicking.');return false\">\
                 + Save to Sitestow</a></p>\
                 <p>Then, on any article, click <b>Save to Sitestow</b>. A small window confirms it and closes. Sitestow must be open.</p>",
                reader::xml_escape(&js)
            );
            Ok(Ok((200, "text/html; charset=utf-8", html_page("Save to Sitestow", &body))))
        }
        _ => {
            // `/read/<id>/<file>`: an article's saved page.
            let (id, rest) = path.split_once('/').unwrap_or((path.as_str(), ""));
            let Ok(id) = id.parse::<i64>() else { bail!("not found") };
            let a = r.article(id)?;
            if a.folder.is_empty() {
                bail!("not found");
            }
            let file = super::server::resolve(Path::new(&a.folder), rest).ok_or_else(|| anyhow!("not found"))?;
            Ok(Err(file))
        }
    }
}

pub fn bookmarklet_code(port: u16, token: &str) -> String {
    format!(
        "javascript:(function(){{window.open('http://127.0.0.1:{port}/read/save?t={token}&u='+encodeURIComponent(location.href),'sitestow','width=460,height=220')}})()"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_addresses() {
        let u = clean_url("https://ex.com/a?utm_source=x&id=3&fbclid=9#top").unwrap();
        assert_eq!(u.as_str(), "https://ex.com/a?id=3");
        assert_eq!(clean_url("ex.com/p?utm_medium=y").unwrap().as_str(), "https://ex.com/p");
        assert!(clean_url("hello").is_err());
    }

    #[test]
    fn reads_exports() {
        let pocket = "title,url,time_added,tags,status\n\"A, title\",https://a.com/1,1700000000,news|tech,unread\nB,https://b.com/2,1700000001,,archive\n";
        let p = parse_csv(pocket);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].title, "A, title");
        assert_eq!(p[0].tags, vec!["news", "tech"]);
        assert_eq!(p[0].added, Some(1_700_000_000));
        assert!(!p[0].archived && p[1].archived);
        let insta = "URL,Title,Selection,Folder,Timestamp,Tags\nhttps://c.com/x,C,,Archive,1600000000,\"[\"\"t1\"\"]\"\n";
        let i = parse_csv(insta);
        assert_eq!(i.len(), 1);
        assert!(i[0].archived);
        assert_eq!(i[0].tags, vec!["t1"]);
        let html = "<h1>Unread</h1><ul><li><a href=\"https://d.com/\" time_added=\"1600000000\" tags=\"x,y\">D &amp; d</a></li></ul>\
                    <h1>Read Archive</h1><ul><li><a href=\"https://e.com/\">E</a></li></ul>";
        let h = parse_html(html);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].title, "D & d");
        assert_eq!(h[0].tags, vec!["x", "y"]);
        assert!(!h[0].archived && h[1].archived);
        let json = r#"[{"url":"https://f.com/","title":"F","labels":[{"name":"L"}],"state":"Archived","savedAt":"2024-03-01T10:00:00.000Z"},
                       {"url":"https://g.com/","title":"G","tags":["a"],"is_archived":0,"is_starred":1}]"#;
        let j = parse_json(json);
        assert_eq!(j.len(), 2);
        assert!(j[0].archived && j[0].tags == vec!["L"]);
        assert_eq!(j[0].added, Some(1_709_287_200));
        assert!(j[1].favourite && !j[1].archived);
        assert_eq!(parse_text("see https://h.com/a, and http://i.org/b.").len(), 2);
    }

    #[test]
    fn dates() {
        assert_eq!(iso_to_secs("1970-01-02"), Some(86_400));
        assert_eq!(super::super::archive::iso_date(iso_to_secs("2026-12-24T08:30:05Z").unwrap()), "2026-12-24T08:30:05Z");
    }
}
