//! Feeds (RSS and Atom) whose new articles go into the reading list by themselves.
//! The XML clean-up and date reading are shared with Reelstow's podcast feeds.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use roxmltree::{Document, Node, ParsingOptions};
use rusqlite::{params, OptionalExtension};

use super::{clean_url, client, read_limited, Reading, MAX_PAGE};
use crate::api::types::FeedInfo;
use crate::engine::util::now_secs;

/// Articles saved from a feed the moment it is followed.
pub const SAVE_ON_FOLLOW: usize = 3;
/// At most this many new articles per feed and check (a feed that republishes everything
/// must not flood the list).
const MAX_NEW_PER_CHECK: usize = 10;
/// How often feeds are checked while Sitestow is open.
const CHECK_EVERY_SECS: i64 = 3 * 3600;

pub(super) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS feeds (
        id INTEGER PRIMARY KEY,
        url TEXT NOT NULL UNIQUE,
        title TEXT NOT NULL DEFAULT '',
        site TEXT NOT NULL DEFAULT '',
        added_at INTEGER NOT NULL,
        last_checked INTEGER NOT NULL DEFAULT 0,
        last_error TEXT,
        etag TEXT,
        last_modified TEXT
    );
    CREATE TABLE IF NOT EXISTS feed_items (
        feed_id INTEGER NOT NULL,
        guid TEXT NOT NULL,
        article_id INTEGER,
        PRIMARY KEY (feed_id, guid)
    );";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedDoc {
    pub title: String,
    /// The site the feed belongs to.
    pub site: String,
    /// Newest first.
    pub items: Vec<FeedItem>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeedItem {
    pub guid: String,
    pub title: String,
    pub link: String,
    /// Milliseconds since 1970, 0 when unknown.
    pub published: i64,
}

/// Read an RSS (0.9x, 1.0, 2.0) or Atom feed.
pub fn parse_feed(xml: &str) -> Result<FeedDoc> {
    let clean = sanitize(xml);
    let doc = parse_doc(&clean)?;
    let root = doc.root_element();
    let mut feed = FeedDoc::default();
    match root.tag_name().name() {
        "rss" | "RDF" => {
            let channel = child(root, "channel").ok_or_else(|| anyhow!("this feed has no channel"))?;
            feed.title = text_of(child(channel, "title"));
            feed.site = channel
                .children()
                .find(|c| c.is_element() && c.tag_name().name() == "link" && c.tag_name().namespace().is_none())
                .map(|l| text_of(Some(l)))
                .unwrap_or_default();
            // RSS 1.0 keeps its items beside the channel, 2.0 inside it.
            let items = root
                .descendants()
                .filter(|c| c.is_element() && c.tag_name().name() == "item");
            for it in items {
                let link = [text_of(child(it, "link")), it.attribute(("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "about")).unwrap_or("").to_string()]
                    .into_iter()
                    .find(|l| l.starts_with("http"))
                    .or_else(|| {
                        // A permalink guid is the article's address.
                        let g = child(it, "guid")?;
                        let t = text_of(Some(g));
                        (g.attribute("isPermaLink") != Some("false") && t.starts_with("http")).then_some(t)
                    })
                    .unwrap_or_default();
                if link.is_empty() {
                    continue;
                }
                let guid = text_of(child(it, "guid"));
                let date = [text_of(child(it, "pubDate")), text_of(child(it, "date")), text_of(child(it, "published"))]
                    .into_iter()
                    .find(|d| !d.is_empty())
                    .unwrap_or_default();
                feed.items.push(FeedItem {
                    guid: if guid.is_empty() { link.clone() } else { guid },
                    title: decode_entities(&text_of(child(it, "title"))),
                    link,
                    published: parse_date(&date),
                });
            }
        }
        "feed" => {
            let link_of = |n: Node| {
                n.children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "link")
                    .find(|c| matches!(c.attribute("rel").unwrap_or("alternate"), "alternate"))
                    .and_then(|c| c.attribute("href"))
                    .unwrap_or("")
                    .to_string()
            };
            feed.title = text_of(child(root, "title"));
            feed.site = link_of(root);
            for e in root.children().filter(|c| c.is_element() && c.tag_name().name() == "entry") {
                let link = link_of(e);
                if link.is_empty() {
                    continue;
                }
                let id = text_of(child(e, "id"));
                feed.items.push(FeedItem {
                    guid: if id.is_empty() { link.clone() } else { id },
                    title: decode_entities(&text_of(child(e, "title"))),
                    link,
                    published: parse_date(&text_of(child(e, "published").or_else(|| child(e, "updated")))),
                });
            }
        }
        other => bail!("not a feed (found <{other}>)"),
    }
    feed.title = decode_entities(feed.title.trim());
    // Newest first; feeds without dates keep their own order.
    if feed.items.iter().all(|i| i.published > 0) {
        feed.items.sort_by(|a, b| b.published.cmp(&a.published));
    }
    Ok(feed)
}

/// Feeds listed in an OPML file (the format every feed reader exports): (title, address).
pub fn parse_opml(xml: &str) -> Result<Vec<(String, String)>> {
    let clean = sanitize(xml);
    let doc = parse_doc(&clean)?;
    let mut out: Vec<(String, String)> = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "outline") {
        let url = n.attribute("xmlUrl").or_else(|| n.attribute("xmlurl")).unwrap_or("").trim();
        if url.is_empty() || out.iter().any(|(_, u)| u == url) {
            continue;
        }
        let title = n.attribute("title").or_else(|| n.attribute("text")).unwrap_or("").to_string();
        out.push((title, url.to_string()));
    }
    if out.is_empty() {
        bail!("No feeds were found in that file");
    }
    Ok(out)
}

pub fn write_opml(feeds: &[FeedInfo]) -> String {
    let attr = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n  <head><title>Sitestow feeds</title></head>\n  <body>\n",
    );
    for f in feeds {
        s.push_str(&format!(
            "    <outline type=\"rss\" text=\"{0}\" title=\"{0}\" xmlUrl=\"{1}\" htmlUrl=\"{2}\"/>\n",
            attr(&f.title),
            attr(&f.url),
            attr(&f.site)
        ));
    }
    s.push_str("  </body>\n</opml>\n");
    s
}

