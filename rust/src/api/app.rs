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
