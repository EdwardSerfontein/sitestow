//! Finding links in pages and stylesheets, and pointing them at the saved copies.
//!
//! The same pass does both jobs. While copying, it only collects links. When building, it
//! also rewrites each one through a callback that knows where every address was saved.

use std::cell::RefCell;

use encoding_rs::Encoding;
use lol_html::html_content::{ContentType, Element};
use lol_html::{element, text, AsciiCompatibleEncoding, HtmlRewriter, Settings};
use regex::bytes::Regex as BytesRegex;
use std::sync::OnceLock;
use url::Url;

/// How a link is used, which decides whether the scope rules treat it as a page to visit
/// or as a file a page needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    /// A page or document the reader can go to (`<a href>`, frames).
    Page,
    /// Something a page needs to display (images, styles, scripts, fonts, media).
    Asset,
    /// Rewritten if it was saved, but never followed (canonical links, form targets).
    Reference,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundLink {
    /// Absolute, without the `#fragment`.
    pub url: String,
    pub kind: LinkKind,
}

/// Given an absolute address (no fragment), return the relative path of its saved copy.
pub type Resolver<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Turn one raw link into an absolute address, or None when it isn't something to copy.
pub fn absolute(raw: &str, base: &Url) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('#') {
        return None;
    }
    let lower = raw.get(..11).unwrap_or(raw).to_ascii_lowercase();
    for skip in ["javascript:", "mailto:", "tel:", "data:", "about:", "blob:", "sms:", "callto:"] {
        if lower.starts_with(skip) {
            return None;
        }
    }
    let url = base.join(raw).ok()?;
    match url.scheme() {
        "http" | "https" => Some(url),
        _ => None,
    }
}

/// The address with its fragment removed: the key a link is stored under.
pub fn key(url: &Url) -> String {
    let mut u = url.clone();
    u.set_fragment(None);
    u.to_string()
}

struct Ctx<'r> {
    base: Url,
    found: Vec<FoundLink>,
    resolve: Option<Resolver<'r>>,
}

impl<'r> Ctx<'r> {
    /// Record a link and return what the attribute should now say (None = leave it alone).
    fn link(&mut self, raw: &str, kind: LinkKind) -> Option<String> {
        let abs = absolute(raw, &self.base)?;
        let k = key(&abs);
        self.found.push(FoundLink { url: k.clone(), kind });
        let resolve = self.resolve?;
        let frag = abs.fragment().map(|f| format!("#{f}")).unwrap_or_default();
        Some(match resolve(&k) {
            Some(local) => format!("{local}{frag}"),
            // Not copied: point at the live site so the link still works when online.
            None => abs.to_string(),
        })
    }

    fn srcset(&mut self, raw: &str) -> Option<String> {
        let mut out = Vec::new();
        let mut changed = false;
        for (url, descriptor) in parse_srcset(raw) {
            match self.link(&url, LinkKind::Asset) {
                Some(new) => {
                    changed = true;
                    out.push(if descriptor.is_empty() { new } else { format!("{new} {descriptor}") });
                }
                None => out.push(if descriptor.is_empty() { url } else { format!("{url} {descriptor}") }),
            }
        }
        if changed {
            Some(out.join(", "))
        } else {
            None
        }
    }

    fn css(&mut self, css: &str) -> Option<String> {
        let resolve = self.resolve;
        let (found, out) = process_css(css.as_bytes(), &self.base, resolve);
        self.found.extend(found);
        if resolve.is_some() {
            Some(String::from_utf8_lossy(&out).into_owned())
        } else {
            None
        }
    }
}

/// Split a `srcset` into (url, descriptor) pairs, following the HTML parsing rules closely
/// enough for real pages (URLs may contain commas; candidates are separated by `, `).
pub fn parse_srcset(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == ',') {
            i += 1;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        let mut url: String = chars[start..i].iter().collect();
        let mut descriptor = String::new();
        if url.ends_with(',') {
            url = url.trim_end_matches(',').to_string();
        } else {
            let d_start = i;
            while i < chars.len() && chars[i] != ',' {
                i += 1;
            }
            descriptor = chars[d_start..i].iter().collect::<String>().trim().to_string();
        }
        if !url.is_empty() {
            out.push((url, descriptor));
        }
    }
    out
}

