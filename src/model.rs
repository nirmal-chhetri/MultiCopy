use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Text,
    Image,
    Files,
}

impl ClipKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ClipKind::Text => "text",
            ClipKind::Image => "image",
            ClipKind::Files => "files",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "image" => ClipKind::Image,
            "files" => ClipKind::Files,
            _ => ClipKind::Text,
        }
    }
}

impl fmt::Display for ClipKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    All,
    Saved,
    Images,
    Queue,
}

impl Tab {
    pub fn next(self) -> Tab {
        match self {
            Tab::All => Tab::Saved,
            Tab::Saved => Tab::Images,
            Tab::Images => Tab::Queue,
            Tab::Queue => Tab::All,
        }
    }

    pub fn prev(self) -> Tab {
        match self {
            Tab::All => Tab::Queue,
            Tab::Saved => Tab::All,
            Tab::Images => Tab::Saved,
            Tab::Queue => Tab::Images,
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ClipItem {
    pub id: i64,
    pub kind: ClipKind,
    pub content_hash: String,
    pub text_content: Option<String>,
    pub html_content: Option<String>,
    pub files: Vec<String>,
    pub blob_rel_path: Option<String>,
    pub thumb_rel_path: Option<String>,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub byte_size: u64,
    pub ocr_text: Option<String>,
    pub source_app: Option<String>,
    pub source_title: Option<String>,
    pub collection: Option<String>,
    pub pinned: bool,
    pub use_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
    /// 1-based position in the active FIFO queue, if queued.
    pub queue_pos: Option<usize>,
}

impl ClipItem {
    pub fn display_preview(&self) -> String {
        match self.kind {
            ClipKind::Text => {
                let raw = self.text_content.as_deref().unwrap_or("");
                compact_whitespace(raw, 220)
            }
            ClipKind::Image => {
                if let Some(ocr) = self.ocr_text.as_deref() {
                    let trimmed = ocr.trim();
                    if !trimmed.is_empty() {
                        return compact_whitespace(trimmed, 160);
                    }
                }
                match (self.image_width, self.image_height) {
                    (Some(w), Some(h)) => format!("Image · {w}×{h}"),
                    _ => "Image".to_string(),
                }
            }
            ClipKind::Files => {
                if self.files.is_empty() {
                    return "Files".to_string();
                }
                let first = std::path::Path::new(&self.files[0])
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&self.files[0]);
                if self.files.len() == 1 {
                    first.to_string()
                } else {
                    format!("{first} (+{} more)", self.files.len() - 1)
                }
            }
        }
    }

    pub fn toast_label(&self) -> String {
        let s = self.display_preview();
        truncate_chars(&s, 36)
    }

    pub fn plain_text_for_merge(&self) -> Option<String> {
        match self.kind {
            ClipKind::Text => self.text_content.clone(),
            ClipKind::Files => Some(self.files.join("\r\n")),
            ClipKind::Image => self.ocr_text.clone().filter(|s| !s.trim().is_empty()),
        }
    }

    pub fn parse_hex_color(&self) -> Option<(u8, u8, u8, u8)> {
        if self.kind != ClipKind::Text {
            return None;
        }
        let s = self.text_content.as_deref()?.trim();
        parse_hex_str(s)
    }

    pub fn is_url(&self) -> bool {
        if self.kind != ClipKind::Text {
            return false;
        }
        let s = self.text_content.as_deref().unwrap_or("").trim();
        if s.contains(char::is_whitespace) || s.len() < 10 {
            return false;
        }
        let lower = s.to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    }

    pub fn is_code_like(&self) -> bool {
        if self.kind != ClipKind::Text || self.parse_hex_color().is_some() || self.is_url() {
            return false;
        }
        let s = self.text_content.as_deref().unwrap_or("").trim();
        if s.is_empty() {
            return false;
        }
        if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']')) {
            return true;
        }
        let prefixes = [
            "fn ", "pub fn ", "struct ", "impl ", "let ", "const ", "function ", "def ", "class ",
            "import ", "SELECT ", "select ", "CREATE ", "curl ", "git ", "cargo ", "npm ",
        ];
        if prefixes.iter().any(|p| s.starts_with(p)) {
            return true;
        }
        let has_indented_line = s
            .lines()
            .skip(1)
            .any(|l| l.starts_with("  ") || l.starts_with('\t'));
        let syntax_hits = s
            .chars()
            .filter(|&c| matches!(c, '{' | '}' | ';' | '`' | '='))
            .count();
        (s.lines().count() >= 2 && has_indented_line) || syntax_hits >= 3
    }

#[cfg(test)]
    pub fn word_and_char_stats(&self) -> (usize, usize) {
        let s = self.text_content.as_deref().unwrap_or("");
        let chars = s.chars().count();
        let words = s.split_whitespace().count();
        (words, chars)
    }

#[cfg(test)]
    pub fn type_label(&self) -> String {
        match self.kind {
            ClipKind::Image => match (self.image_width, self.image_height) {
                (Some(w), Some(h)) => format!("Image · {w}×{h}"),
                _ => "Image".to_string(),
            },
            ClipKind::Files => {
                if self.files.len() == 1 {
                    "File".to_string()
                } else {
                    format!("{} Files", self.files.len())
                }
            }
            ClipKind::Text => {
                if self.parse_hex_color().is_some() {
                    "Color".to_string()
                } else if self.is_url() {
                    "Link".to_string()
                } else if self.is_code_like() {
                    "Code".to_string()
                } else if self.html_content.is_some() {
                    "Rich Text".to_string()
                } else {
                    "Text".to_string()
                }
            }
        }
    }
}

