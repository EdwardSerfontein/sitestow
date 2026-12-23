//! Copy a site from the command line, for testing the engine:
//! `cargo run --release --example copy -- <url> <folder> [scope] [max-depth] [max-pages] [update|continue] [browser]`
//! scope: page | section | site | subdomains

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use rust_lib_sitestow::api::types::{CopySettings, ScopeMode, SpeedMode};
use rust_lib_sitestow::engine::crawler::{self, Job, RunMode};
use rust_lib_sitestow::engine::store::Store;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let url = args.first().expect("url").clone();
    let folder = std::path::PathBuf::from(args.get(1).expect("folder"));
    let scope = match args.get(2).map(|s| s.as_str()) {
        Some("page") => ScopeMode::Page,
        Some("section") => ScopeMode::Section,
        Some("subdomains") => ScopeMode::Subdomains,
        _ => ScopeMode::Site,
    };
    let max_depth = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
    let max_pages = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mode = if args.get(5).map(|s| s == "update").unwrap_or(false) { RunMode::Update } else { RunMode::Continue };
    let render_scripts = args.get(6).map(|s| s == "browser").unwrap_or(false);
    let settings = CopySettings { scope, max_depth, max_pages, render_scripts, speed: SpeedMode::Normal, ..Default::default() };
    let job = Job { project_id: 0, folder: folder.clone(), start_urls: vec![url], settings, stop: Arc::new(AtomicBool::new(false)) };
    let started = Instant::now();
    let last = std::cell::Cell::new(Instant::now());
    let out = crawler::run(&job, mode, &|p| {
        if last.get().elapsed().as_secs() >= 5 {
            last.set(Instant::now());
            eprintln!("{:>4}s  pages {}  files {}  waiting {}  failed {}  {} KB/s", p.elapsed_secs, p.pages, p.files, p.queued, p.failed, p.speed_bps / 1024);
        }
    })
    .expect("copy");
    let st = Store::open(&folder).unwrap();
    let c = st.counts();
    println!("{:?}: {}  ({:.1}s)", out.state, out.message, started.elapsed().as_secs_f64());
    println!("pages {}  files {}  bytes {}  failed {}  skipped {}  waiting {}", c.pages, c.files, c.bytes, c.failed, c.skipped, c.queued);
    for (reason, n, ex) in st.skip_groups(2) {
        println!("  skipped {n:>5}  {reason}  e.g. {}", ex.first().cloned().unwrap_or_default());
    }
    for (url, reason, _) in st.problems(8) {
        println!("  failed  {url}  {reason}");
    }
}
