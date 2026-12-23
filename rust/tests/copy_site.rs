//! End-to-end: serve a small website on this computer, copy it, and check the copy.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use rust_lib_sitestow::api::types::{CopySettings, ProjectState, SpeedMode};
use rust_lib_sitestow::engine::crawler::{self, Job, RunMode};
use rust_lib_sitestow::engine::store::{self, Store};
use rust_lib_sitestow::engine::{archive, search};

type Routes = Arc<Mutex<HashMap<String, (u16, String, Vec<u8>)>>>;

fn serve(routes: Routes) -> u16 {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let found = routes.lock().unwrap().get(req.url()).cloned();
            let (status, ctype, body) = found.unwrap_or((404, "text/html".into(), b"<h1>404</h1>".to_vec()));
            let mut resp = tiny_http::Response::from_data(body).with_status_code(status);
            if !ctype.is_empty() {
                let (k, v) = if status == 301 { ("Location", ctype.as_str()) } else { ("Content-Type", ctype.as_str()) };
                resp = resp.with_header(tiny_http::Header::from_bytes(k, v).unwrap());
            }
            let _ = req.respond(resp);
        }
    });
    port
}

fn add(routes: &Routes, path: &str, status: u16, ctype: &str, body: &str) {
    routes.lock().unwrap().insert(path.into(), (status, ctype.into(), body.as_bytes().to_vec()));
}