pub fn parse_hex_str(s: &str) -> Option<(u8, u8, u8, u8)> {
    let hex = s.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some((r, g, b, 255))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some((r, g, b, a))
        }
        _ => None,
    }
}

#[cfg(test)]
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[derive(Debug, Clone)]
pub enum NewClipPayload {
    Text {
        text: String,
        html: Option<String>,
    },
    Image {
        png_bytes: Vec<u8>,
        thumb_png_bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
    Files {
        paths: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct NewClip {
    pub payload: NewClipPayload,
    pub source_app: Option<String>,
    pub source_title: Option<String>,
    pub pinned: bool,
    pub ocr_text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnipAction {
    CopyImage,
    CopyOcrText,
    SaveImage,
    QueueImage,
}

#[derive(Debug, Clone)]
pub struct SnipRequest {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub action: SnipAction,
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    PasteClip { id: i64, plain_text: bool },
    TogglePin { id: i64 },
    ToggleQueue { id: i64 },
    DeleteClip { id: i64 },
    SetCategory { id: i64, category: Option<String> },
    AddCategory { name: String, assign_clip_id: Option<i64> },
    RemoveCategory { name: String },
    SavePaletteGeometry { x: i32, y: i32, w: f32, h: f32 },
    ToggleAlwaysOnTop,
    StartDragOut { id: i64 },
    TransformPaste {
        id: i64,
        transform: crate::transform::TextTransform,
    },
    CopyOcrText { id: i64 },
    UpdateClipText { id: i64, text: String },
    CreateSnippet {
        text: String,
        category: Option<String>,
    },
    OpenPeek { id: i64 },
    SyncPeek { id: i64 },
    ClosePeek,
    OpenEditClip { id: i64 },
    OpenNewSnippet { category: Option<String> },
    PasteAllQueue,
    ClearQueue,
    OpenPalette,
    StartSnip,
    SnipCompleted(SnipRequest),
    CopyColorHex(String),
    EdgeDropCompleted { clip: NewClip, queue: bool },
    EdgeDropImageUrl { url: String, queue: bool },
    ToggleEdgeDrop,
    TogglePause,
    ToggleStartup,
    ClearUnpinned,
    ExitApp,
    OcrReady { id: i64, text: String },
    TrimMemory,
}

pub fn compact_whitespace(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max_chars + 4));
    let mut prev_ws = false;
    let mut count = 0;
    for ch in s.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
                count += 1;
            }
        } else {
            out.push(ch);
            prev_ws = false;
            count += 1;
        }
        if count >= max_chars {
            out.push('…');
            break;
        }
    }
    out
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
pub fn format_relative_time(unix_secs: i64, now_secs: i64) -> String {
    let diff = (now_secs - unix_secs).max(0);
    if diff < 10 {
        "now".to_string()
    } else if diff < 60 {
        format!("{diff}s")
    } else if diff < 3600 {
        format!("{}m", diff / 60)
    } else if diff < 86400 {
        format!("{}h", diff / 3600)
    } else if diff < 604800 {
        format!("{}d", diff / 86400)
    } else {
        format!("{}w", diff / 604800)
    }
}

pub fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_clip(s: &str) -> ClipItem {
        ClipItem {
            id: 1,
            kind: ClipKind::Text,
            content_hash: String::new(),
            text_content: Some(s.to_string()),
            html_content: None,
            files: Vec::new(),
            blob_rel_path: None,
            thumb_rel_path: None,
            image_width: None,
            image_height: None,
            byte_size: s.len() as u64,
            ocr_text: None,
            source_app: None,
            source_title: None,
            collection: None,
            pinned: false,
            use_count: 0,
            created_at: 0,
            updated_at: 0,
            queue_pos: None,
        }
    }

    #[test]
    fn hex_url_code_and_bytes_helpers() {
        assert_eq!(text_clip("#f0a").parse_hex_color(), Some((255, 0, 170, 255)));
        assert_eq!(
            text_clip(" #1a2B3c ").parse_hex_color(),
            Some((0x1A, 0x2B, 0x3C, 255))
        );
        assert_eq!(
            text_clip("#11223380").parse_hex_color(),
            Some((0x11, 0x22, 0x33, 0x80))
        );
        assert_eq!(text_clip("#12345").parse_hex_color(), None);

        assert!(text_clip("https://github.com/nirmal-chhetri/MultiCopy").is_url());
        assert!(!text_clip("https://example.com hello").is_url());

        assert!(text_clip("fn main() {\n  println!(\"hi\");\n}").is_code_like());
        assert!(text_clip("{\"key\": \"value\"}").is_code_like());
        assert!(!text_clip("Remember to pick up groceries at 5pm").is_code_like());

        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(1_572_864), "1.50 MB");
    }
}
