//! Where each web address is saved on disk, and how saved files link to each other.
//!
//! A copy keeps the site's own structure: `https://example.com/docs/intro` served as HTML is
//! saved as `example.com/docs/intro.html`. Names are made safe for Windows (reserved names,
//! forbidden characters, length), and a query string becomes a short hash so
//! `list?page=2` and `list?page=3` don't overwrite each other.

use url::Url;

use super::util::{fnv64, short_hash};

/// What kind of content a response holds, as far as naming and processing go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentClass {
    Html,
    Css,
    Script,
    Other,
}

pub fn classify(mime: &str) -> ContentClass {
    let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match m.as_str() {
        "text/html" | "application/xhtml+xml" => ContentClass::Html,
        "text/css" => ContentClass::Css,
        "text/javascript" | "application/javascript" | "application/x-javascript"
        | "application/ecmascript" | "text/ecmascript" => ContentClass::Script,
        _ => ContentClass::Other,
    }
}

/// Extensions a server runs code behind. A page at `/news.php` is saved as `news.html`.
const DYNAMIC_EXTS: &[&str] = &[
    "php", "php3", "php4", "php5", "phtml", "asp", "aspx", "jsp", "jspx", "cgi", "pl", "cfm",
    "do", "action", "shtml", "py", "rb",
];

const HTML_EXTS: &[&str] = &["html", "htm", "xhtml"];

/// The usual extension for a MIME type, used when the address has none.
fn ext_for_mime(mime: &str) -> Option<&'static str> {
    let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    Some(match m.as_str() {
        "text/html" | "application/xhtml+xml" => "html",
        "text/css" => "css",
        "text/javascript" | "application/javascript" | "application/x-javascript" => "js",
        "application/json" | "application/manifest+json" => "json",
        "application/ld+json" => "jsonld",
        "text/plain" => "txt",
        "text/xml" | "application/xml" => "xml",
        "application/rss+xml" => "rss",
        "application/atom+xml" => "atom",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" | "image/pjpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "image/bmp" => "bmp",
        "font/woff2" | "application/font-woff2" => "woff2",
        "font/woff" | "application/font-woff" | "application/x-font-woff" => "woff",
        "font/ttf" | "application/x-font-ttf" | "font/sfnt" => "ttf",
        "font/otf" | "application/x-font-otf" => "otf",
        "application/vnd.ms-fontobject" => "eot",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" => "wav",
        "application/wasm" => "wasm",
        "text/vtt" => "vtt",
        _ => return None,
    })
}

/// Windows device names that can't be used as file names, with or without an extension.
pub fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit())
}

/// Make one path segment safe as a Windows file or folder name.
fn clean_segment(raw: &str) -> String {
    let decoded = percent_decode(raw);
    let mut s: String = decoded
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    s = s.trim_end_matches(['.', ' ']).trim_start().to_string();
    if s.is_empty() || s == "." || s == ".." {
        s = "_".into();
    }
    if is_reserved(&s) {
        s.insert(0, '_');
    }
    s
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Cut a long name down, keeping it unique with a hash.
fn limit_len(stem: &str, max_chars: usize) -> String {
    if stem.chars().count() <= max_chars {
        return stem.to_string();
    }
    let head: String = stem.chars().take(max_chars - 9).collect();
    format!("{}_{}", head.trim_end_matches(['.', ' ']), short_hash(stem.as_bytes()))
}

/// The folder a host's files go into: `example.com`, or `example.com_8080` with a port.
pub fn host_folder(url: &Url) -> String {
    let host = url.host_str().unwrap_or("unknown").to_ascii_lowercase();
    let host = host.trim_matches(['[', ']']).replace(':', "_");
    let mut name = clean_segment(&host);
    if let Some(port) = url.port() {
        name = format!("{name}_{port}");
    }
    name
}

/// The relative path (with `/`) a URL should be saved at, given the type the server sent.
/// The result may still clash with another URL's name; the store settles that.
pub fn local_path(url: &Url, mime: &str) -> String {
    let class = classify(mime);
    let mut segments: Vec<String> = url
        .path_segments()
        .map(|s| s.map(|x| x.to_string()).collect())
        .unwrap_or_default();
    let last = segments.pop().unwrap_or_default();
    let mut dirs: Vec<String> = segments
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| limit_len(&clean_segment(s), 80))
        .collect();

    // Split the file name into stem and extension.
    let file = if last.is_empty() { String::new() } else { clean_segment(&last) };
    let (mut stem, mut ext) = match file.rfind('.') {
        Some(i) if i > 0 && file.len() - i - 1 <= 8 && file[i + 1..].chars().all(|c| c.is_ascii_alphanumeric()) => {
            (file[..i].to_string(), file[i + 1..].to_ascii_lowercase())
        }
        _ => (file.clone(), String::new()),
    };
    if stem.is_empty() && ext.is_empty() {
        stem = "index".into();
    }

    // Make the extension match what the file really is, so browsers open it right.
    let wanted = match class {
        ContentClass::Html => Some(("html", HTML_EXTS)),
        ContentClass::Css => Some(("css", &["css"][..])),
        ContentClass::Script => Some(("js", &["js", "mjs", "cjs"][..])),
        ContentClass::Other => None,
    };
    match wanted {
        Some((default_ext, ok)) => {
            if !ok.contains(&ext.as_str()) {
                if !ext.is_empty() && !DYNAMIC_EXTS.contains(&ext.as_str()) {
                    stem = format!("{stem}.{ext}");
                }
                ext = default_ext.into();
            }
        }
        None => {
            let real_ext = ext.chars().any(|c| c.is_ascii_alphabetic());
            if !real_ext && !ext.is_empty() {
                // "font.ttf?v=3.2.1" written as "font.ttf%3Fv=3.2.1": the ".1" is no extension.
                stem = format!("{stem}.{ext}");
                ext.clear();
            }
            if ext.is_empty() || DYNAMIC_EXTS.contains(&ext.as_str()) {
                if let Some(e) = ext_for_mime(mime) {
                    if !ext.is_empty() {
                        stem = format!("{stem}_{ext}");
                    }
                    ext = e.into();
                }
            }
        }
    }

    if let Some(q) = url.query() {
        if !q.is_empty() {
            stem = format!("{}_{}", limit_len(&stem, 60), short_hash(q.as_bytes()));
        }
    }
    stem = limit_len(&stem, 80);
    // A file with no extension could clash with a folder of the same name
    // (`/data` and `/data/x.png`), so every file gets one.
    if ext.is_empty() {
        ext = "bin".into();
    }
    let name = format!("{stem}.{ext}");
    let name = if is_reserved(&name) { format!("_{name}") } else { name };

    let host = host_folder(url);
    let mut path = String::new();
    path.push_str(&host);
    for d in dirs.drain(..) {
        path.push('/');
        path.push_str(&d);
    }
    path.push('/');
    path.push_str(&name);

    // Very deep addresses would pass Windows' 260-character path limit once the project
    // folder is added. Those go flat into a `_long` folder instead.
    if path.chars().count() > 160 {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
        let h = format!("{:016x}", fnv64(url.as_str().as_bytes()));
        path = if ext.is_empty() {
            format!("{host}/_long/{h}")
        } else {
            format!("{host}/_long/{h}.{ext}")
        };
    }
    path
}