/// Which attributes of an element hold links, and how they're used.
fn link_attrs(tag: &str, el: &Element) -> &'static [(&'static str, LinkKind)] {
    use LinkKind::*;
    match tag {
        "a" | "area" => &[("href", Page)],
        "iframe" | "frame" => &[("src", Page)],
        "img" => &[("src", Asset), ("data-src", Asset), ("lowsrc", Asset)],
        "script" | "embed" | "track" | "audio" => &[("src", Asset)],
        "source" => &[("src", Asset)],
        "video" => &[("src", Asset), ("poster", Asset)],
        "object" => &[("data", Asset)],
        "input" => {
            if el.get_attribute("type").is_some_and(|t| t.eq_ignore_ascii_case("image")) {
                &[("src", Asset)]
            } else {
                &[]
            }
        }
        "image" | "use" => &[("href", Asset), ("xlink:href", Asset)],
        "body" | "table" | "td" | "th" => &[("background", Asset)],
        "form" => &[("action", Reference)],
        "link" => {
            let rel = el.get_attribute("rel").unwrap_or_default().to_ascii_lowercase();
            let asset = rel.split_whitespace().any(|r| {
                matches!(
                    r,
                    "stylesheet" | "icon" | "apple-touch-icon" | "apple-touch-icon-precomposed"
                        | "preload" | "modulepreload" | "manifest" | "mask-icon" | "image_src"
                        | "prefetch"
                )
            });
            if asset {
                &[("href", Asset)]
            } else {
                &[("href", Reference)]
            }
        }
        _ => &[],
    }
}

fn meta_refresh_url(content: &str) -> Option<(usize, usize)> {
    // content="5; url=/next" → the byte range of "/next"
    let lower = content.to_ascii_lowercase();
    let i = lower.find("url")?;
    let rest = &content[i + 3..];
    let eq = rest.find('=')?;
    if !rest[..eq].trim().is_empty() {
        return None;
    }
    let mut start = i + 3 + eq + 1;
    let bytes = content.as_bytes();
    while start < content.len() && (bytes[start] == b' ' || bytes[start] == b'\'' || bytes[start] == b'"') {
        start += 1;
    }
    let mut end = content.len();
    while end > start && matches!(bytes[end - 1], b' ' | b'\'' | b'"') {
        end -= 1;
    }
    (end > start).then_some((start, end))
}

/// Work out a page's character set: the server's header first, then the page's own
/// `<meta charset>`, else UTF-8.
pub fn html_encoding(content_type: &str, body: &[u8]) -> &'static Encoding {
    if let Some(enc) = charset_param(content_type).and_then(|c| Encoding::for_label(c.as_bytes())) {
        return enc;
    }
    if let Some((enc, _)) = Encoding::for_bom(body) {
        return enc;
    }
    static META: OnceLock<BytesRegex> = OnceLock::new();
    let re = META.get_or_init(|| {
        BytesRegex::new(r#"(?i)<meta[^>]+charset\s*=\s*["']?\s*([a-z0-9_:.\-]+)"#).unwrap()
    });
    let head = &body[..body.len().min(4096)];
    if let Some(c) = re.captures(head) {
        if let Some(enc) = Encoding::for_label(&c[1]) {
            return enc;
        }
    }
    encoding_rs::UTF_8
}

fn charset_param(content_type: &str) -> Option<String> {
    content_type.split(';').skip(1).find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.trim().eq_ignore_ascii_case("charset").then(|| v.trim().trim_matches('"').to_string())
    })
}

/// Collect the links of an HTML page and, with a resolver, rewrite them to the saved copies.
/// Returns the links found and the (possibly rewritten) page.
pub fn process_html(
    body: &[u8],
    page_url: &Url,
    encoding: &'static Encoding,
    resolve: Option<Resolver>,
) -> (Vec<FoundLink>, Vec<u8>) {
    process_html_with(body, page_url, encoding, resolve, false)
}

/// Is this element a script, or a hint to load one?
fn is_script(tag: &str, el: &Element) -> bool {
    if tag == "script" {
        // Data blocks (JSON-LD and the like) aren't programs; keep them.
        let t = el.get_attribute("type").unwrap_or_default().to_ascii_lowercase();
        return t.is_empty() || t.contains("javascript") || t == "module" || t.contains("ecmascript");
    }
    if tag == "link" {
        let rel = el.get_attribute("rel").unwrap_or_default().to_ascii_lowercase();
        let as_ = el.get_attribute("as").unwrap_or_default().to_ascii_lowercase();
        return rel.contains("modulepreload") || ((rel.contains("preload") || rel.contains("prefetch")) && as_ == "script");
    }
    false
}

