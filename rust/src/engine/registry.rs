//! The list of projects and the app's settings, in `%LOCALAPPDATA%\Sitestow\sitestow.db`.
//! Each project's own details live in its folder (see `store`).

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use super::util::now_secs;
use crate::api::types::{AppSettings, CopySettings, ProjectInfo, ProjectState, SpeedMode};

pub struct Registry {
    conn: Connection,
}

/// `%LOCALAPPDATA%\Sitestow`, or `SITESTOW_HOME` when set (portable use and tests).
pub fn data_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("SITESTOW_HOME") {
        return PathBuf::from(home);
    }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("Sitestow")
}

fn default_base_folder() -> String {
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("Sitestow")
        .to_string_lossy()
        .into_owned()
}

fn state_from(s: &str) -> ProjectState {
    match s {
        "Copying" | "Building" | "Stopped" => ProjectState::Stopped,
        "Complete" => ProjectState::Complete,
        "Failed" => ProjectState::Failed,
        _ => ProjectState::NotStarted,
    }
}

fn speed_from(s: &str) -> SpeedMode {
    match s {
        "Gentle" => SpeedMode::Gentle,
        "Fast" => SpeedMode::Fast,
        _ => SpeedMode::Normal,
    }
}

impl Registry {
    pub fn open(dir: &Path) -> Result<Registry> {
        std::fs::create_dir_all(dir)?;
        let conn = Connection::open(dir.join("sitestow.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS projects (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                folder TEXT NOT NULL,
                start_urls TEXT NOT NULL,
                settings TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                last_run_at INTEGER,
                state TEXT NOT NULL DEFAULT 'New',
                pages INTEGER NOT NULL DEFAULT 0,
                files INTEGER NOT NULL DEFAULT 0,
                bytes INTEGER NOT NULL DEFAULT 0,
                failed INTEGER NOT NULL DEFAULT 0,
                queued INTEGER NOT NULL DEFAULT 0,
                message TEXT NOT NULL DEFAULT '',
                icon TEXT
             );
             CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        Ok(Registry { conn })
    }

    fn row(r: &rusqlite::Row) -> rusqlite::Result<ProjectInfo> {
        let urls: String = r.get(3)?;
        let settings: String = r.get(4)?;
        let state: String = r.get(7)?;
        let folder: String = r.get(2)?;
        let icon: Option<String> = r.get(14)?;
        Ok(ProjectInfo {
            id: r.get(0)?,
            name: r.get(1)?,
            icon_path: icon.map(|i| Path::new(&folder).join(i).to_string_lossy().into_owned()),
            signed_in: super::browser::has_sign_in(Path::new(&folder)),
            folder,
            start_urls: serde_json::from_str(&urls).unwrap_or_default(),
            settings: serde_json::from_str::<CopySettings>(&settings).unwrap_or_default(),
            created_at: r.get(5)?,
            last_run_at: r.get(6)?,
            state: state_from(&state),
            pages: r.get::<_, i64>(8)? as u32,
            files: r.get::<_, i64>(9)? as u32,
            bytes: r.get::<_, i64>(10)?,
            failed: r.get::<_, i64>(11)? as u32,
            queued: r.get::<_, i64>(12)? as u32,
            message: r.get(13)?,
        })
    }

    const COLUMNS: &'static str = "id, name, folder, start_urls, settings, created_at, last_run_at, state, pages, files, bytes, failed, queued, message, icon";

    /// Newest activity first.
    pub fn list(&self) -> Result<Vec<ProjectInfo>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {} FROM projects ORDER BY COALESCE(last_run_at, created_at) DESC, id DESC",
            Self::COLUMNS
        ))?;
        let rows = st.query_map([], Self::row)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn get(&self, id: i64) -> Result<ProjectInfo> {
        self.conn
            .query_row(&format!("SELECT {} FROM projects WHERE id=?1", Self::COLUMNS), [id], Self::row)
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("That copy no longer exists"))
    }

    pub fn folder_of(&self, id: i64) -> Option<PathBuf> {
        self.conn
            .query_row("SELECT folder FROM projects WHERE id=?1", [id], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .map(PathBuf::from)
    }

    pub fn folder_in_use(&self, folder: &str) -> bool {
        self.conn
            .query_row("SELECT COUNT(*) FROM projects WHERE lower(folder)=lower(?1)", [folder], |r| r.get::<_, i64>(0))
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn insert(&self, name: &str, folder: &str, urls: &[String], settings: &CopySettings) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO projects(name, folder, start_urls, settings, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![name, folder, serde_json::to_string(urls)?, serde_json::to_string(settings)?, now_secs()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn set_settings(&self, id: i64, name: &str, settings: &CopySettings) -> Result<()> {
        self.conn.execute(
            "UPDATE projects SET name=?1, settings=?2 WHERE id=?3",
            params![name, serde_json::to_string(settings)?, id],
        )?;
        Ok(())
    }

    pub fn set_running(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE projects SET state='Copying', last_run_at=?1, message='' WHERE id=?2",
            params![now_secs(), id],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish(&self, id: i64, state: ProjectState, message: &str, pages: u32, files: u32, bytes: u64, failed: u32, queued: u32, icon: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE projects SET state=?1, message=?2, pages=?3, files=?4, bytes=?5, failed=?6, queued=?7,
                icon=COALESCE(?8, icon) WHERE id=?9",
            params![format!("{state:?}"), message, pages, files, bytes as i64, failed, queued, icon, id],
        )?;
        Ok(())
    }

    /// After a crash or forced quit, nothing is running any more.
    pub fn settle_interrupted(&self) -> Result<()> {
        self.conn.execute(
            "UPDATE projects SET state='Stopped', message='Interrupted. Continue to copy the rest.'
             WHERE state IN ('Copying','Building')",
            [],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM projects WHERE id=?1", [id])?;
        Ok(())
    }

    fn setting(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    fn put(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn app_settings(&self) -> AppSettings {
        AppSettings {
            base_folder: self.setting("base_folder").unwrap_or_else(default_base_folder),
            notify_on_finish: self.setting("notify_on_finish").map(|v| v == "1").unwrap_or(true),
            default_speed: speed_from(&self.setting("default_speed").unwrap_or_default()),
            start_with_windows: self.setting("start_with_windows").map(|v| v == "1").unwrap_or(false),
        }
    }

    pub fn save_app_settings(&self, s: &AppSettings) -> Result<()> {
        self.put("base_folder", &s.base_folder)?;
        self.put("notify_on_finish", if s.notify_on_finish { "1" } else { "0" })?;
        self.put("default_speed", &format!("{:?}", s.default_speed))?;
        self.put("start_with_windows", if s.start_with_windows { "1" } else { "0" })?;
        Ok(())
    }
}
