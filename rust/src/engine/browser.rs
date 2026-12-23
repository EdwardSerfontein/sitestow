//! A real browser (Microsoft Edge, or Google Chrome) driven over the DevTools protocol.
//!
//! Two jobs need one:
//! - Browser mode: sites that build their pages with JavaScript show almost nothing to a
//!   plain download. The browser runs the page, scrolls it so lazy images load, and hands
//!   back the finished page.
//! - Signing in: the user signs in to a site in a visible browser window; Sitestow reads the
//!   resulting cookies and uses them for that copy.
//!
//! Every browser started here gets its own throwaway profile, so it never touches the
//! user's own browser data and two of them never clash.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

/// A browser installed on this computer: (program, name to show).
pub fn find() -> Option<(PathBuf, &'static str)> {
    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let base = PathBuf::from(base);
            candidates.push((base.join(r"Microsoft\Edge\Application\msedge.exe"), "Microsoft Edge"));
            candidates.push((base.join(r"Google\Chrome\Application\chrome.exe"), "Google Chrome"));
        }
    }
    // Edge first: it comes with Windows.
    candidates.sort_by_key(|(_, n)| if *n == "Microsoft Edge" { 0 } else { 1 });
    candidates.into_iter().find(|(p, _)| p.is_file())
}

pub fn name() -> Option<&'static str> {
    find().map(|(_, n)| n)
}

/// A cookie as Sitestow keeps it (the subset of fields the DevTools protocol accepts back).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default = "slash")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    /// Seconds since 1970; None for a session cookie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
}

fn slash() -> String {
    "/".into()
}

impl Cookie {
    fn from_devtools(v: &Value) -> Option<Cookie> {
        let session = v.get("session").and_then(|s| s.as_bool()).unwrap_or(false);
        let expires = v.get("expires").and_then(|e| e.as_f64()).filter(|e| !session && *e > 0.0);
        Some(Cookie {
            name: v.get("name")?.as_str()?.to_string(),
            value: v.get("value")?.as_str()?.to_string(),
            domain: v.get("domain")?.as_str()?.to_string(),
            path: v.get("path").and_then(|p| p.as_str()).unwrap_or("/").to_string(),
            secure: v.get("secure").and_then(|s| s.as_bool()).unwrap_or(false),
            http_only: v.get("httpOnly").and_then(|s| s.as_bool()).unwrap_or(false),
            same_site: v.get("sameSite").and_then(|s| s.as_str()).map(|s| s.to_string()),
            expires,
        })
    }

    /// Does this cookie belong to one of these sites (same registrable-ish domain)?
    pub fn belongs_to(&self, hosts: &[String]) -> bool {
        let d = self.domain.trim_start_matches('.').to_ascii_lowercase();
        hosts.iter().any(|h| {
            let h = h.to_ascii_lowercase();
            h == d || h.ends_with(&format!(".{d}")) || d.ends_with(&format!(".{h}")) || base_domain(&h) == base_domain(&d)
        })
    }

    /// `name=value; Domain=…; Path=…` for an HTTP cookie jar, with the address it applies to.
    pub fn for_jar(&self) -> (String, String) {
        let host = self.domain.trim_start_matches('.');
        let url = format!("{}://{host}{}", if self.secure { "https" } else { "http" }, self.path);
        let mut s = format!("{}={}; Path={}", self.name, self.value, self.path);
        if self.domain.starts_with('.') {
            s.push_str(&format!("; Domain={host}"));
        }
        if self.secure {
            s.push_str("; Secure");
        }
        (s, url)
    }
}

/// `blog.example.co.uk` → `example.co.uk`, `www.example.com` → `example.com` (good enough
/// for matching sign-in cookies to a site).
fn base_domain(host: &str) -> String {
    let parts: Vec<&str> = host.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 {
        return parts.join(".");
    }
    let second = parts[parts.len() - 2];
    let take = if second.len() <= 3 && parts[parts.len() - 1].len() == 2 { 3 } else { 2 };
    parts[parts.len().saturating_sub(take)..].join(".")
}

pub struct Browser {
    child: Mutex<Child>,
    port: u16,
    profile: PathBuf,
    main_pid: u32,
}

/// A small HTTP/1.1 request to the browser's DevTools endpoint. The browser keeps the
/// connection open, so read exactly the announced length instead of waiting for the end.
fn devtools_http(port: u16, method: &str, path: &str) -> Result<Value> {
    let mut s = TcpStream::connect(("127.0.0.1", port))?;
    s.set_read_timeout(Some(Duration::from_secs(15)))?;
    write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
            if let Some(len) = len {
                if buf.len() >= end + 4 + len {
                    let body = &buf[end + 4..end + 4 + len];
                    return Ok(serde_json::from_slice(body).unwrap_or(Value::Null));
                }
            }
        }
        if Instant::now() > deadline {
            bail!("the browser didn't answer");
        }
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
            Err(e) => return Err(e.into()),
        }
    }
    // Closed without a length: everything after the headers is the body.
    let text = String::from_utf8_lossy(&buf);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    Ok(serde_json::from_str(body.trim()).unwrap_or(Value::Null))
}

