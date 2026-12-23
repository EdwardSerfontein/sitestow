//! robots.txt: the rules a site publishes for automated visitors. Sitestow follows them by
//! default, like WinHTTrack does.

/// The rules that apply to Sitestow on one host.
#[derive(Debug, Default, Clone)]
pub struct Robots {
    rules: Vec<(bool, String)>, // (allow, path pattern)
    pub crawl_delay_secs: Option<f64>,
    pub sitemaps: Vec<String>,
}

impl Robots {
    pub fn parse(text: &str, agent: &str) -> Robots {
        let agent = agent.to_ascii_lowercase();
        // Groups: (agents, rules, delay). Consecutive user-agent lines share one group.
        let mut groups: Vec<(Vec<String>, Vec<(bool, String)>, Option<f64>)> = Vec::new();
        let mut sitemaps = Vec::new();
        let mut last_was_agent = false;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((k, v)) = line.split_once(':') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match k.as_str() {
                "user-agent" => {
                    if !last_was_agent || groups.is_empty() {
                        groups.push((Vec::new(), Vec::new(), None));
                    }
                    groups.last_mut().unwrap().0.push(v.to_ascii_lowercase());
                    last_was_agent = true;
                    continue;
                }
                "allow" | "disallow" => {
                    if let Some(g) = groups.last_mut() {
                        if !v.is_empty() {
                            g.1.push((k == "allow", v.to_string()));
                        }
                    }
                }
                "crawl-delay" => {
                    if let (Some(g), Ok(d)) = (groups.last_mut(), v.parse::<f64>()) {
                        g.2 = Some(d);
                    }
                }
                "sitemap" => {
                    // "Sitemap: https://..." — the split above cut at the scheme's colon.
                    let full = line.splitn(2, ':').nth(1).unwrap_or("").trim();
                    if full.starts_with("http") {
                        sitemaps.push(full.to_string());
                    }
                }
                _ => {}
            }
            last_was_agent = false;
        }
        let pick = groups
            .iter()
            .find(|g| g.0.iter().any(|a| a != "*" && agent.contains(a.as_str())))
            .or_else(|| groups.iter().find(|g| g.0.iter().any(|a| a == "*")));
        match pick {
            Some((_, rules, delay)) => Robots { rules: rules.clone(), crawl_delay_secs: *delay, sitemaps },
            None => Robots { sitemaps, ..Default::default() },
        }
    }

    /// Whether a path (with its query) may be fetched. The longest matching rule wins and
    /// Allow wins a tie, as in RFC 9309.
    pub fn allows(&self, path_and_query: &str) -> bool {
        let mut best: Option<(usize, bool)> = None;
        for (allow, pattern) in &self.rules {
            if pattern_matches(pattern, path_and_query) {
                let len = pattern.len();
                best = match best {
                    Some((l, a)) if l > len || (l == len && a) => Some((l, a)),
                    _ => Some((len, *allow)),
                };
            }
        }
        best.map(|(_, a)| a).unwrap_or(true)
    }
}

/// robots.txt patterns: a prefix match where `*` stands for anything and a final `$`
/// anchors the end.
fn pattern_matches(pattern: &str, path: &str) -> bool {
    let (pattern, anchored) = match pattern.strip_suffix('$') {
        Some(p) => (p, true),
        None => (pattern, false),
    };
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut pos = 0;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            if !path.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if let Some(found) = path[pos..].find(part) {
            pos += found + part.len();
        } else {
            return false;
        }
    }
    if anchored {
        let last = parts.last().copied().unwrap_or("");
        return pos == path.len() || (parts.len() > 1 && path.ends_with(last));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const TXT: &str = "User-agent: Googlebot\nDisallow: /\n\nUser-agent: *\nDisallow: /private/\nAllow: /private/open\nDisallow: /*.pdf$\nCrawl-delay: 2\nSitemap: https://example.com/sitemap.xml\n";

    #[test]
    fn follows_the_rules_for_everyone() {
        let r = Robots::parse(TXT, "Sitestow");
        assert!(r.allows("/docs/a.html"));
        assert!(!r.allows("/private/x"));
        assert!(r.allows("/private/open/page"));
        assert!(!r.allows("/files/a.pdf"));
        assert!(r.allows("/files/a.pdf?download=1"));
        assert_eq!(r.crawl_delay_secs, Some(2.0));
        assert_eq!(r.sitemaps, vec!["https://example.com/sitemap.xml"]);
    }

    #[test]
    fn empty_or_missing_allows_all() {
        assert!(Robots::parse("", "Sitestow").allows("/x"));
        assert!(Robots::parse("User-agent: *\nDisallow:\n", "Sitestow").allows("/x"));
    }
}
