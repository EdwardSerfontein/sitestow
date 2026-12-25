//! Functions the Flutter UI calls. Each one is exposed by flutter_rust_bridge.

use anyhow::Result;

use crate::api::types::*;
use crate::engine::crawler::RunMode;
use crate::engine::{manager, registry, util};
use crate::frb_generated::StreamSink;

#[flutter_rust_bridge::frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}

/// Open the project list. Call once at startup.
pub fn init_core() -> Result<AppSettings> {
    Ok(manager::get()?.settings())
}

pub fn data_dir() -> String {
    registry::data_dir().to_string_lossy().into_owned()
}

/// Live progress of every running copy.
pub fn watch_progress(sink: StreamSink<CopyProgress>) -> Result<()> {
    manager::get()?.set_listener(std::sync::Arc::new(move |p| {
        let _ = sink.add(p);
    }));
    Ok(())
}

pub fn get_settings() -> Result<AppSettings> {
    Ok(manager::get()?.settings())
}

pub fn save_settings(settings: AppSettings) -> Result<()> {
    manager::get()?.save_settings(&settings)
}

#[flutter_rust_bridge::frb(sync)]
pub fn default_copy_settings() -> CopySettings {
    CopySettings::default()
}

/// What a copy of these addresses with these settings would take, in words.
#[flutter_rust_bridge::frb(sync)]
pub fn preview_copy(urls: String, settings: CopySettings) -> ScopePreview {
    manager::preview(&urls, &settings)
}

pub fn list_projects() -> Result<Vec<ProjectInfo>> {
    manager::get()?.list()
}

pub fn get_project(id: i64) -> Result<ProjectInfo> {
    manager::get()?.project(id)
}

/// Make a project. `folder` overrides the default save location.
pub fn create_project(name: String, urls: String, settings: CopySettings, folder: Option<String>) -> Result<ProjectInfo> {
    manager::get()?.create(&name, &urls, settings, folder)
}

pub fn update_project(id: i64, name: String, settings: CopySettings) -> Result<ProjectInfo> {
    manager::get()?.update_settings(id, &name, settings)
}

/// Start a copy, or continue one that was paused.
pub fn start_copy(id: i64) -> Result<()> {
    manager::get()?.start(id, RunMode::Continue)
}

/// Check the whole copy against the site again and fetch what changed.
pub fn update_copy(id: i64) -> Result<()> {
    manager::get()?.start(id, RunMode::Update)
}

/// Try the addresses that failed again (and copy anything still waiting).
pub fn retry_failed(id: i64) -> Result<()> {
    manager::get()?.retry_failed(id)
}

/// Pause a running copy. What's saved stays saved and browsable; continuing picks up here.
pub fn pause_copy(id: i64) -> Result<()> {
    manager::get()?.stop(id);
    Ok(())
}

pub fn pause_all() -> Result<()> {
    manager::get()?.stop_all();
    Ok(())
}

pub fn delete_project(id: i64, delete_files: bool) -> Result<()> {
    manager::get()?.delete(id, delete_files)
}

pub fn project_details(id: i64) -> Result<ProjectDetails> {
    manager::get()?.details(id)
}

/// Open the copy in the browser, served from this computer.
pub fn open_copy(id: i64) -> Result<String> {
    let url = manager::get()?.browse_url(id)?;
    util::open_with_system(&url)?;
    Ok(url)
}

/// The local address a copy can be browsed at (for copying the link).
pub fn copy_address(id: i64) -> Result<String> {
    manager::get()?.browse_url(id)
}

/// Zip the copy to a file the user picks. Returns the zip's path, or None if cancelled.
pub fn export_zip(id: i64) -> Result<Option<String>> {
    let m = manager::get()?;
    let project = m.project(id)?;
    let Some(dest) = rfd::FileDialog::new()
        .set_title("Save the copy as a zip file")
        .set_file_name(format!("{}.zip", util::folder_name(&project.name)))
        .add_filter("Zip file", &["zip"])
        .save_file()
    else {
        return Ok(None);
    };
    m.export_zip(id, &dest)?;
    Ok(Some(dest.to_string_lossy().into_owned()))
}

