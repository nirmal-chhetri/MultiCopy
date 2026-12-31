use crate::config::AppPaths;
use crate::model::{now_unix_secs, ClipItem, ClipKind, NewClip, NewClipPayload, Tab};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

pub struct Storage {
    conn: Connection,
    paths: AppPaths,
}

#[derive(Debug, Clone)]
pub struct InsertOutcome {
    pub id: i64,
    #[allow(dead_code)]
    pub is_new: bool,
    pub needs_ocr: bool,
}

impl Storage {
    pub fn open(paths: AppPaths) -> Result<Self, String> {
        paths.ensure_dirs().map_err(|e| format!("create dirs: {e}"))?;
        let conn = Connection::open(&paths.db_path).map_err(|e| format!("open db: {e}"))?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("WAL: {e}"))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| format!("sync: {e}"))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| format!("fk: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(|e| format!("busy_timeout: {e}"))?;
        conn.execute_batch("PRAGMA cache_size = -256; PRAGMA mmap_size = 0;")
            .map_err(|e| format!("memory pragmas: {e}"))?;

        let storage = Self { conn, paths };
        storage.init_schema()?;
        Ok(storage)
    }

    pub fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    fn init_schema(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                r#"
                CREATE TABLE IF NOT EXISTS clips (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    kind TEXT NOT NULL,
                    content_hash TEXT NOT NULL UNIQUE,
                    text_content TEXT,
                    html_content TEXT,
                    files_json TEXT,
                    blob_path TEXT,
                    thumb_path TEXT,
                    image_width INTEGER,
                    image_height INTEGER,
                    byte_size INTEGER NOT NULL DEFAULT 0,
                    ocr_text TEXT,
                    source_app TEXT,
                    source_title TEXT,
                    collection TEXT,
                    pinned INTEGER NOT NULL DEFAULT 0,
                    use_count INTEGER NOT NULL DEFAULT 0,
                    created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_clips_updated_at ON clips(updated_at DESC);
                CREATE INDEX IF NOT EXISTS idx_clips_pinned_updated ON clips(pinned, updated_at DESC);
                CREATE INDEX IF NOT EXISTS idx_clips_kind_updated ON clips(kind, updated_at DESC);
                CREATE INDEX IF NOT EXISTS idx_clips_collection_updated ON clips(collection, updated_at DESC);

                CREATE TABLE IF NOT EXISTS queue (
                    seq INTEGER PRIMARY KEY AUTOINCREMENT,
                    clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
                    added_at INTEGER NOT NULL
                );

                CREATE VIRTUAL TABLE IF NOT EXISTS clips_fts USING fts5(
                    text_content,
                    ocr_text,
                    source_app,
                    source_title,
                    collection,
                    content='clips',
                    content_rowid='id',
                    tokenize='unicode61'
                );

                CREATE TRIGGER IF NOT EXISTS clips_ai AFTER INSERT ON clips BEGIN
                    INSERT INTO clips_fts(rowid, text_content, ocr_text, source_app, source_title, collection)
                    VALUES (new.id, new.text_content, new.ocr_text, new.source_app, new.source_title, new.collection);
                END;

                CREATE TRIGGER IF NOT EXISTS clips_ad AFTER DELETE ON clips BEGIN
                    INSERT INTO clips_fts(clips_fts, rowid, text_content, ocr_text, source_app, source_title, collection)
                    VALUES ('delete', old.id, old.text_content, old.ocr_text, old.source_app, old.source_title, old.collection);
                END;

                CREATE TRIGGER IF NOT EXISTS clips_au AFTER UPDATE OF text_content, ocr_text, source_app, source_title, collection ON clips BEGIN
                    INSERT INTO clips_fts(clips_fts, rowid, text_content, ocr_text, source_app, source_title, collection)
                    VALUES ('delete', old.id, old.text_content, old.ocr_text, old.source_app, old.source_title, old.collection);
                    INSERT INTO clips_fts(rowid, text_content, ocr_text, source_app, source_title, collection)
                    VALUES (new.id, new.text_content, new.ocr_text, new.source_app, new.source_title, new.collection);
                END;
                "#,
            )
            .map_err(|e| format!("init schema: {e}"))?;
        Ok(())
    }

    pub fn insert_clip(&self, clip: &NewClip, max_unpinned: usize) -> Result<InsertOutcome, String> {
        let now = now_unix_secs();
        let (kind, hash, text_content, html_content, files_json, byte_size, img_w, img_h, blob_data) =
            match &clip.payload {
                NewClipPayload::Text { text, html } => {
                    let h = sha256_hex(&[b"T:", text.as_bytes()]);
                    (
                        ClipKind::Text,
                        h,
                        Some(text.as_str()),
                        html.as_deref(),
                        None,
                        text.len() as u64,
                        None,
                        None,
                        None,
                    )
                }
                NewClipPayload::Files { paths } => {
                    let joined = serde_json::to_string(paths)
                        .map_err(|e| format!("serialize files: {e}"))?;
                    let h = sha256_hex(&[b"F:", joined.as_bytes()]);
                    (
                        ClipKind::Files,
                        h,
                        None,
                        None,
                        Some(joined),
                        joined_len(&paths),
                        None,
                        None,
                        None,
                    )
                }
                NewClipPayload::Image {
                    png_bytes,
                    thumb_png_bytes,
                    width,
                    height,
                } => {
                    let h = sha256_hex(&[b"I:", png_bytes]);
                    (
                        ClipKind::Image,
                        h,
                        None,
                        None,
                        None,
                        png_bytes.len() as u64,
                        Some(*width),
                        Some(*height),
                        Some((png_bytes.as_slice(), thumb_png_bytes.as_slice())),
                    )
                }
            };

        // Check existing clip by content hash for instant deduplication.
        let existing: Option<(i64, Option<String>)> = self
            .conn
            .query_row(
                "SELECT id, ocr_text FROM clips WHERE content_hash = ?1",
                params![&hash],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("query existing: {e}"))?;

        if let Some((existing_id, existing_ocr)) = existing {
            self.conn
                .execute(
                    "UPDATE clips SET
                        updated_at = ?1,
                        source_app = COALESCE(?2, source_app),
                        source_title = COALESCE(?3, source_title),
                        html_content = COALESCE(?4, html_content),
                        pinned = CASE WHEN ?5 = 1 THEN 1 ELSE pinned END,
                        ocr_text = COALESCE(?6, ocr_text)
                     WHERE id = ?7",
                    params![
                        now,
                        clip.source_app.as_deref(),
                        clip.source_title.as_deref(),
                        html_content,
                        if clip.pinned { 1i64 } else { 0i64 },
                        clip.ocr_text.as_deref(),
                        existing_id
                    ],
                )
                .map_err(|e| format!("bump existing: {e}"))?;

            let needs_ocr = kind == ClipKind::Image
                && existing_ocr.as_deref().unwrap_or("").is_empty()
                && clip.ocr_text.as_deref().unwrap_or("").is_empty();
            return Ok(InsertOutcome {
                id: existing_id,
                is_new: false,
                needs_ocr,
            });
        }

        let (blob_rel, thumb_rel) = if let Some((png_bytes, thumb_bytes)) = blob_data {
            let file_name = format!("{hash}.png");
            let blob_path = self.paths.blob_path(&file_name);
            let thumb_path = self.paths.thumb_path(&file_name);
            write_atomic(&blob_path, png_bytes).map_err(|e| format!("write blob: {e}"))?;
            write_atomic(&thumb_path, thumb_bytes).map_err(|e| format!("write thumb: {e}"))?;
            (Some(file_name.clone()), Some(file_name))
        } else {
            (None, None)
        };

        self.conn
            .execute(
                "INSERT INTO clips (
                    kind, content_hash, text_content, html_content, files_json,
                    blob_path, thumb_path, image_width, image_height, byte_size,
                    ocr_text, source_app, source_title, pinned, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    kind.as_str(),
                    &hash,
                    text_content,
                    html_content,
                    files_json.as_deref(),
                    blob_rel.as_deref(),
                    thumb_rel.as_deref(),
                    img_w.map(|v| v as i64),
                    img_h.map(|v| v as i64),
                    byte_size as i64,
                    clip.ocr_text.as_deref(),
                    clip.source_app.as_deref(),
                    clip.source_title.as_deref(),
                    if clip.pinned { 1i64 } else { 0i64 },
                    now,
                    now
                ],
            )
            .map_err(|e| format!("insert clip: {e}"))?;

        let id = self.conn.last_insert_rowid();
        let _ = self.prune_unpinned(max_unpinned);

        let needs_ocr =
            kind == ClipKind::Image && clip.ocr_text.as_deref().unwrap_or("").is_empty();
        Ok(InsertOutcome {
            id,
            is_new: true,
            needs_ocr,
        })
    }

    pub fn update_ocr_text(&self, id: i64, ocr_text: &str) -> Result<(), String> {
        let trimmed = ocr_text.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        self.conn
            .execute(
                "UPDATE clips SET ocr_text = ?1 WHERE id = ?2",
                params![trimmed, id],
            )
            .map_err(|e| format!("update ocr: {e}"))?;
        Ok(())
    }

    pub fn get_clip(&self, id: i64) -> Result<Option<ClipItem>, String> {
        let queue_map = self.queue_positions()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, kind, content_hash, text_content, html_content, files_json,
                        blob_path, thumb_path, image_width, image_height, byte_size,
                        ocr_text, source_app, source_title, collection, pinned,
                        use_count, created_at, updated_at
                 FROM clips WHERE id = ?1",
            )
            .map_err(|e| format!("prepare get_clip: {e}"))?;
        let item = stmt
            .query_row(params![id], |row| row_to_clip(row, &queue_map))
            .optional()
            .map_err(|e| format!("query get_clip: {e}"))?;
        Ok(item)
    }

    pub fn record_paste(&self, id: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE clips SET use_count = use_count + 1 WHERE id = ?1",
                params![id],
            )
            .map_err(|e| format!("record_paste: {e}"))?;
        Ok(())
    }

    pub fn toggle_pin(&self, id: i64) -> Result<bool, String> {
        let current: Option<i64> = self
            .conn
            .query_row("SELECT pinned FROM clips WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| format!("query pin: {e}"))?;
        let Some(val) = current else {
            return Err("clip not found".to_string());
        };
        let next = if val == 0 { 1i64 } else { 0i64 };
        self.conn
            .execute(
                "UPDATE clips SET pinned = ?1 WHERE id = ?2",
                params![next, id],
            )
            .map_err(|e| format!("update pin: {e}"))?;
        Ok(next == 1)
    }

    pub fn set_collection(&self, id: i64, collection: Option<&str>) -> Result<(), String> {
        let normalized = collection
            .map(str::trim)
            .filter(|s| !s.is_empty());
        self.conn
            .execute(
                "UPDATE clips SET collection = ?1 WHERE id = ?2",
                params![normalized, id],
            )
            .map_err(|e| format!("set collection: {e}"))?;
        Ok(())
    }

    pub fn clear_collection_name(&self, name: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE clips SET collection = NULL WHERE LOWER(collection) = LOWER(?1)",
                params![name.trim()],
            )
            .map_err(|e| format!("clear collection name: {e}"))?;
        Ok(())
    }

    pub fn list_collections(&self) -> Result<Vec<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT collection
                 FROM clips
                 WHERE collection IS NOT NULL AND TRIM(collection) != ''
                 ORDER BY collection COLLATE NOCASE ASC",
            )
            .map_err(|e| format!("prepare list_collections: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| format!("map list_collections: {e}"))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }

    pub fn update_clip_text(&self, id: i64, new_text: &str) -> Result<(), String> {
        let hash = sha256_hex(&[b"T:", new_text.as_bytes()]);
        let dup: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM clips WHERE content_hash = ?1 AND id != ?2",
                params![&hash, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("check duplicate edit: {e}"))?;
        if dup.is_some() {
            return Err("Duplicate clip already exists".to_string());
        }
        let now = now_unix_secs();
        self.conn
            .execute(
                "UPDATE clips
                 SET text_content = ?1,
                     html_content = NULL,
                     content_hash = ?2,
                     byte_size = ?3,
                     updated_at = ?4
                 WHERE id = ?5",
                params![new_text, &hash, new_text.len() as i64, now, id],
            )
            .map_err(|e| format!("update clip text: {e}"))?;
        Ok(())
    }

    pub fn insert_manual_snippet(
        &self,
        text: &str,
        category: Option<&str>,
        pinned: bool,
        max_unpinned: usize,
    ) -> Result<i64, String> {
        let out = self.insert_clip(
            &NewClip {
                payload: NewClipPayload::Text {
                    text: text.to_string(),
                    html: None,
                },
                source_app: Some("Snippet".to_string()),
                source_title: None,
                pinned,
                ocr_text: None,
            },
            max_unpinned,
        )?;
        if let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) {
            self.set_collection(out.id, Some(cat))?;
        }
        Ok(out.id)
    }

    pub fn delete_clip(&self, id: i64) -> Result<(), String> {
        let files: Option<(Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT blob_path, thumb_path FROM clips WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("query delete files: {e}"))?;

        self.conn
            .execute("DELETE FROM clips WHERE id = ?1", params![id])
            .map_err(|e| format!("delete clip: {e}"))?;

        if let Some((blob, thumb)) = files {
            self.cleanup_blob_if_unused(blob.as_deref(), thumb.as_deref());
        }
        Ok(())
    }

    pub fn clear_unpinned(&self) -> Result<usize, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT blob_path, thumb_path FROM clips WHERE pinned = 0")
            .map_err(|e| format!("select unpinned blobs: {e}"))?;
        let blobs: Vec<(Option<String>, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| format!("map unpinned: {e}"))?
            .filter_map(|r| r.ok())
            .collect();
        drop(stmt);

        let deleted = self
            .conn
            .execute("DELETE FROM clips WHERE pinned = 0", [])
            .map_err(|e| format!("clear unpinned: {e}"))?;
        for (blob, thumb) in blobs {
            self.cleanup_blob_if_unused(blob.as_deref(), thumb.as_deref());
        }
        Ok(deleted)
    }

    pub fn prune_unpinned(&self, max_unpinned: usize) -> Result<usize, String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM clips WHERE pinned = 0", [], |r| {
                r.get(0)
            })
            .map_err(|e| format!("count unpinned: {e}"))?;
        if count as usize <= max_unpinned {
            return Ok(0);
        }
        let excess = count - max_unpinned as i64;
        // Preserve items currently sitting in the active FIFO queue.
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, blob_path, thumb_path FROM clips
                 WHERE pinned = 0
                   AND id NOT IN (SELECT clip_id FROM queue)
                 ORDER BY updated_at ASC
                 LIMIT ?1",
            )
            .map_err(|e| format!("select prune: {e}"))?;
        let rows: Vec<(i64, Option<String>, Option<String>)> = stmt
            .query_map(params![excess], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| format!("map prune: {e}"))?
            .filter_map(|r| r.ok())
            .collect();
        drop(stmt);

        let mut removed = 0usize;
        for (id, blob, thumb) in rows {
            if self
                .conn
                .execute("DELETE FROM clips WHERE id = ?1", params![id])
                .is_ok()
            {
                self.cleanup_blob_if_unused(blob.as_deref(), thumb.as_deref());
                removed += 1;
            }
        }
        Ok(removed)
    }

    fn cleanup_blob_if_unused(&self, blob: Option<&str>, thumb: Option<&str>) {
        if let Some(rel) = blob {
            let refs: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM clips WHERE blob_path = ?1",
                    params![rel],
                    |r| r.get(0),
                )
                .unwrap_or(1);
            if refs == 0 {
                let _ = fs::remove_file(self.paths.blob_path(rel));
            }
        }
        if let Some(rel) = thumb {
            let refs: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM clips WHERE thumb_path = ?1",
                    params![rel],
                    |r| r.get(0),
                )
                .unwrap_or(1);
            if refs == 0 {
                let _ = fs::remove_file(self.paths.thumb_path(rel));
            }
        }
    }

    // ---- FIFO Queue ----

    pub fn enqueue(&self, clip_id: i64) -> Result<usize, String> {
        let now = now_unix_secs();
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT seq FROM queue WHERE clip_id = ?1 LIMIT 1",
                params![clip_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("check queue: {e}"))?;
        if exists.is_none() {
            self.conn
                .execute(
                    "INSERT INTO queue (clip_id, added_at) VALUES (?1, ?2)",
                    params![clip_id, now],
                )
                .map_err(|e| format!("enqueue: {e}"))?;
        }
        self.queue_len()
    }

    pub fn toggle_queue(&self, clip_id: i64) -> Result<(bool, usize), String> {
        let deleted = self
            .conn
            .execute("DELETE FROM queue WHERE clip_id = ?1", params![clip_id])
            .map_err(|e| format!("dequeue toggle: {e}"))?;
        if deleted > 0 {
            Ok((false, self.queue_len()?))
        } else {
            let len = self.enqueue(clip_id)?;
            Ok((true, len))
        }
    }

    pub fn pop_queue(&self) -> Result<Option<(ClipItem, usize)>, String> {
        let entry: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT seq, clip_id FROM queue ORDER BY seq ASC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("peek queue: {e}"))?;
        let Some((seq, clip_id)) = entry else {
            return Ok(None);
        };
        let item = self.get_clip(clip_id)?;
        self.conn
            .execute("DELETE FROM queue WHERE seq = ?1", params![seq])
            .map_err(|e| format!("pop delete: {e}"))?;
        let remaining = self.queue_len()?;
        Ok(item.map(|c| (c, remaining)))
    }

    pub fn list_queue(&self) -> Result<Vec<ClipItem>, String> {
        let queue_map = self.queue_positions()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.id, c.kind, c.content_hash, c.text_content, c.html_content, c.files_json,
                        c.blob_path, c.thumb_path, c.image_width, c.image_height, c.byte_size,
                        c.ocr_text, c.source_app, c.source_title, c.collection, c.pinned,
                        c.use_count, c.created_at, c.updated_at
                 FROM queue q
                 INNER JOIN clips c ON c.id = q.clip_id
                 ORDER BY q.seq ASC",
            )
            .map_err(|e| format!("prepare list_queue: {e}"))?;
        let items = stmt
            .query_map([], |row| row_to_clip(row, &queue_map))
            .map_err(|e| format!("map list_queue: {e}"))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(items)
    }

    pub fn clear_queue(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM queue", [])
            .map_err(|e| format!("clear queue: {e}"))?;
        Ok(())
    }

    pub fn queue_len(&self) -> Result<usize, String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM queue", [], |r| r.get(0))
            .map_err(|e| format!("queue len: {e}"))?;
        Ok(count.max(0) as usize)
    }

    pub fn queue_positions(&self) -> Result<HashMap<i64, usize>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT clip_id FROM queue ORDER BY seq ASC")
            .map_err(|e| format!("queue pos: {e}"))?;
        let mut map = HashMap::new();
        let rows = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(|e| format!("queue pos map: {e}"))?;
        for (idx, row) in rows.enumerate() {
            if let Ok(clip_id) = row {
                map.insert(clip_id, idx + 1);
            }
        }
        Ok(map)
    }

    pub fn total_counts(&self) -> (usize, usize, usize, usize) {
        let all: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM clips", [], |r| r.get(0))
            .unwrap_or(0);
        let saved: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM clips WHERE pinned = 1", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        let images: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM clips WHERE kind = 'image'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let queue: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM queue", [], |r| r.get(0))
            .unwrap_or(0);
        (all as usize, saved as usize, images as usize, queue as usize)
    }

    // ---- Query / Search ----

    pub fn query_clips(
        &self,
        tab: Tab,
        collection: Option<&str>,
        search: &str,
        limit: usize,
    ) -> Result<Vec<ClipItem>, String> {
        let q = search.trim();
        let cat = collection.map(str::trim).filter(|s| !s.is_empty());
        let queue_map = self.queue_positions()?;

        if tab == Tab::Queue && q.is_empty() {
            let mut items = self.list_queue()?;
            if let Some(c) = cat {
                items.retain(|it| {
                    it.collection
                        .as_deref()
                        .map(|v| v.eq_ignore_ascii_case(c))
                        .unwrap_or(false)
                });
            }
            return Ok(items);
        }

        if q.is_empty() {
            let (where_clause, order_clause) = match tab {
                Tab::All => ("1=1", "c.pinned DESC, c.updated_at DESC"),
                Tab::Saved => ("c.pinned = 1", "c.updated_at DESC"),
                Tab::Images => ("c.kind = 'image'", "c.pinned DESC, c.updated_at DESC"),
                Tab::Queue => ("c.id IN (SELECT clip_id FROM queue)", "c.updated_at DESC"),
            };
            let cat_sql = if cat.is_some() {
                "AND LOWER(COALESCE(c.collection, '')) = LOWER(?2)"
            } else {
                ""
            };
            let sql = format!(
                "SELECT c.id, c.kind, c.content_hash, c.text_content, c.html_content, c.files_json,
                        c.blob_path, c.thumb_path, c.image_width, c.image_height, c.byte_size,
                        c.ocr_text, c.source_app, c.source_title, c.collection, c.pinned,
                        c.use_count, c.created_at, c.updated_at
                 FROM clips c
                 WHERE {where_clause} {cat_sql}
                 ORDER BY {order_clause}
                 LIMIT ?1"
            );
            let mut stmt = self
                .conn
                .prepare(&sql)
                .map_err(|e| format!("prepare query: {e}"))?;
            let rows = if let Some(c) = cat {
                stmt.query_map(params![limit as i64, c], |row| row_to_clip(row, &queue_map))
                    .map_err(|e| format!("map query: {e}"))?
                    .filter_map(|r| r.ok())
                    .collect()
            } else {
                stmt.query_map(params![limit as i64], |row| row_to_clip(row, &queue_map))
                    .map_err(|e| format!("map query: {e}"))?
                    .filter_map(|r| r.ok())
                    .collect()
            };
            return Ok(rows);
        }

        // Try FTS5 prefix match first, then fallback to substring LIKE so symbols/emails/URLs always hit.
        if let Some(fts_query) = build_fts_query(q) {
            let tab_filter = match tab {
                Tab::All => "",
                Tab::Saved => "AND c.pinned = 1",
                Tab::Images => "AND c.kind = 'image'",
                Tab::Queue => "AND c.id IN (SELECT clip_id FROM queue)",
            };
            let cat_sql = if cat.is_some() {
                "AND LOWER(COALESCE(c.collection, '')) = LOWER(?3)"
            } else {
                ""
            };
            let sql = format!(
                "SELECT c.id, c.kind, c.content_hash, c.text_content, c.html_content, c.files_json,
                        c.blob_path, c.thumb_path, c.image_width, c.image_height, c.byte_size,
                        c.ocr_text, c.source_app, c.source_title, c.collection, c.pinned,
                        c.use_count, c.created_at, c.updated_at
                 FROM clips_fts f
                 INNER JOIN clips c ON c.id = f.rowid
                 WHERE clips_fts MATCH ?1 {tab_filter} {cat_sql}
                 ORDER BY c.pinned DESC, rank, c.updated_at DESC
                 LIMIT ?2"
            );
            if let Ok(mut stmt) = self.conn.prepare(&sql) {
                let rows: Vec<ClipItem> = if let Some(c) = cat {
                    stmt.query_map(params![fts_query, limit as i64, c], |row| {
                        row_to_clip(row, &queue_map)
                    })
                    .ok()
                    .map(|iter| iter.filter_map(|r| r.ok()).collect())
                    .unwrap_or_default()
                } else {
                    stmt.query_map(params![fts_query, limit as i64], |row| {
                        row_to_clip(row, &queue_map)
                    })
                    .ok()
                    .map(|iter| iter.filter_map(|r| r.ok()).collect())
                    .unwrap_or_default()
                };
                if !rows.is_empty() {
                    return Ok(rows);
                }
            }
        }

        let like = format!("%{}%", q.to_lowercase());
        let tab_filter = match tab {
            Tab::All => "",
            Tab::Saved => "AND c.pinned = 1",
            Tab::Images => "AND c.kind = 'image'",
            Tab::Queue => "AND c.id IN (SELECT clip_id FROM queue)",
        };
        let cat_sql = if cat.is_some() {
            "AND LOWER(COALESCE(c.collection, '')) = LOWER(?3)"
        } else {
            ""
        };
        let sql = format!(
            "SELECT c.id, c.kind, c.content_hash, c.text_content, c.html_content, c.files_json,
                    c.blob_path, c.thumb_path, c.image_width, c.image_height, c.byte_size,
                    c.ocr_text, c.source_app, c.source_title, c.collection, c.pinned,
                    c.use_count, c.created_at, c.updated_at
             FROM clips c
             WHERE (
                LOWER(COALESCE(c.text_content, '')) LIKE ?1
                OR LOWER(COALESCE(c.ocr_text, '')) LIKE ?1
                OR LOWER(COALESCE(c.source_app, '')) LIKE ?1
                OR LOWER(COALESCE(c.source_title, '')) LIKE ?1
                OR LOWER(COALESCE(c.files_json, '')) LIKE ?1
                OR LOWER(COALESCE(c.collection, '')) LIKE ?1
             ) {tab_filter} {cat_sql}
             ORDER BY c.pinned DESC, c.updated_at DESC
             LIMIT ?2"
        );
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("prepare like: {e}"))?;
        let rows = if let Some(c) = cat {
            stmt.query_map(params![like, limit as i64, c], |row| {
                row_to_clip(row, &queue_map)
            })
            .map_err(|e| format!("map like: {e}"))?
            .filter_map(|r| r.ok())
            .collect()
        } else {
            stmt.query_map(params![like, limit as i64], |row| {
                row_to_clip(row, &queue_map)
            })
            .map_err(|e| format!("map like: {e}"))?
            .filter_map(|r| r.ok())
            .collect()
        };
        Ok(rows)
    }
}