fn read(dir: &Path, rel: &str) -> String {
    std::fs::read_to_string(dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn job(dir: &Path, start: &str, settings: CopySettings) -> Job {
    Job {
        project_id: 1,
        folder: dir.to_path_buf(),
        start_urls: vec![start.into()],
        settings,
        stop: Arc::new(AtomicBool::new(false)),
    }
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sitestow-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn copies_a_site_and_updates_it() {
    let site: Routes = Arc::default();
    let cdn: Routes = Arc::default();
    let a = serve(site.clone());
    let b = serve(cdn.clone());
    let html = "text/html; charset=utf-8";

    add(&site, "/robots.txt", 200, "text/plain", "User-agent: *\nDisallow: /private/\n");
    add(&site, "/", 200, html, &format!(r#"<!doctype html><html><head><title>Home</title>
        <link rel="stylesheet" href="/css/site.css"></head><body>
        <a href="/about">About</a> <a href="/docs/">Docs</a> <a href="/list?page=2">More</a>
        <a href="/private/secret.html">Secret</a> <a href="/old">Old link</a>
        <a href="http://127.0.0.1:{b}/elsewhere.html">Elsewhere</a> <a href="/missing.html">Gone</a>
        <img src="/img/logo.png"></body></html>"#));
    add(&site, "/about", 200, "text/html", "<html><head></head><body>About café<a href=\"/\">Home</a> <a href=\"./docs/\">Docs</a></body></html>");
    add(&site, "/docs/", 200, html, "<a href=\"intro\">Intro</a> <a href=\"../\">Up</a>");
    add(&site, "/docs/intro", 200, html, "<img srcset=\"../img/logo.png 1x, ../img/bg.png 2x\">");
    add(&site, "/css/site.css", 200, "text/css", &format!("body{{background:url(../img/bg.png)}} @font-face{{src:url(http://127.0.0.1:{b}/cdn/font.woff2)}}"));
    add(&site, "/img/logo.png", 200, "image/png", "PNGDATA");
    add(&site, "/img/bg.png", 200, "image/png", "BGDATA");
    add(&site, "/list?page=2", 200, html, "<p>page 2</p>");
    add(&site, "/old", 301, "/about", "");
    add(&site, "/private/secret.html", 200, html, "secret");
    add(&cdn, "/cdn/font.woff2", 200, "font/woff2", "FONT");
    add(&cdn, "/elsewhere.html", 200, html, "elsewhere");

    let dir = temp("site");
    let start = format!("http://127.0.0.1:{a}/");
    let settings = CopySettings { speed: SpeedMode::Fast, ..Default::default() };
    let j = job(&dir, &start, settings.clone());
    let out = crawler::run(&j, RunMode::Continue, &|_| {}).unwrap();
    assert_eq!(out.state, ProjectState::Complete, "{}", out.message);

    let host = format!("127.0.0.1_{a}");
    let cdn_host = format!("127.0.0.1_{b}");
    let index = read(&dir, &format!("{host}/index.html"));
    assert!(index.contains(r#"href="about.html""#), "{index}");
    assert!(index.contains(r#"href="docs/index.html""#));
    assert!(index.contains(r#"href="css/site.css""#));
    assert!(index.contains(r#"src="img/logo.png""#));
    assert!(index.contains(r#"href="about.html">Old link"#), "redirect should point at the saved page");
    assert!(index.contains(&format!(r#"href="http://127.0.0.1:{b}/elsewhere.html""#)), "other sites stay online");
    assert!(index.contains(&format!(r#"href="http://127.0.0.1:{a}/private/secret.html""#)));
    let list = std::fs::read_dir(dir.join(&host)).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.starts_with("list_")).expect("query page saved");
    assert!(index.contains(&format!(r#"href="{list}""#)));

    let about = read(&dir, &format!("{host}/about.html"));
    assert!(about.contains("<meta charset=\"UTF-8\">") && about.contains("café"), "{about}");
    assert!(about.contains(r#"href="index.html""#) && about.contains(r#"href="docs/index.html""#));
    assert!(read(&dir, &format!("{host}/docs/index.html")).contains(r#"href="intro.html""#));
    assert!(read(&dir, &format!("{host}/docs/intro.html")).contains(r#"srcset="../img/logo.png 1x, ../img/bg.png 2x""#));
    let css = read(&dir, &format!("{host}/css/site.css"));
    assert!(css.contains(r#"url("../img/bg.png")"#), "{css}");
    assert!(css.contains(&format!(r#"url("../../{cdn_host}/cdn/font.woff2")"#)), "{css}");
    assert_eq!(read(&dir, &format!("{cdn_host}/cdn/font.woff2")), "FONT");
    assert!(!dir.join(&host).join("private").exists(), "robots.txt is obeyed");
    assert!(!dir.join(&cdn_host).join("elsewhere.html").exists(), "pages on other sites aren't copied");
    assert!(read(&dir, "index.html").contains(&format!("{host}/index.html")));

    {
        let st = Store::open(&dir).unwrap();
        let reasons: Vec<String> = st.skip_groups(5).into_iter().map(|g| g.0).collect();
        assert!(reasons.iter().any(|r| r.contains("robots.txt")), "{reasons:?}");
        assert!(reasons.iter().any(|r| r == "On another website"), "{reasons:?}");
        let problems = st.problems(10);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].0.ends_with("/missing.html") && problems[0].1.contains("404"));
        assert_eq!(problems[0].2.as_deref(), Some(start.as_str()));
        let c = st.counts();
        assert_eq!(c.pages, 5, "{c:?}"); // home, about, docs, intro, list
        assert_eq!(c.queued, 0);
    }

    // The site changes; an update fetches what changed and keeps what disappeared.
    add(&site, "/about", 200, "text/html", "<html><body>About us, rewritten <a href=\"/new.html\">New</a></body></html>");
    add(&site, "/new.html", 200, html, "brand new");
    site.lock().unwrap().remove("/docs/intro");
    let out = crawler::run(&j, RunMode::Update, &|_| {}).unwrap();
    assert_eq!(out.state, ProjectState::Complete);
    assert!(out.message.contains("1 new, 1 changed, 1 gone"), "{}", out.message);
    assert!(read(&dir, &format!("{host}/about.html")).contains("rewritten"));
    assert_eq!(read(&dir, &format!("{host}/new.html")), "<meta charset=\"UTF-8\">brand new");
    assert!(dir.join(&host).join("docs/intro.html").exists(), "the earlier copy stays");

    // The version the update replaced is kept, and the words that changed can be found.
    let st = Store::open(&dir).unwrap();
    let run: i64 = st.meta("last_update_run").unwrap().parse().unwrap();
    let old = store::versions_dir(&dir, run).join(&host).join("about.html");
    let old_text = std::fs::read_to_string(&old).expect("old version kept");
    assert!(old_text.contains("About café") && old_text.contains("href=\"index.html\""), "{old_text}");
    let (_, before) = search::page_text(old_text.as_bytes(), encoding_rs::UTF_8);
    let (_, after) = search::page_text(read(&dir, &format!("{host}/about.html")).as_bytes(), encoding_rs::UTF_8);
    let pieces = search::diff_words(&before, &after);
    assert!(pieces.iter().any(|p| p.kind == 1 && p.text.contains("rewritten")));
    assert!(pieces.iter().any(|p| p.kind == 2 && p.text.contains("café")));
    assert_eq!(st.changed_files(run, 10), vec![(format!("http://127.0.0.1:{a}/about"), true)]);

    // Every saved page is searchable.
    let hits = st.search(&search::fts_query("rewritten").unwrap(), 10).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].local, format!("{host}/about.html"));
    assert!(st.search(&search::fts_query("page 2").unwrap(), 10).unwrap()[0].url.contains("list?page=2"));
    assert_eq!(st.list_pages(100).unwrap().len(), 6);
    drop(st);

    // And the whole copy exports as a web archive.
    let warc = dir.join("copy.warc.gz");
    let n = archive::export_warc(&dir, "Test", &warc).unwrap();
    assert!(n >= 10, "{n} records");
    let mut text = String::new();
    std::io::Read::read_to_string(&mut flate2::read::MultiGzDecoder::new(std::fs::File::open(&warc).unwrap()), &mut text).unwrap();
    assert!(text.starts_with("WARC/1.1\r\nWARC-Type: warcinfo"));
    assert!(text.contains(&format!("WARC-Target-URI: http://127.0.0.1:{a}/old\r\n")));
    assert!(text.contains("HTTP/1.1 301 Moved Permanently\r\nLocation: "));
    assert!(text.contains("Content-Type: font/woff2\r\nContent-Length: 4\r\n\r\nFONT"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn page_limit_then_continue_takes_the_rest() {
    let site: Routes = Arc::default();
    let a = serve(site.clone());
    let html = "text/html";
    let links: String = (1..=6).map(|i| format!("<a href=\"/p{i}.html\">{i}</a>")).collect();
    add(&site, "/", 200, html, &links);
    for i in 1..=6 {
        add(&site, &format!("/p{i}.html"), 200, html, &format!("page {i}"));
    }
    let dir = temp("limit");
    let start = format!("http://127.0.0.1:{a}/");
    let limited = CopySettings { speed: SpeedMode::Fast, obey_robots: false, max_pages: 3, ..Default::default() };
    let out = crawler::run(&job(&dir, &start, limited), RunMode::Continue, &|_| {}).unwrap();
    assert_eq!(out.state, ProjectState::Complete);
    assert_eq!(Store::open(&dir).unwrap().counts().pages, 3);

    let more = CopySettings { speed: SpeedMode::Fast, obey_robots: false, ..Default::default() };
    crawler::run(&job(&dir, &start, more), RunMode::Continue, &|_| {}).unwrap();
    let c = Store::open(&dir).unwrap().counts();
    assert_eq!(c.pages, 7, "{c:?}");
    assert_eq!(c.skipped, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn section_copy_stays_in_its_folder() {
    let site: Routes = Arc::default();
    let a = serve(site.clone());
    add(&site, "/docs/", 200, "text/html", "<a href=\"a.html\">a</a> <a href=\"/blog/\">blog</a> <img src=\"/static/i.png\">");
    add(&site, "/docs/a.html", 200, "text/html", "a");
    add(&site, "/blog/", 200, "text/html", "blog");
    add(&site, "/static/i.png", 200, "image/png", "I");
    let dir = temp("section");
    let s = CopySettings {
        scope: rust_lib_sitestow::api::types::ScopeMode::Section,
        speed: SpeedMode::Fast,
        obey_robots: false,
        ..Default::default()
    };
    crawler::run(&job(&dir, &format!("http://127.0.0.1:{a}/docs/"), s), RunMode::Continue, &|_| {}).unwrap();
    let host = format!("127.0.0.1_{a}");
    assert!(dir.join(&host).join("docs/a.html").exists());
    assert!(dir.join(&host).join("static/i.png").exists(), "files the section needs come along");
    assert!(!dir.join(&host).join("blog").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
