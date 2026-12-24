//! Copying a website: fetch pages and files politely, save them, follow their links, then
//! rebuild every page's links so the copy works offline.
//!
//! One coordinator thread (the caller) owns the project's database and decides what to
//! fetch next. Worker threads only download. Links are rewritten in a separate build pass
//! once every file's final name is known, so a stopped copy is still browsable.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use reqwest::blocking::Client;
use reqwest::header;
use url::Url;

use super::browser::{self, Browser};
use super::links::{self, LinkKind};
use super::names::{self, ContentClass};
use super::robots::Robots;
use super::scope::{Scope, Verdict};
use super::search;
use super::store::{self, DoneRecord, Store, Task};
use super::util::{fnv64, human_size, now_secs};
use crate::api::types::{CopyProgress, CopySettings, ProjectState, SavedFile, SpeedMode};

pub const AGENT_NAME: &str = "Sitestow";
pub const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// Pages and stylesheets are kept in memory for link processing; beyond this they're saved as-is.
const MAX_PARSE_BYTES: u64 = 40 * 1024 * 1024;
const MAX_RETRIES: u32 = 2;

pub fn user_agent(s: &CopySettings) -> String {
    if s.browser_identity {
        BROWSER_UA.to_string()
    } else {
        format!(
            "Mozilla/5.0 (compatible; {AGENT_NAME}/{}; +https://github.com/EdwardSerfontein/sitestow)",
            env!("CARGO_PKG_VERSION")
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// Start, or carry on where the last run stopped.
    Continue,
    /// Check every copied address again and fetch what changed.
    Update,
}

pub struct Job {
    pub project_id: i64,
    pub folder: PathBuf,
    pub start_urls: Vec<String>,
    pub settings: CopySettings,
    pub stop: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub state: ProjectState,
    pub message: String,
}

/// (connections, pause between requests to one site)
fn pace(speed: SpeedMode) -> (usize, Duration) {
    match speed {
        SpeedMode::Gentle => (2, Duration::from_millis(500)),
        SpeedMode::Normal => (4, Duration::from_millis(100)),
        SpeedMode::Fast => (8, Duration::ZERO),
    }
}

// ------------------------------------------------------------------------------ fetching

enum Body {
    Memory(Vec<u8>),
    File(PathBuf, u64), // path, size
}

enum Fetched {
    /// `hash` is of the bytes the server sent, even when a browser rendered the page.
    Ok { status: u16, mime: String, etag: Option<String>, modified: Option<String>, body: Body, hash: u64, rendered: bool },
    NotModified,
    Redirect { status: u16, location: String },
    Http { status: u16 },
    Network(String),
    TooLarge(u64),
    Blocked,
    Stopped,
}

struct Shared {
    client: Client,
    robots: Mutex<HashMap<String, Arc<Robots>>>,
    obey_robots: bool,
    max_file: u64,
    tmp: PathBuf,
    received: AtomicU64,
    stop: Arc<AtomicBool>,
    /// Browser mode's browser, when it is on and one could be started.
    browser: Option<Browser>,
    render_problem: Mutex<Option<String>>,
}

fn host_of(url: &Url) -> String {
    match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or("")),
        None => url.host_str().unwrap_or("").to_string(),
    }
}

fn robots_for(shared: &Shared, url: &Url) -> Arc<Robots> {
    let host = host_of(url);
    if let Some(r) = shared.robots.lock().unwrap().get(&host) {
        return r.clone();
    }
    let robots_url = format!("{}://{host}/robots.txt", url.scheme());
    let text = shared
        .client
        .get(&robots_url)
        .timeout(Duration::from_secs(15))
        .send()
        .ok()
        .filter(|r| r.status().is_success())
        .and_then(|r| r.text().ok())
        .unwrap_or_default();
    let parsed = Arc::new(Robots::parse(&text, AGENT_NAME));
    shared.robots.lock().unwrap().insert(host, parsed.clone());
    parsed
}

fn header_str(h: &header::HeaderMap, name: header::HeaderName) -> Option<String> {
    h.get(name).and_then(|v| v.to_str().ok()).map(|s| s.to_string())
}

