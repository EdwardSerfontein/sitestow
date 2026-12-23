//! Reading the words of saved pages: for searching copies and for showing what changed on
//! a page between two updates.

use std::sync::OnceLock;

use encoding_rs::Encoding;
use regex::Regex;

/// Most text kept per page (characters).
const MAX_TEXT: usize = 400_000;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

/// Decode a few common entities and numeric references.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    static ENT: OnceLock<Regex> = OnceLock::new();
    re(&ENT, r"&(#[0-9]{1,7}|#[xX][0-9a-fA-F]{1,6}|[a-zA-Z]{2,8});")
        .replace_all(s, |c: &regex::Captures| {
            let e = &c[1];
            let ch = if let Some(hex) = e.strip_prefix("#x").or_else(|| e.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = e.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                match e {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    "mdash" => Some('—'),
                    "ndash" => Some('–'),
                    "hellip" => Some('…'),
                    "rsquo" => Some('’'),
                    "lsquo" => Some('‘'),
                    "rdquo" => Some('”'),
                    "ldquo" => Some('“'),
                    "copy" => Some('©'),
                    "reg" => Some('®'),
                    "euro" => Some('€'),
                    "pound" => Some('£'),
                    _ => None,
                }
            };
            ch.map(|c| c.to_string()).unwrap_or_else(|| c[0].to_string())
        })
        .into_owned()
}

/// (title, readable text) of an HTML page.
pub fn page_text(body: &[u8], encoding: &'static Encoding) -> (String, String) {
    let (html, _, _) = encoding.decode(body);
    static TITLE: OnceLock<Regex> = OnceLock::new();
    static TAG: OnceLock<Regex> = OnceLock::new();
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    static SPACE: OnceLock<Regex> = OnceLock::new();
    let title = re(&TITLE, r"(?is)<title[^>]*>(.*?)</title")
        .captures(&html)
        .map(|c| decode_entities(c[1].trim()))
        .unwrap_or_default();
    let title = re(&SPACE, r"\s+").replace_all(&title, " ").trim().to_string();
    // Everything that isn't words for a reader: scripts, styles, the head, comments.
    static DROP: OnceLock<Vec<Regex>> = OnceLock::new();
    let drop = DROP.get_or_init(|| {
        [
            r"(?is)<!--.*?-->",
            r"(?is)<head\b.*?</head\s*>",
            r"(?is)<script\b.*?</script\s*>",
            r"(?is)<style\b.*?</style\s*>",
            r"(?is)<noscript\b.*?</noscript\s*>",
            r"(?is)<template\b.*?</template\s*>",
            r"(?is)<svg\b.*?</svg\s*>",
        ]
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    });
    let mut text = html.into_owned();
    for r in drop {
        text = r.replace_all(&text, " ").into_owned();
    }
    // Line breaks where blocks end, so words from neighbouring blocks don't run together.
    text = re(&BLOCK, r"(?i)</?(p|div|br|li|h[1-6]|tr|td|th|section|article|header|footer|nav|ul|ol|table|blockquote|pre)\b[^>]*>")
        .replace_all(&text, "\n")
        .into_owned();
    text = re(&TAG, r"(?s)<[^>]*>").replace_all(&text, " ").into_owned();
    let text = decode_entities(&text);
    let mut out = String::with_capacity(text.len().min(MAX_TEXT));
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
        if out.len() > MAX_TEXT {
            break;
        }
    }
    if out.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    (title, out)
}

/// A search typed by a person → an FTS5 query: every word must appear, each as a prefix.
pub fn fts_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '(' | ')' | '*' | ':' | '^' | '+' | '-' | ',' | ';'))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"*", w.replace('"', "")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// One piece of a comparison: 0 = the same, 1 = added, 2 = removed.
pub struct Piece {
    pub kind: i32,
    pub text: String,
}

/// Word-by-word differences between two texts, merged into runs.
pub fn diff_words(old: &str, new: &str) -> Vec<Piece> {
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_secs(3))
        .diff_words(old, new);
    let mut out: Vec<Piece> = Vec::new();
    for change in diff.iter_all_changes() {
        let kind = match change.tag() {
            similar::ChangeTag::Equal => 0,
            similar::ChangeTag::Insert => 1,
            similar::ChangeTag::Delete => 2,
        };
        let value = change.value();
        match out.last_mut() {
            Some(last) if last.kind == kind => last.text.push_str(value),
            _ => out.push(Piece { kind, text: value.to_string() }),
        }
    }
    out
}

/// Shorten long unchanged stretches to their ends, so the changes stand out.
pub fn trim_unchanged(pieces: Vec<Piece>, keep: usize) -> Vec<Piece> {
    let n = pieces.len();
    pieces
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            if p.kind != 0 || p.text.chars().count() <= keep * 2 + 20 {
                return p;
            }
            let chars: Vec<char> = p.text.chars().collect();
            let head: String = chars[..keep].iter().collect();
            let tail: String = chars[chars.len() - keep..].iter().collect();
            let text = if i == 0 {
                format!("… {tail}")
            } else if i == n - 1 {
                format!("{head} …")
            } else {
                format!("{head} … {tail}")
            };
            Piece { kind: 0, text }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_page_words() {
        let html = br#"<html><head><title> Travel &amp; Tours </title><style>p{}</style></head>
            <body><script>var x = "<p>no</p>";</script><h1>Hello</h1><p>Caf&eacute; &#233; &#x41; world</p>
            <!-- hidden --><div>Next<br>line</div></body></html>"#;
        let (title, text) = page_text(html, encoding_rs::UTF_8);
        assert_eq!(title, "Travel & Tours");
        assert!(text.contains("Hello"));
        assert!(text.contains("é A world"));
        assert!(!text.contains("no") && !text.contains("hidden") && !text.contains("p{}"));
        assert!(text.contains("Next\nline"));
    }

    #[test]
    fn queries_and_diffs() {
        assert_eq!(fts_query("cheap \"flights\" -x").as_deref(), Some("\"cheap\"* \"flights\"* \"x\"*"));
        assert!(fts_query("  ").is_none());
        let d = diff_words("The price is 10 dollars", "The price is 12 dollars");
        let added: Vec<&str> = d.iter().filter(|p| p.kind == 1).map(|p| p.text.as_str()).collect();
        let removed: Vec<&str> = d.iter().filter(|p| p.kind == 2).map(|p| p.text.as_str()).collect();
        assert_eq!(added, vec!["12"]);
        assert_eq!(removed, vec!["10"]);
    }
}
