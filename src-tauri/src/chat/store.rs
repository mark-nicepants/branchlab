//! The persistent chat cache (SQLite via rusqlite).
//!
//! BranchLab owns this store outright — it is the display source of truth,
//! decoupled from OpenCode's own session storage. That is what lets the
//! transcript survive app restarts and engine session compaction/clear, load
//! instantly on workspace switch (no re-fetch), and span multiple engine
//! sessions under one conversation.
//!
//! `ChatDb` wraps a single `rusqlite::Connection`. SQLite is single-threaded,
//! so the manager holds it in a `Mutex<ChatDb>` shared by the command threads
//! and the engine event loop — every call serializes on that mutex. Time and id
//! generation are the caller's job so this layer stays deterministic and
//! unit-testable.
//!
//! The schema carries a `user_version` ([`SCHEMA_VERSION`]), checked on open:
//! there are no migrations yet, but the mechanism exists so the first one has
//! something to branch on — and so a database written by a newer build is
//! refused instead of silently mangled.
//!
//! Simplification vs. a fully-normalized schema: each entry is one row with its
//! blocks inline as JSON (`data`). Ordering/pagination use the `seq` rowid; the
//! `kind`/`status` columns exist only so we can query active turns cheaply
//! (e.g. failing interrupted turns on startup). If per-block lazy loading is
//! ever needed for pathologically long turns, add a `blocks` table then.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::chat::model::{bound_blocks, Conversation, Entry, SessionReason, TurnStatus};

/// Current on-disk schema version, stamped into SQLite's `user_version`.
/// Bump it when the schema changes and migrate from the stored value.
const SCHEMA_VERSION: i64 = 1;

pub struct ChatDb {
    conn: Connection,
}