/// Guess a type from the address when the server doesn't say.
fn guess_mime(url: &Url) -> String {
    let ext = url.path().rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn fetch(shared: &Shared, task: &Task) -> Fetched {
    let Ok(url) = Url::parse(&task.url) else { return Fetched::Http { status: 400 } };
    if shared.obey_robots && url.path() != "/robots.txt" {
        let path_q = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_string(),
        };
        if !robots_for(shared, &url).allows(&path_q) {
            return Fetched::Blocked;
        }
    }
    let mut req = shared.client.get(url.clone());
    if let Some(p) = &task.parent {
        req = req.header(header::REFERER, p);
    }
    if task.had_local {
        if let Some(e) = &task.etag {
            req = req.header(header::IF_NONE_MATCH, e);
        }
        if let Some(m) = &task.modified {
            req = req.header(header::IF_MODIFIED_SINCE, m);
        }
    }
    let mut resp = match req.send() {
        Ok(r) => r,
        Err(e) => return Fetched::Network(network_reason(&e)),
    };
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    if status == 304 {
        return Fetched::NotModified;
    }
    if (300..400).contains(&status) {
        return match header_str(&headers, header::LOCATION) {
            Some(location) => Fetched::Redirect { status, location },
            None => Fetched::Http { status },
        };
    }
    if !(200..300).contains(&status) {
        return Fetched::Http { status };
    }
    let mime = header_str(&headers, header::CONTENT_TYPE).unwrap_or_else(|| guess_mime(&url));
    let etag = header_str(&headers, header::ETAG);
    let modified = header_str(&headers, header::LAST_MODIFIED);
    if shared.max_file > 0 {
        if let Some(len) = resp.content_length() {
            if len > shared.max_file {
                return Fetched::TooLarge(len);
            }
        }
    }
    let class = names::classify(&mime);
    let in_memory = matches!(class, ContentClass::Html | ContentClass::Css);
    let mut buf = vec![0u8; 64 * 1024];
    let mut hash_state: u64 = 0xcbf2_9ce4_8422_2325;
    let mut size: u64 = 0;
    let mut mem: Vec<u8> = Vec::new();
    let tmp_path = shared.tmp.join(format!("{}.part", task.id));
    let mut file = if in_memory {
        None
    } else {
        match std::fs::File::create(&tmp_path) {
            Ok(f) => Some(std::io::BufWriter::new(f)),
            Err(e) => return Fetched::Network(format!("Couldn't write the file ({e})")),
        }
    };
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Fetched::Stopped;
        }
        let n = match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&tmp_path);
                return Fetched::Network(format!("The download broke off ({})", short(&e.to_string())));
            }
        };
        size += n as u64;
        shared.received.fetch_add(n as u64, Ordering::Relaxed);
        if shared.max_file > 0 && size > shared.max_file {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Fetched::TooLarge(size);
        }
        for b in &buf[..n] {
            hash_state ^= *b as u64;
            hash_state = hash_state.wrapping_mul(0x0000_0100_0000_01b3);
        }
        match file.as_mut() {
            Some(f) => {
                if let Err(e) = f.write_all(&buf[..n]) {
                    drop(file);
                    let _ = std::fs::remove_file(&tmp_path);
                    return Fetched::Network(format!("Couldn't write the file ({e})"));
                }
            }
            None => {
                mem.extend_from_slice(&buf[..n]);
                if size > MAX_PARSE_BYTES {
                    // Too big to process links in; save it like any other file.
                    let mut f = match std::fs::File::create(&tmp_path) {
                        Ok(f) => std::io::BufWriter::new(f),
                        Err(e) => return Fetched::Network(format!("Couldn't write the file ({e})")),
                    };
                    let _ = f.write_all(&mem);
                    mem = Vec::new();
                    file = Some(f);
                }
            }
        }
    }
    let mut mime = mime;
    let mut rendered = false;
    let body = match file {
        Some(mut f) => {
            if f.flush().is_err() {
                return Fetched::Network("Couldn't write the file".into());
            }
            Body::File(tmp_path, size)
        }
        None => {
            if class == ContentClass::Html {
                if let Some(b) = &shared.browser {
                    match b.render(url.as_str(), Some(BROWSER_UA), &shared.stop) {
                        Ok(html) => {
                            mem = html.into_bytes();
                            mime = "text/html; charset=utf-8".into();
                            rendered = true;
                        }
                        Err(e) => {
                            if shared.stop.load(Ordering::Relaxed) {
                                return Fetched::Stopped;
                            }
                            // Keep the page as the server sent it.
                            let mut p = shared.render_problem.lock().unwrap();
                            if p.is_none() {
                                *p = Some(format!("{e:#}"));
                            }
                        }
                    }
                }
            }
            Body::Memory(mem)
        }
    };
    Fetched::Ok { status, mime, etag, modified, body, hash: hash_state, rendered }
}

fn short(s: &str) -> String {
    let s = s.lines().next().unwrap_or(s);
    if s.chars().count() > 120 {
        format!("{}…", s.chars().take(120).collect::<String>())
    } else {
        s.to_string()
    }
}

fn network_reason(e: &reqwest::Error) -> String {
    let text = format!("{e:?}").to_ascii_lowercase();
    if e.is_timeout() {
        "The site took too long to answer".into()
    } else if text.contains("dns") || text.contains("resolve") || text.contains("no such host") {
        "The site's address couldn't be found".into()
    } else if text.contains("certificate") {
        "The site's security certificate isn't valid".into()
    } else if e.is_connect() {
        "Couldn't connect to the site".into()
    } else {
        short(&e.to_string())
    }
}

pub fn http_reason(status: u16) -> String {
    match status {
        400 => "The site rejected the request (400)".into(),
        401 => "Needs a sign-in (401)".into(),
        403 => "The site refused access (403)".into(),
        404 => "Not found on the site (404)".into(),
        410 => "Removed from the site (410)".into(),
        429 => "The site asked to slow down (429)".into(),
        s if s >= 500 => format!("The site had an error ({s})"),
        s => format!("The site answered {s}"),
    }
}

fn build_client(s: &CopySettings, cookies: &[browser::Cookie]) -> Result<Client> {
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
        .user_agent(user_agent(s))
        .default_headers(headers)
        .cookie_provider(jar)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
        .build()?)
}

