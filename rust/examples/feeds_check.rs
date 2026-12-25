//! Follow feeds in a throwaway reading list and report what was saved:
//! `SITESTOW_HOME=<scratch> cargo run --release --example feeds_check -- <site or feed>...`

use std::time::{Duration, Instant};

use rust_lib_sitestow::api::types::*;
use rust_lib_sitestow::engine::{manager, reading, registry};

fn main() {
    let home = registry::data_dir();
    let m = manager::get().unwrap();
    let mut s = m.settings();
    s.base_folder = home.join("copies").to_string_lossy().into_owned();
    m.save_settings(&s).unwrap();
    let r = reading::get().unwrap();
    for url in std::env::args().skip(1) {
        let t = Instant::now();
        match r.follow_feed(&url, 2) {
            Ok(f) => println!("followed {url}\n   -> {} | {} | site {} | {:?}", f.title, f.url, f.site, t.elapsed()),
            Err(e) => println!("follow {url}: ERROR {e:#}"),
        }
    }
    let started = Instant::now();
    while r.counts().unwrap().saving > 0 && started.elapsed() < Duration::from_secs(300) {
        std::thread::sleep(Duration::from_millis(500));
    }
    for a in r.list(ReadingView::All, None, "", ArticleSort::Newest).unwrap() {
        println!("  {:?} | {:?} | {} words | {} | {}", a.state, a.tags, a.words, a.title, a.url);
    }
    // Forget one seen item, so the next check finds it as new.
    let feeds = r.feeds().unwrap();
    println!("check (nothing new expected): {:?}", r.check_feeds(None));
    for f in &feeds {
        println!("  {} saved {} error {:?}", f.title, f.saved, f.last_error);
    }
    std::fs::write(home.join("feeds.opml"), reading::feeds::write_opml(&feeds)).unwrap();
    println!("opml back: {:?}", reading::feeds::parse_opml(&std::fs::read_to_string(home.join("feeds.opml")).unwrap()).map(|l| l.len()));
}