/// The tag articles from a feed get: its name, kept short.
fn feed_tag(title: &str) -> String {
    let t: String = title.split(['|', '–', '—', ':']).next().unwrap_or(title).trim().chars().take(40).collect();
    if t.is_empty() { "Feed".into() } else { t }
}

struct Fetched {
    /// None: not changed since the last check.
    body: Option<String>,
    final_url: String,
    etag: Option<String>,
    last_modified: Option<String>,
}

fn fetch(url: &str, etag: Option<&str>, modified: Option<&str>) -> Result<Fetched> {
    let c = client(&[], true)?;
    let mut req = c
        .get(url)
        .header("Accept", "application/rss+xml, application/atom+xml, application/xml;q=0.9, text/html;q=0.8, */*;q=0.5");
    if let Some(e) = etag {
        req = req.header("If-None-Match", e);
    }
    if let Some(m) = modified {
        req = req.header("If-Modified-Since", m);
    }
    let resp = req.send().with_context(|| format!("Could not reach {url}"))?;
    let header = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let (etag, last_modified, final_url) = (header("etag"), header("last-modified"), resp.url().to_string());
    if resp.status().as_u16() == 304 {
        return Ok(Fetched { body: None, final_url, etag, last_modified });
    }
    if !resp.status().is_success() {
        bail!("The site answered {}", resp.status());
    }
    let body = read_limited(resp, MAX_PAGE)?;
    Ok(Fetched { body: Some(String::from_utf8_lossy(&body).to_string()), final_url, etag, last_modified })
}

/// A feed's address and contents, from the feed itself or a page that links to one.
fn discover(url: &str) -> Result<(String, FeedDoc)> {
    let f = fetch(url, None, None)?;
    let body = f.body.unwrap_or_default();
    if let Ok(doc) = parse_feed(&body) {
        return Ok((f.final_url, doc));
    }
    let link = find_feed_link(&body, &f.final_url).ok_or_else(|| {
        anyhow!("No feed was found on that page. Try the site's RSS or Atom address (often ending in /feed or /rss).")
    })?;
    let f2 = fetch(&link, None, None)?;
    let doc = parse_feed(&f2.body.unwrap_or_default()).context("The site's feed could not be read")?;
    Ok((f2.final_url, doc))
}

