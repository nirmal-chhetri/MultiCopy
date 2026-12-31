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
    pub const ALL: [Tab; 4] = [Tab::All, Tab::Saved, Tab::Images, Tab::Queue];

    pub fn label(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Saved => "Saved",
            Tab::Images => "Images",
            Tab::Queue => "Queue",
        }
    }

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
    PasteAllQueue,
    ClearQueue,
    OpenPalette,
    StartSnip,
    SnipCompleted(SnipRequest),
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
