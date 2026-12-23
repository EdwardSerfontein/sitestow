//! Types shared with the Flutter UI.

use serde::{Deserialize, Serialize};

/// How much of a site a copy covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScopeMode {
    /// Only the start page(s), with what they need to display.
    Page,
    /// The start folder and everything under it, e.g. `/docs/…`.
    Section,
    /// Every page on the start site (`www.` or not).
    Site,
    /// The site and its subdomains (`blog.example.com`, `shop.example.com`…).
    Subdomains,
}

/// How hard to work the website's server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeedMode {
    /// 2 connections, half a second between requests. Kind to small sites.
    Gentle,
    /// 4 connections, a short pause between requests.
    Normal,
    /// 8 connections, no pause. For your own or large, well-provisioned sites.
    Fast,
}

/// How often a copy refreshes itself from the site (while Sitestow is open).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateSchedule {
    Never,
    Daily,
    Weekly,
    Monthly,
}

/// Everything a copy can be told. The defaults copy a whole site politely.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CopySettings {
    pub scope: ScopeMode,
    /// Also save images, styles, scripts, fonts and media the pages load from other sites
    /// (CDNs). Without them many copies look broken.
    pub include_external_files: bool,
    /// Clicks from the start page. 0 = no limit.
    pub max_depth: u32,
    /// 0 = no limit.
    pub max_pages: u32,
    /// Stop when the copy reaches this size. 0 = no limit.
    pub max_total_mb: u32,
    /// Skip single files larger than this. 0 = no limit.
    pub max_file_mb: u32,
    /// Stop after this long. 0 = no limit.
    pub max_minutes: u32,
    pub speed: SpeedMode,
    /// Follow the site's robots.txt.
    pub obey_robots: bool,
    /// Also start from the pages listed in the site's sitemap.
    pub use_sitemap: bool,
    /// Present as a regular web browser instead of as Sitestow. Some sites refuse unknown
    /// programs.
    pub browser_identity: bool,
    /// Your own rules, one per entry: `-*/forum/*` skips, `+*.example.org/*` includes.
    /// The last rule that matches decides.
    pub rules: Vec<String>,
    /// Browser mode: open each page in Microsoft Edge (or Chrome) and save it as the
    /// browser shows it after the site's scripts have run. For sites built with JavaScript.
    pub render_scripts: bool,
    /// Keep the earlier version of every file an update replaces.
    pub keep_versions: bool,
    pub auto_update: UpdateSchedule,
}

impl Default for CopySettings {
    fn default() -> Self {
        CopySettings {
            scope: ScopeMode::Site,
            include_external_files: true,
            max_depth: 0,
            max_pages: 0,
            max_total_mb: 0,
            max_file_mb: 0,
            max_minutes: 0,
            speed: SpeedMode::Normal,
            obey_robots: true,
            use_sitemap: false,
            browser_identity: false,
            rules: Vec::new(),
            render_scripts: false,
            keep_versions: true,
            auto_update: UpdateSchedule::Never,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProjectState {
    /// Created, never run.
    NotStarted,
    Copying,
    /// Rewriting links so the copy works offline.
    Building,
    /// Paused or stopped before the end; it can continue.
    Stopped,
    Complete,
    Failed,
}

#[derive(Debug, Clone)]
pub struct ProjectInfo {
    pub id: i64,
    pub name: String,
    pub folder: String,
    pub start_urls: Vec<String>,
    pub created_at: i64,
    pub last_run_at: Option<i64>,
    pub state: ProjectState,
    pub pages: u32,
    pub files: u32,
    pub bytes: i64,
    pub failed: u32,
    pub queued: u32,
    /// The last thing worth saying about this copy ("Done in 3 min", an error…).
    pub message: String,
    pub settings: CopySettings,
    /// Saved site icon, when the site has one.
    pub icon_path: Option<String>,
    /// A sign-in is kept for this copy.
    pub signed_in: bool,
}

#[derive(Debug, Clone)]
pub struct SavedFile {
    pub url: String,
    pub local_path: String,
    pub size: i64,
    pub is_page: bool,
}

/// Live progress of a running copy.
#[derive(Debug, Clone)]
pub struct CopyProgress {
    pub project_id: i64,
    pub state: ProjectState,
    pub pages: u32,
    pub files: u32,
    pub queued: u32,
    pub failed: u32,
    pub skipped: u32,
    pub bytes: i64,
    pub speed_bps: i64,
    pub elapsed_secs: i64,
    /// Addresses being fetched right now.
    pub active: Vec<String>,
    /// The most recently saved files, newest first.
    pub recent: Vec<SavedFile>,
    pub message: String,
    pub build_done: u32,
    pub build_total: u32,
}

#[derive(Debug, Clone)]
pub struct Problem {
    pub url: String,
    pub reason: String,
    pub found_on: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SkipGroup {
    pub reason: String,
    pub count: u32,
    pub examples: Vec<String>,
}

/// What an update found compared with the copy before it.
#[derive(Debug, Clone)]
pub struct ChangeReport {
    pub added: u32,
    pub changed: u32,
    pub unchanged: u32,
    pub gone: u32,
    pub added_examples: Vec<String>,
    pub changed_files: Vec<ChangedFile>,
    pub gone_examples: Vec<String>,
    /// When the update ran (seconds since 1970).
    pub when: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ChangedFile {
    pub url: String,
    pub is_page: bool,
    /// The version from before the update was kept and can be opened.
    pub has_old_version: bool,
}

/// What changed in a page's text between the kept earlier version and now.
#[derive(Debug, Clone)]
pub struct PageDiff {
    pub url: String,
    pub title: String,
    pub pieces: Vec<DiffPiece>,
    pub added_words: u32,
    pub removed_words: u32,
}

#[derive(Debug, Clone)]
pub struct DiffPiece {
    /// 0 = unchanged, 1 = added, 2 = removed.
    pub kind: i32,
    pub text: String,
}

/// A page found by searching copies. In `snippet`, U+E000 and U+E001 mark the matched words.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub project_id: i64,
    pub project_name: String,
    pub url: String,
    pub local_path: String,
    pub title: String,
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct ProjectDetails {
    pub problems: Vec<Problem>,
    pub skipped: Vec<SkipGroup>,
    pub changes: Option<ChangeReport>,
    /// Advice worth showing, e.g. that the site seems to need browser mode.
    pub hint: Option<String>,
}

/// What the new-copy form shows while you type an address.
#[derive(Debug, Clone)]
pub struct ScopePreview {
    pub ok: bool,
    pub start_urls: Vec<String>,
    pub suggested_name: String,
    pub description: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AppSettings {
    /// Where new copies are saved.
    pub base_folder: String,
    pub notify_on_finish: bool,
    pub default_speed: SpeedMode,
    /// Start Sitestow (minimized) when Windows starts, so scheduled updates run.
    pub start_with_windows: bool,
}