/// Like `process_html`; with `strip_scripts` the page's scripts are neither followed nor kept.
/// Browser mode saves pages after their scripts ran, so running them again offline would
/// only undo that work.
pub fn process_html_with(
    body: &[u8],
    page_url: &Url,
    encoding: &'static Encoding,
    resolve: Option<Resolver>,
    strip_scripts: bool,
) -> (Vec<FoundLink>, Vec<u8>) {
    // lol_html needs an ASCII-compatible encoding; UTF-16 pages are converted to UTF-8 first.
    let (body, encoding): (std::borrow::Cow<[u8]>, _) = match AsciiCompatibleEncoding::new(encoding) {
        Some(e) => (std::borrow::Cow::Borrowed(body), e),
        None => {
            let (text, _, _) = encoding.decode(body);
            (std::borrow::Cow::Owned(text.into_owned().into_bytes()), AsciiCompatibleEncoding::utf_8())
        }
    };
    let rewriting = resolve.is_some();
    let ctx = RefCell::new(Ctx { base: page_url.clone(), found: Vec::new(), resolve });
    let style_buf = RefCell::new(String::new());
    let mut output = Vec::with_capacity(body.len() + 1024);

    {
        let mut rewriter = HtmlRewriter::new(
            Settings {
                element_content_handlers: vec![
                    element!("*", |el| {
                        let tag = el.tag_name().to_ascii_lowercase();
                        if strip_scripts && is_script(&tag, el) {
                            if rewriting {
                                el.remove();
                            }
                            return Ok(());
                        }
                        let mut c = ctx.borrow_mut();

                        if tag == "base" {
                            if let Some(href) = el.get_attribute("href") {
                                if let Ok(b) = c.base.join(href.trim()) {
                                    c.base = b;
                                }
                            }
                            // The copy's links are already right; a <base> would send them online.
                            if rewriting {
                                el.remove();
                            }
                            return Ok(());
                        }
                        if tag == "meta" {
                            let equiv = el.get_attribute("http-equiv").unwrap_or_default().to_ascii_lowercase();
                            if equiv == "refresh" {
                                if let Some(content) = el.get_attribute("content") {
                                    if let Some((s, e)) = meta_refresh_url(&content) {
                                        if let Some(new) = c.link(&content[s..e], LinkKind::Page) {
                                            let v = format!("{}{}{}", &content[..s], new, &content[e..]);
                                            el.set_attribute("content", &v)?;
                                        }
                                    }
                                }
                            } else if equiv == "content-security-policy" && rewriting {
                                // A copied site's policy can block its own saved files.
                                el.remove();
                                return Ok(());
                            }
                        }

                        for (attr, kind) in link_attrs(&tag, el) {
                            if let Some(v) = el.get_attribute(attr) {
                                if let Some(new) = c.link(&v, *kind) {
                                    el.set_attribute(attr, &new)?;
                                }
                            }
                        }
                        for attr in ["srcset", "data-srcset", "imagesrcset"] {
                            if matches!(tag.as_str(), "img" | "source" | "link") {
                                if let Some(v) = el.get_attribute(attr) {
                                    if let Some(new) = c.srcset(&v) {
                                        el.set_attribute(attr, &new)?;
                                    }
                                }
                            }
                        }
                        if let Some(style) = el.get_attribute("style") {
                            if style.contains("url(") {
                                if let Some(new) = c.css(&style) {
                                    el.set_attribute("style", &new)?;
                                }
                            }
                        }
                        if rewriting {
                            // Integrity hashes fail once a stylesheet's links are rewritten.
                            if matches!(tag.as_str(), "link" | "script") {
                                el.remove_attribute("integrity");
                            }
                        }
                        Ok(())
                    }),
                    text!("style", |t| {
                        style_buf.borrow_mut().push_str(t.as_str());
                        if t.last_in_text_node() {
                            let css = std::mem::take(&mut *style_buf.borrow_mut());
                            let new = ctx.borrow_mut().css(&css);
                            if let Some(new) = new {
                                t.replace(&new, ContentType::Html);
                            } else if rewriting {
                                t.replace(&css, ContentType::Html);
                            }
                        } else if rewriting {
                            t.remove();
                        }
                        Ok(())
                    }),
                ],
                encoding,
                ..Settings::new()
            },
            |chunk: &[u8]| output.extend_from_slice(chunk),
        );
        let ok = rewriter.write(&body).is_ok() && rewriter.end().is_ok();
        if !ok {
            // Broken markup the rewriter gave up on: keep the original page as it was.
            output.clear();
            output.extend_from_slice(&body);
        }
    }
    let found = ctx.into_inner().found;
    (found, output)
}