/// Save the copy as a web archive (WARC) file the user picks. Returns its path, or None.
pub fn export_warc(id: i64) -> Result<Option<String>> {
    let m = manager::get()?;
    let project = m.project(id)?;
    let Some(dest) = rfd::FileDialog::new()
        .set_title("Save the copy as a web archive")
        .set_file_name(format!("{}.warc.gz", util::folder_name(&project.name)))
        .add_filter("Web archive", &["warc.gz", "gz"])
        .save_file()
    else {
        return Ok(None);
    };
    m.export_warc(id, &dest)?;
    Ok(Some(dest.to_string_lossy().into_owned()))
}

/// Search the saved pages of every copy (`project_id` None) or one copy. With an empty
/// query and a copy, lists that copy's pages by title.
pub fn search_copies(query: String, project_id: Option<i64>, limit: u32) -> Result<Vec<SearchHit>> {
    manager::get()?.search(&query, project_id, limit)
}

/// Open one saved page in the browser, served from this computer.
pub fn open_saved_page(id: i64, local_path: String) -> Result<()> {
    let url = manager::get()?.file_url(id, &local_path, false)?;
    util::open_with_system(&url)?;
    Ok(())
}

/// Open the saved copy of an address (`old_version`: as it was before the last update).
pub fn open_saved_url(id: i64, url: String, old_version: bool) -> Result<()> {
    let m = manager::get()?;
    let local = m.local_of_url(id, &url)?;
    let address = m.file_url(id, &local, old_version)?;
    util::open_with_system(&address)?;
    Ok(())
}

/// What changed in a page's words at the last update.
pub fn page_diff(id: i64, url: String) -> Result<PageDiff> {
    manager::get()?.page_diff(id, &url)
}

/// The browser browser mode and signing in use, if one is installed.
#[flutter_rust_bridge::frb(sync)]
pub fn browser_name() -> Option<String> {
    crate::engine::browser::name().map(|n| n.to_string())
}

/// Open a browser window at the copy's site so the user can sign in.
pub fn sign_in_start(id: i64) -> Result<()> {
    manager::get()?.sign_in_start(id)
}

/// Keep the sign-in for this copy and close the window. Returns the number of cookies kept.
pub fn sign_in_finish(id: i64) -> Result<u32> {
    manager::get()?.sign_in_finish(id)
}

pub fn sign_in_cancel() -> Result<()> {
    manager::get()?.sign_in_cancel();
    Ok(())
}

pub fn forget_sign_in(id: i64) -> Result<()> {
    manager::get()?.forget_sign_in(id)
}

/// Start the scheduled updates that are due; returns the copies started.
pub fn run_due_updates() -> Result<Vec<i64>> {
    manager::get()?.run_due_updates()
}

pub fn pick_folder(initial: Option<String>) -> Option<String> {
    let mut dialog = rfd::FileDialog::new().set_title("Choose where copies are saved");
    if let Some(dir) = initial {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder().map(|p| p.to_string_lossy().into_owned())
}

pub fn open_path(path: String) -> Result<()> {
    util::open_with_system(&path)?;
    Ok(())
}

pub fn reveal_path(path: String) -> Result<()> {
    util::reveal(&path)?;
    Ok(())
}

pub fn open_url(url: String) -> Result<()> {
    if url.starts_with("http://") || url.starts_with("https://") {
        util::open_with_system(&url)?;
    }
    Ok(())
}

#[flutter_rust_bridge::frb(sync)]
pub fn path_exists(path: String) -> bool {
    std::path::Path::new(&path).exists()
}

// ------------------------------------------------------------------------------ reading list

use crate::engine::reading;

/// Start the reading list (and the local server the browser bookmark saves through).
pub fn reading_start() -> Result<()> {
    reading::get()?.start_feed_checks();
    crate::engine::server::ensure_started(manager::lookup_folder)?;
    Ok(())
}

// ------------------------------------------------------------------------------ feeds

/// The feeds followed, by name.
pub fn reading_feeds() -> Result<Vec<FeedInfo>> {
    reading::get()?.feeds()
}

/// Follow a feed, or a site or blog that announces one. Its newest few articles are saved now,
/// later ones as they appear (checked every few hours while Sitestow is open).
pub fn follow_feed(url: String) -> Result<FeedInfo> {
    reading::get()?.follow_feed(&url, reading::feeds::SAVE_ON_FOLLOW)
}

pub fn unfollow_feed(id: i64) -> Result<()> {
    reading::get()?.unfollow_feed(id)
}

/// Look for new articles now (in one feed, or all). Returns how many were saved.
pub fn check_feeds(id: Option<i64>) -> Result<u32> {
    reading::get()?.check_feeds(id)
}

/// Follow the feeds in an OPML file from another feed reader. Nothing is saved until they
/// publish something new. Returns (feeds followed, feeds that failed); None if cancelled.
pub fn import_feeds() -> Result<Option<(u32, Vec<String>)>> {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Import feeds")
        .add_filter("Feed lists (OPML)", &["opml", "xml"])
        .pick_file()
    else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path)?;
    let list = reading::feeds::parse_opml(&text)?;
    let r = reading::get()?;
    let mut followed = 0;
    let mut failed = Vec::new();
    for (title, url) in list {
        match r.follow_feed(&url, 0) {
            Ok(_) => followed += 1,
            Err(_) => failed.push(if title.is_empty() { url } else { title }),
        }
    }
    Ok(Some((followed, failed)))
}

