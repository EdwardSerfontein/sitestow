//! Small helpers shared by the engine.

use std::time::{SystemTime, UNIX_EPOCH};

/// FNV-1a, 64 bit. Used for short, stable name suffixes and change detection, not security.
pub fn fnv64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub fn short_hash(data: &[u8]) -> String {
    format!("{:08x}", (fnv64(data) >> 32) as u32)
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A command that doesn't flash a console window on Windows.
pub fn hidden_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Open a file, folder or web address with the system's default program.
pub fn open_with_system(target: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // rundll32 opens URLs in the default browser without a console window or quoting issues.
        if target.starts_with("http://") || target.starts_with("https://") {
            hidden_command("rundll32")
                .args(["url.dll,FileProtocolHandler", target])
                .spawn()?;
        } else {
            std::process::Command::new("explorer").arg(target).spawn()?;
        }
    }
    #[cfg(target_os = "macos")]
    std::process::Command::new("open").arg(target).spawn()?;
    #[cfg(all(unix, not(target_os = "macos")))]
    std::process::Command::new("xdg-open").arg(target).spawn()?;
    Ok(())
}

/// Show a file or folder selected in Explorer.
pub fn reveal(path: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{path}\""))
            .spawn()?;
        Ok(())
    }
    #[cfg(not(windows))]
    open_with_system(path)
}

/// Turn a project name into a folder name Windows accepts.
pub fn folder_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_end_matches(['.', ' ']).to_string();
    if out.is_empty() {
        out = "Website".into();
    }
    if out.chars().count() > 80 {
        out = out.chars().take(80).collect::<String>().trim_end().to_string();
    }
    if crate::engine::names::is_reserved(&out) {
        out.insert(0, '_');
    }
    out
}

/// "1.4 MB" style sizes, for messages written by the engine.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} bytes")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Start (or stop starting) Sitestow when Windows starts, minimized, so scheduled updates run.
pub fn set_autostart(enabled: bool) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let status = if enabled {
            let exe = std::env::current_exe()?;
            let value = format!("\"{}\" --background", exe.display());
            hidden_command("reg").args(["add", KEY, "/v", "Sitestow", "/t", "REG_SZ", "/d", &value, "/f"]).status()?
        } else {
            let exists = hidden_command("reg").args(["query", KEY, "/v", "Sitestow"]).status()?.success();
            if !exists {
                return Ok(());
            }
            hidden_command("reg").args(["delete", KEY, "/v", "Sitestow", "/f"]).status()?
        };
        if !status.success() {
            return Err(std::io::Error::other("Windows didn't accept the change"));
        }
    }
    #[cfg(not(windows))]
    let _ = enabled;
    Ok(())
}
