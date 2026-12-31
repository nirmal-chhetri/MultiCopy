use windows::Win32::System::SystemInformation::GetLocalTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTransform {
    CleanUrl,
    SingleLine,
    TrimWhitespace,
    UpperCase,
    LowerCase,
    TitleCase,
    FormatJson,
}

impl TextTransform {
    pub fn label(self) -> &'static str {
        match self {
            TextTransform::CleanUrl => "Clean URL",
            TextTransform::SingleLine => "Single Line",
            TextTransform::TrimWhitespace => "Trim Whitespace",
            TextTransform::UpperCase => "UPPERCASE",
            TextTransform::LowerCase => "lowercase",
            TextTransform::TitleCase => "Title Case",
            TextTransform::FormatJson => "Format JSON",
        }
    }
}

const TRACKING_KEYS: &[&str] = &[
    "fbclid", "gclid", "dclid", "msclkid", "mc_cid", "mc_eid", "si", "igshid", "ref_src",
    "ref_url", "spm", "_hsenc", "_hsmi", "mkt_tok", "vero_id",
];

pub fn apply_transform(input: &str, t: TextTransform) -> Result<String, String> {
    match t {
        TextTransform::CleanUrl => clean_url(input),
        TextTransform::SingleLine => Ok(input.split_whitespace().collect::<Vec<_>>().join(" ")),
        TextTransform::TrimWhitespace => {
            let trimmed_lines: Vec<&str> = input.trim().lines().map(|l| l.trim_end()).collect();
            Ok(trimmed_lines.join("\r\n"))
        }
        TextTransform::UpperCase => Ok(input.to_uppercase()),
        TextTransform::LowerCase => Ok(input.to_lowercase()),
        TextTransform::TitleCase => Ok(to_title_case(input)),
        TextTransform::FormatJson => {
            let val: serde_json::Value = serde_json::from_str(input.trim())
                .map_err(|_| "Not valid JSON".to_string())?;
            serde_json::to_string_pretty(&val).map_err(|_| "Failed to format JSON".to_string())
        }
    }
}

fn clean_url(input: &str) -> Result<String, String> {
    let raw = input.trim();
    let lower = raw.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Not an http(s) URL".to_string());
    }

    let (before_frag, fragment) = match raw.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (raw, None),
    };
    let (base, query) = match before_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (before_frag, None),
    };

    let mut out = base.to_string();
    if let Some(q) = query {
        let kept: Vec<&str> = q
            .split('&')
            .filter(|pair| {
                if pair.is_empty() {
                    return false;
                }
                let key = pair
                    .split_once('=')
                    .map(|(k, _)| k)
                    .unwrap_or(pair)
                    .to_ascii_lowercase();
                if key.starts_with("utm_") {
                    return false;
                }
                !TRACKING_KEYS.contains(&key.as_str())
            })
            .collect();
        if !kept.is_empty() {
            out.push('?');
            out.push_str(&kept.join("&"));
        }
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    Ok(out)
}

fn to_title_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cap_next = true;
    for ch in input.chars() {
        if ch.is_alphabetic() {
            if cap_next {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
                cap_next = false;
            } else {
                for lo in ch.to_lowercase() {
                    out.push(lo);
                }
            }
        } else {
            out.push(ch);
            cap_next = ch.is_whitespace() || matches!(ch, '-' | '_' | '/' | '(' | '[' | '"' | '\'');
        }
    }
    out
}

pub fn expand_snippet_tokens(text: &str) -> String {
    if !text.contains("{{") {
        return text.to_string();
    }
    let st = unsafe { GetLocalTime() };
    expand_snippet_tokens_with(text, st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute)
}

pub fn expand_snippet_tokens_with(
    text: &str,
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
) -> String {
    if !text.contains("{{") {
        return text.to_string();
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    let time = format!("{hour:02}:{minute:02}");
    let datetime = format!("{date} {time}");
    text.replace("{{datetime}}", &datetime)
        .replace("{{date}}", &date)
        .replace("{{time}}", &time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_url_strips_tracking_and_preserves_params_and_fragment() {
        let u = "https://example.com/watch?v=abc123&utm_source=twitter&utm_medium=social&si=xyz&fbclid=999&t=42#comments";
        let cleaned = apply_transform(u, TextTransform::CleanUrl).unwrap();
        assert_eq!(cleaned, "https://example.com/watch?v=abc123&t=42#comments");

        let only_track = "https://site.io/post?utm_campaign=launch&gclid=123";
        assert_eq!(
            apply_transform(only_track, TextTransform::CleanUrl).unwrap(),
            "https://site.io/post"
        );
        assert!(apply_transform("hello world", TextTransform::CleanUrl).is_err());
    }

    #[test]
    fn text_transforms_all_variants() {
        assert_eq!(
            apply_transform("  hello\r\n   world\t!  ", TextTransform::SingleLine).unwrap(),
            "hello world !"
        );
        assert_eq!(
            apply_transform("  line one   \nline two\t  ", TextTransform::TrimWhitespace).unwrap(),
            "line one\r\nline two"
        );
        assert_eq!(
            apply_transform("Hello World", TextTransform::UpperCase).unwrap(),
            "HELLO WORLD"
        );
        assert_eq!(
            apply_transform("Hello World", TextTransform::LowerCase).unwrap(),
            "hello world"
        );
        assert_eq!(
            apply_transform("hello   rust-world", TextTransform::TitleCase).unwrap(),
            "Hello   Rust-World"
        );
        let formatted = apply_transform(r#"{"a":1,"b":[2,3]}"#, TextTransform::FormatJson).unwrap();
        assert!(formatted.contains("\n  \"a\": 1"));
        assert!(apply_transform("not json", TextTransform::FormatJson).is_err());
    }

    #[test]
    fn snippet_tokens_expand_cleanly() {
        let raw = "Date: {{date}} | Time: {{time}} | Full: {{datetime}}";
        assert_eq!(
            expand_snippet_tokens_with(raw, 2026, 12, 31, 9, 5),
            "Date: 2026-12-31 | Time: 09:05 | Full: 2026-12-31 09:05"
        );
        assert_eq!(
            expand_snippet_tokens_with("plain text", 2026, 12, 31, 9, 5),
            "plain text"
        );
    }
}
