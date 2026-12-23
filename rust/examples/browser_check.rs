//! Start the headless browser, render a page, close it, and report what's left running.
use std::sync::atomic::AtomicBool;

use rust_lib_sitestow::engine::browser::Browser;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("signin") {
        // A visible window, as when signing in; read its cookies after a few seconds.
        let url = std::env::args().nth(2).unwrap();
        let s = rust_lib_sitestow::engine::browser::SignIn::start(0, &url).expect("start");
        std::thread::sleep(std::time::Duration::from_secs(8));
        let cookies = s.finish();
        let hosts = vec![url::Url::parse(&url).unwrap().host_str().unwrap().to_string()];
        let mine: Vec<_> = cookies.iter().filter(|c| c.belongs_to(&hosts)).collect();
        println!("sign-in window: {} cookies, {} for the site: {:?}", cookies.len(), mine.len(), mine.iter().map(|c| &c.name).collect::<Vec<_>>());
        return;
    }
    let url = std::env::args().nth(1).unwrap_or_else(|| "https://quotes.toscrape.com/js/".into());
    let t = std::time::Instant::now();
    let b = Browser::launch(true, None).expect("launch");
    println!("launched in {:?}, child pid {}", t.elapsed(), b.pid());
    let html = b.render(&url, None, &AtomicBool::new(false)).expect("render");
    println!("rendered {} bytes in {:?}; quotes: {}", html.len(), t.elapsed(), html.matches("class=\"quote\"").count());
    println!("cookies: {:?}", b.cookies().map(|c| c.len()));
    b.close();
    println!("closed; running: {}", b.is_running());
    drop(b);
    println!("dropped after {:?}", t.elapsed());
}
