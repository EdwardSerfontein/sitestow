//! Which addresses a copy takes, and why it skips the others.

use url::Url;

use super::links::LinkKind;
use crate::api::types::{CopySettings, ScopeMode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Take,
    Skip(String),
}

#[derive(Debug, Clone)]
pub struct Scope {
    mode: ScopeMode,
    /// Hosts without `www.`, with a port if any.
    sites: Vec<String>,
    /// (host, folder) pairs for Section mode.
    sections: Vec<(String, String)>,
    external_files: bool,
    rules: Vec<(bool, String, String)>, // (include, glob, as typed)
    max_depth: u32,
}

/// `example.com:8080`, lowercased, `www.` removed: two addresses with the same key are the
/// same site.
pub fn site_key(url: &Url) -> String {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

fn host_key(url: &Url) -> String {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

/// The folder a Section copy is limited to. `/docs/intro.html` → `/docs/`; `/docs` (no
/// extension) is taken to mean the folder `/docs/`.
fn section_folder(url: &Url) -> String {
    let path = url.path();
    if path.ends_with('/') {
        return path.to_string();
    }
    let last = path.rsplit('/').next().unwrap_or("");
    if last.contains('.') {
        path[..path.len() - last.len()].to_string()
    } else {
        format!("{path}/")
    }
}

/// Normalise a user rule: `-*.zip`, `+cdn.example.org/*`, `forum` (= anything containing it).
fn parse_rule(rule: &str) -> Option<(bool, String, String)> {
    let r = rule.trim();
    if r.is_empty() || r.starts_with('#') {
        return None;
    }
    let (include, pattern) = match r.as_bytes()[0] {
        b'+' => (true, &r[1..]),
        b'-' => (false, &r[1..]),
        _ => (false, r),
    };
    let mut p = pattern.trim().to_ascii_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = p.strip_prefix(scheme) {
            p = rest.to_string();
        }
    }
    if p.is_empty() {
        return None;
    }
    if !p.contains('*') {
        p = format!("*{p}*");
    }
    Some((include, p, r.to_string()))
}

/// `*` matches any run of characters (including none); everything else matches itself.
pub fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut pos = 0;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !text.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == parts.len() - 1 {
            return text.len() >= pos + part.len() && text.ends_with(part);
        } else if let Some(f) = text[pos..].find(part) {
            pos += f + part.len();
        } else {
            return false;
        }
    }
    true
}

impl Scope {
    pub fn new(starts: &[Url], s: &CopySettings) -> Scope {
        let mut scope = Scope {
            mode: s.scope,
            sites: Vec::new(),
            sections: Vec::new(),
            external_files: s.include_external_files,
            rules: s.rules.iter().filter_map(|r| parse_rule(r)).collect(),
            max_depth: s.max_depth,
        };
        for u in starts {
            scope.add_start(u);
        }
        scope
    }

    /// Count a start address (or where it redirected to) as part of the copied site.
    pub fn add_start(&mut self, url: &Url) {
        let site = site_key(url);
        if !self.sites.contains(&site) {
            self.sites.push(site);
        }
        let section = (host_key(url).trim_start_matches("www.").to_string(), section_folder(url));
        if !self.sections.contains(&section) {
            self.sections.push(section);
        }
    }

    pub fn same_site(&self, url: &Url) -> bool {
        self.sites.contains(&site_key(url))
    }

    fn same_domain(&self, url: &Url) -> bool {
        let key = site_key(url);
        self.sites.iter().any(|s| key == *s || key.ends_with(&format!(".{s}")))
    }

    fn in_section(&self, url: &Url) -> bool {
        let host = host_key(url);
        let host = host.trim_start_matches("www.");
        let path = url.path();
        self.sections.iter().any(|(h, folder)| {
            h == host
                && (path.starts_with(folder.as_str())
                    || path == folder.trim_end_matches('/'))
        })
    }