impl ChatDb {
    /// Open (creating if needed) the chat database at `path` and run migrations.
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        Self::init(conn)
    }

    /// In-memory database, for tests that don't need durability.
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| e.to_string())?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, String> {
        // WAL keeps reads (snapshots) from blocking writes.
        conn.pragma_update(None, "journal_mode", "WAL").map_err(|e| e.to_string())?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(|e| e.to_string())?;
        // 0 = fresh file, or one written before versioning existed (the schema
        // is identical either way — `CREATE TABLE IF NOT EXISTS` below covers
        // both). Anything above what we know is a downgrade: refuse it rather
        // than write v1 rows into a newer schema.
        let found: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(|e| e.to_string())?;
        if found > SCHEMA_VERSION {
            return Err(format!(
                "chat.db has schema v{found}, newer than this build understands (v{SCHEMA_VERSION}) —                  update BranchLab or move chat.db aside"
            ));
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS conversations (
               id TEXT PRIMARY KEY,
               workspace_id TEXT NOT NULL UNIQUE,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL,
               active_engine_session TEXT
             );
             CREATE TABLE IF NOT EXISTS engine_sessions (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               conversation_id TEXT NOT NULL REFERENCES conversations(id),
               acp_session_id TEXT NOT NULL,
               engine TEXT NOT NULL,
               reason TEXT NOT NULL,
               started_at INTEGER NOT NULL,
               active INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_es_conv ON engine_sessions(conversation_id);
             CREATE TABLE IF NOT EXISTS entries (
               seq INTEGER PRIMARY KEY AUTOINCREMENT,
               conversation_id TEXT NOT NULL REFERENCES conversations(id),
               entry_id TEXT NOT NULL UNIQUE,
               kind TEXT NOT NULL,
               status TEXT,
               origin TEXT,
               created_at INTEGER NOT NULL,
               data TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_entries_conv_seq ON entries(conversation_id, seq);",
        )
        .map_err(|e| e.to_string())?;
        if found != SCHEMA_VERSION {
            conn.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(|e| e.to_string())?;
        }
        // The 400 ms streaming flush rewrites the whole entry, so a 544 MB
        // entry once grew a 1.1 GB WAL: cap the WAL file (truncated on
        // checkpoint). The repair of such rows runs in the background after
        // open (`ChatManager::new`) — not here, where it would block first paint.
        conn.pragma_update(None, "journal_size_limit", 64 * 1024 * 1024).map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    // ── Repair ─────────────────────────────────────────────────────────────
    //
    // Entries written before payload bounding existed (`ToolBlock::
    // bound_payloads`) can be hundreds of MB. Three steps so the caller can
    // hold the store mutex per ROW, not for the whole pass: a concurrent
    // `chat_open` waits on one rewrite, not a multi-second scan.

    /// Seqs of rows that can only be unbounded engine payloads. Anything
    /// legitimately this large is re-parsed on every launch and left alone —
    /// cheap once the table is small.
    ///
    /// ponytail: an index-less `length(data)` scan every launch; a one-shot
    /// SCHEMA_VERSION migration if the table ever grows past a few thousand rows.
    pub fn oversized_seqs(&self) -> Result<Vec<i64>, String> {
        self.conn
            .prepare("SELECT seq FROM entries WHERE length(data) > ?1")
            .and_then(|mut st| st.query_map([REPAIR_MIN_BYTES], |r| r.get(0))?.collect())
            .map_err(|e| e.to_string())
    }

    /// Bound one entry's tool payloads in place; returns bytes saved (0 when
    /// nothing changed). A row that fails to parse is logged and skipped — a
    /// repair must never take the store down.
    pub fn repair_entry(&self, seq: i64) -> Result<u64, String> {
        let data: String = self
            .conn
            .query_row("SELECT data FROM entries WHERE seq = ?1", [seq], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        let mut entry: Entry = match serde_json::from_str(&data) {
            Ok(e) => e,
            Err(e) => {
                crate::logf!("store", "repair: entry seq={seq} unparseable, skipped: {e}");
                return Ok(0);
            }
        };
        let Entry::Assistant(a) = &mut entry else { return Ok(0) };
        if !bound_blocks(&mut a.blocks) {
            return Ok(0);
        }
        entry.set_seq(seq);
        let slim = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        self.conn
            .execute("UPDATE entries SET data = ?2 WHERE seq = ?1", params![seq, slim])
            .map_err(|e| e.to_string())?;
        Ok((data.len() - slim.len()) as u64)
    }

    /// Reclaim space after a repair: VACUUM only when it freed real space (it
    /// rewrites the file — seconds on a GB-scale db), then truncate the WAL.
    pub fn compact(&self, saved: u64) -> Result<(), String> {
        if saved > 100 * 1024 * 1024 {
            let t = std::time::Instant::now();
            self.conn.execute_batch("VACUUM").map_err(|e| e.to_string())?;
            crate::logf!("store", "vacuum after repair freed {saved} bytes: {} ms", t.elapsed().as_millis());
        }
        self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).map_err(|e| e.to_string())
    }

    // ── Conversations ──────────────────────────────────────────────────────

    pub fn get_conversation(&self, workspace_id: &str) -> Result<Option<Conversation>, String> {
        self.conn
            .query_row(
                "SELECT id, workspace_id, created_at, active_engine_session
                 FROM conversations WHERE workspace_id = ?1",
                params![workspace_id],
                |r| {
                    Ok(Conversation {
                        id: r.get(0)?,
                        workspace_id: r.get(1)?,
                        created_at: r.get(2)?,
                        active_engine_session: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn create_conversation(&self, c: &Conversation) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO conversations (id, workspace_id, created_at, updated_at, active_engine_session)
                 VALUES (?1, ?2, ?3, ?3, ?4)",
                params![c.id, c.workspace_id, c.created_at, c.active_engine_session],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    // ── Engine sessions ────────────────────────────────────────────────────

    /// Open a new engine session under a conversation, mark it active (and the
    /// prior one inactive), and point the conversation at it. Keeps all entries.
    pub fn add_engine_session(
        &self,
        conversation_id: &str,
        acp_session_id: &str,
        engine: &str,
        reason: SessionReason,
        started_at: i64,
    ) -> Result<(), String> {
        self.conn
            .execute("UPDATE engine_sessions SET active = 0 WHERE conversation_id = ?1", params![conversation_id])
            .map_err(|e| e.to_string())?;
        let reason_s = enum_str(&reason);
        self.conn
            .execute(
                "INSERT INTO engine_sessions (conversation_id, acp_session_id, engine, reason, started_at, active)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1)",
                params![conversation_id, acp_session_id, engine, reason_s, started_at],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "UPDATE conversations SET active_engine_session = ?2 WHERE id = ?1",
                params![conversation_id, acp_session_id],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The ACP session worth resuming for a conversation: the one that was live
    /// when the last user/assistant entry was written (see `pick_resume`), not
    /// merely the newest row — older builds opened a fresh, empty engine
    /// session on every launch, so `active_engine_session` often points at a
    /// session that never saw a message.
    pub fn resume_candidate(&self, conversation_id: &str) -> Result<Option<String>, String> {
        let last_msg_at: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(created_at) FROM entries WHERE conversation_id = ?1 AND kind IN ('user', 'assistant')",
                params![conversation_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let mut stmt = self
            .conn
            .prepare("SELECT acp_session_id, reason, started_at FROM engine_sessions WHERE conversation_id = ?1 ORDER BY started_at DESC, id DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![conversation_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(pick_resume(&rows, last_msg_at))
    }

    /// Whether a conversation has ever had an engine session (drives the
    /// Started-vs-Reloaded divider for a conversation loaded from disk).
    pub fn has_engine_sessions(&self, conversation_id: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM engine_sessions WHERE conversation_id = ?1)",
                params![conversation_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
    }

    // ── Entries ────────────────────────────────────────────────────────────

    /// Insert a new entry and return its assigned `seq`. The entry's in-memory
    /// `seq` is a placeholder until this returns; callers should set it after.
    pub fn insert_entry(&self, conversation_id: &str, entry: &Entry) -> Result<i64, String> {
        let (kind, status, origin, created_at) = entry_columns(entry);
        let data = serde_json::to_string(entry).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT INTO entries (conversation_id, entry_id, kind, status, origin, created_at, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![conversation_id, entry.entry_id(), kind, status, origin, created_at, data],
            )
            .map_err(|e| e.to_string())?;
        self.touch(conversation_id, created_at)?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Persist the current state of an existing entry (by `entry_id`). Used to
    /// flush a streaming assistant turn and to record terminal status/summary.
    pub fn update_entry(&self, entry: &Entry) -> Result<(), String> {
        let (kind, status, origin, _created) = entry_columns(entry);
        let data = serde_json::to_string(entry).map_err(|e| e.to_string())?;
        // Runs every ~400 ms per streaming turn — the cached statement skips
        // re-parsing the SQL each time.
        self.conn
            .prepare_cached("UPDATE entries SET kind = ?2, status = ?3, origin = ?4, data = ?5 WHERE entry_id = ?1")
            .and_then(|mut st| st.execute(params![entry.entry_id(), kind, status, origin, data]))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn touch(&self, conversation_id: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute("UPDATE conversations SET updated_at = ?2 WHERE id = ?1", params![conversation_id, now])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The newest `limit` entries, returned ascending by `seq` (chat order).
    pub fn recent_entries(&self, conversation_id: &str, limit: i64) -> Result<Vec<Entry>, String> {
        self.query_entries(
            "SELECT seq, data FROM entries WHERE conversation_id = ?1 ORDER BY seq DESC LIMIT ?2",
            params![conversation_id, limit],
        )
    }

    /// The `limit` entries older than `before_seq`, ascending by `seq`.
    pub fn entries_before(&self, conversation_id: &str, before_seq: i64, limit: i64) -> Result<Vec<Entry>, String> {
        self.query_entries(
            "SELECT seq, data FROM entries WHERE conversation_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
            params![conversation_id, before_seq, limit],
        )
    }

    /// One entry by `seq`, scoped to its conversation (the `chat_block_detail`
    /// path — seq is a global rowid, so the scope check keeps a workspace from
    /// reading another's transcript).
    pub fn get_entry(&self, conversation_id: &str, seq: i64) -> Result<Option<Entry>, String> {
        Ok(self
            .query_entries(
                "SELECT seq, data FROM entries WHERE conversation_id = ?1 AND seq = ?2",
                params![conversation_id, seq],
            )?
            .pop())
    }

    fn query_entries(&self, sql: &str, p: impl rusqlite::Params) -> Result<Vec<Entry>, String> {
        let mut stmt = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(p, |r| {
                let seq: i64 = r.get(0)?;
                let data: String = r.get(1)?;
                Ok((seq, data))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, data) = row.map_err(|e| e.to_string())?;
            let mut entry: Entry = serde_json::from_str(&data).map_err(|e| e.to_string())?;
            entry.set_seq(seq); // the column is authoritative
            out.push(entry);
        }
        out.reverse(); // DESC query -> ascending result
        Ok(out)
    }

    /// On startup, any assistant turn left mid-flight (non-terminal) can never
    /// resume, so mark it Failed — otherwise the UI shows a permanent spinner.
    /// Returns how many turns were repaired.
    pub fn fail_active_turns(&self) -> Result<usize, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT seq, data FROM entries WHERE kind = 'assistant' AND status IN ('queued','streaming','awaitingPermission')")
            .map_err(|e| e.to_string())?;
        let pending: Vec<(i64, String)> = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        drop(stmt);
        let mut n = 0;
        for (seq, data) in pending {
            let mut entry: Entry = serde_json::from_str(&data).map_err(|e| e.to_string())?;
            if let Entry::Assistant(a) = &mut entry {
                a.status = TurnStatus::Failed;
                a.summary = crate::chat::model::compute_collapse(&a.blocks, true);
                entry.set_seq(seq);
                self.update_entry(&entry)?;
                n += 1;
            }
        }
        Ok(n)
    }
}

/// Row size above which `oversized_seqs` reports an entry for repair.
const REPAIR_MIN_BYTES: i64 = 256 * 1024;

/// The serde-derived wire string of a unit enum variant (the same string the
/// entry's JSON blob uses, so the queryable columns can never drift from it).
/// Pick the session to resume from engine-session rows `(acp_session_id,
/// reason, started_at)` sorted newest first, given when the last real message
/// was written. Rules: no messages → nothing to resume; the newest session was
/// a "cleared" opened after the last message → the user wants fresh context;
/// otherwise the newest session that started before the last message ran it.
/// If every row started after the last message (the turn was queued before the
/// first engine came up), the oldest session is the one that ran it.
fn pick_resume(rows: &[(String, String, i64)], last_msg_at: Option<i64>) -> Option<String> {
    let last = last_msg_at?;
    let newest = rows.first()?;
    if newest.1 == "cleared" && newest.2 > last {
        return None;
    }
    rows.iter().find(|r| r.2 <= last).or(rows.last()).map(|r| r.0.clone())
}

fn enum_str<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|s| s.as_str().map(str::to_string)).unwrap_or_default()
}

/// Column values (kind, status, origin, created_at) derived from an entry.
fn entry_columns(entry: &Entry) -> (&'static str, Option<String>, Option<String>, i64) {
    match entry {
        Entry::User(e) => ("user", None, Some(enum_str(&e.origin)), e.created_at),
        Entry::Assistant(e) => ("assistant", Some(enum_str(&e.status)), Some(enum_str(&e.origin)), e.started_at),
        Entry::System(e) => ("system", None, None, e.created_at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::model::{AssistantEntry, Block, CollapseSummary, SystemEntry, SystemKind, TurnOrigin, UserEntry};

    fn conv(db: &ChatDb) -> Conversation {
        let c = Conversation {
            id: "conv-1".into(),
            workspace_id: "ws-1".into(),
            created_at: 100,
            active_engine_session: None,
        };
        db.create_conversation(&c).unwrap();
        c
    }

    fn user(id: &str, display: &str, sent: &str) -> Entry {
        Entry::User(UserEntry {
            seq: 0,
            entry_id: id.into(),
            display: display.into(),
            sent: sent.into(),
            attachments: vec![],
            model: None,
            variant: None,
            agent: None,
            origin: TurnOrigin::User,
            created_at: 1,
        })
    }

    fn assistant(id: &str, status: TurnStatus, blocks: Vec<Block>) -> Entry {
        Entry::Assistant(AssistantEntry {
            seq: 0,
            entry_id: id.into(),
            status,
            origin: TurnOrigin::User,
            blocks,
            summary: CollapseSummary::default(),
            usage: None,
            started_at: 2,
            ended_at: None,
        })
    }

    #[test]
    fn create_and_get_conversation() {
        let db = ChatDb::open_in_memory().unwrap();
        assert!(db.get_conversation("ws-1").unwrap().is_none());
        let c = conv(&db);
        let got = db.get_conversation("ws-1").unwrap().unwrap();
        assert_eq!(got.id, c.id);
        assert_eq!(got.workspace_id, "ws-1");
    }

    #[test]
    fn insert_assigns_monotonic_seq_and_reads_back_ascending() {
        let db = ChatDb::open_in_memory().unwrap();
        conv(&db);
        let s1 = db.insert_entry("conv-1", &user("u1", "hi", "hi")).unwrap();
        let s2 = db.insert_entry("conv-1", &assistant("a1", TurnStatus::Completed, vec![])).unwrap();
        let s3 = db.insert_entry("conv-1", &user("u2", "again", "again")).unwrap();
        assert!(s1 < s2 && s2 < s3);
        let entries = db.recent_entries("conv-1", 10).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].entry_id(), "u1");
        assert_eq!(entries[2].entry_id(), "u2");
        // seq comes from the column, not the stale in-memory placeholder
        assert_eq!(entries[0].seq(), s1);
        assert_eq!(entries[2].seq(), s3);
    }

    #[test]
    fn pagination_before_cursor() {
        let db = ChatDb::open_in_memory().unwrap();
        conv(&db);
        let mut seqs = vec![];
        for i in 0..5 {
            seqs.push(db.insert_entry("conv-1", &user(&format!("u{i}"), "x", "x")).unwrap());
        }
        // newest 2
        let recent = db.recent_entries("conv-1", 2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].entry_id(), "u3");
        assert_eq!(recent[1].entry_id(), "u4");
        // older page before the oldest-shown
        let older = db.entries_before("conv-1", recent[0].seq(), 10).unwrap();
        assert_eq!(older.len(), 3);
        assert_eq!(older[0].entry_id(), "u0");
        assert_eq!(older[2].entry_id(), "u2");
    }

    #[test]
    fn update_entry_persists_new_state() {
        let db = ChatDb::open_in_memory().unwrap();
        conv(&db);
        let seq = db.insert_entry("conv-1", &assistant("a1", TurnStatus::Streaming, vec![])).unwrap();
        let usage = crate::chat::model::UsageInfo {
            input: Some(1200),
            output: Some(340),
            reasoning: None,
            cache_read: Some(9000),
            cache_write: None,
        };
        let updated = Entry::Assistant(AssistantEntry {
            seq,
            entry_id: "a1".into(),
            status: TurnStatus::Completed,
            origin: TurnOrigin::User,
            blocks: vec![Block::Text { block_id: "t1".into(), text: "hello".into() }],
            summary: CollapseSummary { collapsed: true, headline: "Responded".into(), ..Default::default() },
            usage: Some(usage.clone()),
            started_at: 2,
            ended_at: Some(9),
        });
        db.update_entry(&updated).unwrap();
        let back = db.recent_entries("conv-1", 10).unwrap();
        match &back[0] {
            Entry::Assistant(a) => {
                assert_eq!(a.status, TurnStatus::Completed);
                assert_eq!(a.blocks.len(), 1);
                assert!(a.summary.collapsed);
                // usage rides the entry's JSON blob through SQLite unchanged
                assert_eq!(a.usage.as_ref(), Some(&usage));
            }
            _ => panic!("expected assistant"),
        }
    }

    #[test]
    fn engine_sessions_span_a_conversation() {
        let db = ChatDb::open_in_memory().unwrap();
        conv(&db);
        assert!(!db.has_engine_sessions("conv-1").unwrap());
        db.add_engine_session("conv-1", "acp-a", "opencode", SessionReason::Started, 10).unwrap();
        db.add_engine_session("conv-1", "acp-b", "opencode", SessionReason::Compacted, 20).unwrap();
        assert!(db.has_engine_sessions("conv-1").unwrap());
        // conversation now points at the newest engine session
        let c = db.get_conversation("ws-1").unwrap().unwrap();
        assert_eq!(c.active_engine_session.as_deref(), Some("acp-b"));
    }

    #[test]
    fn fail_active_turns_repairs_interrupted() {
        let db = ChatDb::open_in_memory().unwrap();
        conv(&db);
        db.insert_entry("conv-1", &assistant("a1", TurnStatus::Streaming, vec![])).unwrap();
        db.insert_entry("conv-1", &assistant("a2", TurnStatus::Completed, vec![])).unwrap();
        db.insert_entry("conv-1", &user("u1", "x", "x")).unwrap();
        db.insert_entry(
            "conv-1",
            &Entry::System(SystemEntry {
                seq: 0,
                entry_id: "s1".into(),
                kind: SystemKind::Info,
                text: "note".into(),
                created_at: 1,
                steps: Vec::new(),
                action: None,
            }),
        )
        .unwrap();
        let n = db.fail_active_turns().unwrap();
        assert_eq!(n, 1);
        let entries = db.recent_entries("conv-1", 10).unwrap();
        match entries.iter().find(|e| e.entry_id() == "a1").unwrap() {
            Entry::Assistant(a) => assert_eq!(a.status, TurnStatus::Failed),
            _ => panic!(),
        }
        // untouched
        match entries.iter().find(|e| e.entry_id() == "a2").unwrap() {
            Entry::Assistant(a) => assert_eq!(a.status, TurnStatus::Completed),
            _ => panic!(),
        }
    }

    #[test]
    fn durable_across_reopen() {
        let dir = std::env::temp_dir().join(format!("branchlab-chat-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.db");
        {
            let db = ChatDb::open(&path).unwrap();
            conv(&db);
            db.insert_entry("conv-1", &user("u1", "persist me", "persist me")).unwrap();
        }
        {
            let db = ChatDb::open(&path).unwrap();
            let entries = db.recent_entries("conv-1", 10).unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].entry_id(), "u1");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_shrinks_oversized_entries_and_truncates_the_wal() {
        use crate::chat::model::{ToolBlock, ToolStatus};
        let dir = std::env::temp_dir().join(format!("branchlab-chat-repair-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.db");
        let wal = dir.join("chat.db-wal");
        let diagnostics = serde_json::json!({ "src/a.rs": vec!["error: x"; 40_000] });
        let fat = Block::Tool(Box::new(ToolBlock {
            block_id: "b1".into(),
            call_id: "c1".into(),
            name: "edit".into(),
            title: None,
            status: ToolStatus::Completed,
            input: serde_json::json!({ "filePath": "src/a.rs" }),
            output: Some("ok".into()),
            diff: None,
            locations: vec![],
            raw_output: Some(serde_json::json!({ "exitCode": 0, "metadata": { "diagnostics": diagnostics } })),
            started_at: None,
            ended_at: None,
            subagent: None,
            summary: None,
            light: false,
        }));
        let size = |db: &ChatDb| -> i64 {
            db.conn.query_row("SELECT length(data) FROM entries WHERE entry_id = 'a1'", [], |r| r.get(0)).unwrap()
        };
        {
            let db = ChatDb::open(&path).unwrap();
            conv(&db);
            db.insert_entry("conv-1", &assistant("a1", TurnStatus::Completed, vec![fat])).unwrap();
            assert!(size(&db) > REPAIR_MIN_BYTES, "fixture must exceed the repair threshold");
            assert!(std::fs::metadata(&wal).unwrap().len() > 0, "the insert lives in the WAL");
        }
        let db = ChatDb::open(&path).unwrap();
        // The background job in `ChatManager::new` runs exactly this sequence.
        let seqs = db.oversized_seqs().unwrap();
        assert_eq!(seqs.len(), 1);
        let saved: u64 = seqs.iter().map(|&s| db.repair_entry(s).unwrap()).sum();
        assert!(saved > 0);
        db.compact(saved).unwrap();
        assert!(size(&db) < REPAIR_MIN_BYTES, "diagnostics stripped");
        assert!(db.oversized_seqs().unwrap().is_empty(), "nothing left to repair");
        assert_eq!(std::fs::metadata(&wal).unwrap().len(), 0, "WAL truncated by compact");
        match &db.recent_entries("conv-1", 1).unwrap()[0] {
            Entry::Assistant(a) => match &a.blocks[0] {
                Block::Tool(t) => {
                    assert_eq!(t.raw_output, Some(serde_json::json!({ "exitCode": 0, "metadata": {} })));
                    assert_eq!(t.output.as_deref(), Some("ok"), "the rest of the block is intact");
                }
                _ => panic!("expected tool"),
            },
            _ => panic!("expected assistant"),
        }
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Perf rig against a real chat.db copy (never the live one):
    /// `BL_BENCH_DB=/path/copy.db cargo test --lib bench_open -- --ignored --nocapture`.
    /// Times what `chat_open` does for the heaviest known conversation: open
    /// (incl. any repair), the page read, and the JSON that IPC ships.
    #[test]
    #[ignore]
    fn bench_open() {
        let Ok(path) = std::env::var("BL_BENCH_DB") else { return };
        let conv = std::env::var("BL_BENCH_CONV").unwrap_or_else(|_| "01M1XRDXE5JKNVFVSMZZ8SDDSG".into());
        let size = |suffix: &str| std::fs::metadata(format!("{path}{suffix}")).map(|m| m.len()).unwrap_or(0);
        eprintln!("file before: db={} wal={}", size(""), size("-wal"));
        let t = std::time::Instant::now();
        let db = ChatDb::open(Path::new(&path)).unwrap();
        eprintln!("open (first): {} ms", t.elapsed().as_millis());
        let t = std::time::Instant::now();
        let seqs = db.oversized_seqs().unwrap();
        let saved: u64 = seqs.iter().map(|&s| db.repair_entry(s).unwrap()).sum();
        db.compact(saved).unwrap();
        eprintln!(
            "background repair: {} rows, saved {saved} bytes in {} ms; file after: db={} wal={}",
            seqs.len(),
            t.elapsed().as_millis(),
            size(""),
            size("-wal")
        );
        drop(db);
        let t = std::time::Instant::now();
        let db = ChatDb::open(Path::new(&path)).unwrap();
        eprintln!("open (second): {} ms", t.elapsed().as_millis());
        let t = std::time::Instant::now();
        let entries = db.recent_entries(&conv, 50).unwrap();
        let blocks: usize = entries.iter().map(|e| if let Entry::Assistant(a) = e { a.blocks.len() } else { 0 }).sum();
        eprintln!("recent_entries(50): {} ms, {} entries, {} blocks", t.elapsed().as_millis(), entries.len(), blocks);
        let t = std::time::Instant::now();
        let full = serde_json::to_string(&entries).unwrap();
        eprintln!("to_string full: {} ms, {} bytes", t.elapsed().as_millis(), full.len());
        let mut entries = entries;
        let t = std::time::Instant::now();
        crate::chat::model::lighten_entries(&mut entries);
        let light = serde_json::to_string(&entries).unwrap();
        eprintln!("lighten + to_string light: {} ms, {} bytes", t.elapsed().as_millis(), light.len());
    }

    #[test]
    fn pick_resume_prefers_the_session_that_ran_the_last_message() {
        let r = |id: &str, reason: &str, at: i64| (id.to_string(), reason.to_string(), at);
        // Legacy shape: real turn in s1, then three empty relaunch sessions.
        let rows =
            vec![r("s4", "reloaded", 400), r("s3", "reloaded", 300), r("s2", "reloaded", 200), r("s1", "started", 100)];
        assert_eq!(pick_resume(&rows, Some(150)).as_deref(), Some("s1"));
        // Message after the newest session → that session ran it.
        assert_eq!(pick_resume(&rows, Some(450)).as_deref(), Some("s4"));
        // No messages yet → nothing to resume.
        assert_eq!(pick_resume(&rows, None), None);
        // Cleared after the last message → honor the clear.
        let cleared = vec![r("s2", "cleared", 200), r("s1", "started", 100)];
        assert_eq!(pick_resume(&cleared, Some(150)), None);
        // Cleared, then a message in the new session → resume it.
        assert_eq!(pick_resume(&cleared, Some(250)).as_deref(), Some("s2"));
        // Turn queued before the first engine came up → the oldest ran it.
        let held = vec![r("s2", "reloaded", 300), r("s1", "started", 200)];
        assert_eq!(pick_resume(&held, Some(100)).as_deref(), Some("s1"));
    }
}