impl Reading {
    fn feed_row(r: &rusqlite::Row) -> rusqlite::Result<FeedInfo> {
        Ok(FeedInfo {
            id: r.get(0)?,
            url: r.get(1)?,
            title: r.get(2)?,
            site: r.get(3)?,
            last_checked: r.get(4)?,
            last_error: r.get(5)?,
            saved: r.get::<_, i64>(6)? as u32,
        })
    }

    pub fn feeds(&self) -> Result<Vec<FeedInfo>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT f.id, f.url, f.title, f.site, f.last_checked, f.last_error,
                (SELECT COUNT(*) FROM feed_items i WHERE i.feed_id = f.id AND i.article_id IS NOT NULL)
             FROM feeds f ORDER BY f.title COLLATE NOCASE",
        )?;
        let rows = st.query_map([], Self::feed_row)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    fn feed(&self, id: i64) -> Result<FeedInfo> {
        self.feeds()?.into_iter().find(|f| f.id == id).ok_or_else(|| anyhow!("That feed is no longer followed"))
    }

    /// Follow a feed (or a site that announces one). Its items so far count as seen; the
    /// newest `save_now` are saved to the list straight away.
    pub fn follow_feed(&'static self, input: &str, save_now: usize) -> Result<FeedInfo> {
        let url = clean_url(input)?;
        if let Some(id) = self.feed_id(url.as_str()) {
            return self.feed(id);
        }
        let (feed_url, doc) = discover(url.as_str())?;
        if let Some(id) = self.feed_id(&feed_url) {
            return self.feed(id);
        }
        let title = if doc.title.is_empty() { super::host_of(&feed_url) } else { doc.title.clone() };
        let id = {
            let c = self.conn.lock().unwrap();
            c.execute(
                "INSERT INTO feeds (url, title, site, added_at, last_checked) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![feed_url, title, doc.site, now_secs()],
            )?;
            c.last_insert_rowid()
        };
        let tag = feed_tag(&title);
        for (i, item) in doc.items.iter().enumerate() {
            let article = if i < save_now { self.save_from_feed(&item.link, &tag) } else { None };
            let c = self.conn.lock().unwrap();
            c.execute(
                "INSERT OR IGNORE INTO feed_items (feed_id, guid, article_id) VALUES (?1, ?2, ?3)",
                params![id, item.guid, article],
            )?;
        }
        self.feed(id)
    }

    fn feed_id(&self, url: &str) -> Option<i64> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT id FROM feeds WHERE url = ?1", [url], |r| r.get(0)).optional().ok().flatten()
    }

    /// Save an article found in a feed. One already in the list is left where it is (an
    /// archived article stays archived).
    fn save_from_feed(&'static self, link: &str, tag: &str) -> Option<i64> {
        let url = clean_url(link).ok()?;
        let existing: Option<i64> = {
            let c = self.conn.lock().unwrap();
            c.query_row("SELECT id FROM articles WHERE url = ?1", [url.as_str()], |r| r.get(0)).optional().ok().flatten()
        };
        if existing.is_some() {
            return existing;
        }
        self.add(url.as_str(), &[tag.to_string()]).ok().map(|(a, _)| a.id)
    }

    pub fn unfollow_feed(&self, id: i64) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute("DELETE FROM feed_items WHERE feed_id = ?1", [id])?;
        c.execute("DELETE FROM feeds WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Look for new articles in every feed (or one). Returns how many were saved.
    pub fn check_feeds(&'static self, only: Option<i64>) -> Result<u32> {
        let mut saved = 0;
        for f in self.feeds()?.into_iter().filter(|f| only.is_none_or(|o| o == f.id)) {
            match self.check_feed(&f) {
                Ok(n) => saved += n,
                Err(e) => {
                    let c = self.conn.lock().unwrap();
                    let _ = c.execute(
                        "UPDATE feeds SET last_checked = ?2, last_error = ?3 WHERE id = ?1",
                        params![f.id, now_secs(), format!("{e:#}")],
                    );
                }
            }
        }
        Ok(saved)
    }

    fn check_feed(&'static self, f: &FeedInfo) -> Result<u32> {
        let (etag, modified): (Option<String>, Option<String>) = {
            let c = self.conn.lock().unwrap();
            c.query_row("SELECT etag, last_modified FROM feeds WHERE id = ?1", [f.id], |r| Ok((r.get(0)?, r.get(1)?)))?
        };
        let fetched = fetch(&f.url, etag.as_deref(), modified.as_deref())?;
        let mut saved = 0;
        if let Some(body) = &fetched.body {
            let doc = parse_feed(body).context("The feed could not be read")?;
            let tag = feed_tag(&f.title);
            let new: Vec<&FeedItem> = {
                let c = self.conn.lock().unwrap();
                doc.items
                    .iter()
                    .filter(|i| {
                        c.query_row("SELECT 1 FROM feed_items WHERE feed_id = ?1 AND guid = ?2", params![f.id, i.guid], |_| Ok(()))
                            .optional()
                            .ok()
                            .flatten()
                            .is_none()
                    })
                    .collect()
            };
            for (n, item) in new.iter().enumerate() {
                let article = if n < MAX_NEW_PER_CHECK { self.save_from_feed(&item.link, &tag) } else { None };
                if article.is_some() {
                    saved += 1;
                }
                let c = self.conn.lock().unwrap();
                c.execute(
                    "INSERT OR IGNORE INTO feed_items (feed_id, guid, article_id) VALUES (?1, ?2, ?3)",
                    params![f.id, item.guid, article],
                )?;
            }
        }
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE feeds SET last_checked = ?2, last_error = NULL,
                etag = COALESCE(?3, etag), last_modified = COALESCE(?4, last_modified) WHERE id = ?1",
            params![f.id, now_secs(), fetched.etag, fetched.last_modified],
        )?;
        Ok(saved)
    }

    /// Check the feeds every few hours while Sitestow runs.
    pub fn start_feed_checks(&'static self) {
        static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(60));
            loop {
                let due = self
                    .feeds()
                    .map(|fs| fs.iter().any(|f| now_secs() - f.last_checked >= CHECK_EVERY_SECS))
                    .unwrap_or(false);
                if due {
                    let _ = self.check_feeds(None);
                }
                std::thread::sleep(Duration::from_secs(15 * 60));
            }
        });
    }
}