// ------------------------------------------------------------------------------ the run

struct Run<'a> {
    job: &'a Job,
    store: Store,
    scope: Scope,
    run: i64,
    mode: RunMode,
    known: HashMap<String, i64>,
    queue: VecDeque<Task>,
    planned_pages: u32,
    counts: store::Counts,
    recent: VecDeque<SavedFile>,
    note: String,
}

impl Run<'_> {
    /// Decide about one link found on a page (or a redirect target) and remember it.
    fn consider(&mut self, url: &str, kind: LinkKind, depth: u32, parent: Option<(i64, &str)>) -> Result<()> {
        if kind == LinkKind::Reference || self.known.contains_key(url) {
            return Ok(());
        }
        let Ok(parsed) = Url::parse(url) else { return Ok(()) };
        let db_kind = if kind == LinkKind::Page { store::KIND_PAGE } else { store::KIND_ASSET };
        let mut verdict = self.scope.check(&parsed, kind, depth);
        let mut skip_kind = store::SKIP_SCOPE;
        if verdict == Verdict::Take && kind == LinkKind::Page {
            let max = self.job.settings.max_pages;
            if max > 0 && self.planned_pages >= max {
                verdict = Verdict::Skip(format!("Over the {max}-page limit"));
                skip_kind = store::SKIP_LIMIT;
            }
        }
        let parent_id = parent.map(|p| p.0);
        match verdict {
            Verdict::Take => {
                let id = self.store.insert(url, db_kind, depth, parent_id, store::QUEUED, None, None)?;
                self.known.insert(url.to_string(), id);
                if kind == LinkKind::Page {
                    self.planned_pages += 1;
                }
                self.counts.queued += 1;
                self.queue.push_back(Task {
                    id,
                    url: url.to_string(),
                    kind: db_kind,
                    depth,
                    parent: parent.map(|p| p.1.to_string()),
                    etag: None,
                    modified: None,
                    had_local: false,
                    attempts: 0,
                });
            }
            Verdict::Skip(reason) => {
                let id = self.store.insert(url, db_kind, depth, parent_id, store::SKIPPED, Some(&reason), Some(skip_kind))?;
                self.known.insert(url.to_string(), id);
                self.counts.skipped += 1;
            }
        }
        Ok(())
    }

    fn saved(&mut self, url: &str, local: &str, size: u64, is_page: bool) {
        self.recent.push_front(SavedFile { url: url.into(), local_path: local.into(), size: size as i64, is_page });
        self.recent.truncate(12);
    }

    /// Settle the file name for a download and make sure its folder exists.
    fn place(&mut self, task: &Task, url: &Url, mime: &str) -> Result<(String, PathBuf)> {
        let candidate = names::local_path(url, mime);
        let previous = self.store.local_of(task.id);
        let local = match previous {
            // Keep the name an earlier run gave it, unless the file's type changed.
            Some(p) if p.rsplit('.').next() == candidate.rsplit('.').next() => p,
            _ => self.store.claim_local(&candidate, task.id)?,
        };
        let path = self.job.folder.join(&local);
        if let Some(dir) = path.parent() {
            if std::fs::create_dir_all(dir).is_err() || path.is_dir() {
                // A file is in the way of a folder (or the reverse): use a flat name instead.
                let ext = candidate.rsplit_once('.').map(|(_, e)| e).unwrap_or("bin");
                let flat = format!("{}/_files/{:016x}.{ext}", names::host_folder(url), fnv64(url.as_str().as_bytes()));
                let local = self.store.claim_local(&flat, task.id)?;
                let path = self.job.folder.join(&local);
                std::fs::create_dir_all(path.parent().unwrap())?;
                return Ok((local, path));
            }
        }
        Ok((local, path))
    }

    /// A start page with almost no words but scripts is probably built by JavaScript:
    /// remember to suggest browser mode.
    fn check_scripted(&self, bytes: &[u8], enc: &'static encoding_rs::Encoding) {
        let lower_has_script = bytes.windows(7).any(|w| w.eq_ignore_ascii_case(b"<script"));
        if !lower_has_script {
            return;
        }
        let (_, text) = search::page_text(bytes, enc);
        if text.chars().filter(|c| c.is_alphanumeric()).count() < 120 {
            let _ = self.store.set_meta("hint_scripts", "1");
        }
    }

    fn change_for(&self, task: &Task, hash: u64) -> i64 {
        if self.mode != RunMode::Update || !task.had_local {
            return store::CHANGE_ADDED;
        }
        match self.store.hash_of(task.id) {
            Some(h) if h == format!("{hash:016x}") => store::CHANGE_NONE,
            _ => store::CHANGE_CHANGED,
        }
    }

    fn handle(&mut self, mut task: Task, result: Fetched, retry_at: &mut HashMap<String, Instant>) -> Result<()> {
        let url = Url::parse(&task.url)?;
        match result {
            Fetched::Stopped => {
                // Still queued in the database; the next run picks it up.
            }
            Fetched::Ok { status, mime, etag, modified, body, hash, rendered } => {
                self.counts.queued = self.counts.queued.saturating_sub(1);
                let class = names::classify(&mime);
                let (local, path) = self.place(&task, &url, &mime)?;
                let is_page = class == ContentClass::Html;
                let change = self.change_for(&task, hash);
                if change == store::CHANGE_CHANGED && self.job.settings.keep_versions && path.is_file() {
                    // Keep what the copy showed before this update.
                    let old = store::versions_dir(&self.job.folder, self.run).join(&local);
                    if let Some(dir) = old.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    if std::fs::rename(&path, &old).is_err() {
                        let _ = std::fs::copy(&path, &old);
                    }
                }
                let (size, raw) = match body {
                    Body::Memory(bytes) => {
                        let found = match class {
                            ContentClass::Html => {
                                let enc = links::html_encoding(&mime, &bytes);
                                if task.depth == 0 && !rendered && !self.job.settings.render_scripts {
                                    self.check_scripted(&bytes, enc);
                                }
                                links::process_html_with(&bytes, &url, enc, None, rendered).0
                            }
                            ContentClass::Css => links::process_css(&bytes, &url, None).0,
                            _ => Vec::new(),
                        };
                        // The original goes to disk now (so the copy is usable even if
                        // stopped); the build pass rewrites its links later.
                        std::fs::write(&path, &bytes).with_context(|| format!("saving {local}"))?;
                        self.store.begin();
                        for f in &found {
                            let depth = if f.kind == LinkKind::Page { task.depth + 1 } else { task.depth };
                            self.consider(&f.url, f.kind, depth, Some((task.id, &task.url)))?;
                        }
                        self.store.commit();
                        (bytes.len() as u64, Some(bytes))
                    }
                    Body::File(tmp, size) => {
                        let _ = std::fs::remove_file(&path);
                        if std::fs::rename(&tmp, &path).is_err() {
                            std::fs::copy(&tmp, &path).with_context(|| format!("saving {local}"))?;
                            let _ = std::fs::remove_file(&tmp);
                        }
                        (size, None)
                    }
                };
                self.store.mark_done(
                    task.id,
                    &DoneRecord {
                        status,
                        mime: &mime,
                        size,
                        etag: etag.as_deref(),
                        modified: modified.as_deref(),
                        local: &local,
                        raw: raw.as_deref(),
                        hash,
                        change,
                        run: self.run,
                        is_page,
                        rendered,
                    },
                )?;
                self.counts.files += 1;
                self.counts.bytes += size;
                if is_page {
                    self.counts.pages += 1;
                }
                self.saved(&task.url, &local, size, is_page);
            }
            Fetched::NotModified => {
                self.counts.queued = self.counts.queued.saturating_sub(1);
                self.store.mark_unchanged(task.id, self.run)?;
                self.counts.files += 1;
            }
            Fetched::Redirect { status, location } => {
                self.counts.queued = self.counts.queued.saturating_sub(1);
                let Ok(target) = url.join(location.trim()) else {
                    self.store.mark_failed(task.id, Some(status), "The site sent a broken redirect", self.run)?;
                    self.counts.failed += 1;
                    return Ok(());
                };
                let target_key = links::key(&target);
                self.store.mark_redirect(task.id, status, &target_key, self.run)?;
                if task.depth == 0 && task.kind == store::KIND_PAGE && !self.scope.same_site(&target) {
                    // The start address moved (http → https, example.com → www.example.com):
                    // the new place is the site now.
                    self.scope.add_start(&target);
                    let mut extra: Vec<String> = self
                        .store
                        .meta("extra_starts")
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_default();
                    extra.push(target_key.clone());
                    self.store.set_meta("extra_starts", &serde_json::to_string(&extra)?)?;
                }
                let kind = if task.kind == store::KIND_PAGE { LinkKind::Page } else { LinkKind::Asset };
                if task.depth == 0 && !self.known.contains_key(&target_key) {
                    // Always follow where a start address leads, whatever the scope says.
                    let id = self.store.insert(&target_key, task.kind, 0, Some(task.id), store::QUEUED, None, None)?;
                    self.known.insert(target_key.clone(), id);
                    self.counts.queued += 1;
                    self.queue.push_front(Task { id, url: target_key, depth: 0, parent: task.parent.clone(), etag: None, modified: None, had_local: false, attempts: 0, kind: task.kind });
                } else {
                    let parent_url = task.parent.clone().unwrap_or_default();
                    self.consider(&target_key, kind, task.depth, Some((task.id, &parent_url)))?;
                }
            }
            Fetched::Http { status } => {
                if matches!(status, 429 | 500 | 502 | 503 | 504) && task.attempts < MAX_RETRIES {
                    task.attempts += 1;
                    let wait = Duration::from_secs(if status == 429 { 30 } else { 5 } * task.attempts as u64);
                    retry_at.insert(host_of(&url), Instant::now() + wait);
                    self.queue.push_back(task);
                    return Ok(());
                }
                self.counts.queued = self.counts.queued.saturating_sub(1);
                if self.mode == RunMode::Update && task.had_local && matches!(status, 404 | 410) {
                    self.store.mark_gone(task.id, status, self.run)?;
                    self.counts.files += 1;
                } else {
                    self.store.mark_failed(task.id, Some(status), &http_reason(status), self.run)?;
                    self.counts.failed += 1;
                }
            }
            Fetched::Network(reason) => {
                if task.attempts < MAX_RETRIES {
                    task.attempts += 1;
                    retry_at.insert(host_of(&url), Instant::now() + Duration::from_secs(3 * task.attempts as u64));
                    self.queue.push_back(task);
                    return Ok(());
                }
                self.counts.queued = self.counts.queued.saturating_sub(1);
                self.store.mark_failed(task.id, None, &reason, self.run)?;
                self.counts.failed += 1;
            }
            Fetched::TooLarge(size) => {
                self.counts.queued = self.counts.queued.saturating_sub(1);
                let note = format!("Larger than your {} MB file limit", self.job.settings.max_file_mb);
                self.store.mark_skipped(task.id, &note, store::SKIP_SIZE, Some(size))?;
                self.counts.skipped += 1;
            }
            Fetched::Blocked => {
                self.counts.queued = self.counts.queued.saturating_sub(1);
                self.store.mark_skipped(task.id, "The site's robots.txt asks programs not to copy this", store::SKIP_ROBOTS, None)?;
                self.counts.skipped += 1;
            }
        }
        Ok(())
    }
}