/// `name.ext` → `name-2.ext`, used when two addresses want the same file.
pub fn numbered(path: &str, n: u32) -> String {
    let (dir, file) = match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    };
    match file.rfind('.') {
        Some(i) if i > 0 => format!("{dir}{}-{n}{}", &file[..i], &file[i..]),
        _ => format!("{dir}{file}-{n}"),
    }
}

/// A link from one saved file to another, relative, with each part escaped for use in HTML.
pub fn relative_link(from_file: &str, to_file: &str) -> String {
    let from: Vec<&str> = from_file.split('/').collect();
    let to: Vec<&str> = to_file.split('/').collect();
    let from_dirs = &from[..from.len().saturating_sub(1)];
    let to_dirs = &to[..to.len().saturating_sub(1)];
    let mut common = 0;
    while common < from_dirs.len()
        && common < to_dirs.len()
        && from_dirs[common].eq_ignore_ascii_case(to_dirs[common])
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_dirs.len() {
        parts.push("..".into());
    }
    for seg in &to[common..] {
        parts.push(escape_segment(seg));
    }
    let s = parts.join("/");
    if s.is_empty() {
        "./".into()
    } else {
        s
    }
}

/// Percent-escape what a path segment can't hold literally in a link.
pub fn escape_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'!' | b'$'
            | b'&' | b'\'' | b'(' | b')' | b'+' | b',' | b';' | b'=' | b'@' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(u: &str, mime: &str) -> String {
        local_path(&Url::parse(u).unwrap(), mime)
    }

    #[test]
    fn pages_get_html_names() {
        assert_eq!(p("https://example.com/", "text/html"), "example.com/index.html");
        assert_eq!(p("https://Example.com/docs/", "text/html; charset=utf-8"), "example.com/docs/index.html");
        assert_eq!(p("https://example.com/about", "text/html"), "example.com/about.html");
        assert_eq!(p("https://example.com/news.php", "text/html"), "example.com/news.html");
        assert_eq!(p("https://example.com/v1.2", "text/html"), "example.com/v1.2.html");
        assert_eq!(p("https://example.com/a.htm", "text/html"), "example.com/a.htm");
    }

    #[test]
    fn queries_ports_and_types() {
        let a = p("https://example.com/list?page=2", "text/html");
        let b = p("https://example.com/list?page=3", "text/html");
        assert!(a.starts_with("example.com/list_") && a.ends_with(".html"));
        assert_ne!(a, b);
        assert_eq!(p("http://127.0.0.1:8080/x.css", "text/css"), "127.0.0.1_8080/x.css");
        assert_eq!(p("https://cdn.example.com/img/logo", "image/png"), "cdn.example.com/img/logo.png");
        assert_eq!(p("https://example.com/image.php?id=4", "image/jpeg").rsplit('.').next(), Some("jpg"));
        assert_eq!(p("https://example.com/f/data.bin", "application/octet-stream"), "example.com/f/data.bin");
        assert_eq!(p("https://example.com/style", "text/css"), "example.com/style.css");
        assert_eq!(p("https://example.com/f/font.ttf%3Fv=3.2.1", "font/ttf"), "example.com/f/font.ttf_v=3.2.1.ttf");
    }

    #[test]
    fn windows_safe_names() {
        assert_eq!(p("https://example.com/con", "text/plain"), "example.com/_con.txt");
        assert_eq!(p("https://example.com/a%3Ab/c%20d.png", "image/png"), "example.com/a_b/c d.png");
        let long = format!("https://example.com/{}/x.png", "d/".repeat(90));
        assert!(p(&long, "image/png").starts_with("example.com/_long/"));
    }

    #[test]
    fn relative_links() {
        assert_eq!(relative_link("a.com/index.html", "a.com/docs/x.html"), "docs/x.html");
        assert_eq!(relative_link("a.com/docs/x.html", "a.com/index.html"), "../index.html");
        assert_eq!(relative_link("a.com/docs/x.html", "cdn.com/i/p q.png"), "../../cdn.com/i/p%20q.png");
        assert_eq!(numbered("a.com/index.html", 2), "a.com/index-2.html");
    }
}
