//! Runs copies in the background and keeps the project list in step with them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use url::Url;

use super::browser::{self, SignIn};
use super::crawler::{self, Job, RunMode};
use super::registry::{self, Registry};
use super::scope;
use super::search;
use super::store::{self, Store};
use super::util::{folder_name, now_secs};
use crate::api::types::*;

type Listener = Arc<dyn Fn(CopyProgress) + Send + Sync>;

pub struct Manager {
    reg: Mutex<Registry>,
    running: Mutex<HashMap<i64, Arc<AtomicBool>>>,
    listener: Mutex<Option<Listener>>,
    sign_in: Mutex<Option<SignIn>>,
}

static MANAGER: OnceLock<Manager> = OnceLock::new();

pub fn get() -> Result<&'static Manager> {
    if let Some(m) = MANAGER.get() {
        return Ok(m);
    }
    let reg = Registry::open(&registry::data_dir())?;
    reg.settle_interrupted()?;
    browser::clean_leftovers();
    let _ = MANAGER.set(Manager {
        reg: Mutex::new(reg),
        running: Mutex::new(HashMap::new()),
        listener: Mutex::new(None),
        sign_in: Mutex::new(None),
    });
    Ok(MANAGER.get().unwrap())
}

/// Turn what was typed into start addresses: one per line or separated by spaces;
/// `example.com` means `https://example.com/`.
pub fn parse_start_urls(text: &str) -> Result<Vec<Url>, String> {
    let mut out: Vec<Url> = Vec::new();
    for raw in text.split_whitespace() {
        let raw = raw.trim().trim_end_matches(',');
        if raw.is_empty() {
            continue;
        }
        let with_scheme = if raw.contains("://") { raw.to_string() } else { format!("https://{raw}") };
        let url = Url::parse(&with_scheme).map_err(|_| format!("“{raw}” isn't a web address"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("“{raw}” isn't a web address (only http and https can be copied)"));
        }
        let host = url.host_str().unwrap_or("");
        if host.is_empty() || (!host.contains('.') && host != "localhost" && url.port().is_none()) {
            return Err(format!("“{raw}” isn't a complete web address"));
        }
        let mut url = url;
        url.set_fragment(None);
        if !out.contains(&url) {
            out.push(url);
        }
    }
    if out.is_empty() {
        return Err("Type the address of a website".into());
    }
    Ok(out)
}