/// Collect the links of a stylesheet (`url(...)` and `@import`) and optionally rewrite them.
/// Works on bytes so a stylesheet in any ASCII-compatible encoding passes through intact.
pub fn process_css(css: &[u8], base: &Url, resolve: Option<Resolver>) -> (Vec<FoundLink>, Vec<u8>) {
    static RE: OnceLock<BytesRegex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        BytesRegex::new(
            r#"(?i)url\(\s*(?:"([^"]*)"|'([^']*)'|([^)"'\s]*))\s*\)|@import\s+(?:"([^"]*)"|'([^']*)')"#,
        )
        .unwrap()
    });
    let mut found = Vec::new();
    let out = re.replace_all(css, |caps: &regex::bytes::Captures| {
        let whole = caps.get(0).unwrap().as_bytes().to_vec();
        let (idx, m) = match (1..=5).find_map(|i| caps.get(i).map(|m| (i, m))) {
            Some(x) => x,
            None => return whole,
        };
        let raw = String::from_utf8_lossy(m.as_bytes()).into_owned();
        let Some(abs) = absolute(&raw, base) else { return whole };
        let k = key(&abs);
        found.push(FoundLink { url: k.clone(), kind: LinkKind::Asset });
        let Some(resolve) = resolve else { return whole };
        let frag = abs.fragment().map(|f| format!("#{f}")).unwrap_or_default();
        let new = match resolve(&k) {
            Some(local) => format!("{local}{frag}"),
            None => abs.to_string(),
        };
        let new = new.replace('"', "%22");
        if idx <= 3 {
            format!("url(\"{new}\")").into_bytes()
        } else {
            format!("@import \"{new}\"").into_bytes()
        }
    });
    (found, out.into_owned())
}

