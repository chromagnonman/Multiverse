use std::path::Path;

use protocol::{ParseError, TelemetryFrame};
use rusqlite::{Connection, params};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("Corrupted Telemetry payload: {0}")]
    Protocol(#[from] ParseError),
}

pub struct TelemetryStore {
    conn: Connection,
}

impl TelemetryStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, StorageError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS telemetry_buffer (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                asset_id        INTEGER NOT NULL,
                recorded_at     INTEGER NOT NULL,
                payload         BLOB NOT NULL    
            );",
        )?;
        Ok(Self { conn })
    }

    pub fn enqueue(
        &self,
        recorded_at_unix: i64,
        frame: &TelemetryFrame,
    ) -> Result<i64, StorageError> {
        self.conn.execute(
            "INSERT INTO telemetry_buffer (asset_id, recorded_at, payload)
             VALUES (?1, ?2, ?3)",
            params![frame.asset_id, recorded_at_unix, frame.to_bytes()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn peek_batch(&self, limit: usize) -> Result<Vec<(i64, TelemetryFrame)>, StorageError> {
        let mut statement = self
            .conn
            .prepare("SELECT id, payload FROM telemetry_buffer ORDER BY id ASC LIMIT ?1")?;

        let mut batch = Vec::with_capacity(limit);
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);

        let mut rows = statement.query([limit])?;

        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let payload: Vec<u8> = row.get(1)?;
            let frame = TelemetryFrame::try_from(payload.as_slice())?;
            batch.push((id, frame));
        }

        Ok(batch)
    }

    pub fn ack_batch(&mut self, ids: &[i64]) -> Result<usize, StorageError> {
        if ids.is_empty() {
            return Ok(0);
        }

        let tx = self.conn.transaction()?;
        let deleted = {
            let mut statement = tx.prepare("DELETE FROM telemetry_buffer WHERE id = ?1")?;
            let mut deleted = 0;
            for id in ids {
                deleted += statement.execute([id])?;
            }
            deleted
        };
        tx.commit()?;
        Ok(deleted)
    }

    pub fn pending_count(&self) -> Result<usize, StorageError> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM telemetry_buffer", [], |row| {
                    row.get(0)
                })?;
        Ok(count as usize)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{StorageError, TelemetryStore};
    use protocol::TelemetryFrame;
    use rusqlite::params;

    fn frame(asset_id: u8) -> TelemetryFrame {
        TelemetryFrame {
            asset_id,
            voltage_mv: 48_000,
            current_ma: 0,
            temp_deci_c: 200,
            soc_percent: 50,
        }
    }

    #[test]
    fn enqueue_peek_and_ack_fifo_order() -> Result<(), StorageError> {
        let mut store = TelemetryStore::open_in_memory()?;

        for asset_id in 1..=5 {
            let recorded_at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs() as i64)
                .unwrap_or(0);
            store.enqueue(recorded_at, &frame(asset_id))?;
        }

        assert_eq!(store.pending_count()?, 5);

        let batch = store.peek_batch(3)?;
        assert_eq!(
            batch
                .iter()
                .map(|(_, frame)| frame.asset_id)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(store.pending_count()?, 5);

        let ids: Vec<i64> = batch.iter().map(|(id, _)| *id).collect();
        assert_eq!(store.ack_batch(&ids)?, 3);
        assert_eq!(store.pending_count()?, 2);

        let remaining = store.peek_batch(10)?;
        assert_eq!(
            remaining
                .iter()
                .map(|(_, frame)| frame.asset_id)
                .collect::<Vec<_>>(),
            vec![4, 5]
        );

        Ok(())
    }

    #[test]
    fn corrupted_payload_returns_protocol_error() -> Result<(), StorageError> {
        let store = TelemetryStore::open_in_memory()?;
        store.conn.execute(
            "INSERT INTO telemetry_buffer (asset_id, recorded_at, payload)
             VALUES (?1, ?2, ?3)",
            params![1, 0, b"bad_bytes".as_slice()],
        )?;

        assert!(matches!(
            store.peek_batch(10),
            Err(StorageError::Protocol(_))
        ));

        Ok(())
    }
}