/// A name for a new copy: the site's name, plus the section for a section copy.
pub fn suggest_name(url: &Url, mode: ScopeMode) -> String {
    let host = url.host_str().unwrap_or("Website");
    let host = host.strip_prefix("www.").unwrap_or(host);
    let mut segs: Vec<&str> = url.path_segments().map(|s| s.filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    // ".../travel_2/index.html" is better named after its folder.
    if segs.last().is_some_and(|l| {
        let stem = l.split('.').next().unwrap_or("").to_ascii_lowercase();
        matches!(stem.as_str(), "index" | "default" | "home" | "main")
    }) {
        segs.pop();
    }
    match mode {
        ScopeMode::Section | ScopeMode::Page if !segs.is_empty() => {
            let last = segs.last().unwrap();
            let last = last.rsplit_once('.').map(|(a, _)| a).unwrap_or(last);
            format!("{host} - {last}")
        }
        _ => host.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_addresses() {
        let u = Url::parse("https://www.example.com/books/travel_2/index.html").unwrap();
        assert_eq!(suggest_name(&u, ScopeMode::Section), "example.com - travel_2");
        assert_eq!(suggest_name(&u, ScopeMode::Site), "example.com");
        assert_eq!(parse_start_urls("example.com").unwrap()[0].as_str(), "https://example.com/");
        assert!(parse_start_urls("hello").is_err());
        assert!(parse_start_urls("ftp://x.org").is_err());
        assert_eq!(parse_start_urls("a.com\nb.org a.com").unwrap().len(), 2);
    }
}

pub fn preview(text: &str, settings: &CopySettings) -> ScopePreview {
    match parse_start_urls(text) {
        Ok(urls) => ScopePreview {
            ok: true,
            suggested_name: suggest_name(&urls[0], settings.scope),
            description: scope::describe(&urls, settings),
            start_urls: urls.iter().map(|u| u.to_string()).collect(),
            error: None,
        },
        Err(e) => ScopePreview {
            ok: false,
            start_urls: Vec::new(),
            suggested_name: String::new(),
            description: String::new(),
            error: Some(e),
        },
    }
}

pub fn lookup_folder(id: i64) -> Option<PathBuf> {
    get().ok()?.reg.lock().ok()?.folder_of(id)
}

impl Manager {
    pub fn set_listener(&self, l: Listener) {
        *self.listener.lock().unwrap() = Some(l);
    }

    fn emit(&self, p: CopyProgress) {
        let l = self.listener.lock().unwrap().clone();
        if let Some(l) = l {
            l(p);
        }
    }

    pub fn settings(&self) -> AppSettings {
        self.reg.lock().unwrap().app_settings()
    }

    pub fn save_settings(&self, s: &AppSettings) -> Result<()> {
        let before = self.settings();
        if before.start_with_windows != s.start_with_windows {
            super::util::set_autostart(s.start_with_windows)
                .map_err(|e| anyhow::anyhow!("Couldn't change starting with Windows: {e}"))?;
        }
        self.reg.lock().unwrap().save_app_settings(s)
    }

    pub fn list(&self) -> Result<Vec<ProjectInfo>> {
        let mut list = self.reg.lock().unwrap().list()?;
        let running = self.running.lock().unwrap();
        for p in &mut list {
            if running.contains_key(&p.id) {
                p.state = ProjectState::Copying;
            }
        }
        Ok(list)
    }

    pub fn project(&self, id: i64) -> Result<ProjectInfo> {
        let mut p = self.reg.lock().unwrap().get(id)?;
        if self.is_running(id) {
            p.state = ProjectState::Copying;
        }
        Ok(p)
    }

    pub fn is_running(&self, id: i64) -> bool {
        self.running.lock().unwrap().contains_key(&id)
    }

    /// Make a new project and its folder. Doesn't start copying.
    pub fn create(&self, name: &str, urls_text: &str, settings: CopySettings, base_folder: Option<String>) -> Result<ProjectInfo> {
        let urls = parse_start_urls(urls_text).map_err(|e| anyhow::anyhow!(e))?;
        let name = if name.trim().is_empty() { suggest_name(&urls[0], settings.scope) } else { name.trim().to_string() };
        let base = base_folder.filter(|b| !b.trim().is_empty()).unwrap_or_else(|| self.settings().base_folder);
        let base = PathBuf::from(base);
        std::fs::create_dir_all(&base)?;
        let reg = self.reg.lock().unwrap();
        // A fresh folder: never mix two copies, or a copy and other files.
        let stem = folder_name(&name);
        let mut folder = base.join(&stem);
        let mut n = 2;
        while folder.exists() && folder.read_dir().map(|mut d| d.next().is_some()).unwrap_or(true)
            || reg.folder_in_use(&folder.to_string_lossy())
        {
            folder = base.join(format!("{stem} ({n})"));
            n += 1;
        }
        std::fs::create_dir_all(&folder)?;
        let url_strings: Vec<String> = urls.iter().map(|u| u.to_string()).collect();
        let id = reg.insert(&name, &folder.to_string_lossy(), &url_strings, &settings)?;
        reg.get(id)
    }

    pub fn update_settings(&self, id: i64, name: &str, settings: CopySettings) -> Result<ProjectInfo> {
        if self.is_running(id) {
            anyhow::bail!("Pause the copy before changing its settings");
        }
        let reg = self.reg.lock().unwrap();
        let current = reg.get(id)?;
        let name = if name.trim().is_empty() { current.name } else { name.trim().to_string() };
        reg.set_settings(id, &name, &settings)?;
        reg.get(id)
    }

    /// Start, continue or update a copy in the background. Progress goes to the listener.
    pub fn start(&'static self, id: i64, mode: RunMode) -> Result<()> {
        let project = self.reg.lock().unwrap().get(id)?;
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut running = self.running.lock().unwrap();
            if running.contains_key(&id) {
                return Ok(());
            }
            running.insert(id, stop.clone());
        }
        if !Path::new(&project.folder).exists() {
            std::fs::create_dir_all(&project.folder)?;
        }
        self.reg.lock().unwrap().set_running(id)?;
        std::thread::spawn(move || {
            let job = Job {
                project_id: id,
                folder: PathBuf::from(&project.folder),
                start_urls: project.start_urls.clone(),
                settings: project.settings.clone(),
                stop,
            };
            let result = crawler::run(&job, mode, &|p: CopyProgress| {
                let terminal = matches!(p.state, ProjectState::Complete | ProjectState::Stopped | ProjectState::Failed);
                if terminal {
                    // Record the result before telling the UI, so a refresh shows it.
                    self.record(id, &job.folder, p.state, &p.message);
                    self.running.lock().unwrap().remove(&id);
                }
                self.emit(p);
            });
            if let Err(e) = result {
                let message = format!("{e:#}");
                self.record(id, &job.folder, ProjectState::Failed, &message);
                self.running.lock().unwrap().remove(&id);
                self.emit(CopyProgress {
                    project_id: id,
                    state: ProjectState::Failed,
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
                    message,
                    build_done: 0,
                    build_total: 0,
                });
            }
        });
        Ok(())
    }

    /// Put failed addresses back in the queue and continue the copy.
    pub fn retry_failed(&'static self, id: i64) -> Result<()> {
        if self.is_running(id) {
            return Ok(());
        }
        let folder = self.reg.lock().unwrap().folder_of(id).ok_or_else(|| anyhow::anyhow!("That copy no longer exists"))?;
        Store::open(&folder)?.requeue_failed()?;
        self.start(id, RunMode::Continue)
    }

    fn record(&self, id: i64, folder: &Path, state: ProjectState, message: &str) {
        let (counts, icon) = match Store::open(folder) {
            Ok(st) => (st.counts(), st.icon()),
            Err(_) => (Default::default(), None),
        };
        let _ = self.reg.lock().unwrap().finish(
            id,
            state,
            message,
            counts.pages,
            counts.files,
            counts.bytes,
            counts.failed,
            counts.queued,
            icon.as_deref(),
        );
    }

    pub fn stop(&self, id: i64) {
        if let Some(flag) = self.running.lock().unwrap().get(&id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn stop_all(&self) {
        for flag in self.running.lock().unwrap().values() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn delete(&self, id: i64, delete_files: bool) -> Result<()> {
        if self.is_running(id) {
            anyhow::bail!("Pause the copy before deleting it");
        }
        let folder = self.reg.lock().unwrap().folder_of(id);
        if delete_files {
            if let Some(f) = &folder {
                crawler::delete_files(f)?;
            }
        }
        self.reg.lock().unwrap().delete(id)
    }

    fn folder(&self, id: i64) -> Result<PathBuf> {
        self.reg.lock().unwrap().folder_of(id).ok_or_else(|| anyhow::anyhow!("That copy no longer exists"))
    }

    pub fn details(&self, id: i64) -> Result<ProjectDetails> {
        let folder = self.folder(id)?;
        if !folder.join(".sitestow").exists() {
            return Ok(ProjectDetails { problems: Vec::new(), skipped: Vec::new(), changes: None, hint: None });
        }
        let st = Store::open(&folder)?;
        let problems = st
            .problems(500)
            .into_iter()
            .map(|(url, reason, found_on)| Problem { url, reason, found_on })
            .collect();
        let skipped = st
            .skip_groups(8)
            .into_iter()
            .map(|(reason, count, examples)| SkipGroup { reason, count, examples })
            .collect();
        let changes = st.meta("last_update_run").and_then(|r| r.parse::<i64>().ok()).map(|run| {
            let [same, added, changed, gone] = st.changes(run, 30);
            let versions = store::versions_dir(&folder, run);
            let changed_files = st
                .changed_files(run, 60)
                .into_iter()
                .map(|(url, is_page)| {
                    let has_old_version = st.saved_row(&url).is_some_and(|(local, _, _, _)| versions.join(local).is_file());
                    ChangedFile { url, is_page, has_old_version }
                })
                .collect();
            ChangeReport {
                unchanged: same.0,
                added: added.0,
                changed: changed.0,
                gone: gone.0,
                added_examples: added.1,
                changed_files,
                gone_examples: gone.1,
                when: st.meta(&format!("run_date_{run}")).and_then(|d| d.parse().ok()),
            }
        });
        let project = self.reg.lock().unwrap().get(id)?;
        let hint = (st.meta("hint_scripts").as_deref() == Some("1") && !project.settings.render_scripts).then(|| {
            let browser = browser::name().unwrap_or("a browser");
            format!(
                "This site seems to build its pages with JavaScript, so the copy may look empty. \
                 Turn on browser mode in Settings: Sitestow then opens each page in {browser} and saves what it shows."
            )
        });
        Ok(ProjectDetails { problems, skipped, changes, hint })
    }

    // ------------------------------------------------------------------ search

    /// Search the saved pages of one copy, or of all of them. An empty search lists the
    /// copy's pages by title.
    pub fn search(&self, query: &str, project: Option<i64>, limit: u32) -> Result<Vec<SearchHit>> {
        let projects = match project {
            Some(id) => vec![self.reg.lock().unwrap().get(id)?],
            None => self.reg.lock().unwrap().list()?,
        };
        let fts = search::fts_query(query);
        let mut hits: Vec<(f64, SearchHit)> = Vec::new();
        for p in projects {
            let folder = PathBuf::from(&p.folder);
            if !folder.join(".sitestow").exists() || (self.is_running(p.id) && project.is_none()) {
                continue;
            }
            let Ok(st) = Store::open(&folder) else { continue };
            if crawler::ensure_index(&st).is_err() {
                continue;
            }
            let found = match &fts {
                Some(q) => st.search(q, limit),
                None if project.is_some() => st.list_pages(limit),
                None => Ok(Vec::new()),
            };
            for h in found.unwrap_or_default() {
                hits.push((
                    h.rank,
                    SearchHit {
                        project_id: p.id,
                        project_name: p.name.clone(),
                        url: h.url,
                        local_path: h.local,
                        title: h.title,
                        snippet: h.snippet.replace('\n', " "),
                    },
                ));
            }
        }
        if fts.is_some() {
            hits.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        }
        Ok(hits.into_iter().take(limit as usize).map(|(_, h)| h).collect())
    }

    /// The local address of one saved file (or of the version an update replaced).
    pub fn file_url(&self, id: i64, local: &str, old_version: bool) -> Result<String> {
        let folder = self.folder(id)?;
        let port = super::server::ensure_started(lookup_folder)?;
        let escaped: Vec<String> = local.split('/').map(super::names::escape_segment).collect();
        if old_version {
            let st = Store::open(&folder)?;
            let run = st.meta("last_update_run").ok_or_else(|| anyhow::anyhow!("This copy hasn't been updated yet"))?;
            Ok(format!("http://127.0.0.1:{port}/{id}/{}{run}/{}", super::server::OLD_PREFIX, escaped.join("/")))
        } else {
            Ok(format!("http://127.0.0.1:{port}/{id}/{}", escaped.join("/")))
        }
    }

    /// The saved file of an address, for opening it.
    pub fn local_of_url(&self, id: i64, url: &str) -> Result<String> {
        let st = Store::open(&self.folder(id)?)?;
        st.saved_row(url).map(|r| r.0).ok_or_else(|| anyhow::anyhow!("That address isn't in the copy"))
    }

    /// Word-by-word changes of a page between the version an update replaced and now.
    pub fn page_diff(&self, id: i64, url: &str) -> Result<PageDiff> {
        let folder = self.folder(id)?;
        let st = Store::open(&folder)?;
        let run: i64 = st
            .meta("last_update_run")
            .and_then(|r| r.parse().ok())
            .ok_or_else(|| anyhow::anyhow!("This copy hasn't been updated yet"))?;
        let (local, is_page, _, _) = st.saved_row(url).ok_or_else(|| anyhow::anyhow!("That address isn't in the copy"))?;
        if !is_page {
            anyhow::bail!("Changes can be shown for pages only");
        }
        let old = std::fs::read(store::versions_dir(&folder, run).join(&local))
            .map_err(|_| anyhow::anyhow!("The earlier version of this page wasn't kept"))?;
        let new = std::fs::read(folder.join(&local))?;
        let (_, old_text) = search::page_text(&old, super::links::html_encoding("", &old));
        let (title, new_text) = search::page_text(&new, super::links::html_encoding("", &new));
        let pieces = search::trim_unchanged(search::diff_words(&old_text, &new_text), 160);
        let count = |k: i32| pieces.iter().filter(|p| p.kind == k).map(|p| p.text.split_whitespace().count() as u32).sum();
        Ok(PageDiff {
            url: url.to_string(),
            title,
            added_words: count(1),
            removed_words: count(2),
            pieces: pieces.into_iter().map(|p| DiffPiece { kind: p.kind, text: p.text }).collect(),
        })
    }

    pub fn export_warc(&self, id: i64, dest: &Path) -> Result<u64> {
        let project = self.reg.lock().unwrap().get(id)?;
        super::archive::export_warc(Path::new(&project.folder), &project.name, dest)
    }

    // ------------------------------------------------------------------ sign-in

    /// Open a browser window at the site for the user to sign in.
    pub fn sign_in_start(&self, id: i64) -> Result<()> {
        let project = self.reg.lock().unwrap().get(id)?;
        let url = project.start_urls.first().cloned().unwrap_or_default();
        let mut slot = self.sign_in.lock().unwrap();
        if let Some(old) = slot.take() {
            let _ = old.finish();
        }
        *slot = Some(SignIn::start(id, &url)?);
        Ok(())
    }

    /// Keep the sign-in from the browser window and close it. Returns how many cookies the
    /// site set.
    pub fn sign_in_finish(&self, id: i64) -> Result<u32> {
        let session = self.sign_in.lock().unwrap().take().ok_or_else(|| anyhow::anyhow!("No sign-in window is open"))?;
        if session.project_id != id {
            let _ = session.finish();
            anyhow::bail!("The sign-in window was for another copy");
        }
        let project = self.reg.lock().unwrap().get(id)?;
        let hosts: Vec<String> = project
            .start_urls
            .iter()
            .filter_map(|u| Url::parse(u).ok()?.host_str().map(|h| h.to_string()))
            .collect();
        let cookies: Vec<browser::Cookie> = session.finish().into_iter().filter(|c| c.belongs_to(&hosts)).collect();
        if cookies.is_empty() {
            anyhow::bail!("The site didn't keep a sign-in. Sign in again and click Done while the window is still open.");
        }
        browser::save_cookies(Path::new(&project.folder), &cookies)?;
        Ok(cookies.len() as u32)
    }

    pub fn sign_in_cancel(&self) {
        if let Some(s) = self.sign_in.lock().unwrap().take() {
            let _ = s.finish();
        }
    }

    pub fn forget_sign_in(&self, id: i64) -> Result<()> {
        browser::forget_cookies(&self.folder(id)?);
        Ok(())
    }

    // ------------------------------------------------------------------ schedules

    /// Start the scheduled updates that are due. Returns the copies started.
    pub fn run_due_updates(&'static self) -> Result<Vec<i64>> {
        let now = now_secs();
        let mut started = Vec::new();
        for p in self.list()? {
            let every = match p.settings.auto_update {
                UpdateSchedule::Never => continue,
                UpdateSchedule::Daily => 86_400,
                UpdateSchedule::Weekly => 7 * 86_400,
                UpdateSchedule::Monthly => 30 * 86_400,
            };
            if p.state != ProjectState::Complete || self.is_running(p.id) {
                continue;
            }
            let last = p.last_run_at.unwrap_or(p.created_at);
            // A little slack so "daily" doesn't drift later each day.
            if now - last >= every - 600 {
                self.start(p.id, RunMode::Update)?;
                started.push(p.id);
            }
        }
        Ok(started)
    }

    /// The address to browse a copy at, served from this computer.
    pub fn browse_url(&self, id: i64) -> Result<String> {
        let project = self.reg.lock().unwrap().get(id)?;
        let folder = PathBuf::from(&project.folder);
        if !folder.join("index.html").exists() {
            anyhow::bail!("Nothing has been copied yet");
        }
        let port = super::server::ensure_started(lookup_folder)?;
        // Go straight to the first start page when it's known.
        let first = project.start_urls.first().and_then(|u| Url::parse(u).ok()).and_then(|u| {
            let st = Store::open(&folder).ok()?;
            st.first_local(&super::links::key(&u))
        });
        Ok(match first {
            Some(local) => {
                let escaped: Vec<String> = local.split('/').map(super::names::escape_segment).collect();
                format!("http://127.0.0.1:{port}/{id}/{}", escaped.join("/"))
            }
            None => format!("http://127.0.0.1:{port}/{id}/"),
        })
    }

    /// Zip the copy (without Sitestow's own state) for sharing or archiving.
    pub fn export_zip(&self, id: i64, dest: &Path) -> Result<u64> {
        let folder = self.reg.lock().unwrap().folder_of(id).ok_or_else(|| anyhow::anyhow!("That copy no longer exists"))?;
        let file = std::fs::File::create(dest)?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(true);
        let mut count = 0u64;
        let mut stack = vec![folder.clone()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let rel = path.strip_prefix(&folder)?.to_string_lossy().replace('\\', "/");
                if rel == ".sitestow" {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else {
                    zip.start_file(rel, options)?;
                    let mut f = std::fs::File::open(&path)?;
                    std::io::copy(&mut f, &mut zip)?;
                    count += 1;
                }
            }
        }
        zip.finish()?;
        Ok(count)
    }
}