/// Save the followed feeds as an OPML file. Returns where, or None if cancelled.
pub fn export_feeds() -> Result<Option<String>> {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Export feeds")
        .set_file_name("Sitestow feeds.opml")
        .add_filter("Feed list (OPML)", &["opml"])
        .save_file()
    else {
        return Ok(None);
    };
    let feeds = reading::get()?.feeds()?;
    std::fs::write(&path, reading::feeds::write_opml(&feeds))?;
    Ok(Some(path.to_string_lossy().to_string()))
}

/// Live news of articles being saved.
pub fn watch_reading(sink: StreamSink<ReadingEvent>) -> Result<()> {
    reading::get()?.set_listener(std::sync::Arc::new(move |e| {
        let _ = sink.add(e);
    }));
    Ok(())
}

/// The articles in a view (or, with a search, every article that matches, best first).
pub fn reading_list(view: ReadingView, tag: Option<String>, query: String, sort: ArticleSort) -> Result<Vec<Article>> {
    reading::get()?.list(view, tag.as_deref(), &query, sort)
}

pub fn reading_counts() -> Result<ReadingCounts> {
    reading::get()?.counts()
}

/// Save an article. Returns it (still saving) and whether it is new to the list.
pub fn save_article(url: String, tags: Vec<String>) -> Result<SaveResult> {
    let (article, is_new) = reading::get()?.add(&url, &tags)?;
    Ok(SaveResult { article, is_new })
}

/// Fetch an article again, optionally opening it in the browser first (for sites that
/// build their pages with scripts).
pub fn resave_article(id: i64, use_browser: bool) -> Result<()> {
    reading::get()?.resave(id, use_browser)
}

pub fn get_article(id: i64) -> Result<Article> {
    reading::get()?.article(id)
}

pub fn article_content(id: i64) -> Result<ArticleContent> {
    reading::get()?.content(id)
}

pub fn set_article_archived(id: i64, archived: bool) -> Result<()> {
    reading::get()?.set_archived(id, archived)
}

pub fn set_article_favourite(id: i64, favourite: bool) -> Result<()> {
    reading::get()?.set_favourite(id, favourite)
}

pub fn set_article_tags(id: i64, tags: Vec<String>) -> Result<()> {
    reading::get()?.set_tags(id, &tags)
}

pub fn set_article_progress(id: i64, progress: f64) -> Result<()> {
    reading::get()?.set_progress(id, progress)
}

pub fn rename_tag(from: String, to: String) -> Result<()> {
    reading::get()?.rename_tag(&from, &to)
}

pub fn delete_article(id: i64) -> Result<()> {
    reading::get()?.delete(id)
}

#[allow(clippy::too_many_arguments)]
pub fn add_highlight(
    article_id: i64,
    start_block: u32,
    start_offset: u32,
    end_block: u32,
    end_offset: u32,
    text: String,
    color: i32,
    note: String,
) -> Result<Highlight> {
    reading::get()?.add_highlight(article_id, start_block, start_offset, end_block, end_offset, &text, color, &note)
}

pub fn update_highlight(id: i64, note: String, color: i32) -> Result<Highlight> {
    reading::get()?.update_highlight(id, &note, color)
}

pub fn delete_highlight(id: i64) -> Result<()> {
    reading::get()?.delete_highlight(id)
}