/// The process listening on a local port, from `netstat`.
fn listening_pid(port: u16) -> Option<u32> {
    let out = super::util::hidden_command("netstat").args(["-ano", "-p", "TCP"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let local = format!("127.0.0.1:{port}");
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() >= 5 && f[1] == local && f[3] == "LISTENING").then(|| f[4].parse().ok()).flatten()
    })
}

fn process_alive(pid: u32) -> bool {
    super::util::hidden_command("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
        .unwrap_or(false)
}

struct Cdp {
    ws: WebSocket<TcpStream>,
    next: u64,
    events: Vec<Value>,
}

impl Cdp {
    fn connect(ws_url: &str) -> Result<Cdp> {
        let rest = ws_url.strip_prefix("ws://").ok_or_else(|| anyhow!("unexpected DevTools address"))?;
        let addr = rest.split('/').next().unwrap_or("");
        let stream = TcpStream::connect(addr)?;
        // A busy browser can take a while to answer the handshake; reads after it time out
        // quickly so waiting for events can also watch the stop flag.
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(512 << 20))
            .max_frame_size(Some(512 << 20));
        let (ws, _) = tungstenite::client::client_with_config(ws_url, stream, Some(config))
            .map_err(|e| anyhow!("couldn't talk to the browser: {e}"))?;
        ws.get_ref().set_read_timeout(Some(Duration::from_millis(250)))?;
        Ok(Cdp { ws, next: 1, events: Vec::new() })
    }

    /// Read one message, or None after the read timeout.
    fn read(&mut self) -> Result<Option<Value>> {
        match self.ws.read() {
            Ok(Message::Text(t)) => Ok(serde_json::from_str(t.as_str()).ok()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                Ok(None)
            }
            Err(e) => Err(anyhow!("the browser connection closed: {e}")),
        }
    }

    fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next;
        self.next += 1;
        let msg = json!({ "id": id, "method": method, "params": params });
        self.ws.send(Message::text(msg.to_string()))?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(v) = self.read()? {
                if v.get("id").and_then(|i| i.as_u64()) == Some(id) {
                    if let Some(err) = v.get("error") {
                        bail!("{}", err.get("message").and_then(|m| m.as_str()).unwrap_or("browser error"));
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
                if v.get("method").is_some() {
                    self.events.push(v);
                    if self.events.len() > 200 {
                        self.events.drain(..100);
                    }
                }
            }
        }
        bail!("the browser didn't answer in time ({method})")
    }

    /// Wait for an event; true if it came.
    fn wait_event(&mut self, name: &str, timeout: Duration, stop: &AtomicBool) -> Result<bool> {
        if let Some(i) = self.events.iter().position(|e| e.get("method").and_then(|m| m.as_str()) == Some(name)) {
            self.events.remove(i);
            return Ok(true);
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
            if let Some(v) = self.read()? {
                if v.get("method").and_then(|m| m.as_str()) == Some(name) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn eval(&mut self, expression: &str, timeout: Duration) -> Result<Value> {
        let r = self.call(
            "Runtime.evaluate",
            json!({ "expression": expression, "awaitPromise": true, "returnByValue": true }),
            timeout,
        )?;
        if let Some(ex) = r.get("exceptionDetails") {
            bail!("the page's script failed: {}", ex.get("text").and_then(|t| t.as_str()).unwrap_or("error"));
        }
        Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }
}

/// Scroll down the page in steps so lazy-loaded pictures and sections appear, then back up.
const SCROLL: &str = r#"(async () => {
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  let y = 0;
  for (let i = 0; i < 30; i++) {
    const h = Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0);
    if (y >= h) break;
    y += Math.max(innerHeight, 400);
    window.scrollTo(0, y);
    await sleep(120);
  }
  window.scrollTo(0, 0);
  await sleep(500);
  return true;
})()"#;

/// The finished page as HTML. The saved page is UTF-8, so say so in the page itself.
const SNAPSHOT: &str = r#"(() => {
  document.querySelectorAll('meta[charset]').forEach(m => m.setAttribute('charset', 'utf-8'));
  document.querySelectorAll('meta[http-equiv]').forEach(m => {
    if ((m.getAttribute('http-equiv') || '').toLowerCase() === 'content-type') m.remove();
  });
  if (!document.querySelector('meta[charset]') && document.head) {
    const m = document.createElement('meta');
    m.setAttribute('charset', 'utf-8');
    document.head.prepend(m);
  }
  // Form fields keep what scripts typed into them.
  document.querySelectorAll('input').forEach(i => { if (i.value) i.setAttribute('value', i.value); });
  const dt = document.doctype ? new XMLSerializer().serializeToString(document.doctype) : '<!DOCTYPE html>';
  return dt + '\n' + document.documentElement.outerHTML;
})()"#;

