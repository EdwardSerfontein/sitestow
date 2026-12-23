//! A copy's memory, kept inside the project in `.sitestow/state.db`: every address seen, what
//! happened to it, where it was saved, and the original pages (so links can be rebuilt and
//! the site updated later). Moving the project folder keeps all of it.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use super::names;

pub const QUEUED: i64 = 0;
pub const DONE: i64 = 2;
pub const FAILED: i64 = 3;
pub const SKIPPED: i64 = 4;
pub const REDIRECT: i64 = 5;

pub const KIND_PAGE: i64 = 0;
pub const KIND_ASSET: i64 = 1;

/// Why something was skipped, so a later run knows whether to try it again.
pub const SKIP_SCOPE: i64 = 1;
pub const SKIP_ROBOTS: i64 = 2;
pub const SKIP_SIZE: i64 = 3;
pub const SKIP_LIMIT: i64 = 4;

pub const CHANGE_NONE: i64 = 0;
pub const CHANGE_ADDED: i64 = 1;
pub const CHANGE_CHANGED: i64 = 2;
pub const CHANGE_GONE: i64 = 3;

pub struct Store {
    conn: Connection,
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: i64,
    pub url: String,
    pub kind: i64,
    pub depth: u32,
    pub parent: Option<String>,
    pub etag: Option<String>,
    pub modified: Option<String>,
    pub had_local: bool,
    pub attempts: u32,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub pages: u32,
    pub files: u32,
    pub queued: u32,
    pub failed: u32,
    pub skipped: u32,
    pub bytes: u64,
}

pub struct DoneRecord<'a> {
    pub status: u16,
    pub mime: &'a str,
    pub size: u64,
    pub etag: Option<&'a str>,
    pub modified: Option<&'a str>,
    pub local: &'a str,
    pub raw: Option<&'a [u8]>,
    pub hash: u64,
    pub change: i64,
    pub run: i64,
    pub is_page: bool,
}

pub fn state_dir(folder: &Path) -> PathBuf {
    folder.join(".sitestow")
}