pub fn all_highlights(query: String) -> Result<Vec<HighlightEntry>> {
    reading::get()?.all_highlights(&query)
}

/// Save highlights (of one article, or all) as a Markdown file the user picks.
pub fn export_highlights(article_id: Option<i64>) -> Result<Option<String>> {
    let text = reading::get()?.highlights_markdown(article_id)?;
    let Some(dest) = rfd::FileDialog::new()
        .set_title("Save highlights")
        .set_file_name("Highlights.md")
        .add_filter("Markdown", &["md"])
        .add_filter("Text", &["txt"])
        .save_file()
    else {
        return Ok(None);
    };
    std::fs::write(&dest, text)?;
    Ok(Some(dest.to_string_lossy().into_owned()))
}

/// Put articles in an EPUB e-book the user saves. Returns its path, or None if cancelled.
pub fn export_epub(ids: Vec<i64>, title: String) -> Result<Option<String>> {
    let Some(dest) = rfd::FileDialog::new()
        .set_title("Save as an e-book")
        .set_file_name(format!("{}.epub", util::folder_name(&title)))
        .add_filter("E-book (EPUB)", &["epub"])
        .save_file()
    else {
        return Ok(None);
    };
    reading::get()?.export_epub(&ids, &dest, &title)?;
    Ok(Some(dest.to_string_lossy().into_owned()))
}

/// Import links from Pocket, Instapaper, Omnivore, Wallabag, browser bookmarks or any
/// file of web addresses. None if the user cancelled.
pub fn import_reading_list() -> Result<Option<ImportSummary>> {
    let Some(path) = rfd::FileDialog::new()
        .set_title("Import a reading list")
        .add_filter("Exports (CSV, HTML, JSON, ZIP, text)", &["csv", "html", "htm", "json", "zip", "txt"])
        .pick_file()
    else {
        return Ok(None);
    };
    let items = reading::parse_export(&path)?;
    if items.is_empty() {
        anyhow::bail!("No web addresses were found in that file");
    }
    Ok(Some(reading::get()?.add_many(&items)?))
}

/// Open the article as a web page in the browser (served from this computer).
pub fn open_article_in_browser(id: i64) -> Result<()> {
    let r = reading::get()?;
    let a = r.article(id)?;
    if let Some(f) = a.file_path {
        util::open_with_system(&f)?;
        return Ok(());
    }
    let port = crate::engine::server::ensure_started(manager::lookup_folder)?;
    util::open_with_system(&format!("http://127.0.0.1:{port}/read/{id}/index.html"))?;
    Ok(())
}

pub fn reading_sign_in_start(url: String) -> Result<()> {
    reading::get()?.sign_in_start(&url)
}

pub fn reading_sign_in_finish() -> Result<u32> {
    reading::get()?.sign_in_finish()
}

pub fn reading_sign_in_cancel() -> Result<()> {
    reading::get()?.sign_in_cancel();
    Ok(())
}

pub fn reading_signed_in_sites() -> Result<Vec<String>> {
    Ok(reading::get()?.signed_in_sites())
}

pub fn reading_forget_sign_in(site: String) -> Result<()> {
    reading::get()?.forget_sign_in(&site)
}

pub fn reader_prefs() -> Result<ReaderPrefs> {
    Ok(reading::get()?.prefs())
}

pub fn save_reader_prefs(prefs: ReaderPrefs) -> Result<()> {
    reading::get()?.save_prefs(&prefs)
}

/// Saving from the web browser: the bookmark, and a page that sets it up.
pub fn browser_saving() -> Result<BrowserSaving> {
    let r = reading::get()?;
    let port = crate::engine::server::ensure_started(manager::lookup_folder)?;
    let token = r.token();
    Ok(BrowserSaving {
        bookmarklet: reading::bookmarklet_code(port, &token),
        setup_page: format!("http://127.0.0.1:{port}/read/setup?t={token}"),
        stable: port == crate::engine::server::USUAL_PORT,
    })
}

/// Read an article aloud from a block on, with Windows' voice.
pub fn speak_article(id: i64, from_block: u32) -> Result<()> {
    reading::get()?.speak(id, from_block)
}

pub fn stop_speaking() -> Result<()> {
    reading::get()?.stop_speaking();
    Ok(())
}

pub fn is_speaking() -> Result<bool> {
    Ok(reading::get()?.speaking())
}