    pub fn check(&self, url: &Url, kind: LinkKind, depth: u32) -> Verdict {
        let too_deep = kind == LinkKind::Page && self.max_depth > 0 && depth > self.max_depth;
        let target = format!(
            "{}{}{}",
            host_key(url),
            url.path(),
            url.query().map(|q| format!("?{q}")).unwrap_or_default()
        )
        .to_ascii_lowercase();
        if let Some((include, _, typed)) =
            self.rules.iter().rev().find(|(_, g, _)| glob(g, &target))
        {
            if !include {
                return Verdict::Skip(format!("Excluded by your rule {typed}"));
            }
            if too_deep {
                return Verdict::Skip(self.depth_reason());
            }
            return Verdict::Take;
        }
        match kind {
            LinkKind::Reference => Verdict::Skip("Not followed".into()),
            LinkKind::Asset => {
                if self.external_files || self.same_domain(url) {
                    Verdict::Take
                } else {
                    Verdict::Skip("A file on another website (files from other websites are off)".into())
                }
            }
            LinkKind::Page => {
                let inside = match self.mode {
                    ScopeMode::Page => false,
                    ScopeMode::Section => self.in_section(url),
                    ScopeMode::Site => self.same_site(url),
                    ScopeMode::Subdomains => self.same_domain(url),
                };
                if !inside {
                    return Verdict::Skip(
                        match self.mode {
                            ScopeMode::Page => "Only the start page is copied",
                            ScopeMode::Section if self.same_site(url) => "Outside the copied section",
                            _ => "On another website",
                        }
                        .into(),
                    );
                }
                if too_deep {
                    return Verdict::Skip(self.depth_reason());
                }
                Verdict::Take
            }
        }
    }

    fn depth_reason(&self) -> String {
        if self.max_depth == 1 {
            "More than 1 click from the start page".into()
        } else {
            format!("More than {} clicks from the start page", self.max_depth)
        }
    }
}

/// A plain-English sentence about what a copy will take, for the new-copy form.
pub fn describe(starts: &[Url], s: &CopySettings) -> String {
    let Some(first) = starts.first() else { return String::new() };
    let host = first.host_str().unwrap_or("").to_string();
    let bare = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let more = if starts.len() > 1 { format!(" (and {} more start addresses)", starts.len() - 1) } else { String::new() };
    let mut out = match s.scope {
        ScopeMode::Page => format!("Copies only {}{more}, with the images, styles and scripts it needs.", first),
        ScopeMode::Section => {
            let folder = section_folder(first);
            format!("Copies {host}{folder} and every page under it{more}.")
        }
        ScopeMode::Site => format!("Copies every page on {bare}{more} that links lead to."),
        ScopeMode::Subdomains => {
            format!("Copies every page on {bare} and its subdomains, such as blog.{bare}{more}.")
        }
    };
    if s.scope != ScopeMode::Page {
        out.push_str(if s.include_external_files {
            " Images, styles and fonts the pages load from other websites are saved too."
        } else {
            " Files from other websites stay online."
        });
    }
    let mut limits = Vec::new();
    if s.max_depth > 0 && s.scope != ScopeMode::Page {
        limits.push(if s.max_depth == 1 {
            "1 click from the start page".to_string()
        } else {
            format!("{} clicks from the start page", s.max_depth)
        });
    }
    if s.max_pages > 0 {
        limits.push(format!("{} pages", s.max_pages));
    }
    if s.max_total_mb > 0 {
        limits.push(if s.max_total_mb >= 1024 && s.max_total_mb % 1024 == 0 {
            format!("{} GB", s.max_total_mb / 1024)
        } else {
            format!("{} MB", s.max_total_mb)
        });
    }
    if s.max_minutes > 0 {
        limits.push(format!("{} minutes", s.max_minutes));
    }
    if !limits.is_empty() {
        out.push_str(&format!(" Stops at {}.", join_or(&limits)));
    }
    if s.render_scripts {
        let browser = super::browser::name().unwrap_or("a browser");
        out.push_str(&format!(" Each page is opened in {browser} first, so pages built by scripts are saved as you see them."));
    }
    let rules = s.rules.iter().filter(|r| parse_rule(r).is_some()).count();
    if rules > 0 {
        out.push_str(&format!(" {rules} rule{} of your own appl{}.", if rules == 1 { "" } else { "s" }, if rules == 1 { "ies" } else { "y" }));
    }
    out
}