/// Copy (or update) a project. Blocks until the copy ends, is stopped or fails.
pub fn run(job: &Job, mode: RunMode, report: &dyn Fn(CopyProgress)) -> Result<Outcome> {
    let started = Instant::now();
    std::fs::create_dir_all(&job.folder)?;
    let store = Store::open(&job.folder)?;
    let tmp = store::state_dir(&job.folder).join("tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;

    let s = &job.settings;
    let starts: Vec<Url> = job.start_urls.iter().filter_map(|u| Url::parse(u).ok()).collect();
    if starts.is_empty() {
        anyhow::bail!("This copy has no valid start address");
    }
    let mut scope = Scope::new(&starts, s);
    let extra: Vec<String> = store.meta("extra_starts").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    for e in &extra {
        if let Ok(u) = Url::parse(e) {
            scope.add_start(&u);
        }
    }

    let first_run = store.is_empty();
    let mut run_no: i64 = store.meta("run").and_then(|v| v.parse().ok()).unwrap_or(0);
    if first_run || run_no == 0 || mode == RunMode::Update {
        run_no += 1;
        store.set_meta("run", &run_no.to_string())?;
    }
    if mode == RunMode::Update {
        store.reset_for_update()?;
        store.set_meta("last_update_run", &run_no.to_string())?;
        store.set_meta(&format!("run_date_{run_no}"), &now_secs().to_string())?;
    }
    if s.render_scripts {
        let _ = store.set_meta("hint_scripts", "");
    }
    // Browser mode turned on or off: pages must be fetched in full again to be saved the
    // new way, even where the site says they haven't changed.
    let render_mode = if s.render_scripts { "1" } else { "0" };
    if store.meta("render_mode").as_deref().unwrap_or("0") != render_mode {
        store.forget_page_validators()?;
        store.set_meta("render_mode", render_mode)?;
    }

    // A sign-in kept for this copy.
    let hosts: Vec<String> = starts.iter().filter_map(|u| u.host_str().map(|h| h.to_string())).collect();
    let cookies: Vec<browser::Cookie> =
        browser::saved_cookies(&job.folder).into_iter().filter(|c| c.belongs_to(&hosts)).collect();

    let mut render_problem = None;
    let browser = if s.render_scripts {
        report(progress_bare(job, ProjectState::Copying, "Starting the browser…"));
        match Browser::launch(true, None) {
            Ok(b) => {
                if let Err(e) = b.set_cookies(&cookies) {
                    render_problem = Some(format!("The sign-in couldn't be given to the browser ({e:#})"));
                }
                Some(b)
            }
            Err(e) => {
                render_problem = Some(format!("{e:#}"));
                None
            }
        }
    } else {
        None
    };

    let client = build_client(s, &cookies)?;
    let shared = Arc::new(Shared {
        client,
        robots: Mutex::new(HashMap::new()),
        obey_robots: s.obey_robots,
        max_file: s.max_file_mb as u64 * 1024 * 1024,
        tmp: tmp.clone(),
        received: AtomicU64::new(0),
        stop: job.stop.clone(),
        browser,
        render_problem: Mutex::new(render_problem),
    });

    let mut r = Run {
        job,
        store,
        scope,
        run: run_no,
        mode,
        known: HashMap::new(),
        queue: VecDeque::new(),
        planned_pages: 0,
        counts: Default::default(),
        recent: VecDeque::new(),
        note: String::new(),
    };
    r.known = r.store.all_urls()?;

    // Start addresses.
    r.store.begin();
    for u in &starts {
        let key = links::key(u);
        if !r.known.contains_key(&key) {
            let id = r.store.insert(&key, store::KIND_PAGE, 0, None, store::QUEUED, None, None)?;
            r.known.insert(key, id);
        }
    }
    // Addresses skipped before that the current settings would take.
    for (id, url, kind, depth, skip_kind, size) in r.store.skipped()? {
        let retake = match skip_kind {
            store::SKIP_ROBOTS => !s.obey_robots,
            store::SKIP_SIZE => s.max_file_mb == 0 || size.unwrap_or(u64::MAX) <= s.max_file_mb as u64 * 1024 * 1024,
            _ => Url::parse(&url).is_ok_and(|u| {
                let k = if kind == store::KIND_PAGE { LinkKind::Page } else { LinkKind::Asset };
                r.scope.check(&u, k, depth) == Verdict::Take
            }),
        };
        if retake {
            r.store.requeue(id)?;
        }
    }
    r.store.commit();
    r.planned_pages = r.store.planned_pages();

    // Pages listed in the sitemap, once.
    if s.use_sitemap && r.store.meta("sitemap_done").is_none() && s.scope != crate::api::types::ScopeMode::Page {
        report(progress(job, &r, ProjectState::Copying, 0, started, Vec::new(), "Reading the sitemap…".into()));
        let mut found = Vec::new();
        for start in &starts {
            let robots = robots_for(&shared, start);
            let mut maps = robots.sitemaps.clone();
            if maps.is_empty() {
                maps.push(format!("{}://{}/sitemap.xml", start.scheme(), host_of(start)));
            }
            let mut seen = 0;
            while let Some(m) = maps.pop() {
                seen += 1;
                if seen > 20 || found.len() > 20_000 {
                    break;
                }
                let Ok(resp) = shared.client.get(&m).send() else { continue };
                if !resp.status().is_success() {
                    continue;
                }
                let Ok(bytes) = resp.bytes() else { continue };
                for loc in links::sitemap_locations(&bytes) {
                    let lower = loc.to_ascii_lowercase();
                    if lower.ends_with(".xml") && lower.contains("sitemap") {
                        maps.push(loc);
                    } else if !lower.ends_with(".gz") {
                        found.push(loc);
                    }
                }
            }
        }
        r.store.begin();
        for loc in found {
            if let Ok(u) = Url::parse(&loc) {
                r.consider(&links::key(&u), LinkKind::Page, 1, None)?;
            }
        }
        r.store.commit();
        r.store.set_meta("sitemap_done", "1")?;
    }

    r.queue = r.store.queued()?.into();
    r.counts = r.store.counts();

    // Workers.
    let (conns, gap) = pace(s.speed);
    let (work_tx, work_rx) = mpsc::channel::<Task>();
    let work_rx = Arc::new(Mutex::new(work_rx));
    let (res_tx, res_rx) = mpsc::channel::<(Task, Fetched)>();
    let mut workers = Vec::new();
    for _ in 0..conns {
        let rx = work_rx.clone();
        let tx = res_tx.clone();
        let sh = shared.clone();
        workers.push(std::thread::spawn(move || loop {
            let task = match rx.lock().unwrap().recv() {
                Ok(t) => t,
                Err(_) => break,
            };
            let result = fetch(&sh, &task);
            if tx.send((task, result)).is_err() {
                break;
            }
        }));
    }
    drop(res_tx);

    let max_bytes = s.max_total_mb as u64 * 1024 * 1024;
    let max_time = (s.max_minutes > 0).then(|| Duration::from_secs(s.max_minutes as u64 * 60));
    let mut next_ok: HashMap<String, Instant> = HashMap::new();
    let mut retry_at: HashMap<String, Instant> = HashMap::new();
    let mut in_flight: HashMap<i64, String> = HashMap::new();
    let mut host_busy: HashMap<String, usize> = HashMap::new();
    let mut last_report = Instant::now() - Duration::from_secs(1);
    let mut speed_window: VecDeque<(Instant, u64)> = VecDeque::new();
    let mut stopped = false;
    let mut limit_note: Option<String> = None;

    loop {
        if job.stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        if let Some(t) = max_time {
            if started.elapsed() >= t {
                limit_note = Some(format!("Stopped at your {}-minute limit", s.max_minutes));
                break;
            }
        }
        if max_bytes > 0 && r.counts.bytes >= max_bytes {
            limit_note = Some(format!("Stopped at your {} size limit", human_size(max_bytes)));
            break;
        }

        // Hand out work, keeping each site's pace.
        let now = Instant::now();
        let mut i = 0;
        while in_flight.len() < conns && i < r.queue.len().min(400) {
            let task = &r.queue[i];
            let host = Url::parse(&task.url).map(|u| host_of(&u)).unwrap_or_default();
            let delay = shared
                .robots
                .lock()
                .unwrap()
                .get(&host)
                .and_then(|rb| rb.crawl_delay_secs)
                .map(|d| Duration::from_secs_f64(d.min(10.0)))
                .unwrap_or(Duration::ZERO)
                .max(gap);
            let ready = next_ok.get(&host).is_none_or(|t| *t <= now)
                && retry_at.get(&host).is_none_or(|t| *t <= now)
                && host_busy.get(&host).copied().unwrap_or(0) < conns;
            if ready {
                let task = r.queue.remove(i).unwrap();
                next_ok.insert(host.clone(), now + delay);
                *host_busy.entry(host).or_default() += 1;
                in_flight.insert(task.id, task.url.clone());
                if work_tx.send(task).is_err() {
                    break;
                }
            } else {
                i += 1;
            }
        }

        if in_flight.is_empty() && r.queue.is_empty() {
            break;
        }

        match res_rx.recv_timeout(Duration::from_millis(100)) {
            Ok((task, result)) => {
                in_flight.remove(&task.id);
                if let Ok(u) = Url::parse(&task.url) {
                    if let Some(n) = host_busy.get_mut(&host_of(&u)) {
                        *n = n.saturating_sub(1);
                    }
                }
                if let Err(e) = r.handle(task, result, &mut retry_at) {
                    // Most likely the disk is full or the folder went away: stop cleanly.
                    r.note = format!("Stopped: {e:#}");
                    stopped = true;
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if last_report.elapsed() >= Duration::from_millis(300) {
            last_report = Instant::now();
            let rx = shared.received.load(Ordering::Relaxed);
            speed_window.push_back((last_report, rx));
            while speed_window.len() > 1 && speed_window.front().is_some_and(|(t, _)| t.elapsed() > Duration::from_secs(3)) {
                speed_window.pop_front();
            }
            let speed = match (speed_window.front(), speed_window.back()) {
                (Some((t0, b0)), Some((t1, b1))) if t1 > t0 => ((b1 - b0) as f64 / (*t1 - *t0).as_secs_f64()) as u64,
                _ => 0,
            };
            let active: Vec<String> = in_flight.values().cloned().collect();
            report(progress(job, &r, ProjectState::Copying, speed, started, active, String::new()));
        }
    }

    // Wind down: ask workers to stop and collect what's already finished.
    if stopped || limit_note.is_some() {
        job.stop.store(true, Ordering::Relaxed);
        report(progress(job, &r, ProjectState::Building, 0, started, Vec::new(), "Finishing…".into()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !in_flight.is_empty() && Instant::now() < deadline {
            match res_rx.recv_timeout(Duration::from_millis(100)) {
                Ok((task, result)) => {
                    in_flight.remove(&task.id);
                    let _ = r.handle(task, result, &mut retry_at);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    drop(work_tx);
    // Workers exit once their current download returns; they're not waited for.
    drop(workers);

    // Build: rewrite links now that every saved file has its final name.
    build(job, &r.store, &|done, total| {
        let mut p = progress(job, &r, ProjectState::Building, 0, started, Vec::new(), "Linking the pages together…".into());
        p.build_done = done;
        p.build_total = total;
        report(p);
    })?;

    let _ = std::fs::remove_dir_all(&tmp);
    if let Some(b) = &shared.browser {
        b.close();
    }
    let render_note = shared.render_problem.lock().unwrap().clone();
    r.counts = r.store.counts();
    let took = format_duration(started.elapsed());
    let (state, message) = if !r.note.is_empty() {
        (ProjectState::Stopped, r.note.clone())
    } else if stopped {
        (ProjectState::Stopped, format!("Paused with {} addresses still to copy", r.counts.queued))
    } else if let Some(n) = limit_note {
        (ProjectState::Stopped, format!("{n}. Continue to copy the {} addresses left.", r.counts.queued))
    } else if mode == RunMode::Update {
        let [_, added, changed, gone] = r.store.changes(run_no, 0);
        (
            ProjectState::Complete,
            format!("Updated in {took}: {} new, {} changed, {} gone from the site", added.0, changed.0, gone.0),
        )
    } else {
        (ProjectState::Complete, format!("Copied in {took}"))
    };
    let message = match render_note {
        Some(n) if s.render_scripts => format!("{message}. Browser mode: {n}; some pages were saved as the site sent them."),
        _ => message,
    };
    r.store.set_meta("state", &format!("{state:?}"))?;
    r.store.set_meta("message", &message)?;
    let mut done = progress(job, &r, state, 0, started, Vec::new(), message.clone());
    done.queued = r.counts.queued;
    report(done);
    Ok(Outcome { state, message })
}

fn progress_bare(job: &Job, state: ProjectState, message: &str) -> CopyProgress {
    CopyProgress {
        project_id: job.project_id,
        state,
        pages: 0,
        files: 0,
        queued: 0,
        failed: 0,
        skipped: 0,
        bytes: 0,
        speed_bps: 0,
        elapsed_secs: 0,
        active: Vec::new(),
        recent: Vec::new(),
        message: message.into(),
        build_done: 0,
        build_total: 0,
    }
}

fn progress(job: &Job, r: &Run, state: ProjectState, speed: u64, started: Instant, active: Vec<String>, message: String) -> CopyProgress {
    CopyProgress {
        project_id: job.project_id,
        state,
        pages: r.counts.pages,
        files: r.counts.files,
        queued: r.counts.queued,
        failed: r.counts.failed,
        skipped: r.counts.skipped,
        bytes: r.counts.bytes as i64,
        speed_bps: speed as i64,
        elapsed_secs: started.elapsed().as_secs() as i64,
        active,
        recent: r.recent.iter().cloned().collect(),
        message,
        build_done: 0,
        build_total: 0,
    }
}

fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

/// Rewrite the links of every saved page and stylesheet to point at the saved copies, and
/// write the project's front page.
pub fn build(job: &Job, store: &Store, report: &dyn Fn(u32, u32)) -> Result<()> {
    let map = store.url_map()?;
    let ids = store.buildable()?;
    let total = ids.len() as u32;
    store.begin();
    store.clear_index()?;
    for (i, id) in ids.into_iter().enumerate() {
        if i % 25 == 0 {
            report(i as u32, total);
        }
        let Ok(o) = store.original(id) else { continue };
        let Ok(page_url) = Url::parse(&o.url) else { continue };
        let local = &o.local;
        let resolve = |u: &str| map.get(u).map(|target| names::relative_link(local, target));
        let out = match names::classify(&o.mime) {
            ContentClass::Html => {
                let enc = links::html_encoding(&o.mime, &o.bytes);
                let out = links::process_html_with(&o.bytes, &page_url, enc, Some(&resolve), o.rendered).1;
                let (title, text) = search::page_text(&o.bytes, enc);
                let _ = store.index_page(&o.url, local, &title, &text);
                declare_charset(out, enc.name())
            }
            ContentClass::Css => links::process_css(&o.bytes, &page_url, Some(&resolve)).1,
            _ => continue,
        };
        let path = job.folder.join(local);
        if let Err(e) = std::fs::write(&path, out) {
            store.commit();
            anyhow::bail!("Couldn't save {local}: {e}");
        }
    }
    store.set_meta("index_version", "1")?;
    store.commit();
    report(total, total);
    write_front_page(job, &map)?;
    Ok(())
}

/// Build the search index of a copy made before Sitestow could search.
pub fn ensure_index(store: &Store) -> Result<()> {
    if store.meta("index_version").is_some() {
        return Ok(());
    }
    store.begin();
    store.clear_index()?;
    for id in store.buildable()? {
        let Ok(o) = store.original(id) else { continue };
        if names::classify(&o.mime) == ContentClass::Html {
            let enc = links::html_encoding(&o.mime, &o.bytes);
            let (title, text) = search::page_text(&o.bytes, enc);
            let _ = store.index_page(&o.url, &o.local, &title, &text);
        }
    }
    store.set_meta("index_version", "1")?;
    store.commit();
    Ok(())
}

/// Pages often rely on the server's header for their character set. A saved page has no
/// header, so say it in the page itself (right after `<head>`) when it doesn't already.
pub fn declare_charset(page: Vec<u8>, charset: &str) -> Vec<u8> {
    let head_len = page.len().min(4096);
    let start = String::from_utf8_lossy(&page[..head_len]).to_ascii_lowercase();
    if start.contains("charset") && start.contains("<meta") {
        return page;
    }
    let after = |tag: &str| -> Option<usize> {
        let i = start.find(tag)?;
        let close = start[i..].find('>')?;
        Some(i + close + 1)
    };
    let at = after("<head").or_else(|| after("<html")).or_else(|| after("<!doctype")).unwrap_or(0);
    // The lowercase copy can differ in length only for non-ASCII text, which can't come
    // before these tags in a real page; stay safe anyway.
    let at = if at <= head_len && page.is_char_boundary_safe(at) { at } else { 0 };
    let mut out = Vec::with_capacity(page.len() + 40);
    out.extend_from_slice(&page[..at]);
    out.extend_from_slice(format!("<meta charset=\"{charset}\">").as_bytes());
    out.extend_from_slice(&page[at..]);
    out
}

trait SafeSplit {
    fn is_char_boundary_safe(&self, at: usize) -> bool;
}

impl SafeSplit for Vec<u8> {
    fn is_char_boundary_safe(&self, at: usize) -> bool {
        at <= self.len() && self[..at].iter().all(|b| b.is_ascii())
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `index.html` at the top of the project: opens the first start page.
fn write_front_page(job: &Job, map: &HashMap<String, String>) -> Result<()> {
    let entries: Vec<(String, String)> = job
        .start_urls
        .iter()
        .filter_map(|u| {
            let key = Url::parse(u).ok().map(|x| links::key(&x))?;
            map.get(&key).map(|l| (u.clone(), names::relative_link("index.html", l)))
        })
        .collect();
    let Some((_, first)) = entries.first() else { return Ok(()) };
    let list: String = entries
        .iter()
        .map(|(u, l)| format!("<li><a href=\"{}\">{}</a></li>", html_escape(l), html_escape(u)))
        .collect();
    let page = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Website copy</title>\
         <meta http-equiv=\"refresh\" content=\"0; url={first}\"></head>\
         <body style=\"font-family:system-ui,sans-serif;margin:3em\"><p>Opening the copy… \
         If nothing happens, choose a start page:</p><ul>{list}</ul>\
         <p style=\"color:#777\">Saved with Sitestow.</p></body></html>",
        first = html_escape(first)
    );
    std::fs::write(job.folder.join("index.html"), page)?;
    Ok(())
}

/// Remove a project's saved website and state. Only ever called on a project folder.
pub fn delete_files(folder: &Path) -> Result<()> {
    if folder.join(".sitestow").exists() {
        std::fs::remove_dir_all(folder)?;
    } else if folder.read_dir().is_ok_and(|mut d| d.next().is_none()) {
        std::fs::remove_dir(folder)?;
    }
    Ok(())
}
