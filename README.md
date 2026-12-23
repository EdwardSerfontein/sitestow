# Sitestow

Copy websites to your computer and read them offline. Sitestow saves a site's pages, images,
styles, scripts and fonts, links them together so the copy browses like the original, and can
update the copy later by fetching only what changed.

It is a Windows desktop app with a Flutter interface and a Rust engine. It needs no other
programs; browser mode and sign-in use the Microsoft Edge that comes with Windows (or Google
Chrome).

## New in 1.1

- **Browser mode, for modern sites.** Many sites build their pages with JavaScript, and
  classic copiers (HTTrack, WebCopy, SiteSucker) save an empty shell. Sitestow can open each
  page in a headless Edge or Chrome, scroll it so lazy images load, and save the page as you'd
  see it, without its scripts. When a copy looks script-built, Sitestow says so and offers
  browser mode in one click.
- **Sign in once, copy what you see signed in.** "Sign in to the site…" opens a separate
  browser window (a fresh profile, so your own browser isn't touched). Sign in there, click
  Done, and the copy uses that sign-in when copying and updating. "Forget the sign-in" removes
  it. If pages refuse access (401/403), the Problems tab suggests signing in.
- **Search inside your copies.** Search every saved page of every copy from the sidebar, with
  the matching words highlighted, or browse and search one copy's pages in its new Pages tab.
  Click a result to open that page from the copy.
- **See exactly what changed.** An update keeps the earlier version of each changed page.
  The Changes tab shows "What changed" (words added in green, removed struck through in red)
  and opens the page as it was **Before** or as it is **Now**.
- **Keep copies up to date automatically:** update every day, week or month while Sitestow is
  open. Settings can start Sitestow with Windows (minimized), so the updates happen.
- **Export as a web archive (WARC).** A standard `.warc.gz` that opens in archive tools such as
  ReplayWeb.page and can be kept by libraries and archives.
- **Copy what you just copied:** a web address you copy in another program is offered as a new
  copy when you come back to Sitestow.

## Features

- **Choose what to copy in one click:** this page, this section (a folder and everything under
  it), the whole site, or the site and its subdomains. A plain-English preview says what will be
  copied before you start.
- **Files from other servers come along.** Most sites load images, fonts and styles from CDNs.
  Sitestow saves those by default, so copies don't come out broken.
- **Limits that make sense:** how many clicks deep, how many pages, how large the copy may grow,
  the largest single file, and a time limit.
- **Polite by default.** Gentle, Normal and Fast speeds set connections and pauses per site. It
  follows `robots.txt` and the site's `Crawl-delay`, backs off when a site says it is busy
  (429/503), and identifies itself honestly. You can choose to present as a browser instead.
- **Your own rules:** `-*/forum/*` skips addresses, `+*.example-cdn.com/*` includes them, and
  the last matching rule wins. One-click chips skip videos, archives or PDFs.
- **Pause and continue at any time.** Everything saved stays saved and the copy is browsable
  straight away. Continuing picks up where it stopped, even after the app is closed.
- **Update:** re-checks every copied address with conditional requests (ETag/Last-Modified),
  fetches only what changed, and reports what's new, changed and gone. Removed pages keep their
  earlier copy.
- **You see what happened and why.** A live view shows what is being fetched and saved. The
  Problems tab lists what failed (with the page that linked to it, plus a Try again button). The
  Skipped tab groups what the settings left out by reason: another website, outside the section,
  robots.txt, too deep, over a limit, or one of your rules.
- **Copies that work offline:**
  - Links are rewritten to relative paths after the copy finishes, so every link points at the
    right file whatever its type.
  - Handled: `srcset`, CSS `url()` and `@import`, inline styles, `<base>`, meta refresh and
    redirects.
  - Integrity hashes and content-security policies that would block the saved files are
    removed.
  - Pages declare their character set.
- **Open copy** serves the copy from this computer (127.0.0.1 only), so modern sites that break
  under `file://` work as they did online. Opening `index.html` in the folder works too.
- **Windows-safe file names:** reserved names, illegal characters and very long paths are all
  handled. Query strings get short hashes, and names that clash are numbered.
- **Sitemap support:** optionally start from every page the site lists in its sitemap.
- **Export as zip**, desktop notifications, and taskbar progress.

## Where things are kept

- **Copies:** `Documents\Sitestow\<name>` by default; change it in Settings or per copy. Each
  copy holds:
  - one folder per website (`example.com\…`);
  - an `index.html` that opens the start page;
  - a hidden `.sitestow` folder with the copy's state: what was fetched, the original pages, and
    what's still waiting. Keep that folder for Continue and Update to work.
- **Project list and settings:** `%LOCALAPPDATA%\Sitestow`. Set `SITESTOW_HOME` to keep them
  elsewhere (portable use, tests).

## Build

Requirements: Flutter 3.50+, Rust (stable), and the Visual Studio C++ workload.

```powershell
flutter_rust_bridge_codegen generate   # after changing rust/src/api
flutter build windows --release
powershell -ExecutionPolicy Bypass -File scripts\install-windows.ps1
```

The engine has unit tests and end-to-end tests. The end-to-end tests serve a small website on
127.0.0.1, then copy, update, search, compare and export it. An integration test drives the real
app through the 1.1 features.

```powershell
cd rust
cargo test
cargo run --release --example copy -- https://example.com C:\temp\copy site 2
# browser mode:
cargo run --release --example copy -- https://quotes.toscrape.com/js/ C:\temp\js section 1 0 continue browser
cd ..
$env:SITESTOW_HOME = "$env:TEMP\sitestow-it"; flutter test integration_test -d windows
```

## Please copy responsibly

Copy sites you are allowed to copy, keep the speed gentle on small sites, and leave
`robots.txt` on unless the site is yours. Only sign in to sites with your own account, and respect their
terms. The sign-in is stored with the copy (`.sitestow\signin.json`), so treat a copy that
holds one like a password.

## Roadmap

- WACZ (zipped web archive) export.
- Import cookies from a `cookies.txt` file.
- A "watch this page" mode that notifies you when a page changes.

## License

GPL-3.0. Sitestow's design was informed by studying the free software WinHTTrack (also GPL);
Sitestow's code is its own.
