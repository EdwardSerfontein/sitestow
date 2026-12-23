//! The app's own calls, end to end: copy, update, see what changed, open old versions,
//! search, and scheduled updates. Runs in its own process with its own data folder.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rust_lib_sitestow::api::types::{CopySettings, ProjectState, SpeedMode, UpdateSchedule};
use rust_lib_sitestow::engine::crawler::RunMode;
use rust_lib_sitestow::engine::manager::{self, Manager};

type Routes = Arc<Mutex<HashMap<String, String>>>;

fn serve(routes: Routes) -> u16 {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let found = routes.lock().unwrap().get(req.url()).cloned();
            let resp = match found {
                Some(body) => tiny_http::Response::from_string(body)
                    .with_header(tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap()),
                None => tiny_http::Response::from_string("nope").with_status_code(404),
            };
            let _ = req.respond(resp);
        }
    });
    port
}

fn wait(m: &Manager, id: i64) {
    let t = Instant::now();
    std::thread::sleep(Duration::from_millis(200));
    while m.is_running(id) {
        assert!(t.elapsed() < Duration::from_secs(60), "copy took too long");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn get(url: &str) -> String {
    reqwest::blocking::get(url).unwrap().text().unwrap()
}

#[test]
fn copy_update_compare_search_and_schedule() {
    let home = std::env::temp_dir().join(format!("sitestow-flow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("SITESTOW_HOME", &home);

    let site: Routes = Arc::default();
    let port = serve(site.clone());
    let page = |title: &str, body: &str| format!("<html><head><title>{title}</title></head><body>{body}</body></html>");
    site.lock().unwrap().insert("/".into(), page("Garden home", r#"<p>Welcome to the garden.</p><a href="/roses.html">Roses</a> <a href="/tulips.html">Tulips</a>"#));
    site.lock().unwrap().insert("/roses.html".into(), page("Roses", "<p>Roses need six hours of sun and deep watering twice a week.</p>"));
    site.lock().unwrap().insert("/tulips.html".into(), page("Tulips", "<p>Plant tulip bulbs in autumn, pointy end up.</p>"));

    let m = manager::get().unwrap();
    let settings = CopySettings {
        speed: SpeedMode::Fast,
        obey_robots: false,
        auto_update: UpdateSchedule::Daily,
        ..Default::default()
    };
    assert!(settings.keep_versions, "versions are kept by default");
    let p = m
        .create("Garden", &format!("http://127.0.0.1:{port}/"), settings, Some(home.join("copies").to_string_lossy().into_owned()))
        .unwrap();
    m.start(p.id, RunMode::Continue).unwrap();
    wait(m, p.id);
    let p = m.project(p.id).unwrap();
    assert_eq!(p.state, ProjectState::Complete, "{}", p.message);
    assert_eq!(p.pages, 3);
    assert!(!p.signed_in);

    // Search: across all copies, and one copy's page list.
    let hits = m.search("watering", None, 50).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].title, "Roses");
    assert_eq!(hits[0].project_name, "Garden");
    assert!(hits[0].snippet.contains("\u{E000}watering\u{E001}"), "{}", hits[0].snippet);
    assert_eq!(m.search("tulip", None, 50).unwrap()[0].title, "Tulips", "prefix search");
    assert_eq!(m.search("", Some(p.id), 50).unwrap().len(), 3);
    assert!(m.search("cactus", None, 50).unwrap().is_empty());
    let served = get(&m.file_url(p.id, &hits[0].local_path, false).unwrap());
    assert!(served.contains("six hours"), "{served}");

    // Nothing is due straight after a copy.
    assert!(m.run_due_updates().unwrap().is_empty());

    // The site changes, and a day passes: the scheduled update runs.
    site.lock().unwrap().insert("/roses.html".into(), page("Roses", "<p>Roses need eight hours of sun and deep watering twice a week.</p>"));
    let db = rusqlite::Connection::open(home.join("sitestow.db")).unwrap();
    db.execute("UPDATE projects SET last_run_at = last_run_at - 90000 WHERE id = ?1", [p.id]).unwrap();
    assert_eq!(m.run_due_updates().unwrap(), vec![p.id]);
    wait(m, p.id);
    let p = m.project(p.id).unwrap();
    assert_eq!(p.state, ProjectState::Complete, "{}", p.message);
    assert!(p.message.contains("0 new, 1 changed"), "{}", p.message);

    // What changed: the Changes tab and its dialogs.
    let d = m.details(p.id).unwrap();
    let c = d.changes.expect("change report");
    assert_eq!(c.changed, 1);
    assert!(c.when.is_some());
    let roses = format!("http://127.0.0.1:{port}/roses.html");
    assert_eq!(c.changed_files.len(), 1);
    assert_eq!(c.changed_files[0].url, roses);
    assert!(c.changed_files[0].is_page && c.changed_files[0].has_old_version);
    let diff = m.page_diff(p.id, &roses).unwrap();
    assert_eq!(diff.title, "Roses");
    assert_eq!((diff.added_words, diff.removed_words), (1, 1), "{:?}", diff.pieces);
    assert!(diff.pieces.iter().any(|x| x.kind == 1 && x.text.contains("eight")));
    assert!(diff.pieces.iter().any(|x| x.kind == 2 && x.text.contains("six")));

    // Before and now, served from this computer.
    let local = m.local_of_url(p.id, &roses).unwrap();
    assert!(get(&m.file_url(p.id, &local, true).unwrap()).contains("six hours"));
    assert!(get(&m.file_url(p.id, &local, false).unwrap()).contains("eight hours"));
    // A file that didn't change opens the current copy from the old address too.
    let tulips = m.local_of_url(p.id, &format!("http://127.0.0.1:{port}/tulips.html")).unwrap();
    assert!(get(&m.file_url(p.id, &tulips, true).unwrap()).contains("pointy end"));

    // The index follows the update.
    assert!(m.search("eight", None, 50).unwrap().len() == 1);
    assert!(m.search("six", None, 50).unwrap().is_empty());

    // Web-archive export.
    let warc = home.join("garden.warc.gz");
    assert_eq!(m.export_warc(p.id, &warc).unwrap(), 3);
    assert!(std::fs::metadata(&warc).unwrap().len() > 300);

    m.delete(p.id, true).unwrap();
    drop(db);
    let _ = std::fs::remove_dir_all(&home);
}