/// Addresses listed in a sitemap (`<loc>` entries), for seeding a copy.
pub fn sitemap_locations(xml: &[u8]) -> Vec<String> {
    static RE: OnceLock<BytesRegex> = OnceLock::new();
    let re = RE.get_or_init(|| BytesRegex::new(r"(?is)<loc>\s*(.*?)\s*</loc>").unwrap());
    re.captures_iter(xml)
        .map(|c| {
            String::from_utf8_lossy(&c[1])
                .replace("&amp;", "&")
                .replace("<![CDATA[", "")
                .replace("]]>", "")
                .trim()
                .to_string()
        })
        .filter(|s| s.starts_with("http"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<!doctype html><html><head>
<meta charset="utf-8">
<link rel="stylesheet" href="/css/site.css" integrity="sha384-x">
<link rel="canonical" href="https://example.com/docs/">
<style>body{background:url('../img/bg.png')}</style>
</head><body>
<a href="intro.html#top">Intro</a>
<a href="mailto:me@example.com">mail</a>
<a href="https://other.org/page">elsewhere</a>
<img src="pic.jpg" srcset="pic-2x.jpg 2x, https://cdn.example.net/p,1.jpg 3x">
<div style="background-image:url(hero.webp)"></div>
<script src="//cdn.example.net/app.js"></script>
</body></html>"#;

    fn base() -> Url {
        Url::parse("https://example.com/docs/").unwrap()
    }

    #[test]
    fn finds_every_kind_of_link() {
        let (found, _) = process_html(PAGE.as_bytes(), &base(), encoding_rs::UTF_8, None);
        let urls: Vec<(&str, LinkKind)> = found.iter().map(|f| (f.url.as_str(), f.kind)).collect();
        assert!(urls.contains(&("https://example.com/css/site.css", LinkKind::Asset)));
        assert!(urls.contains(&("https://example.com/docs/", LinkKind::Reference)));
        assert!(urls.contains(&("https://example.com/img/bg.png", LinkKind::Asset)));
        assert!(urls.contains(&("https://example.com/docs/intro.html", LinkKind::Page)));
        assert!(urls.contains(&("https://other.org/page", LinkKind::Page)));
        assert!(urls.contains(&("https://example.com/docs/pic-2x.jpg", LinkKind::Asset)));
        assert!(urls.contains(&("https://cdn.example.net/p,1.jpg", LinkKind::Asset)));
        assert!(urls.contains(&("https://example.com/docs/hero.webp", LinkKind::Asset)));
        assert!(urls.contains(&("https://cdn.example.net/app.js", LinkKind::Asset)));
        assert!(!urls.iter().any(|(u, _)| u.starts_with("mailto")));
    }

    #[test]
    fn rewrites_saved_links_and_leaves_the_rest_online() {
        let resolve = |u: &str| -> Option<String> {
            match u {
                "https://example.com/docs/intro.html" => Some("intro.html".into()),
                "https://example.com/css/site.css" => Some("../css/site.css".into()),
                "https://example.com/img/bg.png" => Some("../img/bg.png".into()),
                "https://cdn.example.net/app.js" => Some("../../cdn.example.net/app.js".into()),
                _ => None,
            }
        };
        let (_, out) = process_html(PAGE.as_bytes(), &base(), encoding_rs::UTF_8, Some(&resolve));
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains(r#"href="intro.html#top""#), "{out}");
        assert!(out.contains(r#"href="../css/site.css""#));
        assert!(!out.contains("integrity"));
        assert!(out.contains(r#"url("../img/bg.png")"#));
        assert!(out.contains(r#"src="../../cdn.example.net/app.js""#));
        assert!(out.contains(r#"href="https://other.org/page""#));
        assert!(out.contains(r#"src="https://example.com/docs/pic.jpg""#));
        assert!(out.contains("mailto:me@example.com"));
    }

    #[test]
    fn base_tag_changes_resolution_and_is_dropped() {
        let html = r#"<head><base href="https://example.com/v2/"></head><a href="x.html">x</a>"#;
        let resolve = |_: &str| -> Option<String> { None };
        let (found, out) = process_html(html.as_bytes(), &base(), encoding_rs::UTF_8, Some(&resolve));
        assert_eq!(found[0].url, "https://example.com/v2/x.html");
        assert!(!String::from_utf8(out).unwrap().contains("<base"));
    }

    #[test]
    fn css_imports_and_meta_refresh() {
        let css = br#"@import "theme.css"; .a{background:url(data:image/png;base64,AAA)} @font-face{src:url("f.woff2") format("woff2")}"#;
        let (found, _) = process_css(css, &base(), None);
        let urls: Vec<&str> = found.iter().map(|f| f.url.as_str()).collect();
        assert_eq!(urls, vec!["https://example.com/docs/theme.css", "https://example.com/docs/f.woff2"]);
        let html = r#"<meta http-equiv="refresh" content="0; url=/new/">"#;
        let (found, _) = process_html(html.as_bytes(), &base(), encoding_rs::UTF_8, None);
        assert_eq!(found[0].url, "https://example.com/new/");
    }

    #[test]
    fn browser_mode_drops_scripts_but_keeps_data() {
        let html = r#"<head><script src="/app.js"></script><link rel="modulepreload" href="/m.js">
<script type="application/ld+json">{"a":1}</script></head><body><script>boot()</script><p>Hi</p></body>"#;
        let resolve = |_: &str| -> Option<String> { None };
        let (found, out) = process_html_with(html.as_bytes(), &base(), encoding_rs::UTF_8, Some(&resolve), true);
        let out = String::from_utf8(out).unwrap();
        assert!(found.iter().all(|f| !f.url.ends_with(".js")), "{found:?}");
        assert!(!out.contains("app.js") && !out.contains("boot()") && !out.contains("m.js"));
        assert!(out.contains("ld+json") && out.contains("<p>Hi</p>"));
    }

    #[test]
    fn detects_charsets() {
        assert_eq!(html_encoding("text/html; charset=ISO-8859-1", b""), encoding_rs::WINDOWS_1252);
        assert_eq!(html_encoding("text/html", b"<meta charset=\"shift_jis\">"), encoding_rs::SHIFT_JIS);
        assert_eq!(html_encoding("text/html", b"<p>hi"), encoding_rs::UTF_8);
    }

    #[test]
    fn reads_sitemaps() {
        let xml = b"<urlset><url><loc> https://example.com/a?x=1&amp;y=2 </loc></url><url><loc>https://example.com/b</loc></url></urlset>";
        assert_eq!(sitemap_locations(xml), vec!["https://example.com/a?x=1&y=2", "https://example.com/b"]);
    }
}
