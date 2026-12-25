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

// ------------------------------------------------------------------------------ reading list

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    /// `level` 2–4.
    Heading,
    /// `level` = how deeply quoted.
    Quote,
    Code,
    /// `level` = how deeply nested; `marker` = "•", "3." or "" for a follow-on paragraph.
    ListItem,
    /// `image` = the saved picture (relative to the article's folder) or an online address.
    Image,
    Caption,
    Rule,
}

#[derive(Debug, Clone)]
pub struct TextRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ArticleBlock {
    pub kind: BlockKind,
    pub level: u32,
    pub marker: String,
    pub spans: Vec<TextRun>,
    pub image: Option<String>,
    pub alt: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArticleState {
    /// Waiting or being saved.
    Saving,
    Ready,
    Failed,
}

#[derive(Debug, Clone)]
pub struct Article {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub site: String,
    pub byline: Option<String>,
    pub excerpt: String,
    pub published: Option<String>,
    /// The article's folder.
    pub folder: String,
    /// Full path of the cover picture, when there is one.
    pub cover_path: Option<String>,
    pub words: u32,
    pub minutes: u32,
    pub added_at: i64,
    pub state: ArticleState,
    /// Why saving failed, or a note about the article.
    pub message: String,
    pub archived: bool,
    pub favourite: bool,
    /// How far it has been read, 0–1.
    pub progress: f64,
    pub tags: Vec<String>,
    pub highlights: u32,
    /// A file that isn't a web page (a PDF…): its full path. The reader offers to open it.
    pub file_path: Option<String>,
    /// From a search: the matched words, marked with U+E000 and U+E001.
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct Highlight {
    pub id: i64,
    pub article_id: i64,
    pub start_block: u32,
    pub start_offset: u32,
    pub end_block: u32,
    pub end_offset: u32,
    pub text: String,
    pub note: String,
    /// 0 yellow, 1 green, 2 blue, 3 pink.
    pub color: i32,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct ArticleContent {
    pub article: Article,
    pub blocks: Vec<ArticleBlock>,
    pub highlights: Vec<Highlight>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadingView {
    Unread,
    Favourites,
    Archive,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArticleSort {
    Newest,
    Oldest,
    Shortest,
    Longest,
}

#[derive(Debug, Clone)]
pub struct TagCount {
    pub tag: String,
    pub count: u32,
}

#[derive(Debug, Clone)]
pub struct ReadingCounts {
    pub unread: u32,
    pub favourites: u32,
    pub archived: u32,
    pub all: u32,
    pub highlights: u32,
    pub saving: u32,
    pub tags: Vec<TagCount>,
}

/// A highlight with the article it is in, for the Highlights page.
#[derive(Debug, Clone)]
pub struct HighlightEntry {
    pub highlight: Highlight,
    pub article_title: String,
    pub article_site: String,
}

/// Something happened to an article (saved, failed, added from the browser…).
#[derive(Debug, Clone)]
pub struct ReadingEvent {
    pub article_id: i64,
    pub state: ArticleState,
    pub title: String,
    pub message: String,
}

/// A feed (RSS or Atom) whose new articles are saved to the reading list by themselves.
#[derive(Debug, Clone)]
pub struct FeedInfo {
    pub id: i64,
    pub url: String,
    pub title: String,
    /// The site the feed belongs to.
    pub site: String,
    /// Seconds since 1970.
    pub last_checked: i64,
    pub last_error: Option<String>,
    /// Articles saved from it so far.
    pub saved: u32,
}

#[derive(Debug, Clone)]
pub struct ImportSummary {
    pub found: u32,
    pub added: u32,
    pub already_saved: u32,
}

#[derive(Debug, Clone)]
pub struct ReaderPrefs {
    /// Text size in points.
    pub font_size: f64,
    pub serif: bool,
    /// Widest line, in logical pixels.
    pub width: f64,
    /// 0 follow the app, 1 light, 2 sepia, 3 dark.
    pub theme: i32,
    pub line_height: f64,
    /// Reading aloud: -10 (slow) … 10 (fast).
    pub speech_rate: i32,
}

/// Saving from the web browser with a bookmark.
#[derive(Debug, Clone)]
pub struct BrowserSaving {
    /// The bookmark's address (`javascript:…`).
    pub bookmarklet: String,
    /// A page to open in the browser that shows the button to drag to the bookmarks bar.
    pub setup_page: String,
    /// The bookmark keeps working after Sitestow restarts (it got its usual port).
    pub stable: bool,
}

#[derive(Debug, Clone)]
pub struct SaveResult {
    pub article: Article,
    pub is_new: bool,
}
