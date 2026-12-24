//! A tiny web server on this computer only (127.0.0.1) for browsing copies.
//!
//! Opening a copy's `index.html` straight from disk works for simple sites, but browsers
//! block many modern features (scripts loaded as modules, `fetch`) on `file://` pages.
//! Served over http they behave as they did online. Each project is at `/<id>/`.

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use anyhow::Result;

static PORT: OnceLock<u16> = OnceLock::new();

/// `/<id>/_old/<run>/<file>` serves the version of a file that update `<run>` replaced, or
/// the current file when it didn't change, so an old page's links keep working.
pub const OLD_PREFIX: &str = "_old/";

/// The port Sitestow asks for first (saving from the browser relies on it).
pub const USUAL_PORT: u16 = 47_311;

/// The port, once the server runs.
pub fn port() -> Option<u16> {
    PORT.get().copied()
}

/// Finds a project's folder by its id.
pub type FolderLookup = fn(i64) -> Option<PathBuf>;

/// Start the server once and return its port.
pub fn ensure_started(lookup: FolderLookup) -> Result<u16> {
    if let Some(p) = PORT.get() {
        return Ok(*p);
    }
    // The usual port first, so the browser bookmark keeps working between runs.
    let server = match tiny_http::Server::http(format!("127.0.0.1:{USUAL_PORT}")) {
        Ok(s) => s,
        Err(_) => tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?,
    };
    let port = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(0);
    let _ = PORT.set(port);
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            std::thread::spawn(move || {
                let _ = serve(request, lookup);
            });
        }
    });
    Ok(port)
}

fn content_type(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" | "xhtml" => "text/html; charset=utf-8",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "json" | "jsonld" => "application/json",
        "xml" | "rss" | "atom" => "application/xml",
        "txt" => "text/plain; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "wasm" => "application/wasm",
        "vtt" => "text/vtt",
        _ => "application/octet-stream",
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The file a request asks for, never outside the project folder.
pub fn resolve(root: &Path, rest: &str) -> Option<PathBuf> {
    let rest = percent_decode(rest.split(['?', '#']).next().unwrap_or(""));
    let mut path = root.to_path_buf();
    for comp in Path::new(&rest).components() {
        match comp {
            Component::Normal(c) => {
                if c.to_string_lossy().eq_ignore_ascii_case(".sitestow") {
                    return None;
                }
                path.push(c)
            }
            Component::CurDir | Component::RootDir => {}
            _ => return None,
        }
    }
    if path.is_dir() {
        path.push("index.html");
    }
    path.is_file().then_some(path)
}

fn serve(request: tiny_http::Request, lookup: FolderLookup) -> Result<()> {
    let url = request.url().to_string();
    let trimmed = url.trim_start_matches('/');
    if let Some(rest) = trimmed.strip_prefix("read/") {
        return serve_reading(request, rest);
    }
    let (id, rest) = trimmed.split_once('/').unwrap_or((trimmed, ""));
    let file = id.parse::<i64>().ok().and_then(lookup).and_then(|root| {
        if let Some(old) = rest.strip_prefix(OLD_PREFIX) {
            let (run, path) = old.split_once('/').unwrap_or((old, ""));
            if run.is_empty() || !run.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let versions = super::store::versions_dir(&root, run.parse().ok()?);
            return resolve(&versions, path).or_else(|| resolve(&root, path));
        }
        resolve(&root, rest)
    });
    let Some(file) = file else {
        let body = "<!doctype html><meta charset=utf-8><title>Not in the copy</title>\
            <body style=\"font-family:system-ui,sans-serif;margin:3em\"><h1>Not in the copy</h1>\
            <p>This page or file wasn't saved. It may be outside what the copy was set to take, \
            or it may have failed; the project's Problems and Skipped lists say which.</p>";
        let resp = tiny_http::Response::from_string(body)
            .with_status_code(404)
            .with_header(tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap());
        request.respond(resp)?;
        return Ok(());
    };
    // A saved page keeps the bytes the site sent; let the page's own <meta charset> decide
    // unless it is UTF-8 anyway.
    let mut ctype = content_type(&file).to_string();
    if ctype.starts_with("text/html") {
        ctype = "text/html".into();
    }
    let f = std::fs::File::open(&file)?;
    let resp = tiny_http::Response::from_file(f)
        .with_header(tiny_http::Header::from_bytes("Content-Type", ctype.as_bytes()).unwrap())
        .with_header(tiny_http::Header::from_bytes("Cache-Control", "no-cache").unwrap());
    request.respond(resp)?;
    Ok(())
}

fn serve_reading(request: tiny_http::Request, rest: &str) -> Result<()> {
    let html = |s: &str| tiny_http::Header::from_bytes("Content-Type", s.as_bytes()).unwrap();
    match super::reading::serve(rest) {
        Ok(Ok((status, ctype, body))) => {
            request.respond(tiny_http::Response::from_string(body).with_status_code(status).with_header(html(ctype)))?;
        }
        Ok(Err(file)) => {
            let f = std::fs::File::open(&file)?;
            let resp = tiny_http::Response::from_file(f)
                .with_header(html(content_type(&file)))
                .with_header(tiny_http::Header::from_bytes("Cache-Control", "no-cache").unwrap());
            request.respond(resp)?;
        }
        Err(_) => {
            request.respond(tiny_http::Response::from_string("Not found").with_status_code(404))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_leaves_the_project() {
        let root = std::env::temp_dir().join(format!("sitestow-srv-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a.com/docs")).unwrap();
        std::fs::create_dir_all(root.join(".sitestow")).unwrap();
        std::fs::write(root.join("a.com/docs/index.html"), "x").unwrap();
        std::fs::write(root.join("a.com/p q.html"), "x").unwrap();
        std::fs::write(root.join(".sitestow/state.db"), "x").unwrap();
        assert!(resolve(&root, "a.com/docs/").is_some());
        assert!(resolve(&root, "a.com/p%20q.html?x=1").is_some());
        assert!(resolve(&root, "../secret").is_none());
        assert!(resolve(&root, "a.com/%2e%2e/%2e%2e/x").is_none());
        assert!(resolve(&root, ".sitestow/state.db").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
