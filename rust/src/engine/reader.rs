//! Turning a web page into a clean article: the text, headings, lists, quotes and images,
//! without menus, ads and sidebars. Used by the reading list.

use dom_query::{Document, NodeRef};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::api::types::{ArticleBlock, BlockKind, TextRun};

/// What was found on a page.
#[derive(Debug, Clone, Default)]
pub struct Extracted {
    pub title: String,
    pub byline: Option<String>,
    pub site_name: Option<String>,
    pub excerpt: String,
    pub published: Option<String>,
    pub lead_image: Option<String>,
    pub blocks: Vec<ArticleBlock>,
}

impl Extracted {
    pub fn words(&self) -> u32 {
        self.blocks.iter().map(|b| block_text(b).split_whitespace().count() as u32).sum()
    }
}

/// The article as saved next to its images (`article.json`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SavedArticle {
    pub url: String,
    pub title: String,
    pub byline: Option<String>,
    pub site_name: Option<String>,
    pub excerpt: String,
    pub published: Option<String>,
    pub cover: Option<String>,
    pub blocks: Vec<SavedBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SavedBlock {
    pub k: u8,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub level: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub marker: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<SavedSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SavedSpan {
    pub t: String,
    /// 1 bold, 2 italic, 4 code.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub s: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l: Option<String>,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}
fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

fn kind_code(k: BlockKind) -> u8 {
    match k {
        BlockKind::Paragraph => 0,
        BlockKind::Heading => 1,
        BlockKind::Quote => 2,
        BlockKind::Code => 3,
        BlockKind::ListItem => 4,
        BlockKind::Image => 5,
        BlockKind::Caption => 6,
        BlockKind::Rule => 7,
    }
}

fn kind_from(c: u8) -> BlockKind {
    match c {
        1 => BlockKind::Heading,
        2 => BlockKind::Quote,
        3 => BlockKind::Code,
        4 => BlockKind::ListItem,
        5 => BlockKind::Image,
        6 => BlockKind::Caption,
        7 => BlockKind::Rule,
        _ => BlockKind::Paragraph,
    }
}

pub fn to_saved(b: &ArticleBlock) -> SavedBlock {
    SavedBlock {
        k: kind_code(b.kind),
        level: b.level,
        marker: b.marker.clone(),
        spans: b
            .spans
            .iter()
            .map(|s| SavedSpan {
                t: s.text.clone(),
                s: (s.bold as u8) | ((s.italic as u8) << 1) | ((s.code as u8) << 2),
                l: s.link.clone(),
            })
            .collect(),
        image: b.image.clone(),
        alt: b.alt.clone(),
    }
}

pub fn from_saved(b: &SavedBlock) -> ArticleBlock {
    ArticleBlock {
        kind: kind_from(b.k),
        level: b.level,
        marker: b.marker.clone(),
        spans: b
            .spans
            .iter()
            .map(|s| TextRun {
                text: s.t.clone(),
                bold: s.s & 1 != 0,
                italic: s.s & 2 != 0,
                code: s.s & 4 != 0,
                link: s.l.clone(),
            })
            .collect(),
        image: b.image.clone(),
        alt: b.alt.clone(),
    }
}

/// The plain text of a block, as the reader shows it (highlights count in these characters).
pub fn block_text(b: &ArticleBlock) -> String {
    b.spans.iter().map(|s| s.text.as_str()).collect()
}

/// Find the article in a page. `None` when the page has no readable article.
pub fn extract(html: &str, url: &str) -> Option<Extracted> {
    let cfg = dom_smoothie::Config { max_elements_to_parse: 0, ..Default::default() };
    let mut r = dom_smoothie::Readability::new(html, Some(url), Some(cfg)).ok()?;
    let a = r.parse().ok()?;
    let base = Url::parse(url).ok();
    let blocks = blocks_from_html(&a.content, base.as_ref());
    let clean = |s: Option<String>| s.map(|v| squash(&v)).filter(|v| !v.is_empty());
    let mut title = squash(&a.title);
    if title.is_empty() {
        title = base
            .as_ref()
            .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
            .unwrap_or_else(|| "Untitled".into());
    }
    // "Article | Site name" → "Article".
    if let Some(site) = a.site_name.as_deref().map(squash).filter(|x| !x.is_empty()) {
        for sep in [" | ", " - ", " – ", " — ", " · ", " :: "] {
            if let Some(rest) = title.strip_suffix(&format!("{sep}{site}")) {
                title = rest.trim().to_string();
                break;
            }
        }
    }
    if let Some((head, tail)) = title.rsplit_once(" | ") {
        // A short tail after a bar is nearly always the site's name.
        if tail.split_whitespace().count() <= 4 && head.split_whitespace().count() >= 2 {
            title = head.trim().to_string();
        }
    }
    // A company's legal name ("Wikimedia Foundation, Inc.") is a poor name for a site.
    let mut site_name = clean(a.site_name.clone());
    if site_name.as_deref().is_some_and(|n| {
        let l = n.to_ascii_lowercase();
        ["inc.", " inc", "llc", " ltd", "foundation", "corporation", "gmbh"].iter().any(|w| l.contains(w))
    }) {
        site_name = None;
    }
    let lead_image = a.image.as_deref().and_then(|i| absolute(i, base.as_ref()));
    let mut ex = Extracted {
        title,
        byline: clean(a.byline),
        site_name,
        excerpt: clean(a.excerpt).unwrap_or_default(),
        published: clean(a.published_time),
        lead_image,
        blocks,
    };
    // A heading that only repeats the title.
    if let Some(first) = ex.blocks.first() {
        if first.kind == BlockKind::Heading && squash(&block_text(first)).eq_ignore_ascii_case(&ex.title) {
            ex.blocks.remove(0);
        }
    }
    if ex.excerpt.is_empty() {
        ex.excerpt = ex
            .blocks
            .iter()
            .find(|b| b.kind == BlockKind::Paragraph)
            .map(|b| cut(&block_text(b), 220))
            .unwrap_or_default();
    }
    Some(ex)
}

/// The page's `<title>`, for pages without an article.
pub fn page_title(html: &str) -> Option<String> {
    let doc = Document::from(html);
    let t = squash(&doc.select("title").text());
    (!t.is_empty()).then_some(t)
}

pub fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    if let Some(i) = out.rfind(' ') {
        out.truncate(i);
    }
    out.push('…');
    out
}

fn absolute(src: &str, base: Option<&Url>) -> Option<String> {
    let src = src.trim();
    if src.is_empty() || src.starts_with("data:") || src.starts_with("javascript:") {
        return None;
    }
    let u = match base {
        Some(b) => b.join(src).ok()?,
        None => Url::parse(src).ok()?,
    };
    matches!(u.scheme(), "http" | "https").then(|| u.to_string())
}

// ------------------------------------------------------------------------------ blocks

#[derive(Clone, Copy, Default, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    code: bool,
}

