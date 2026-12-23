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