fn join_or(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        _ => format!("{} or {}", items[..items.len() - 1].join(", "), items[items.len() - 1]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn settings(mode: ScopeMode) -> CopySettings {
        CopySettings { scope: mode, ..Default::default() }
    }

    #[test]
    fn site_mode_stays_on_the_site_but_takes_cdn_files() {
        let sc = Scope::new(&[u("https://www.example.com/")], &settings(ScopeMode::Site));
        assert_eq!(sc.check(&u("https://example.com/a"), LinkKind::Page, 1), Verdict::Take);
        assert_eq!(sc.check(&u("https://other.org/"), LinkKind::Page, 1), Verdict::Skip("On another website".into()));
        assert_eq!(sc.check(&u("https://cdn.net/x.png"), LinkKind::Asset, 1), Verdict::Take);
        let off = Scope::new(&[u("https://example.com/")], &CopySettings { include_external_files: false, ..Default::default() });
        assert!(matches!(off.check(&u("https://cdn.net/x.png"), LinkKind::Asset, 1), Verdict::Skip(_)));
        assert_eq!(off.check(&u("https://img.example.com/x.png"), LinkKind::Asset, 1), Verdict::Take);
    }

    #[test]
    fn section_mode() {
        let sc = Scope::new(&[u("https://example.com/docs/intro.html")], &settings(ScopeMode::Section));
        assert_eq!(sc.check(&u("https://example.com/docs/b/c"), LinkKind::Page, 1), Verdict::Take);
        assert_eq!(sc.check(&u("https://example.com/blog/"), LinkKind::Page, 1), Verdict::Skip("Outside the copied section".into()));
        assert_eq!(sc.check(&u("https://example.com/static/a.css"), LinkKind::Asset, 1), Verdict::Take);
        let sc = Scope::new(&[u("https://example.com/docs")], &settings(ScopeMode::Section));
        assert_eq!(sc.check(&u("https://example.com/docs"), LinkKind::Page, 0), Verdict::Take);
        assert_eq!(sc.check(&u("https://example.com/docs/x"), LinkKind::Page, 1), Verdict::Take);
        assert!(matches!(sc.check(&u("https://example.com/docsx"), LinkKind::Page, 1), Verdict::Skip(_)));
    }

    #[test]
    fn depth_rules_and_subdomains() {
        let s = CopySettings {
            scope: ScopeMode::Subdomains,
            max_depth: 2,
            rules: vec!["-*/forum/*".into(), "+*/forum/rules*".into(), "zip".into()],
            ..Default::default()
        };
        let sc = Scope::new(&[u("https://example.com/")], &s);
        assert_eq!(sc.check(&u("https://blog.example.com/p"), LinkKind::Page, 2), Verdict::Take);
        assert!(matches!(sc.check(&u("https://blog.example.com/p"), LinkKind::Page, 3), Verdict::Skip(r) if r.contains("2 clicks")));
        assert_eq!(sc.check(&u("https://example.com/forum/t/1"), LinkKind::Page, 1), Verdict::Skip("Excluded by your rule -*/forum/*".into()));
        assert_eq!(sc.check(&u("https://example.com/forum/rules.html"), LinkKind::Page, 1), Verdict::Take);
        assert!(matches!(sc.check(&u("https://example.com/f.ZIP"), LinkKind::Page, 1), Verdict::Skip(_)));
        assert_eq!(sc.check(&u("https://example.com.evil.org/"), LinkKind::Page, 1), Verdict::Skip("On another website".into()));
    }

    #[test]
    fn page_mode_and_descriptions() {
        let sc = Scope::new(&[u("https://example.com/a.html")], &settings(ScopeMode::Page));
        assert!(matches!(sc.check(&u("https://example.com/b.html"), LinkKind::Page, 1), Verdict::Skip(_)));
        assert_eq!(sc.check(&u("https://example.com/a.png"), LinkKind::Asset, 0), Verdict::Take);
        let d = describe(&[u("https://www.example.com/")], &CopySettings { max_pages: 500, max_total_mb: 2048, ..Default::default() });
        assert_eq!(d, "Copies every page on example.com that links lead to. Images, styles and fonts the pages load from other websites are saved too. Stops at 500 pages or 2 GB.");
    }

    #[test]
    fn globs() {
        assert!(glob("*.zip", "a.com/x.zip"));
        assert!(!glob("*.zip", "a.com/x.zip?x"));
        assert!(glob("a.com/*", "a.com/x"));
        assert!(glob("*/forum/*", "a.com/forum/x"));
        assert!(!glob("*/forum/*", "a.com/forums"));
    }
}