struct ListCtx {
    ordered: bool,
    next: u32,
}

struct Builder<'b> {
    base: Option<&'b Url>,
    blocks: Vec<ArticleBlock>,
    cur: Vec<TextRun>,
    /// Kind forced on the next flush (heading, caption, code).
    forced: Option<(BlockKind, u32)>,
    quote: u32,
    lists: Vec<ListCtx>,
    /// The marker of the list item being filled ("•", "3."); empty once used.
    marker: Option<String>,
    pre: u32,
}

const SKIP: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "math", "form", "button", "input", "select", "textarea",
    "nav", "aside", "object", "embed", "canvas", "audio", "head", "title", "meta", "link",
];
const BLOCKS: &[&str] = &[
    "p", "div", "section", "article", "main", "header", "footer", "address", "center", "details", "summary", "dl",
    "dd", "dt", "table", "thead", "tbody", "tfoot", "caption", "body", "html", "hgroup", "fieldset",
];

pub fn blocks_from_html(html: &str, base: Option<&Url>) -> Vec<ArticleBlock> {
    let doc = Document::from(html);
    let mut b = Builder { base, blocks: Vec::new(), cur: Vec::new(), forced: None, quote: 0, lists: Vec::new(), marker: None, pre: 0 };
    let root = doc.root();
    for child in root.children() {
        b.visit(&child, Style::default(), None);
    }
    b.flush();
    // Drop a run of empty or decorative blocks at the edges.
    while b.blocks.last().is_some_and(|x| x.kind == BlockKind::Rule) {
        b.blocks.pop();
    }
    while b.blocks.first().is_some_and(|x| x.kind == BlockKind::Rule) {
        b.blocks.remove(0);
    }
    b.blocks
}

