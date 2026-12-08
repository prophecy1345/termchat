//! Relay storage on disk (ADR-005, ADR-023): queues, their prekeys and
//! undelivered envelopes.
//!
//! Deliberately absent: users, keys of people, senders, IPs. A queue is two
//! random IDs and the SHA-256 of its owner's token. Every call takes `now`
//! (unix seconds) so expiry is testable.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use termchat_proto::{Envelope, QueueId, QueueToken, SignedKey};

pub type Result<T> = rusqlite::Result<T>;

/// Version 3: anonymous queues (ADR-023). Older files held accounts, keys and
/// who wrote to whom; they are erased, not migrated. Version 4 adds groups
/// (ADR-027) and keeps everything of version 3. Version 5 keeps each queue's
/// envelope count and bytes beside it (audit 2026-12-06, finding 4).
const VERSION: i64 = 5;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS groups (
    id BLOB PRIMARY KEY,
    send_id BLOB NOT NULL UNIQUE,
    token_hash BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS queues (
    recv_id BLOB PRIMARY KEY,
    send_id BLOB NOT NULL UNIQUE,
    token_hash BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    push TEXT,
    fallback_key BLOB,
    fallback_sig BLOB,
    fallback_used INTEGER NOT NULL DEFAULT 0,
    grp BLOB REFERENCES groups(id) ON DELETE CASCADE,
    envelopes INTEGER NOT NULL DEFAULT 0,
    bytes INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS queues_grp ON queues(grp);
CREATE INDEX IF NOT EXISTS queues_seen ON queues(last_seen);
CREATE INDEX IF NOT EXISTS queues_created ON queues(created_at);
CREATE TABLE IF NOT EXISTS prekeys (
    id INTEGER PRIMARY KEY,
    queue BLOB NOT NULL REFERENCES queues(recv_id) ON DELETE CASCADE,
    key BLOB NOT NULL,
    sig BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS prekeys_queue ON prekeys(queue, id);
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY,
    queue BLOB NOT NULL REFERENCES queues(recv_id) ON DELETE CASCADE,
    envelope BLOB NOT NULL,
    size INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS messages_queue ON messages(queue, id);
CREATE INDEX IF NOT EXISTS messages_created ON messages(created_at);
-- A send checks its queue's size under the relay's lock: kept here, in the
-- statement that adds or drops the envelope, never summed again.
CREATE TRIGGER IF NOT EXISTS messages_in AFTER INSERT ON messages BEGIN
    UPDATE queues SET envelopes = envelopes + 1, bytes = bytes + NEW.size
    WHERE recv_id = NEW.queue;
END;
CREATE TRIGGER IF NOT EXISTS messages_out AFTER DELETE ON messages BEGIN
    UPDATE queues SET envelopes = envelopes - 1, bytes = bytes - OLD.size
    WHERE recv_id = OLD.queue;
END;
";

pub struct Db {
    conn: Connection,
    /// Sum of queued envelope sizes, kept here instead of summing on every send.
    queue_bytes: u64,
    /// ADR-055 B: bytes in queues younger than `young_queue_age`; recounted by `cleanup`.
    young_bytes: u64,
    /// Last envelope id handed out. SQLite alone gives `max(id) + 1`, so an
    /// emptied queue starts again at 1, and a connection that already got
    /// ids up to N in its subscribe pages would skip the live ones (lib.rs).
    /// Kept here, ids only grow while the relay runs; a restart drops every
    /// connection, so starting over from the table then is safe.
    last_id: u64,
}

pub struct Queued {
    pub id: u64,
    pub envelope: Envelope,
}

pub fn token_hash(token: &QueueToken) -> [u8; 32] {
    Sha256::digest(token).into()
}

/// Constant time: how long a wrong token takes must not tell how close it was.
fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Db {
    /// `None` keeps everything in memory (tests).
    pub fn open(path: Option<&Path>) -> Result<Self> {
        // File permissions come from the umask set in `main` (0600 for the WAL too).
        let conn = match path {
            Some(p) => Connection::open(p)?,
            None => Connection::open_in_memory()?,
        };
        // auto_vacuum must be set before the first table exists.
        // synchronous = NORMAL: in WAL mode an fsync per checkpoint, not per
        // transaction, so a client cannot turn every frame into a disk flush
        // under the global lock (ADR-005). A power cut may lose the last
        // transactions; the file itself stays consistent.
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )?;
        let mut version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let has = |sql: &str| {
            conn.query_row(sql, [], |r| r.get::<_, i64>(0))
                .map(|n| n > 0)
        };
        if version < 3 {
            // ADR-023: nothing of the account era survives, and VACUUM
            // rewrites the file so its old pages are gone too.
            conn.execute_batch(&format!(
                "DROP TABLE IF EXISTS queue; DROP TABLE IF EXISTS prekeys; DROP TABLE IF EXISTS accounts;
                 VACUUM; PRAGMA user_version = {VERSION};"
            ))?;
        } else if version == 3 {
            // ADR-027: groups join; every queue stays. One transaction, and
            // what a relay before it left done halfway is not done again
            // (audit 2026-11-30 G6).
            let groups =
                has("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'groups'")?;
            let grp = has("SELECT COUNT(*) FROM pragma_table_info('queues') WHERE name = 'grp'")?;
            let mut steps = String::from("BEGIN;");
            if !groups {
                steps += "CREATE TABLE groups (id BLOB PRIMARY KEY, send_id BLOB NOT NULL UNIQUE,
                     token_hash BLOB NOT NULL, created_at INTEGER NOT NULL, last_seen INTEGER NOT NULL);";
            }
            if !grp {
                steps += "ALTER TABLE queues ADD COLUMN grp BLOB REFERENCES groups(id) ON DELETE CASCADE;";
            }
            conn.execute_batch(&format!("{steps} PRAGMA user_version = 4; COMMIT;"))?;
            version = 4;
        }
        if version == 4 {
            // The counters start from what waits now; the triggers in SCHEMA
            // keep them from here. One transaction with the version.
            let mut steps = String::from(
                "BEGIN; ALTER TABLE queues ADD COLUMN envelopes INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE queues ADD COLUMN bytes INTEGER NOT NULL DEFAULT 0;",
            );
            if has("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'messages'")?
            {
                steps += "UPDATE queues SET
                     envelopes = (SELECT COUNT(*) FROM messages WHERE queue = recv_id),
                     bytes = (SELECT COALESCE(SUM(size), 0) FROM messages WHERE queue = recv_id);";
            }
            conn.execute_batch(&format!("{steps} PRAGMA user_version = {VERSION}; COMMIT;"))?;
        }
        conn.execute_batch(SCHEMA)?;
        let (queue_bytes, last_id): (i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(size), 0), COALESCE(MAX(id), 0) FROM messages",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Self {
            conn,
            queue_bytes: queue_bytes as u64,
            young_bytes: 0,
            last_id: last_id as u64,
        })
    }

    /// A queue; with `group`, a reader of that group: an ordinary queue of
    /// its own.
    pub fn create(
        &self,
        recv_id: &QueueId,
        send_id: &QueueId,
        token: &QueueToken,
        now: i64,
        group: Option<&QueueId>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO queues (recv_id, send_id, token_hash, created_at, last_seen, grp) VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            params![recv_id, send_id, token_hash(token), now, group],
        )?;
        Ok(())
    }

    /// Whether `token` opens the queue. An unknown queue and a wrong token
    /// look the same to the caller.
    pub fn owns(&self, recv_id: &QueueId, token: &QueueToken) -> Result<bool> {
        let stored: Option<[u8; 32]> = self
            .conn
            .query_row(
                "SELECT token_hash FROM queues WHERE recv_id = ?",
                [recv_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(stored.is_some_and(|h| same(&h, &token_hash(token))))
    }

    /// The queue that `send_id` writes to.
    pub fn recv_id(&self, send_id: &QueueId) -> Result<Option<QueueId>> {
        self.conn
            .query_row(
                "SELECT recv_id FROM queues WHERE send_id = ?",
                [send_id],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn touch(&self, recv_id: &QueueId, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE queues SET last_seen = ? WHERE recv_id = ?",
            params![now, recv_id],
        )?;
        Ok(())
    }

    /// Forgets the queue with its prekeys and envelopes.
    pub fn delete(&mut self, recv_id: &QueueId) -> Result<()> {
        let freed: i64 = self
            .conn
            .query_row(
                "SELECT bytes FROM queues WHERE recv_id = ?",
                [recv_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        self.conn
            .execute("DELETE FROM queues WHERE recv_id = ?", [recv_id])?;
        self.queue_bytes = self.queue_bytes.saturating_sub(freed as u64);
        Ok(())
    }

    /// Adds one-time keys (keeping the newest `keep`) and replaces the fallback key.
    pub fn publish(
        &self,
        queue: &QueueId,
        one_time: &[SignedKey],
        fallback: Option<&SignedKey>,
        keep: usize,
    ) -> Result<()> {
        for k in one_time {
            self.conn.execute(
                "INSERT INTO prekeys (queue, key, sig) VALUES (?, ?, ?)",
                params![queue, k.key, k.signature.as_slice()],
            )?;
        }
        self.conn.execute(
            "DELETE FROM prekeys WHERE queue = ?1 AND id NOT IN
             (SELECT id FROM prekeys WHERE queue = ?1 ORDER BY id DESC LIMIT ?2)",
            params![queue, keep as i64],
        )?;
        if let Some(k) = fallback {
            self.conn.execute(
                "UPDATE queues SET fallback_key = ?, fallback_sig = ?, fallback_used = 0 WHERE recv_id = ?",
                params![k.key, k.signature.as_slice(), queue],
            )?;
        }
        Ok(())
    }

    /// One-time keys left and whether the fallback key was handed out.
    pub fn key_count(&self, queue: &QueueId) -> Result<(u32, bool)> {
        self.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM prekeys WHERE queue = ?1), fallback_used FROM queues WHERE recv_id = ?1",
            [queue],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    /// Oldest one-time key (removed), or the fallback key if none or not allowed.
    /// A contact queue has no fallback key (ADR-023), so it answers `None` then.
    pub fn claim(&self, queue: &QueueId, one_time_allowed: bool) -> Result<Option<SignedKey>> {
        if one_time_allowed {
            let row: Option<(i64, [u8; 32], Vec<u8>)> = self
                .conn
                .query_row(
                    "SELECT id, key, sig FROM prekeys WHERE queue = ? ORDER BY id LIMIT 1",
                    [queue],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((id, key, sig)) = row {
                self.conn
                    .execute("DELETE FROM prekeys WHERE id = ?", [id])?;
                return Ok(signed(key, &sig));
            }
        }
        let fallback = self
            .conn
            .query_row(
                "SELECT fallback_key, fallback_sig FROM queues WHERE recv_id = ?",
                [queue],
                |r| {
                    let key: Option<[u8; 32]> = r.get(0)?;
                    let sig: Option<Vec<u8>> = r.get(1)?;
                    Ok(key.zip(sig).and_then(|(k, s)| signed(k, &s)))
                },
            )
            .optional()?
            .flatten();
        if fallback.is_some() {
            self.conn.execute(
                "UPDATE queues SET fallback_used = 1 WHERE recv_id = ?",
                [queue],
            )?;
        }
        Ok(fallback)
    }

    /// Envelopes and bytes waiting in the queue.
    /// Only an invite queue has a fallback key (ADR-023): strangers write to it.
    pub fn is_invite(&self, queue: &QueueId) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT fallback_key IS NOT NULL FROM queues WHERE recv_id = ?",
                [queue],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Envelopes and bytes waiting in `queue`, and when it was created.
    pub fn queue_stats(&self, queue: &QueueId) -> Result<(usize, u64, i64)> {
        Ok(self
            .conn
            .query_row(
                "SELECT envelopes, bytes, created_at FROM queues WHERE recv_id = ?",
                [queue],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as usize,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?
            .unwrap_or((0, 0, 0)))
    }

    pub fn young_queue_bytes(&self) -> u64 {
        self.young_bytes
    }

    /// An envelope went into a young queue.
    pub fn count_young(&mut self, size: u64) {
        self.young_bytes += size;
    }

    /// Bytes in queues created after `since`, from each queue's kept byte
    /// count, not its envelopes (audit 2026-12-06b, finding 9).
    /// shortcut: deliveries are not taken off between recounts (every 10
    /// minutes), so the count errs high; on a relay moving more than the pool
    /// (2 GiB) through young queues in 10 minutes, subtract on `delete` instead.
    pub fn recount_young(&mut self, since: i64) -> Result<()> {
        self.young_bytes = self.conn.query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM queues WHERE created_at > ?",
            [since],
            |r| r.get::<_, i64>(0),
        )? as u64;
        Ok(())
    }

    pub fn total_queue_bytes(&self) -> u64 {
        self.queue_bytes
    }

    /// One transaction around several writes (a group's fan-out).
    pub fn begin(&self) -> Result<()> {
        self.conn.execute_batch("BEGIN")
    }

    pub fn commit(&self) -> Result<()> {
        self.conn.execute_batch("COMMIT")
    }

    /// Undoes an open transaction; nothing to undo is fine.
    pub fn rollback(&self) {
        let _ = self.conn.execute_batch("ROLLBACK");
    }

    pub fn enqueue(&mut self, queue: &QueueId, envelope: &Envelope, now: i64) -> Result<u64> {
        let size = envelope.body.len();
        let id = self.last_id + 1;
        self.conn.execute(
            "INSERT INTO messages (id, queue, envelope, size, created_at) VALUES (?, ?, ?, ?, ?)",
            params![id as i64, queue, envelope.encode(), size as i64, now],
        )?;
        self.last_id = id;
        self.queue_bytes += size as u64;
        Ok(id)
    }

    /// Up to `limit` envelopes with an id above `after`, oldest first, and the
    /// id to continue from. A whole queue is 10 MiB: a connection holds one
    /// page of it at a time, not all of it.
    pub fn queued_after(
        &self,
        queue: &QueueId,
        after: u64,
        limit: usize,
    ) -> Result<(Vec<Queued>, u64)> {
        let mut stmt = self.conn.prepare(
            "SELECT id, envelope FROM messages WHERE queue = ? AND id > ? ORDER BY id LIMIT ?",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt.query_map(params![queue, after as i64, limit], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = Vec::new();
        let mut last = after;
        for row in rows {
            let (id, bytes) = row?;
            last = id as u64;
            // Written by us, so it decodes; skip rather than fail if the file was tampered with.
            if let Ok(envelope) = Envelope::decode(&bytes) {
                out.push(Queued {
                    id: id as u64,
                    envelope,
                });
            }
        }
        Ok((out, last))
    }

    /// Deletes a delivered envelope, only from the queue it was in.
    pub fn ack(&mut self, queue: &QueueId, id: u64) -> Result<()> {
        let size: Option<i64> = self
            .conn
            .query_row(
                "DELETE FROM messages WHERE id = ? AND queue = ? RETURNING size",
                params![id as i64, queue],
                |r| r.get(0),
            )
            .optional()?;
        self.queue_bytes = self.queue_bytes.saturating_sub(size.unwrap_or(0) as u64);
        Ok(())
    }

    /// Stores or forgets the push endpoint; it goes with the queue (ADR-012).
    pub fn set_push(&self, queue: &QueueId, endpoint: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE queues SET push = ? WHERE recv_id = ?",
            params![endpoint, queue],
        )?;
        Ok(())
    }

    pub fn push(&self, queue: &QueueId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT push FROM queues WHERE recv_id = ?", [queue], |r| {
                r.get(0)
            })
            .optional()?
            .flatten())
    }

    /// A group queue (ADR-027): what is sent to `send_id` goes to each of its readers.
    pub fn create_group(
        &self,
        id: &QueueId,
        send_id: &QueueId,
        token: &QueueToken,
        now: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO groups (id, send_id, token_hash, created_at, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)",
            params![id, send_id, token_hash(token), now],
        )?;
        Ok(())
    }

    /// Whether `token` is the admin's for group `id`; an unknown group looks the same.
    pub fn owns_group(&self, id: &QueueId, token: &QueueToken) -> Result<bool> {
        let stored: Option<[u8; 32]> = self
            .conn
            .query_row("SELECT token_hash FROM groups WHERE id = ?", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(stored.is_some_and(|h| same(&h, &token_hash(token))))
    }

    /// The group that `send_id` writes to, touched as used.
    pub fn group_of(&self, send_id: &QueueId, now: i64) -> Result<Option<QueueId>> {
        let id: Option<QueueId> = self
            .conn
            .query_row("SELECT id FROM groups WHERE send_id = ?", [send_id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(id) = &id {
            self.conn.execute(
                "UPDATE groups SET last_seen = ? WHERE id = ?",
                params![now, id],
            )?;
        }
        Ok(id)
    }

    pub fn readers(&self, group: &QueueId) -> Result<Vec<QueueId>> {
        self.conn
            .prepare("SELECT recv_id FROM queues WHERE grp = ?")?
            .query_map([group], |r| r.get(0))?
            .collect()
    }

    /// Whether `recv_id` is a reader of `group`.
    pub fn is_reader(&self, group: &QueueId, recv_id: &QueueId) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM queues WHERE recv_id = ? AND grp = ?",
                params![recv_id, group],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
    }

    /// Forgets the group and every reader with what waits for them.
    pub fn delete_group(&mut self, id: &QueueId) -> Result<()> {
        let freed: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM queues WHERE grp = ?",
            [id],
            |r| r.get(0),
        )?;
        self.conn.execute("DELETE FROM groups WHERE id = ?", [id])?;
        self.queue_bytes = self.queue_bytes.saturating_sub(freed as u64);
        Ok(())
    }

    /// Marks every queue in `ids` as seen at `now`, in one transaction.
    pub fn touch_all(&mut self, ids: &[QueueId], now: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute(
                "UPDATE queues SET last_seen = ? WHERE recv_id = ?",
                params![now, id],
            )?;
        }
        tx.commit()
    }

    /// Drops up to `batch` envelopes older than `queue_ttl` (seconds); how
    /// many went. Small batches let the relay serve others in between.
    pub fn expire_envelopes(&mut self, now: i64, queue_ttl: i64, batch: usize) -> Result<usize> {
        let mut stmt = self.conn.prepare_cached(
            "DELETE FROM messages WHERE id IN
                 (SELECT id FROM messages WHERE created_at < ?1 LIMIT ?2) RETURNING size",
        )?;
        let sizes = stmt
            .query_map(params![now - queue_ttl, batch as i64], |r| {
                r.get::<_, i64>(0)
            })?
            .collect::<Result<Vec<_>>>()?;
        let freed: i64 = sizes.iter().sum();
        self.queue_bytes = self.queue_bytes.saturating_sub(freed as u64);
        Ok(sizes.len())
    }

    /// Drops up to `batch` queues unseen for `idle_ttl` (seconds) with what
    /// waits in them; how many went. Found by `last_seen`, counted by queue:
    /// no scan of all messages (audit 2026-11-30 G9).
    pub fn expire_queues(&mut self, now: i64, idle_ttl: i64, batch: usize) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let ids = tx
            .prepare_cached("SELECT recv_id FROM queues WHERE last_seen < ? LIMIT ?")?
            .query_map(params![now - idle_ttl, batch as i64], |r| {
                r.get::<_, Vec<u8>>(0)
            })?
            .collect::<Result<Vec<_>>>()?;
        let mut freed = 0i64;
        for id in &ids {
            freed += tx.query_row("SELECT bytes FROM queues WHERE recv_id = ?", [id], |r| {
                r.get::<_, i64>(0)
            })?;
            tx.execute("DELETE FROM queues WHERE recv_id = ?", [id])?;
        }
        tx.commit()?;
        self.queue_bytes = self.queue_bytes.saturating_sub(freed as u64);
        Ok(ids.len())
    }

    /// Drops groups no reader still uses, then gives the freed pages back
    /// so old ciphertext does not linger in the file.
    pub fn expire_groups(&mut self, now: i64, idle_ttl: i64) -> Result<()> {
        // A quiet group lives on while any reader still comes by.
        self.conn.execute(
            "DELETE FROM groups WHERE last_seen < ?1 AND NOT EXISTS
                 (SELECT 1 FROM queues WHERE grp = groups.id AND last_seen >= ?1)",
            [now - idle_ttl],
        )?;
        Ok(())
    }

    /// Gives up to `pages` free pages back to the file system; whether
    /// more could go. In steps, so the lock is not held for all of them
    /// after a large cleanup (audit 2026-11-30c G13). A file made without
    /// incremental auto-vacuum frees nothing: then `false`, never a loop.
    pub fn vacuum_some(&mut self, pages: u32) -> Result<bool> {
        let free =
            |c: &Connection| c.query_row("PRAGMA freelist_count", [], |r| r.get::<_, i64>(0));
        let before = free(&self.conn)?;
        // Each row read frees one page: read them all (audit 2026-11-30d, 7).
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA incremental_vacuum({pages})"))?;
        let mut rows = stmt.query([])?;
        while rows.next()?.is_some() {}
        drop(rows);
        drop(stmt);
        let after = free(&self.conn)?;
        Ok(after > 0 && after < before)
    }
}

fn signed(key: [u8; 32], sig: &[u8]) -> Option<SignedKey> {
    Some(SignedKey {
        key,
        signature: sig.try_into().ok()?,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn queued(db: &Db, queue: &QueueId) -> Result<Vec<Queued>> {
        Ok(db.queued_after(queue, 0, usize::MAX)?.0)
    }

    /// Codex review 2026-12-05, 9: the young-queue recount, under the relay's
    /// lock, reads young queues, not every stored envelope; audit
    /// 2026-12-06b, 9: and not their envelopes either.
    #[test]
    fn young_recount_reads_only_young_queues() {
        let db = Db::open(None).unwrap();
        let plan: Vec<String> = db
            .conn
            .prepare("EXPLAIN QUERY PLAN SELECT COALESCE(SUM(bytes), 0) FROM queues WHERE created_at > ?")
            .unwrap()
            .query_map([0], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter().any(|l| l.contains("queues_created")),
            "{plan:?}"
        );
        assert!(!plan.iter().any(|l| l.starts_with("SCAN")), "{plan:?}");
    }

    fn expire(db: &mut Db, now: i64, queue_ttl: i64, idle_ttl: i64) {
        while db.expire_envelopes(now, queue_ttl, 2).unwrap() > 0 {}
        while db.expire_queues(now, idle_ttl, 2).unwrap() > 0 {}
        db.expire_groups(now, idle_ttl).unwrap();
        while db.vacuum_some(2).unwrap() {}
        // Counted as they go, the bytes still match a full sum.
        let sum: i64 = db
            .conn
            .query_row("SELECT COALESCE(SUM(size), 0) FROM messages", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(db.total_queue_bytes(), sum as u64);
    }

    const DAY: i64 = 86_400;

    fn key(n: u8) -> SignedKey {
        SignedKey {
            key: [n; 32],
            signature: [n; 64],
        }
    }

    fn env() -> Envelope {
        Envelope {
            version: termchat_proto::VERSION,
            olm_type: 1,
            body: vec![7; 100],
        }
    }

    /// Queue `n`: recv_id `[n]`, send_id `[n + 100]`, token `[n]`.
    fn queue(db: &Db, n: u8, now: i64) {
        db.create(&[n; 16], &[n + 100; 16], &[n; 32], now, None)
            .unwrap();
    }

    fn remove(path: &Path) {
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    /// ADR-055 B: the recount takes only queues created after the cut.
    #[test]
    fn young_bytes_count_only_young_queues() {
        let mut db = Db::open(None).unwrap();
        queue(&db, 1, 0);
        queue(&db, 2, 10 * DAY);
        db.enqueue(&[1; 16], &env(), 10 * DAY).unwrap();
        db.enqueue(&[2; 16], &env(), 10 * DAY).unwrap();
        db.enqueue(&[2; 16], &env(), 10 * DAY).unwrap();
        db.recount_young(3 * DAY).unwrap();
        assert_eq!(db.young_queue_bytes(), 200);
        assert_eq!(db.queue_stats(&[2; 16]).unwrap(), (2, 200, 10 * DAY));
    }

    /// Audit 2026-11-30d, finding 7: one call gives back many pages, not one.
    #[test]
    fn a_vacuum_step_frees_many_pages() {
        let path =
            std::env::temp_dir().join(format!("termchat-relay-vac-{}.db", std::process::id()));
        remove(&path);
        let mut db = Db::open(Some(&path)).unwrap();
        db.create(&[1; 16], &[101; 16], &[1; 32], 0, None).unwrap();
        let big = Envelope {
            body: vec![7; 60_000],
            ..env()
        };
        for _ in 0..100 {
            db.enqueue(&[1; 16], &big, 0).unwrap();
        }
        db.delete(&[1; 16]).unwrap();
        let free = |db: &Db| -> i64 {
            db.conn
                .query_row("PRAGMA freelist_count", [], |r| r.get(0))
                .unwrap()
        };
        let before = free(&db);
        assert!(before > 600, "{before}");
        db.vacuum_some(500).unwrap();
        assert_eq!(free(&db), before - 500);
        remove(&path);
    }

    #[test]
    fn everything_survives_reopen_and_only_the_hash_is_stored() {
        let path = std::env::temp_dir().join(format!("termchat-relay-q-{}.db", std::process::id()));
        remove(&path);
        {
            let mut db = Db::open(Some(&path)).unwrap();
            queue(&db, 1, 0);
            db.publish(&[1; 16], &[key(1), key(2)], Some(&key(9)), 100)
                .unwrap();
            db.enqueue(&[1; 16], &env(), 0).unwrap();
        }
        let mut db = Db::open(Some(&path)).unwrap();
        assert!(db.owns(&[1; 16], &[1; 32]).unwrap());
        assert!(!db.owns(&[1; 16], &[2; 32]).unwrap(), "wrong token");
        assert!(!db.owns(&[2; 16], &[1; 32]).unwrap(), "unknown queue");
        assert_eq!(db.recv_id(&[101; 16]).unwrap(), Some([1; 16]));
        assert_eq!(
            db.recv_id(&[1; 16]).unwrap(),
            None,
            "recv_id is not a send_id"
        );
        assert_eq!(db.key_count(&[1; 16]).unwrap(), (2, false));
        assert_eq!(db.total_queue_bytes(), 100);
        let stored: Vec<u8> = db
            .conn
            .query_row("SELECT token_hash FROM queues", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, token_hash(&[1; 32]));
        assert_ne!(stored, [1; 32]);

        // Only the queue an envelope is in can ack it.
        let q = queued(&db, &[1; 16]).unwrap();
        assert_eq!((q.len(), q[0].envelope.clone()), (1, env()));
        db.ack(&[2; 16], q[0].id).unwrap();
        assert_eq!(queued(&db, &[1; 16]).unwrap().len(), 1);
        db.ack(&[1; 16], q[0].id).unwrap();
        assert!(queued(&db, &[1; 16]).unwrap().is_empty());
        assert_eq!(db.total_queue_bytes(), 0);
        drop(db);
        remove(&path);
    }

    #[test]
    fn an_account_era_file_is_erased() {
        let path = std::env::temp_dir().join(format!("termchat-relay-v2-{}", std::process::id()));
        remove(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE accounts (key BLOB PRIMARY KEY, push TEXT);
                 CREATE TABLE queue (id INTEGER PRIMARY KEY, recipient BLOB, sender BLOB);
                 INSERT INTO accounts VALUES (x'0101', 'https://ntfy.sh/secret');
                 INSERT INTO queue VALUES (1, x'0101', x'0202');
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        }
        let db = Db::open(Some(&path)).unwrap();
        let tables: Vec<String> = db
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();
        assert_eq!(tables, ["groups", "messages", "prekeys", "queues"]);
        drop(db);
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes.windows(6).any(|w| w == b"secret"),
            "old rows are gone from the file, not just unlinked"
        );
        // Opening again keeps what the new schema holds.
        let db = Db::open(Some(&path)).unwrap();
        queue(&db, 1, 0);
        drop(db);
        let db = Db::open(Some(&path)).unwrap();
        assert!(db.owns(&[1; 16], &[1; 32]).unwrap());
        drop(db);
        remove(&path);
    }

    #[test]
    fn the_queue_reads_in_pages() {
        let mut db = Db::open(None).unwrap();
        queue(&db, 2, 0);
        queue(&db, 3, 0);
        for _ in 0..5 {
            db.enqueue(&[2; 16], &env(), 0).unwrap();
            db.enqueue(&[3; 16], &env(), 0).unwrap();
        }
        let (mut seen, mut after) = (Vec::new(), 0);
        loop {
            let (page, last) = db.queued_after(&[2; 16], after, 2).unwrap();
            assert!(page.len() <= 2);
            if page.is_empty() {
                break;
            }
            assert_eq!(last, page[page.len() - 1].id);
            seen.extend(page.iter().map(|q| q.id));
            after = last;
        }
        let all: Vec<u64> = queued(&db, &[2; 16])
            .unwrap()
            .iter()
            .map(|q| q.id)
            .collect();
        assert_eq!(
            (seen.len(), &seen),
            (5, &all),
            "every envelope once, in order"
        );
        assert_eq!(db.queue_stats(&[2; 16]).unwrap().0, 5);
        assert_eq!(db.queue_stats(&[2; 16]).unwrap().1, 500);
    }

    #[test]
    fn claims_oldest_first_then_fallback_and_contact_queues_have_none() {
        let db = Db::open(None).unwrap();
        queue(&db, 2, 0);
        db.publish(&[2; 16], &[key(1), key(2), key(3)], Some(&key(9)), 2)
            .unwrap();
        // Trimmed to the newest two.
        assert_eq!(db.claim(&[2; 16], true).unwrap(), Some(key(2)));
        assert_eq!(db.claim(&[2; 16], false).unwrap(), Some(key(9)));
        assert_eq!(db.key_count(&[2; 16]).unwrap(), (1, true));
        assert_eq!(db.claim(&[2; 16], true).unwrap(), Some(key(3)));
        assert_eq!(db.claim(&[2; 16], true).unwrap(), Some(key(9)));
        db.publish(&[2; 16], &[], Some(&key(8)), 2).unwrap();
        assert_eq!(db.key_count(&[2; 16]).unwrap(), (0, false));
        assert_eq!(db.claim(&[5; 16], true).unwrap(), None);

        queue(&db, 3, 0);
        db.publish(&[3; 16], &[key(4)], None, 2).unwrap();
        assert_eq!(db.claim(&[3; 16], true).unwrap(), Some(key(4)));
        assert_eq!(db.claim(&[3; 16], true).unwrap(), None);
    }

    #[test]
    fn old_envelopes_and_idle_queues_expire() {
        let mut db = Db::open(None).unwrap();
        queue(&db, 1, 0);
        queue(&db, 2, 0);
        db.enqueue(&[2; 16], &env(), 0).unwrap();
        db.enqueue(&[2; 16], &env(), 13 * DAY).unwrap();
        db.touch(&[2; 16], 80 * DAY).unwrap();

        expire(&mut db, 15 * DAY, 14 * DAY, 90 * DAY);
        assert_eq!(queued(&db, &[2; 16]).unwrap().len(), 1);
        assert_eq!(db.total_queue_bytes(), 100);
        expire(&mut db, 91 * DAY, 14 * DAY, 90 * DAY);
        assert!(!db.owns(&[1; 16], &[1; 32]).unwrap(), "idle queue removed");
        assert!(db.owns(&[2; 16], &[2; 32]).unwrap(), "seen at day 80, kept");
        assert_eq!(db.total_queue_bytes(), 0);
    }

    #[test]
    fn delete_removes_keys_envelopes_and_push() {
        let mut db = Db::open(None).unwrap();
        queue(&db, 1, 0);
        queue(&db, 2, 0);
        db.publish(&[2; 16], &[key(1)], Some(&key(2)), 10).unwrap();
        db.set_push(&[2; 16], Some("https://ntfy.sh/up1")).unwrap();
        assert_eq!(
            db.push(&[2; 16]).unwrap().as_deref(),
            Some("https://ntfy.sh/up1")
        );
        db.enqueue(&[2; 16], &env(), 0).unwrap();
        db.enqueue(&[1; 16], &env(), 0).unwrap();
        db.delete(&[2; 16]).unwrap();
        assert!(!db.owns(&[2; 16], &[2; 32]).unwrap());
        assert_eq!(db.recv_id(&[102; 16]).unwrap(), None);
        assert_eq!(db.claim(&[2; 16], true).unwrap(), None);
        assert_eq!(db.push(&[2; 16]).unwrap(), None);
        assert!(queued(&db, &[2; 16]).unwrap().is_empty());
        assert_eq!(queued(&db, &[1; 16]).unwrap().len(), 1, "other queues stay");
        assert_eq!(db.total_queue_bytes(), 100);
        db.set_push(&[1; 16], Some("https://ntfy.sh/up1")).unwrap();
        db.set_push(&[1; 16], None).unwrap();
        assert_eq!(db.push(&[1; 16]).unwrap(), None);
    }

    /// Audit 2026-11-30 F6, G6: an upgrade an older relay left halfway
    /// (groups made, version still 3) finishes on the next start.
    #[test]
    fn a_halfway_version_3_upgrade_finishes() {
        let path = std::env::temp_dir().join(format!("termchat-relay-v3h-{}", std::process::id()));
        remove(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE queues (recv_id BLOB PRIMARY KEY, send_id BLOB NOT NULL UNIQUE,
                 token_hash BLOB NOT NULL, created_at INTEGER NOT NULL, last_seen INTEGER NOT NULL,
                 push TEXT, fallback_key BLOB, fallback_sig BLOB,
                 fallback_used INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE groups (id BLOB PRIMARY KEY, send_id BLOB NOT NULL UNIQUE,
                 token_hash BLOB NOT NULL, created_at INTEGER NOT NULL, last_seen INTEGER NOT NULL);
             PRAGMA user_version = 3;",
        )
        .unwrap();
        drop(conn);
        let db = Db::open(Some(&path)).unwrap();
        db.create_group(&[7; 16], &[8; 16], &[7; 32], 0).unwrap();
        db.create(&[9; 16], &[10; 16], &[9; 32], 0, Some(&[7; 16]))
            .unwrap();
        assert_eq!(db.readers(&[7; 16]).unwrap(), [[9; 16]]);
        drop(db);
        remove(&path);
    }

    #[test]
    fn a_version_3_file_keeps_its_queues_and_gains_groups() {
        let path = std::env::temp_dir().join(format!("termchat-relay-v3-{}", std::process::id()));
        remove(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE queues (recv_id BLOB PRIMARY KEY, send_id BLOB NOT NULL UNIQUE,
                     token_hash BLOB NOT NULL, created_at INTEGER NOT NULL, last_seen INTEGER NOT NULL,
                     push TEXT, fallback_key BLOB, fallback_sig BLOB,
                     fallback_used INTEGER NOT NULL DEFAULT 0);
                 PRAGMA user_version = 3;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO queues (recv_id, send_id, token_hash, created_at, last_seen) VALUES (?1, ?2, ?3, 0, 0)",
                params![[1u8; 16], [101u8; 16], token_hash(&[1; 32])],
            )
            .unwrap();
        }
        let db = Db::open(Some(&path)).unwrap();
        assert!(db.owns(&[1; 16], &[1; 32]).unwrap(), "the queue survives");
        db.create_group(&[7; 16], &[8; 16], &[7; 32], 0).unwrap();
        db.create(&[9; 16], &[10; 16], &[9; 32], 0, Some(&[7; 16]))
            .unwrap();
        assert_eq!(db.readers(&[7; 16]).unwrap(), [[9; 16]]);
        drop(db);
        remove(&path);
    }

    /// Audit 2026-12-06, finding 4: the counters match a full count after
    /// sends, an ack, expiry and a deleted queue, and a version 4 file
    /// starts them from what waits in it.
    #[test]
    fn queue_counters_follow_every_change() {
        let full = |db: &Db, q: &QueueId| {
            db.conn
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM messages WHERE queue = ?",
                    [q],
                    |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as u64)),
                )
                .unwrap()
        };
        let path = std::env::temp_dir().join(format!("termchat-relay-v4-{}", std::process::id()));
        remove(&path);
        let mut db = Db::open(Some(&path)).unwrap();
        queue(&db, 1, 0);
        queue(&db, 2, 0);
        let first = db.enqueue(&[1; 16], &env(), 0).unwrap();
        db.enqueue(&[1; 16], &env(), DAY).unwrap();
        db.enqueue(&[2; 16], &env(), DAY).unwrap();
        // Back to version 4: no counters, no triggers.
        db.conn
            .execute_batch(
                "DROP TRIGGER messages_in; DROP TRIGGER messages_out;
                 ALTER TABLE queues DROP COLUMN envelopes; ALTER TABLE queues DROP COLUMN bytes;
                 PRAGMA user_version = 4;",
            )
            .unwrap();
        drop(db);
        let mut db = Db::open(Some(&path)).unwrap();
        for q in [[1; 16], [2; 16]] {
            let (n, b, _) = db.queue_stats(&q).unwrap();
            assert_eq!((n, b), full(&db, &q));
        }
        assert_eq!(db.queue_stats(&[1; 16]).unwrap().0, 2);
        db.ack(&[1; 16], first).unwrap();
        db.ack(&[2; 16], first).unwrap(); // not its envelope: nothing changes
        while db.expire_envelopes(16 * DAY, 14 * DAY, 2).unwrap() > 0 {}
        for q in [[1; 16], [2; 16]] {
            let (n, b, _) = db.queue_stats(&q).unwrap();
            assert_eq!((n, b), full(&db, &q));
            assert_eq!(n, 0);
        }
        db.enqueue(&[2; 16], &env(), 16 * DAY).unwrap();
        db.delete(&[2; 16]).unwrap();
        assert_eq!(db.queue_stats(&[2; 16]).unwrap(), (0, 0, 0));
        assert_eq!(db.total_queue_bytes(), 0);
        drop(db);
        remove(&path);
    }

    #[test]
    fn a_group_goes_with_its_readers_and_lives_while_one_comes_by() {
        let mut db = Db::open(None).unwrap();
        let day = 86_400;
        db.create_group(&[7; 16], &[8; 16], &[7; 32], 0).unwrap();
        db.create(&[9; 16], &[10; 16], &[9; 32], 0, Some(&[7; 16]))
            .unwrap();
        db.enqueue(&[9; 16], &env(), 0).unwrap();
        assert!(db.total_queue_bytes() > 0);
        // No message for 91 days, but its reader came by yesterday.
        db.touch(&[9; 16], 90 * day).unwrap();
        expire(&mut db, 91 * day, 14 * day, 90 * day);
        assert!(db.owns_group(&[7; 16], &[7; 32]).unwrap());
        assert!(
            !db.owns_group(&[7; 16], &[9; 32]).unwrap(),
            "a reader's token is not the admin's"
        );
        db.delete_group(&[7; 16]).unwrap();
        assert!(db.readers(&[7; 16]).unwrap().is_empty());
        assert!(
            !db.owns(&[9; 16], &[9; 32]).unwrap(),
            "readers go with the group"
        );
        assert_eq!(db.total_queue_bytes(), 0);
    }
}