// ------------------------------------------------------------------ shared with Reelstow

/// Make the XML that real feeds send acceptable to a strict parser.
fn sanitize(xml: &str) -> String {
    let xml = xml.trim_start_matches('\u{feff}').trim_start();
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    // HTML entities (&nbsp; &rsquo; …) are common outside CDATA but unknown to XML.
    while let Some(i) = rest.find(['&', '<']) {
        out.push_str(&rest[..i]);
        if rest[i..].starts_with('<') {
            // CDATA is taken as it is.
            let end = if rest[i..].starts_with("<![CDATA[") {
                rest[i..].find("]]>").map(|e| i + e + 3).unwrap_or(rest.len())
            } else {
                i + 1
            };
            out.push_str(&rest[i..end]);
            rest = &rest[end..];
            continue;
        }
        let tail = &rest[i + 1..];
        let end = tail.find(';').filter(|&e| e <= 10);
        let name = end.map(|e| &tail[..e]);
        match name {
            Some(n) if ["amp", "lt", "gt", "quot", "apos"].contains(&n) || n.starts_with('#') => {
                out.push('&');
                out.push_str(n);
                out.push(';');
                rest = &tail[n.len() + 1..];
            }
            Some(n) if n.chars().all(|c| c.is_ascii_alphanumeric()) && !n.is_empty() => {
                match html_entity(n) {
                    Some(c) => out.push_str(&format!("&#{};", c as u32)),
                    None => out.push_str(&format!("&amp;{n};")),
                }
                rest = &tail[n.len() + 1..];
            }
            _ => {
                out.push_str("&amp;");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    // Control characters are not allowed in XML 1.0.
    out.retain(|c| !(c.is_control() && !matches!(c, '\n' | '\r' | '\t')));
    out
}

fn html_entity(name: &str) -> Option<char> {
    Some(match name {
        "nbsp" => '\u{a0}',
        "rsquo" => '’',
        "lsquo" => '‘',
        "rdquo" => '”',
        "ldquo" => '“',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "eacute" => 'é',
        "egrave" => 'è',
        "aacute" => 'á',
        "agrave" => 'à',
        "iacute" => 'í',
        "oacute" => 'ó',
        "uacute" => 'ú',
        "ntilde" => 'ñ',
        "ccedil" => 'ç',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "auml" => 'ä',
        "szlig" => 'ß',
        "bull" => '•',
        "middot" => '·',
        "laquo" => '«',
        "raquo" => '»',
        "euro" => '€',
        "pound" => '£',
        _ => return None,
    })
}

fn parse_doc(xml: &str) -> Result<Document<'_>> {
    let opt = ParsingOptions { allow_dtd: true, ..ParsingOptions::default() };
    Ok(Document::parse_with_options(xml, opt)?)
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

fn text_of(n: Option<Node>) -> String {
    n.map(|n| n.descendants().filter(|d| d.is_text()).map(|d| d.text().unwrap_or("")).collect::<String>())
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let end = tail.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let n = &tail[..e];
            let c = match n {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                _ if n.starts_with("#x") || n.starts_with("#X") => {
                    u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32)
                }
                _ if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
                _ => html_entity(n),
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(if c == '\u{a0}' { ' ' } else { c });
                rest = &tail[e + 1..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// RFC 822 dates ("Wed, 23 Dec 2026 14:40:04 +0000", "GMT", "EST") and ISO 8601
/// ("2026-12-23T14:40:04Z") -> milliseconds since 1970 (0 when unreadable).
fn parse_date(s: &str) -> i64 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    if s.len() >= 10 && s.as_bytes()[4] == b'-' {
        return parse_iso(s);
    }
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let words: Vec<&str> = s
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .collect();
    let mut day = None;
    let mut month = None;
    let mut year = None;
    let mut time = (0i64, 0i64, 0i64);
    let mut offset_min = 0i64;
    for w in words {
        let lw = w.to_ascii_lowercase();
        if let Some(m) = MONTHS.iter().position(|m| lw.starts_with(m)) {
            if lw.len() <= 9 && lw.chars().all(|c| c.is_ascii_alphabetic() || c == '.') {
                month = Some(m as i64 + 1);
                continue;
            }
        }
        if w.contains(':') {
            let p: Vec<i64> = w.split(':').filter_map(|x| x.parse().ok()).collect();
            time = (*p.first().unwrap_or(&0), *p.get(1).unwrap_or(&0), *p.get(2).unwrap_or(&0));
            continue;
        }
        if (w.starts_with('+') || w.starts_with('-')) && w.len() == 5 {
            if let (Ok(h), Ok(m)) = (w[1..3].parse::<i64>(), w[3..5].parse::<i64>()) {
                let sign = if w.starts_with('-') { -1 } else { 1 };
                offset_min = sign * (h * 60 + m);
            }
            continue;
        }
        let zone = match lw.as_str() {
            "est" => Some(-300),
            "edt" => Some(-240),
            "cst" => Some(-360),
            "cdt" => Some(-300),
            "mst" => Some(-420),
            "mdt" => Some(-360),
            "pst" => Some(-480),
            "pdt" => Some(-420),
            "gmt" | "ut" | "utc" | "z" => Some(0),
            _ => None,
        };
        if let Some(z) = zone {
            offset_min = z;
            continue;
        }
        if let Ok(n) = w.parse::<i64>() {
            if n > 31 || (day.is_some() && year.is_none()) {
                year = Some(if n < 100 { n + 2000 } else { n });
            } else if day.is_none() {
                day = Some(n);
            }
        }
    }
    match (day, month, year) {
        (Some(d), Some(m), Some(y)) => {
            let secs = days_from_civil(y, m, d) * 86_400 + time.0 * 3600 + time.1 * 60 + time.2 - offset_min * 60;
            secs * 1000
        }
        _ => 0,
    }
}

fn parse_iso(s: &str) -> i64 {
    let num = |a: usize, b: usize| s.get(a..b).and_then(|x| x.parse::<i64>().ok());
    let (Some(y), Some(m), Some(d)) = (num(0, 4), num(5, 7), num(8, 10)) else { return 0 };
    let (h, mi, se) = if s.len() >= 19 {
        (num(11, 13).unwrap_or(0), num(14, 16).unwrap_or(0), num(17, 19).unwrap_or(0))
    } else {
        (0, 0, 0)
    };
    let tail = s.get(19..).unwrap_or("");
    let tail = tail.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = if tail.len() >= 6 && (tail.starts_with('+') || tail.starts_with('-')) {
        let sign = if tail.starts_with('-') { -1 } else { 1 };
        let h: i64 = tail[1..3].parse().unwrap_or(0);
        let m: i64 = tail[4..6].parse().unwrap_or(0);
        sign * (h * 60 + m)
    } else {
        0
    };
    (days_from_civil(y, m, d) * 86_400 + h * 3600 + mi * 60 + se - offset * 60) * 1000
}

/// The address of a feed a web page announces (`<link rel="alternate" type="application/rss+xml">`).
fn find_feed_link(html: &str, base: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<link") {
        let start = from + i;
        let end = lower[start..].find('>').map(|e| start + e)?;
        let tag = &html[start..end];
        let ltag = &lower[start..end];
        if ltag.contains("alternate") && (ltag.contains("rss+xml") || ltag.contains("atom+xml")) {
            if let Some(href) = attr_value(tag, "href") {
                let href = decode_entities(&href);
                return reqwest::Url::parse(base)
                    .ok()
                    .and_then(|b| b.join(&href).ok())
                    .map(|u| u.to_string())
                    .or(Some(href));
            }
        }
        from = end;
    }
    None
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let i = lower.find(&format!("{name}="))?;
    let rest = &tag[i + name.len() + 1..];
    let (q, rest) = match rest.chars().next()? {
        c @ ('"' | '\'') => (c, &rest[1..]),
        _ => (' ', rest),
    };
    let end = rest.find(q).unwrap_or(rest.len());
    Some(rest[..end].to_string())
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rss_and_atom() {
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>A Blog &amp; more</title>
            <link>https://blog.example/</link>
            <item><title>Older</title><link>https://blog.example/old</link><pubDate>Mon, 21 Dec 2026 10:00:00 GMT</pubDate></item>
            <item><title>Newer&nbsp;post</title><link>https://blog.example/new?utm_source=rss</link><guid isPermaLink="false">n1</guid><pubDate>Wed, 23 Dec 2026 10:00:00 +0000</pubDate></item>
            <item><title>Guid only</title><guid>https://blog.example/g</guid><pubDate>Tue, 22 Dec 2026 10:00:00 GMT</pubDate></item>
            </channel></rss>"#;
        let f = parse_feed(rss).unwrap();
        assert_eq!(f.title, "A Blog & more");
        assert_eq!(f.site, "https://blog.example/");
        assert_eq!(f.items.len(), 3);
        assert_eq!(f.items[0].title, "Newer\u{a0}post");
        assert_eq!(f.items[0].guid, "n1");
        assert_eq!(f.items[1].link, "https://blog.example/g");
        assert_eq!(f.items[2].title, "Older");

        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Notes</title>
            <link rel="self" href="https://n.example/atom.xml"/><link href="https://n.example/"/>
            <entry><title>First</title><id>tag:n,1</id><link rel="alternate" href="https://n.example/1"/><updated>2026-12-20T08:00:00Z</updated></entry>
            </feed>"#;
        let f = parse_feed(atom).unwrap();
        assert_eq!(f.site, "https://n.example/");
        assert_eq!(f.items, vec![FeedItem { guid: "tag:n,1".into(), title: "First".into(), link: "https://n.example/1".into(), published: f.items[0].published }]);
        assert!(f.items[0].published > 0);
    }

    #[test]
    fn reads_opml_and_finds_feed_links() {
        let opml = r#"<opml><body><outline text="Tech"><outline text="A" xmlUrl="https://a.example/feed"/><outline title="B" xmlUrl="https://b.example/rss"/></outline></body></opml>"#;
        assert_eq!(
            parse_opml(opml).unwrap(),
            vec![("A".to_string(), "https://a.example/feed".to_string()), ("B".to_string(), "https://b.example/rss".to_string())]
        );
        let html = r#"<head><link rel="alternate" type="application/rss+xml" href="/feed/"></head>"#;
        assert_eq!(find_feed_link(html, "https://c.example/post/1").as_deref(), Some("https://c.example/feed/"));
        assert_eq!(feed_tag("The Verge - All Posts | Tech"), "The Verge - All Posts");
    }
}
