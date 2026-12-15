//! SQLite serializes per-device transitions across processes. Only hashes enter
//! the database; callers must authenticate requests before invoking this API.
use crate::Playback;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

pub struct Store(Connection);

pub fn identity_hash(identifier: &str) -> String {
    Sha256::digest(identifier.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS playback (
               user_hash TEXT NOT NULL, device_hash TEXT NOT NULL,
               state TEXT NOT NULL, PRIMARY KEY(user_hash,device_hash));
             CREATE TABLE IF NOT EXISTS requests (
               user_hash TEXT NOT NULL, device_hash TEXT NOT NULL,
               request_hash TEXT NOT NULL, created_at INTEGER NOT NULL,
               PRIMARY KEY(user_hash,device_hash,request_hash));
             CREATE INDEX IF NOT EXISTS request_expiry ON requests(created_at);",
        )?;
        Ok(Self(connection))
    }

    /// Run exactly one authenticated, timestamp-checked transition atomically.
    /// Duplicates return an empty Alexa response, never a second enqueue.
    /// Retention exceeds the 150-second accepted timestamp window. `now` must
    /// be server UTC seconds, never a timestamp supplied by the caller's client.
    pub fn transition(
        &mut self,
        user: &str,
        device: &str,
        request: &str,
        now: i64,
        apply: impl FnOnce(&mut Option<Playback>) -> Result<Value>,
    ) -> Result<Value> {
        let user = identity_hash(user);
        let device = identity_hash(device);
        let request = identity_hash(request);
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM requests WHERE created_at < ?1", [now - 300])?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO requests VALUES (?1,?2,?3,?4)",
            params![user, device, request, now],
        )?;
        if inserted == 0 {
            tx.commit()?;
            return Ok(serde_json::json!({"version":"1.0","response":{}}));
        }
        let serialized: Option<String> = tx
            .query_row(
                "SELECT state FROM playback WHERE user_hash=?1 AND device_hash=?2",
                params![user, device],
                |row| row.get(0),
            )
            .optional()?;
        let mut state = serialized.map(|s| serde_json::from_str(&s)).transpose()?;
        let response = apply(&mut state)?;
        if let Some(state) = state {
            tx.execute(
                "INSERT INTO playback VALUES (?1,?2,?3)
                 ON CONFLICT(user_hash,device_hash) DO UPDATE SET state=excluded.state",
                params![user, device, serde_json::to_string(&state)?],
            )?;
        }
        tx.commit()?;
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn restart_deduplication_and_isolation() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("state.db");
        let mut store = Store::open(&path)?;
        store.transition("user", "device", "start", 1000, |state| {
            *state = Some(Playback::start("shambho".into(), Some(21)).unwrap());
            Ok(json!({}))
        })?;
        drop(store);
        let mut store = Store::open(&path)?;
        store.transition("user", "device", "start", 1001, |_| panic!("duplicate"))?;
        store.transition("user", "device", "next", 1001, |state| {
            assert_eq!(state.as_ref().unwrap().remaining, Some(21));
            Ok(json!({}))
        })?;
        store.transition("user", "second", "next", 1001, |state| {
            assert!(state.is_none());
            Ok(json!({}))
        })?;
        Ok(())
    }

    #[test]
    fn failed_transition_rolls_back_and_retention_is_bounded() -> Result<()> {
        let mut store = Store::open(":memory:")?;
        assert!(
            store
                .transition("u", "d", "r", 0, |_| anyhow::bail!("failure"))
                .is_err()
        );
        store.transition("u", "d", "r", 0, |_| Ok(json!({})))?;
        for i in 1..1000 {
            store.transition("u", "d", &i.to_string(), i, |_| Ok(json!({})))?;
        }
        let count: i64 = store
            .0
            .query_row("SELECT count(*) FROM requests", [], |r| r.get(0))?;
        assert_eq!(count, 301);
        Ok(())
    }
}
