//! Save articles to a throwaway reading list and report what was found:
//! `SITESTOW_HOME=<scratch> cargo run --release --example read_check -- <url>...`
//! (also writes `<scratch>/book.epub` and `<scratch>/highlights.md`).

use std::time::{Duration, Instant};

use rust_lib_sitestow::api::types::*;
use rust_lib_sitestow::engine::{manager, reader, reading, registry};

fn main() {
    let home = registry::data_dir();
    let m = manager::get().unwrap();
    let mut s = m.settings();
    s.base_folder = home.join("copies").to_string_lossy().into_owned();
    m.save_settings(&s).unwrap();
    let r = reading::get().unwrap();
    let mut ids = Vec::new();
    for url in std::env::args().skip(1) {
        let (a, new) = r.add(&url, &["test".to_string()]).unwrap();
        println!("added {} (new: {new})", a.url);
        ids.push(a.id);
    }
    let started = Instant::now();
    loop {
        let done = ids.iter().all(|id| r.article(*id).map(|a| a.state != ArticleState::Saving).unwrap_or(true));
        if done || started.elapsed() > Duration::from_secs(240) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    println!("took {:.1}s", started.elapsed().as_secs_f64());
    for id in &ids {
        let a = r.article(*id).unwrap();
        println!("\n#{} {:?} {}\n  title: {}\n  site: {} | by: {:?} | words: {} | {} min | cover: {:?}\n  note: {}",
            a.id, a.state, a.url, a.title, a.site, a.byline, a.words, a.minutes, a.cover_path.is_some(), a.message);
        if let Ok(c) = r.content(*id) {
            let imgs = c.blocks.iter().filter(|b| b.kind == BlockKind::Image).count();
            let local = c.blocks.iter().filter(|b| b.image.as_deref().is_some_and(|i| !i.starts_with("http"))).count();
            println!("  blocks: {} | images: {imgs} (saved {local})", c.blocks.len());
            for b in c.blocks.iter().take(6) {
                println!("   [{:?}{}] {}", b.kind, if b.marker.is_empty() { String::new() } else { format!(" {}", b.marker) }, reader::cut(&reader::block_text(b), 90));
            }
            if let Some(b) = c.blocks.iter().position(|b| b.kind == BlockKind::Paragraph) {
                let text = reader::block_text(&c.blocks[b]);
                let end = text.char_indices().nth(40).map(|x| x.0).unwrap_or(text.len());
                r.add_highlight(*id, b as u32, 0, b as u32, text[..end].chars().count() as u32, &text[..end], 0, "a note").unwrap();
            }
        }
    }
    let hits = r.list(ReadingView::All, None, "the", ArticleSort::Newest).unwrap();
    println!("\nsearch 'the': {} hits; first snippet: {}", hits.len(), hits.first().map(|h| h.snippet.clone()).unwrap_or_default());
    let counts = r.counts().unwrap();
    println!("counts: unread {} all {} highlights {} tags {:?}", counts.unread, counts.all, counts.highlights, counts.tags.iter().map(|t| (&t.tag, t.count)).collect::<Vec<_>>());
    let n = r.export_epub(&ids, &home.join("book.epub"), "Test book");
    println!("epub: {n:?}");
    std::fs::write(home.join("highlights.md"), r.highlights_markdown(None).unwrap()).unwrap();
}