fn compress(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

fn decompress(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = flate2::read::DeflateDecoder::new(data).read_to_end(&mut out);
    out
}

impl Store {
    pub fn open(folder: &Path) -> Result<Store> {
        let dir = state_dir(folder);
        std::fs::create_dir_all(&dir)?;
        #[cfg(windows)]
        {
            // Hide the state folder so the copy's folder shows only the website.
            let _ = super::util::hidden_command("attrib").arg("+h").arg(&dir).status();
        }
        let conn = Connection::open(dir.join("state.db"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS urls (
                id INTEGER PRIMARY KEY,
                url TEXT NOT NULL UNIQUE,
                kind INTEGER NOT NULL,
                depth INTEGER NOT NULL,
                state INTEGER NOT NULL,
                parent INTEGER,
                status INTEGER,
                mime TEXT,
                size INTEGER,
                etag TEXT,
                modified TEXT,
                local TEXT,
                local_key TEXT UNIQUE,
                note TEXT,
                skip_kind INTEGER,
                redirect TEXT,
                raw BLOB,
                hash TEXT,
                is_page INTEGER NOT NULL DEFAULT 0,
                run INTEGER NOT NULL DEFAULT 0,
                change INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS urls_state ON urls(state);",
        )?;
        Ok(Store { conn })
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn begin(&self) {
        let _ = self.conn.execute_batch("BEGIN");
    }

    pub fn commit(&self) {
        let _ = self.conn.execute_batch("COMMIT");
    }

    pub fn is_empty(&self) -> bool {
        self.conn
            .query_row("SELECT COUNT(*) FROM urls", [], |r| r.get::<_, i64>(0))
            .map(|n| n == 0)
            .unwrap_or(true)
    }

    /// Every address seen so far, for skipping duplicates quickly.
    pub fn all_urls(&self) -> Result<HashMap<String, i64>> {
        let mut st = self.conn.prepare("SELECT url, id FROM urls")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn insert(&self, url: &str, kind: i64, depth: u32, parent: Option<i64>, state: i64, note: Option<&str>, skip_kind: Option<i64>) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO urls(url, kind, depth, state, parent, note, skip_kind) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![url, kind, depth, state, parent, note, skip_kind],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Everything waiting to be fetched, shallowest first.
    pub fn queued(&self) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare(
            "SELECT u.id, u.url, u.kind, u.depth, p.url, u.etag, u.modified, u.local IS NOT NULL
             FROM urls u LEFT JOIN urls p ON p.id = u.parent
             WHERE u.state = ?1 ORDER BY u.depth, u.id",
        )?;
        let rows = st.query_map([QUEUED], |r| {
            Ok(Task {
                id: r.get(0)?,
                url: r.get(1)?,
                kind: r.get(2)?,
                depth: r.get(3)?,
                parent: r.get(4)?,
                etag: r.get(5)?,
                modified: r.get(6)?,
                had_local: r.get(7)?,
                attempts: 0,
            })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Skipped addresses, so a run with different settings can take them after all.
    pub fn skipped(&self) -> Result<Vec<(i64, String, i64, u32, i64, Option<u64>)>> {
        let mut st = self.conn.prepare("SELECT id, url, kind, depth, COALESCE(skip_kind, 1), size FROM urls WHERE state=?1")?;
        let rows = st.query_map([SKIPPED], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, Option<i64>>(5)?.map(|v| v as u64))))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn requeue(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE urls SET state=?1, note=NULL, skip_kind=NULL WHERE id=?2", params![QUEUED, id])?;
        Ok(())
    }

    /// Give everything that failed another go.
    pub fn requeue_failed(&self) -> Result<usize> {
        Ok(self.conn.execute("UPDATE urls SET state=?1, note=NULL WHERE state=?2", params![QUEUED, FAILED])?)
    }

    /// Before an update: check every copied address again.
    pub fn reset_for_update(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE urls SET state=?1 WHERE state IN (?2, ?3, ?4)",
            params![QUEUED, DONE, FAILED, REDIRECT],
        )?)
    }

    pub fn local_of(&self, id: i64) -> Option<String> {
        self.conn
            .query_row("SELECT local FROM urls WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    pub fn hash_of(&self, id: i64) -> Option<String> {
        self.conn
            .query_row("SELECT hash FROM urls WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    /// Reserve a file name for an address, numbering it (`page-2.html`) if another address
    /// already has it. Names are compared without case, as Windows does.
    pub fn claim_local(&self, candidate: &str, id: i64) -> Result<String> {
        for n in 1..10_000u32 {
            let name = if n == 1 { candidate.to_string() } else { names::numbered(candidate, n) };
            let key = name.to_lowercase();
            let owner: Option<i64> = self
                .conn
                .query_row("SELECT id FROM urls WHERE local_key=?1", [&key], |r| r.get(0))
                .optional()?;
            match owner {
                Some(o) if o != id => continue,
                _ => {
                    self.conn.execute("UPDATE urls SET local=?1, local_key=?2 WHERE id=?3", params![name, key, id])?;
                    return Ok(name);
                }
            }
        }
        anyhow::bail!("no free file name for {candidate}")
    }

    pub fn mark_done(&self, id: i64, d: &DoneRecord) -> Result<()> {
        let raw = d.raw.map(compress);
        self.conn.execute(
            "UPDATE urls SET state=?1, status=?2, mime=?3, size=?4, etag=?5, modified=?6, local=?7,
                local_key=?8, raw=?9, hash=?10, change=?11, run=?12, is_page=?13, note=NULL, redirect=NULL
             WHERE id=?14",
            params![
                DONE, d.status, d.mime, d.size as i64, d.etag, d.modified, d.local, d.local.to_lowercase(),
                raw, format!("{:016x}", d.hash), d.change, d.run, d.is_page, id
            ],
        )?;
        Ok(())
    }

    /// The server said nothing changed: keep everything, note the check.
    pub fn mark_unchanged(&self, id: i64, run: i64) -> Result<()> {
        self.conn.execute("UPDATE urls SET state=?1, change=?2, run=?3 WHERE id=?4", params![DONE, CHANGE_NONE, run, id])?;
        Ok(())
    }

    /// Gone from the site, but the earlier copy stays and keeps working.
    pub fn mark_gone(&self, id: i64, status: u16, run: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE urls SET state=?1, change=?2, run=?3, status=?4, note='No longer on the site (the earlier copy is kept)' WHERE id=?5",
            params![DONE, CHANGE_GONE, run, status, id],
        )?;
        Ok(())
    }

    pub fn mark_failed(&self, id: i64, status: Option<u16>, note: &str, run: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE urls SET state=?1, status=?2, note=?3, run=?4 WHERE id=?5",
            params![FAILED, status, note, run, id],
        )?;
        Ok(())
    }

    pub fn mark_skipped(&self, id: i64, note: &str, skip_kind: i64, size: Option<u64>) -> Result<()> {
        self.conn.execute(
            "UPDATE urls SET state=?1, note=?2, skip_kind=?3, size=COALESCE(?4, size) WHERE id=?5",
            params![SKIPPED, note, skip_kind, size.map(|s| s as i64), id],
        )?;
        Ok(())
    }

    pub fn mark_redirect(&self, id: i64, status: u16, target: &str, run: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE urls SET state=?1, status=?2, redirect=?3, run=?4 WHERE id=?5",
            params![REDIRECT, status, target, run, id],
        )?;
        Ok(())
    }

    pub fn counts(&self) -> Counts {
        let q = |sql: &str| -> i64 { self.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
        Counts {
            pages: q("SELECT COUNT(*) FROM urls WHERE state=2 AND is_page=1") as u32,
            files: q("SELECT COUNT(*) FROM urls WHERE state=2") as u32,
            queued: q("SELECT COUNT(*) FROM urls WHERE state=0") as u32,
            failed: q("SELECT COUNT(*) FROM urls WHERE state=3") as u32,
            skipped: q("SELECT COUNT(*) FROM urls WHERE state=4") as u32,
            bytes: q("SELECT COALESCE(SUM(size),0) FROM urls WHERE state=2") as u64,
        }
    }

    /// Pages planned so far (copied or waiting), for the page limit.
    pub fn planned_pages(&self) -> u32 {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM urls WHERE (state=2 AND is_page=1) OR (state=0 AND kind=0)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as u32
    }

    /// Address → saved file, with redirects followed to where they ended up.
    pub fn url_map(&self) -> Result<HashMap<String, String>> {
        let mut map = HashMap::new();
        {
            let mut st = self.conn.prepare("SELECT url, local FROM urls WHERE state=2 AND local IS NOT NULL")?;
            for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
                let (u, l) = row?;
                map.insert(u, l);
            }
        }
        let mut redirects: HashMap<String, String> = HashMap::new();
        {
            let mut st = self.conn.prepare("SELECT url, redirect FROM urls WHERE state=5 AND redirect IS NOT NULL")?;
            for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
                let (u, t) = row?;
                redirects.insert(u, t);
            }
        }
        for (from, first) in &redirects {
            let mut target = first.clone();
            for _ in 0..10 {
                match redirects.get(&target) {
                    Some(next) => target = next.clone(),
                    None => break,
                }
            }
            if let Some(local) = map.get(&target).cloned() {
                map.insert(from.clone(), local);
            }
        }
        Ok(map)
    }

    /// Ids of saved pages and stylesheets whose links need rebuilding.
    pub fn buildable(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare("SELECT id FROM urls WHERE state=2 AND raw IS NOT NULL AND local IS NOT NULL ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// (url, local, mime, original bytes) of one saved page or stylesheet.
    pub fn original(&self, id: i64) -> Result<(String, String, String, Vec<u8>)> {
        let (url, local, mime, raw): (String, String, String, Vec<u8>) = self.conn.query_row(
            "SELECT url, local, COALESCE(mime,''), raw FROM urls WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        Ok((url, local, mime, decompress(&raw)))
    }

    pub fn recent(&self, n: u32) -> Vec<(String, String, u64, bool)> {
        let Ok(mut st) = self.conn.prepare(
            "SELECT url, local, COALESCE(size,0), is_page FROM urls WHERE state=2 AND local IS NOT NULL ORDER BY rowid DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        st.query_map([n], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64, r.get(3)?)))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }

    /// (url, reason, page it was found on) for everything that failed.
    pub fn problems(&self, limit: u32) -> Vec<(String, String, Option<String>)> {
        let Ok(mut st) = self.conn.prepare(
            "SELECT u.url, COALESCE(u.note,'Failed'), p.url FROM urls u LEFT JOIN urls p ON p.id=u.parent
             WHERE u.state=3 ORDER BY u.id LIMIT ?1",
        ) else {
            return Vec::new();
        };
        st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }

    /// (reason, count, up to `examples` addresses) for skipped addresses, biggest group first.
    pub fn skip_groups(&self, examples: u32) -> Vec<(String, u32, Vec<String>)> {
        let Ok(mut st) = self.conn.prepare(
            "SELECT COALESCE(note,'Skipped'), COUNT(*) FROM urls WHERE state=4 GROUP BY 1 ORDER BY 2 DESC",
        ) else {
            return Vec::new();
        };
        let groups: Vec<(String, u32)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32)))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default();
        groups
            .into_iter()
            .map(|(reason, count)| {
                let ex = self
                    .conn
                    .prepare("SELECT url FROM urls WHERE state=4 AND COALESCE(note,'Skipped')=?1 ORDER BY id LIMIT ?2")
                    .and_then(|mut st| {
                        st.query_map(params![reason, examples], |r| r.get(0))
                            .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<String>>())
                    })
                    .unwrap_or_default();
                (reason, count, ex)
            })
            .collect()
    }

    /// Counts and examples of what the given run added, changed and found gone.
    pub fn changes(&self, run: i64, examples: u32) -> [(u32, Vec<String>); 4] {
        let one = |change: i64| -> (u32, Vec<String>) {
            let count = self
                .conn
                .query_row("SELECT COUNT(*) FROM urls WHERE run=?1 AND state=2 AND change=?2", params![run, change], |r| r.get::<_, i64>(0))
                .unwrap_or(0) as u32;
            let ex = self
                .conn
                .prepare("SELECT url FROM urls WHERE run=?1 AND state=2 AND change=?2 ORDER BY is_page DESC, id LIMIT ?3")
                .and_then(|mut st| {
                    st.query_map(params![run, change, examples], |r| r.get(0))
                        .map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<String>>())
                })
                .unwrap_or_default();
            (count, ex)
        };
        [one(CHANGE_NONE), one(CHANGE_ADDED), one(CHANGE_CHANGED), one(CHANGE_GONE)]
    }

    /// A small picture to show for the project: the site's touch icon or a PNG favicon.
    pub fn icon(&self) -> Option<String> {
        self.conn
            .query_row(
                "SELECT local FROM urls WHERE state=2 AND local IS NOT NULL
                   AND mime IN ('image/png','image/jpeg','image/gif','image/webp')
                   AND (url LIKE '%icon%' OR url LIKE '%logo%') AND depth=0
                 ORDER BY CASE WHEN url LIKE '%apple-touch-icon%' THEN 0 WHEN url LIKE '%icon%' THEN 1 ELSE 2 END, id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn first_local(&self, url: &str) -> Option<String> {
        self.url_map().ok()?.get(url).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sitestow-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_never_clash_and_redirects_resolve() {
        let dir = temp_dir("store");
        let s = Store::open(&dir).unwrap();
        let a = s.insert("https://a.com/X", KIND_PAGE, 0, None, QUEUED, None, None).unwrap();
        let b = s.insert("https://a.com/x", KIND_PAGE, 1, Some(a), QUEUED, None, None).unwrap();
        let r = s.insert("https://a.com/old", KIND_PAGE, 1, Some(a), QUEUED, None, None).unwrap();
        assert_eq!(s.claim_local("a.com/X.html", a).unwrap(), "a.com/X.html");
        assert_eq!(s.claim_local("a.com/x.html", b).unwrap(), "a.com/x-2.html");
        assert_eq!(s.claim_local("a.com/X.html", a).unwrap(), "a.com/X.html");
        let rec = |local: &'static str| DoneRecord {
            status: 200, mime: "text/html", size: 10, etag: None, modified: None, local,
            raw: Some(b"<p>hi</p>"), hash: 1, change: CHANGE_ADDED, run: 1, is_page: true,
        };
        s.mark_done(a, &rec("a.com/X.html")).unwrap();
        s.mark_redirect(r, 301, "https://a.com/X", 1).unwrap();
        let map = s.url_map().unwrap();
        assert_eq!(map["https://a.com/old"], "a.com/X.html");
        assert_eq!(s.original(a).unwrap().3, b"<p>hi</p>");
        assert_eq!(s.counts().pages, 1);
        assert_eq!(s.queued().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