impl Builder<'_> {
    fn push_text(&mut self, text: &str, style: Style, link: Option<&str>) {
        self.push(text, style, link, self.pre > 0);
    }

    fn push(&mut self, text: &str, style: Style, link: Option<&str>, keep_spaces: bool) {
        let text = if keep_spaces {
            text.to_string()
        } else {
            let mut s = String::with_capacity(text.len());
            let mut space = false;
            for c in text.chars() {
                if c.is_whitespace() {
                    space = true;
                } else {
                    if space {
                        s.push(' ');
                        space = false;
                    }
                    s.push(c);
                }
            }
            if space {
                s.push(' ');
            }
            // No double spaces where two text pieces meet.
            let ends_space = self.cur.last().is_none_or(|l| l.text.ends_with(' ') || l.text.ends_with('\n'));
            if ends_space && s.starts_with(' ') {
                s.remove(0);
            }
            s
        };
        if text.is_empty() {
            return;
        }
        let link = link.map(|l| l.to_string());
        if let Some(last) = self.cur.last_mut() {
            if last.bold == style.bold && last.italic == style.italic && last.code == style.code && last.link == link {
                last.text.push_str(&text);
                return;
            }
        }
        self.cur.push(TextRun { text, bold: style.bold, italic: style.italic, code: style.code || self.pre > 0, link });
    }

    fn flush(&mut self) {
        let spans = std::mem::take(&mut self.cur);
        let forced = self.forced;
        let mut spans: Vec<TextRun> = spans.into_iter().filter(|s| !s.text.is_empty()).collect();
        if self.pre == 0 || forced.map(|f| f.0) != Some(BlockKind::Code) {
            // Trim the edges.
            if let Some(f) = spans.first_mut() {
                f.text = f.text.trim_start().to_string();
            }
            if let Some(l) = spans.last_mut() {
                l.text = l.text.trim_end().to_string();
            }
            spans.retain(|s| !s.text.is_empty());
        } else {
            if let Some(l) = spans.last_mut() {
                l.text = l.text.trim_end_matches(['\n', '\r']).to_string();
            }
            if let Some(f) = spans.first_mut() {
                f.text = f.text.trim_start_matches(['\n', '\r']).to_string();
            }
        }
        if spans.iter().all(|s| s.text.trim().is_empty()) {
            return;
        }
        let (kind, level, marker) = if let Some((k, lvl)) = forced {
            (k, lvl, String::new())
        } else if !self.lists.is_empty() {
            (BlockKind::ListItem, self.lists.len() as u32, self.marker.take().unwrap_or_default())
        } else if self.quote > 0 {
            (BlockKind::Quote, self.quote, String::new())
        } else {
            (BlockKind::Paragraph, 0, String::new())
        };
        self.blocks.push(ArticleBlock { kind, level, marker, spans, image: None, alt: String::new() });
    }

    fn image(&mut self, el: &NodeRef) {
        let pick = |attr: &str| el.attr(attr).map(|v| v.to_string()).filter(|v| !v.trim().is_empty() && !v.starts_with("data:"));
        let src = pick("src")
            .or_else(|| pick("data-src"))
            .or_else(|| pick("data-original"))
            .or_else(|| pick("srcset").or_else(|| pick("data-srcset")).and_then(|s| best_from_srcset(&s)));
        let Some(src) = src.and_then(|s| absolute(&s, self.base)) else { return };
        self.flush();
        let alt = squash(&el.attr("alt").map(|a| a.to_string()).unwrap_or_default());
        if self.blocks.iter().any(|b| b.image.as_deref() == Some(src.as_str())) {
            return;
        }
        self.blocks.push(ArticleBlock {
            kind: BlockKind::Image,
            level: 0,
            marker: String::new(),
            spans: Vec::new(),
            image: Some(src),
            alt,
        });
    }

    fn visit(&mut self, node: &NodeRef, style: Style, link: Option<&str>) {
        if node.is_text() {
            let t = node.text();
            self.push_text(&t, style, link);
            return;
        }
        if !node.is_element() {
            return;
        }
        let Some(name) = node.node_name() else { return };
        let name = name.to_ascii_lowercase();
        let tag = name.as_str();
        if SKIP.contains(&tag) {
            return;
        }
        if node.attr("hidden").is_some() || node.attr("aria-hidden").is_some_and(|v| &*v == "true") {
            return;
        }
        let kids = |b: &mut Self, st: Style, ln: Option<&str>| {
            for c in node.children() {
                b.visit(&c, st, ln);
            }
        };
        match tag {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                let level = tag[1..].parse::<u32>().unwrap_or(2).clamp(2, 4);
                self.forced = Some((BlockKind::Heading, level));
                kids(self, Style { bold: false, ..style }, link);
                self.flush();
                self.forced = None;
            }
            "pre" => {
                self.flush();
                self.pre += 1;
                self.forced = Some((BlockKind::Code, 0));
                kids(self, Style { code: true, ..style }, link);
                self.flush();
                self.forced = None;
                self.pre -= 1;
            }
            "blockquote" => {
                self.flush();
                self.quote += 1;
                kids(self, style, link);
                self.flush();
                self.quote -= 1;
            }
            "ul" | "ol" | "menu" => {
                self.flush();
                let start = node.attr("start").and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
                self.lists.push(ListCtx { ordered: tag == "ol", next: start });
                kids(self, style, link);
                self.flush();
                self.lists.pop();
            }
            "li" => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some(l) if l.ordered => {
                        let m = format!("{}.", l.next);
                        l.next += 1;
                        m
                    }
                    _ => "•".to_string(),
                };
                self.marker = Some(marker);
                kids(self, style, link);
                self.flush();
                self.marker = None;
            }
            "figcaption" => {
                self.flush();
                self.forced = Some((BlockKind::Caption, 0));
                kids(self, style, link);
                self.flush();
                self.forced = None;
            }
            "hr" => {
                self.flush();
                if self.blocks.last().is_some_and(|b| b.kind != BlockKind::Rule) {
                    self.blocks.push(ArticleBlock {
                        kind: BlockKind::Rule,
                        level: 0,
                        marker: String::new(),
                        spans: Vec::new(),
                        image: None,
                        alt: String::new(),
                    });
                }
            }
            "br" => self.push_text_raw("\n", style, link),
            "img" => self.image(node),
            "picture" | "figure" => {
                self.flush();
                kids(self, style, link);
                self.flush();
            }
            "iframe" | "video" => {
                let src = node.attr("src").map(|s| s.to_string()).unwrap_or_default();
                if let Some(src) = absolute(&src, self.base) {
                    let label = if src.contains("youtube") || src.contains("youtu.be") || src.contains("vimeo") || tag == "video" {
                        "▶ Video (opens online)"
                    } else {
                        "Embedded content (opens online)"
                    };
                    self.flush();
                    self.push_text(label, Style { italic: true, ..Style::default() }, Some(&src));
                    self.flush();
                }
            }
            "tr" => {
                self.flush();
                let mut first = true;
                for cell in node.children() {
                    let cname = cell.node_name().map(|n| n.to_ascii_lowercase()).unwrap_or_default();
                    if cname != "td" && cname != "th" {
                        continue;
                    }
                    if !first {
                        self.push_text_raw("  ·  ", style, None);
                    }
                    first = false;
                    let st = Style { bold: style.bold || cname == "th", ..style };
                    for c in cell.children() {
                        self.visit_inline_only(&c, st, link);
                    }
                }
                self.flush();
            }
            "dt" => {
                self.flush();
                kids(self, Style { bold: true, ..style }, link);
                self.flush();
            }
            "a" => {
                let href = node.attr("href").and_then(|h| absolute(&h, self.base));
                kids(self, style, href.as_deref().or(link));
            }
            "b" | "strong" => kids(self, Style { bold: true, ..style }, link),
            "i" | "em" | "cite" | "dfn" | "var" => kids(self, Style { italic: true, ..style }, link),
            "code" | "kbd" | "samp" | "tt" => kids(self, Style { code: true, ..style }, link),
            "sup" | "sub" => {
                // Footnote markers stay readable without layout.
                kids(self, style, link);
            }
            _ if BLOCKS.contains(&tag) => {
                self.flush();
                kids(self, style, link);
                self.flush();
            }
            _ => kids(self, style, link),
        }
    }

    /// Table cells: their text and links, without starting new blocks.
    fn visit_inline_only(&mut self, node: &NodeRef, style: Style, link: Option<&str>) {
        if node.is_text() {
            let t = node.text();
            self.push_text(&t, style, link);
            return;
        }
        let name = node.node_name().map(|n| n.to_ascii_lowercase()).unwrap_or_default();
        if SKIP.contains(&name.as_str()) {
            return;
        }
        let href = (name == "a").then(|| node.attr("href").and_then(|h| absolute(&h, self.base))).flatten();
        let st = match name.as_str() {
            "b" | "strong" => Style { bold: true, ..style },
            "i" | "em" => Style { italic: true, ..style },
            "code" => Style { code: true, ..style },
            _ => style,
        };
        if name == "br" || name == "p" || name == "div" {
            self.push_text_raw(" ", st, None);
        }
        for c in node.children() {
            self.visit_inline_only(&c, st, href.as_deref().or(link));
        }
    }

    /// Text placed as is (a line break, a cell separator): never code, spaces kept.
    fn push_text_raw(&mut self, text: &str, style: Style, link: Option<&str>) {
        self.push(text, Style { code: false, ..style }, link, true);
    }
}