impl Browser {
    /// Start a browser. Headless for copying; visible (at `open_url`) for signing in.
    pub fn launch(headless: bool, open_url: Option<&str>) -> Result<Browser> {
        let (exe, _) = find().ok_or_else(|| anyhow!("Browser mode needs Microsoft Edge or Google Chrome on this computer"))?;
        static N: AtomicU64 = AtomicU64::new(0);
        let profile = super::registry::data_dir()
            .join("browser")
            .join(format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile)?;
        let mut cmd = super::util::hidden_command(&exe.to_string_lossy());
        cmd.arg("--remote-debugging-port=0")
            .arg("--remote-allow-origins=*")
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-sync",
                "--disable-features=msEdgeSidebarV2,msHubApps,msEdgeShopping,EdgeCollections,Translate",
                "--disable-background-networking",
                "--mute-audio",
            ]);
        if headless {
            cmd.args(["--headless=new", "--disable-gpu", "--hide-scrollbars", "--window-size=1366,900", "about:blank"]);
        } else {
            cmd.arg("--new-window").arg(open_url.unwrap_or("about:blank"));
        }
        let child = cmd.spawn().context("couldn't start the browser")?;
        // The browser writes the port it picked into the profile.
        let port_file = profile.join("DevToolsActivePort");
        let deadline = Instant::now() + Duration::from_secs(20);
        let port = loop {
            if let Some(p) = std::fs::read_to_string(&port_file)
                .ok()
                .and_then(|t| t.lines().next().and_then(|l| l.trim().parse::<u16>().ok()))
            {
                break p;
            }
            if Instant::now() > deadline {
                let mut c = child;
                let _ = c.kill();
                bail!("The browser didn't start");
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        // The program started may hand over to another process and exit: the browser is
        // whichever process answers on the port.
        let main_pid = listening_pid(port).unwrap_or_else(|| child.id());
        Ok(Browser { child: Mutex::new(child), port, profile, main_pid })
    }

    pub fn pid(&self) -> u32 {
        self.main_pid
    }

    pub fn is_running(&self) -> bool {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok()
    }

    fn browser_socket(&self) -> Result<Cdp> {
        let v = devtools_http(self.port, "GET", "/json/version")?;
        let ws = v.get("webSocketDebuggerUrl").and_then(|w| w.as_str()).ok_or_else(|| anyhow!("the browser isn't answering"))?;
        Cdp::connect(ws)
    }

    /// Every cookie the browser holds.
    pub fn cookies(&self) -> Result<Vec<Cookie>> {
        let mut cdp = self.browser_socket()?;
        let r = cdp.call("Storage.getCookies", json!({}), Duration::from_secs(10))?;
        Ok(r.get("cookies")
            .and_then(|c| c.as_array())
            .map(|a| a.iter().filter_map(Cookie::from_devtools).collect())
            .unwrap_or_default())
    }

    pub fn set_cookies(&self, cookies: &[Cookie]) -> Result<()> {
        if cookies.is_empty() {
            return Ok(());
        }
        let mut cdp = self.browser_socket()?;
        cdp.call("Storage.setCookies", json!({ "cookies": cookies }), Duration::from_secs(10))?;
        Ok(())
    }

    /// Load a page, let its scripts run, scroll it, and return the finished HTML.
    pub fn render(&self, url: &str, user_agent: Option<&str>, stop: &AtomicBool) -> Result<String> {
        let target = devtools_http(self.port, "PUT", "/json/new?about:blank")?;
        let id = target.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let ws = target
            .get("webSocketDebuggerUrl")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("the browser couldn't open a tab"))?
            .to_string();
        let result = (|| -> Result<String> {
            let mut cdp = Cdp::connect(&ws)?;
            let t = Duration::from_secs(15);
            if let Some(ua) = user_agent {
                cdp.call("Network.setUserAgentOverride", json!({ "userAgent": ua }), t)?;
            }
            cdp.call("Page.enable", json!({}), t)?;
            let nav = cdp.call("Page.navigate", json!({ "url": url }), Duration::from_secs(40))?;
            if let Some(err) = nav.get("errorText").and_then(|e| e.as_str()).filter(|e| !e.is_empty()) {
                bail!("the browser couldn't open the page ({err})");
            }
            // Wait for the page to load; slow pages get what they have after 30 s.
            cdp.wait_event("Page.loadEventFired", Duration::from_secs(30), stop)?;
            if stop.load(Ordering::Relaxed) {
                bail!("stopped");
            }
            let _ = cdp.eval(SCROLL, Duration::from_secs(12));
            let html = cdp.eval(SNAPSHOT, Duration::from_secs(20))?;
            html.as_str().map(|s| s.to_string()).ok_or_else(|| anyhow!("the page came back empty"))
        })();
        if !id.is_empty() {
            let _ = devtools_http(self.port, "GET", &format!("/json/close/{id}"));
        }
        result
    }

    pub fn close(&self) {
        if !self.is_running() {
            let _ = self.child.lock().unwrap().try_wait();
            return;
        }
        match self.browser_socket() {
            Ok(mut cdp) => {
                if let Err(e) = cdp.call("Browser.close", json!({}), Duration::from_secs(3)) {
                    if std::env::var_os("SITESTOW_DEBUG").is_some() {
                        eprintln!("Browser.close: {e:#}");
                    }
                }
            }
            Err(e) => {
                if std::env::var_os("SITESTOW_DEBUG").is_some() {
                    eprintln!("browser socket: {e:#}");
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && process_alive(self.main_pid) {
            std::thread::sleep(Duration::from_millis(100));
        }
        if process_alive(self.main_pid) {
            // End the browser and every helper process it started.
            let _ = super::util::hidden_command("taskkill")
                .args(["/PID", &self.main_pid.to_string(), "/T", "/F"])
                .output();
        }
        let mut child = self.child.lock().unwrap();
        if matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
        }
        let _ = child.wait();
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.close();
        // The profile is locked for a moment after the browser exits.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.profile).is_ok() || !self.profile.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

/// Remove profiles left behind by a crash.
pub fn clean_leftovers() {
    let dir = super::registry::data_dir().join("browser");
    let _ = std::fs::remove_dir_all(dir);
}

// ------------------------------------------------------------------------------ sign-in

fn cookies_file(folder: &Path) -> PathBuf {
    super::store::state_dir(folder).join("signin.json")
}

pub fn saved_cookies(folder: &Path) -> Vec<Cookie> {
    std::fs::read_to_string(cookies_file(folder))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn has_sign_in(folder: &Path) -> bool {
    cookies_file(folder).is_file()
}

pub fn save_cookies(folder: &Path, cookies: &[Cookie]) -> Result<()> {
    std::fs::create_dir_all(super::store::state_dir(folder))?;
    std::fs::write(cookies_file(folder), serde_json::to_string_pretty(cookies)?)?;
    Ok(())
}

pub fn forget_cookies(folder: &Path) {
    let _ = std::fs::remove_file(cookies_file(folder));
}

/// A sign-in in progress: the visible browser, and the cookies last seen in it (kept
/// fresh, so closing the window first still keeps the sign-in).
pub struct SignIn {
    pub project_id: i64,
    pub browser: std::sync::Arc<Browser>,
    pub latest: std::sync::Arc<Mutex<Vec<Cookie>>>,
    pub done: std::sync::Arc<AtomicBool>,
}

impl SignIn {
    pub fn start(project_id: i64, url: &str) -> Result<SignIn> {
        let browser = std::sync::Arc::new(Browser::launch(false, Some(url))?);
        let latest = std::sync::Arc::new(Mutex::new(Vec::new()));
        let done = std::sync::Arc::new(AtomicBool::new(false));
        {
            let (b, l, d) = (browser.clone(), latest.clone(), done.clone());
            std::thread::spawn(move || {
                while !d.load(Ordering::Relaxed) && b.is_running() {
                    if let Ok(c) = b.cookies() {
                        *l.lock().unwrap() = c;
                    }
                    std::thread::sleep(Duration::from_millis(1500));
                }
            });
        }
        Ok(SignIn { project_id, browser, latest, done })
    }

    /// The cookies to keep: read now if the window is still open, else the last ones seen.
    pub fn finish(self) -> Vec<Cookie> {
        self.done.store(true, Ordering::Relaxed);
        let now = if self.browser.is_running() { self.browser.cookies().ok() } else { None };
        let cookies = now.unwrap_or_else(|| self.latest.lock().unwrap().clone());
        self.browser.close();
        cookies
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_match_their_sites() {
        let c = Cookie {
            name: "sid".into(),
            value: "1".into(),
            domain: ".example.co.uk".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: None,
            expires: None,
        };
        assert!(c.belongs_to(&["www.example.co.uk".into()]));
        assert!(c.belongs_to(&["shop.example.co.uk".into()]));
        assert!(!c.belongs_to(&["other.co.uk".into()]));
        let (s, url) = c.for_jar();
        assert_eq!(url, "https://example.co.uk/");
        assert!(s.contains("Domain=example.co.uk") && s.contains("Secure"));
        assert_eq!(base_domain("a.b.example.com"), "example.com");
    }
}