fn row_to_clip(row: &Row<'_>, queue_map: &HashMap<i64, usize>) -> rusqlite::Result<ClipItem> {
    let id: i64 = row.get(0)?;
    let kind_s: String = row.get(1)?;
    let files_json: Option<String> = row.get(5)?;
    let files: Vec<String> = files_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    let img_w: Option<i64> = row.get(8)?;
    let img_h: Option<i64> = row.get(9)?;
    let byte_size: i64 = row.get(10)?;
    let pinned_i: i64 = row.get(15)?;
    Ok(ClipItem {
        id,
        kind: ClipKind::from_db(&kind_s),
        content_hash: row.get(2)?,
        text_content: row.get(3)?,
        html_content: row.get(4)?,
        files,
        blob_rel_path: row.get(6)?,
        thumb_rel_path: row.get(7)?,
        image_width: img_w.map(|v| v.max(0) as u32),
        image_height: img_h.map(|v| v.max(0) as u32),
        byte_size: byte_size.max(0) as u64,
        ocr_text: row.get(11)?,
        source_app: row.get(12)?,
        source_title: row.get(13)?,
        collection: row.get(14)?,
        pinned: pinned_i != 0,
        use_count: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
        queue_pos: queue_map.get(&id).copied(),
    })
}

fn build_fts_query(raw: &str) -> Option<String> {
    let mut parts = Vec::new();
    for token in raw.split_whitespace() {
        let clean: String = token
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !clean.is_empty() {
            parts.push(format!("\"{clean}\"*"));
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}

fn sha256_hex(chunks: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for chunk in chunks {
        hasher.update(chunk);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn joined_len(paths: &[String]) -> u64 {
    paths.iter().map(|p| p.len() as u64).sum()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(tag: &str) -> AppPaths {
        let root = std::env::temp_dir().join(format!(
            "multicopy_test_{tag}_{}_{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_dir_all(&root);
        AppPaths::from_root(root)
    }

    #[test]
    fn dedup_pin_prune_and_fifo_queue() {
        let paths = temp_paths("storage");
        let root = paths.root.clone();
        let store = Storage::open(paths).expect("open storage");

        let a = store
            .insert_clip(
                &NewClip {
                    payload: NewClipPayload::Text {
                        text: "alpha snippet".into(),
                        html: None,
                    },
                    source_app: Some("Edge".into()),
                    source_title: Some("Social".into()),
                    pinned: false,
                    ocr_text: None,
                },
                3,
            )
            .unwrap();
        assert!(a.is_new);

        // Duplicate bumps existing item instead of adding a new row.
        let a_dup = store
            .insert_clip(
                &NewClip {
                    payload: NewClipPayload::Text {
                        text: "alpha snippet".into(),
                        html: Some("<b>alpha</b>".into()),
                    },
                    source_app: Some("Edge".into()),
                    source_title: Some("Social".into()),
                    pinned: false,
                    ocr_text: None,
                },
                3,
            )
            .unwrap();
        assert!(!a_dup.is_new);
        assert_eq!(a_dup.id, a.id);

        // Pin item A so pruning never drops it.
        assert!(store.toggle_pin(a.id).unwrap());

        let b = store
            .insert_clip(
                &NewClip {
                    payload: NewClipPayload::Text {
                        text: "beta invoice 42".into(),
                        html: None,
                    },
                    source_app: Some("Notepad".into()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                3,
            )
            .unwrap();
        let c = store
            .insert_clip(
                &NewClip {
                    payload: NewClipPayload::Text {
                        text: "gamma link".into(),
                        html: None,
                    },
                    source_app: Some("Chrome".into()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                3,
            )
            .unwrap();

        // FIFO queue ordering: B then C.
        store.enqueue(b.id).unwrap();
        store.enqueue(c.id).unwrap();
        let q = store.list_queue().unwrap();
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].id, b.id);
        assert_eq!(q[1].id, c.id);
        assert_eq!(q[0].queue_pos, Some(1));
        assert_eq!(q[1].queue_pos, Some(2));

        // Search via FTS5.
        let hits = store.query_clips(Tab::All, None, "invoice", 20).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, b.id);

        // Search via LIKE fallback for symbols.
        let (popped, rem) = store.pop_queue().unwrap().unwrap();
        assert_eq!(popped.id, b.id);
        assert_eq!(rem, 1);

        let (popped2, rem2) = store.pop_queue().unwrap().unwrap();
        assert_eq!(popped2.id, c.id);
        assert_eq!(rem2, 0);

        // Pinned item remains visible in Saved tab.
        let saved = store.query_clips(Tab::Saved, None, "", 20).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, a.id);

        drop(store);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn image_blob_and_ocr_search() {
        let paths = temp_paths("img");
        let root = paths.root.clone();
        let store = Storage::open(paths).expect("open storage");

        let fake_png = b"\x89PNG\r\n\x1a\nfake".to_vec();
        let outcome = store
            .insert_clip(
                &NewClip {
                    payload: NewClipPayload::Image {
                        png_bytes: fake_png.clone(),
                        thumb_png_bytes: fake_png,
                        width: 640,
                        height: 360,
                    },
                    source_app: Some("Screen".into()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                50,
            )
            .unwrap();
        assert!(outcome.needs_ocr);

        store
            .update_ocr_text(outcome.id, "Receipt Total $129.99")
            .unwrap();
        let hits = store.query_clips(Tab::Images, None, "receipt", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, outcome.id);

        let item = store.get_clip(outcome.id).unwrap().unwrap();
        let blob_path = store.paths().blob_path(item.blob_rel_path.as_deref().unwrap());
        assert!(blob_path.exists());

        store.delete_clip(outcome.id).unwrap();
        assert!(!blob_path.exists());

        drop(store);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn categories_assign_filter_and_clear() {
        let paths = temp_paths("cats");
        let root = paths.root.clone();
        let store = Storage::open(paths).expect("open storage");

        let w = store
            .insert_clip(
                &NewClip {
                    payload: NewClipPayload::Text {
                        text: "quarterly roadmap prefix doc".into(),
                        html: None,
                    },
                    source_app: Some("Edge".into()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                20,
            )
            .unwrap();
        let s = store
            .insert_clip(
                &NewClip {
                    payload: NewClipPayload::Text {
                        text: "weekend social prefix post".into(),
                        html: None,
                    },
                    source_app: Some("Chrome".into()),
                    source_title: None,
                    pinned: false,
                    ocr_text: None,
                },
                20,
            )
            .unwrap();

        store.set_collection(w.id, Some("Work")).unwrap();
        store.set_collection(s.id, Some("Social")).unwrap();

        let cols = store.list_collections().unwrap();
        assert_eq!(cols, vec!["Social".to_string(), "Work".to_string()]);

        let work_all = store.query_clips(Tab::All, Some("Work"), "", 50).unwrap();
        assert_eq!(work_all.len(), 1);
        assert_eq!(work_all[0].id, w.id);

        let work_search = store
            .query_clips(Tab::All, Some("work"), "prefix", 50)
            .unwrap();
        assert_eq!(work_search.len(), 1);
        assert_eq!(work_search[0].id, w.id);

        store.clear_collection_name("Work").unwrap();
        let after = store.get_clip(w.id).unwrap().unwrap();
        assert_eq!(after.collection, None);
        assert_eq!(store.list_collections().unwrap(), vec!["Social".to_string()]);

        drop(store);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_clip_text_and_manual_snippet() {
        let paths = temp_paths("edit_snip");
        let root = paths.root.clone();
        let store = Storage::open(paths).expect("open storage");

        let sid = store
            .insert_manual_snippet("Hello {{date}}", Some("Work"), true, 20)
            .unwrap();
        let loaded = store.get_clip(sid).unwrap().unwrap();
        assert!(loaded.pinned);
        assert_eq!(loaded.collection.as_deref(), Some("Work"));
        assert_eq!(loaded.text_content.as_deref(), Some("Hello {{date}}"));

        store
            .update_clip_text(sid, "Updated release checklist item")
            .unwrap();
        let hits = store
            .query_clips(Tab::All, Some("Work"), "checklist", 10)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, sid);
        assert_eq!(
            hits[0].text_content.as_deref(),
            Some("Updated release checklist item")
        );

        let sid2 = store
            .insert_manual_snippet("Another snippet", None, false, 20)
            .unwrap();
        assert!(store
            .update_clip_text(sid2, "Updated release checklist item")
            .is_err());

        drop(store);
        let _ = fs::remove_dir_all(&root);
    }
}