/// The candidate of a `srcset` closest to 1200 px wide (or the largest density).
fn best_from_srcset(srcset: &str) -> Option<String> {
    let mut best: Option<(i64, String)> = None;
    for part in srcset.split(',') {
        let mut it = part.split_whitespace();
        let Some(url) = it.next() else { continue };
        let w = it
            .next()
            .and_then(|d| {
                if let Some(n) = d.strip_suffix('w') {
                    n.parse::<i64>().ok()
                } else {
                    d.strip_suffix('x').and_then(|n| n.parse::<f64>().ok()).map(|x| (x * 700.0) as i64)
                }
            })
            .unwrap_or(800);
        let score = (w - 1200).abs();
        if best.as_ref().is_none_or(|(s, _)| score < *s) {
            best = Some((score, url.to_string()));
        }
    }
    best.map(|b| b.1)
}

// ------------------------------------------------------------------------------ output

pub fn xml_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c if (c as u32) < 0x20 && c != '\n' && c != '\t' => {}
            c => o.push(c),
        }
    }
    o
}

fn spans_html(spans: &[TextRun]) -> String {
    let mut o = String::new();
    for s in spans {
        let mut t = xml_escape(&s.text).replace('\n', "<br/>");
        if s.code {
            t = format!("<code>{t}</code>");
        }
        if s.italic {
            t = format!("<em>{t}</em>");
        }
        if s.bold {
            t = format!("<strong>{t}</strong>");
        }
        if let Some(l) = &s.link {
            t = format!("<a href=\"{}\">{t}</a>", xml_escape(l));
        }
        o.push_str(&t);
    }
    o
}

