//! Export a copy as a WARC file (`.warc.gz`), the standard format of web archives. It opens
//! in ReplayWeb.page and the tools libraries and the Internet Archive use.

use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use flate2::write::GzEncoder;
use flate2::Compression;

use super::store::Store;
use super::util::now_secs;

/// `2026-12-23T08:12:00Z` from seconds since 1970.
pub fn iso_date(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn record_id() -> String {
    let a = std::collections::hash_map::RandomState::new().build_hasher().finish();
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(a ^ now_secs() as u64);
    let b = h.finish();
    let x = format!("{a:016x}{b:016x}");
    format!("<urn:uuid:{}-{}-4{}-a{}-{}>", &x[0..8], &x[8..12], &x[13..16], &x[17..20], &x[20..32])
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        _ => "OK",
    }
}

fn write_record(out: &mut impl Write, kind: &str, headers: &[(&str, String)], block: &[u8]) -> Result<()> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    write!(gz, "WARC/1.1\r\nWARC-Type: {kind}\r\nWARC-Record-ID: {}\r\n", record_id())?;
    for (k, v) in headers {
        write!(gz, "{k}: {v}\r\n")?;
    }
    write!(gz, "Content-Length: {}\r\n\r\n", block.len())?;
    gz.write_all(block)?;
    gz.write_all(b"\r\n\r\n")?;
    out.write_all(&gz.finish()?)?;
    Ok(())
}

/// Write every saved page and file (and redirect) of a copy to `dest`. Returns the number
/// of records.
pub fn export_warc(folder: &Path, name: &str, dest: &Path) -> Result<u64> {
    let store = Store::open(folder)?;
    let file = std::fs::File::create(dest)?;
    let mut out = std::io::BufWriter::new(file);
    let date = iso_date(now_secs());
    let info = format!(
        "software: Sitestow/{}\r\nformat: WARC File Format 1.1\r\ntitle: {}\r\n",
        env!("CARGO_PKG_VERSION"),
        name.replace(['\r', '\n'], " ")
    );
    write_record(
        &mut out,
        "warcinfo",
        &[
            ("WARC-Date", date.clone()),
            ("WARC-Filename", dest.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()),
            ("Content-Type", "application/warc-fields".into()),
        ],
        info.as_bytes(),
    )?;
    let mut count = 0u64;
    for row in store.archive_rows()? {
        let (status, body, location) = match &row.redirect {
            Some(target) => (row.status.unwrap_or(301), Vec::new(), Some(target.clone())),
            None => {
                let body = match store.raw_bytes(row.id) {
                    Some(b) => b,
                    None => match row.local.as_ref().map(|l| folder.join(l)) {
                        Some(p) => match std::fs::read(&p) {
                            Ok(b) => b,
                            Err(_) => continue,
                        },
                        None => continue,
                    },
                };
                (row.status.unwrap_or(200), body, None)
            }
        };
        let mut http = format!("HTTP/1.1 {status} {}\r\n", reason(status));
        if let Some(loc) = &location {
            http.push_str(&format!("Location: {loc}\r\n"));
        } else {
            let mime = row.mime.clone().unwrap_or_else(|| "application/octet-stream".into());
            http.push_str(&format!("Content-Type: {mime}\r\n"));
        }
        http.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        let mut block = http.into_bytes();
        block.extend_from_slice(&body);
        write_record(
            &mut out,
            "response",
            &[
                ("WARC-Target-URI", row.url.clone()),
                ("WARC-Date", date.clone()),
                ("Content-Type", "application/http;msgtype=response".into()),
            ],
            &block,
        )?;
        count += 1;
    }
    out.flush()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(iso_date(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_date(1_798_006_313), "2026-12-23T06:11:53Z");
        assert_eq!(iso_date(951_782_400), "2000-02-29T00:00:00Z");
    }
}