/// The article body as (X)HTML. `image_src` maps a block's image to the address to use
/// (None drops the image). Well-formed XML, so it works in EPUB too.
pub fn body_html(blocks: &[ArticleBlock], image_src: &dyn Fn(&str) -> Option<String>) -> String {
    let mut o = String::new();
    let mut open_list = false;
    for b in blocks {
        if b.kind != BlockKind::ListItem && open_list {
            o.push_str("</ul>\n");
            open_list = false;
        }
        match b.kind {
            BlockKind::Heading => {
                let n = b.level.clamp(2, 4);
                o.push_str(&format!("<h{n}>{}</h{n}>\n", spans_html(&b.spans)));
            }
            BlockKind::Quote => o.push_str(&format!("<blockquote><p>{}</p></blockquote>\n", spans_html(&b.spans))),
            BlockKind::Code => {
                let text: String = b.spans.iter().map(|s| s.text.as_str()).collect();
                o.push_str(&format!("<pre><code>{}</code></pre>\n", xml_escape(&text)));
            }
            BlockKind::ListItem => {
                if !open_list {
                    o.push_str("<ul class=\"l\">\n");
                    open_list = true;
                }
                let indent = b.level.saturating_sub(1) * 24;
                o.push_str(&format!(
                    "<li style=\"margin-left:{indent}px\"><span class=\"m\">{}</span> {}</li>\n",
                    xml_escape(&b.marker),
                    spans_html(&b.spans)
                ));
            }
            BlockKind::Image => {
                if let Some(src) = b.image.as_deref().and_then(image_src) {
                    o.push_str(&format!("<p class=\"img\"><img src=\"{}\" alt=\"{}\"/></p>\n", xml_escape(&src), xml_escape(&b.alt)));
                }
            }
            BlockKind::Caption => o.push_str(&format!("<p class=\"cap\">{}</p>\n", spans_html(&b.spans))),
            BlockKind::Rule => o.push_str("<hr/>\n"),
            BlockKind::Paragraph => o.push_str(&format!("<p>{}</p>\n", spans_html(&b.spans))),
        }
    }
    if open_list {
        o.push_str("</ul>\n");
    }
    o
}

pub const ARTICLE_CSS: &str = "body{font-family:Georgia,'Times New Roman',serif;line-height:1.65;max-width:42em;margin:2.5em auto;padding:0 1.2em;color:#222;background:#fdfdfb}\
h1{font-size:2em;line-height:1.2;margin-bottom:.2em}.meta{color:#666;font-family:system-ui,sans-serif;font-size:.9em;margin-bottom:2em}\
img{max-width:100%;height:auto}p.img{text-align:center}.cap{color:#666;font-size:.9em;text-align:center;margin-top:-.6em}\
blockquote{border-left:3px solid #ccc;margin-left:0;padding-left:1em;color:#444}pre{background:#f3f3f0;padding:.8em;overflow:auto;font-size:.85em}\
code{font-family:Consolas,monospace;font-size:.92em}ul.l{list-style:none;padding-left:0}ul.l li{margin:.3em 0}.m{display:inline-block;min-width:1.4em;color:#666}\
a{color:#0b6e57}@media (prefers-color-scheme:dark){body{background:#1c1c1a;color:#ddd}.meta,.cap{color:#999}pre{background:#2a2a28}blockquote{color:#bbb}a{color:#5fd3b0}}";

/// A page anyone can open without Sitestow: the article with its saved images.
pub fn standalone_html(a: &SavedArticle, blocks: &[ArticleBlock]) -> String {
    let mut meta = Vec::new();
    if let Some(s) = &a.site_name {
        meta.push(xml_escape(s));
    }
    if let Some(b) = &a.byline {
        meta.push(xml_escape(b));
    }
    meta.push(format!("<a href=\"{}\">Original</a>", xml_escape(&a.url)));
    let cover = match (&a.cover, blocks.iter().take(4).any(|b| b.kind == BlockKind::Image)) {
        (Some(c), false) => format!("<p class=\"img\"><img src=\"{}\" alt=\"\"/></p>\n", xml_escape(c)),
        _ => String::new(),
    };
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"/><meta name=\"viewport\" content=\"width=device-width\"/>\
         <title>{t}</title><style>{css}</style></head><body>\n<h1>{t}</h1>\n<div class=\"meta\">{m}</div>\n{cover}{body}</body></html>\n",
        t = xml_escape(&a.title),
        css = ARTICLE_CSS,
        m = meta.join(" · "),
        body = body_html(blocks, &|src| (!src.starts_with("http")).then(|| src.to_string())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_article() {
        let body = "This is a sentence about reading lists and how they help people keep articles. ".repeat(12);
        let html = format!(
            "<html><head><title>Saving articles | Example News</title>\
             <meta property=\"og:site_name\" content=\"Example News\"></head><body>\
             <nav><a href=\"/\">Home</a> <a href=\"/x\">Sport</a></nav>\
             <article><h1>Saving articles</h1><p class=\"byline\">By Ann Writer</p>\
             <p>{body}</p><h2>Lists</h2><ul><li>One <b>bold</b> thing</li><li>Two</li></ul>\
             <ol start=\"3\"><li>Third</li></ol>\
             <figure><img src=\"/pic.jpg\" alt=\"A picture\"><figcaption>The caption</figcaption></figure>\
             <blockquote><p>Quoted words here.</p></blockquote><pre>let x = 1;\n  y</pre>\
             <p>More text with <a href=\"/more\">a link</a> and {body}</p></article>\
             <aside>Buy things now</aside></body></html>"
        );
        let a = extract(&html, "https://news.example.com/2025/saving").expect("an article");
        assert_eq!(a.site_name.as_deref(), Some("Example News"));
        assert!(a.title.starts_with("Saving articles"));
        let kinds: Vec<BlockKind> = a.blocks.iter().map(|b| b.kind).collect();
        assert!(kinds.contains(&BlockKind::Heading));
        assert!(kinds.contains(&BlockKind::Quote));
        assert!(kinds.contains(&BlockKind::Code));
        assert!(kinds.contains(&BlockKind::Caption));
        let items: Vec<&ArticleBlock> = a.blocks.iter().filter(|b| b.kind == BlockKind::ListItem).collect();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].marker, "•");
        assert_eq!(items[2].marker, "3.");
        assert!(items[0].spans.iter().any(|s| s.bold && s.text == "bold"));
        let img = a.blocks.iter().find(|b| b.kind == BlockKind::Image).unwrap();
        assert_eq!(img.image.as_deref(), Some("https://news.example.com/pic.jpg"));
        assert!(a.blocks.iter().flat_map(|b| &b.spans).any(|s| s.link.as_deref() == Some("https://news.example.com/more")));
        let code = a.blocks.iter().find(|b| b.kind == BlockKind::Code).unwrap();
        assert_eq!(block_text(code), "let x = 1;\n  y");
        let all: String = a.blocks.iter().map(block_text).collect::<Vec<_>>().join("\n");
        assert!(!all.contains("Buy things"));
        assert!(!all.contains("Sport"));
        assert!(a.words() > 150);
        // Saving and loading keeps everything.
        let back: Vec<ArticleBlock> = a.blocks.iter().map(to_saved).map(|s| from_saved(&s)).collect();
        assert_eq!(back.len(), a.blocks.len());
        assert_eq!(block_text(&back[0]), block_text(&a.blocks[0]));
        let x = body_html(&back, &|s| Some(s.to_string()));
        assert!(x.contains("<strong>bold</strong>") && x.contains("<blockquote>"));
    }

    #[test]
    fn srcset_choice() {
        assert_eq!(best_from_srcset("a.jpg 400w, b.jpg 1200w, c.jpg 2400w").as_deref(), Some("b.jpg"));
        assert_eq!(best_from_srcset("a.jpg 1x, b.jpg 2x").as_deref(), Some("b.jpg"));
    }
}
