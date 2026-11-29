//! SQLite persistence: per-process 1-minute rollups, retention pruning, and
//! history queries (decisions #7/#17).
//!
//! All rusqlite calls block; every async entry point wraps them in
//! `spawn_blocking` so the tokio runtime is never stalled. Writes are
//! UPSERTs that ADD to existing rows — the flusher may write the same
//! minute bucket more than once (e.g. after a restart overlap).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;
use tokio::sync::{broadcast, Mutex as TokioMutex};

use netpulse_common::protocol::{
    Event, Granularity, HistoryData, HistoryPoint, HistoryQuery, ProcessHistoryPoint,
};

/// Default retention when the settings table has no entry.
const DEFAULT_RETENTION_DAYS: u32 = 90;
/// How many processes appear in per-process history results.
const TOP_PROCESSES: usize = 20;
/// Prune cadence.
const PRUNE_INTERVAL: Duration = Duration::from_secs(6 * 3600);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS usage_minute (
    minute_ts INTEGER NOT NULL,       -- epoch seconds, floored to the minute
    pid INTEGER NOT NULL,
    name TEXT NOT NULL,
    rx INTEGER NOT NULL,
    tx INTEGER NOT NULL,
    PRIMARY KEY (minute_ts, pid)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_usage_pid ON usage_minute (pid, minute_ts);
";

pub struct Store {
    conn: TokioMutex<Connection>,
}

pub type SharedStore = Option<Arc<Store>>;

impl Store {
    /// Open (creating schema). Parent dirs must exist.
    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Store { conn: TokioMutex::new(conn) })
    }

    /// In-memory store for tests.
    pub fn open_in_memory() -> rusqlite::Result<Store> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        Ok(Store { conn: TokioMutex::new(conn) })
    }

    // ---- synchronous core (async wrappers below) ----

    fn record_minute_sync(
        conn: &Connection,
        minute_ts: i64,
        rows: &[(u32, String, u64, u64)],
    ) -> rusqlite::Result<()> {
        let mut stmt = conn.prepare_cached(
            "INSERT INTO usage_minute (minute_ts, pid, name, rx, tx)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (minute_ts, pid) DO UPDATE
             SET rx = rx + excluded.rx, tx = tx + excluded.tx, name = excluded.name",
        )?;
        for (pid, name, rx, tx) in rows {
            stmt.execute(rusqlite::params![minute_ts, pid, name, *rx as i64, *tx as i64])?;
        }
        Ok(())
    }

    fn prune_sync(conn: &Connection, older_than_ts: i64) -> rusqlite::Result<usize> {
        conn.execute(
            "DELETE FROM usage_minute WHERE minute_ts < ?1",
            rusqlite::params![older_than_ts],
        )
    }

    fn retention_sync(conn: &Connection) -> u32 {
        conn.query_row(
            "SELECT value FROM settings WHERE key = 'retention_days'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_RETENTION_DAYS)
    }

    fn get_settings_raw_sync(conn: &Connection) -> rusqlite::Result<HashMap<String, String>> {
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut map = HashMap::new();
        for r in rows.flatten() {
            map.insert(r.0, r.1);
        }
        Ok(map)
    }

    fn set_setting_sync(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value],
        )?;
        Ok(())
    }

    /// (month-to-date total, per-name day totals) from stored rollups.
    fn period_totals_sync(
        conn: &Connection,
        month_start_ts: i64,
        day_start_ts: i64,
    ) -> rusqlite::Result<(f64, HashMap<String, f64>)> {
        let month_total: f64 = conn
            .query_row(
                "SELECT COALESCE(SUM(rx + tx), 0) FROM usage_minute WHERE minute_ts >= ?1",
                rusqlite::params![month_start_ts],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0) as f64;
        let mut day = HashMap::new();
        let mut stmt = conn.prepare(
            "SELECT name, SUM(rx + tx) FROM usage_minute
             WHERE minute_ts >= ?1 GROUP BY name",
        )?;
        let rows = stmt.query_map(rusqlite::params![day_start_ts], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? as f64,
            ))
        })?;
        for r in rows.flatten() {
            day.insert(r.0, r.1);
        }
        Ok((month_total, day))
    }

    fn set_retention_sync(conn: &Connection, days: u32) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('retention_days', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            rusqlite::params![days.to_string()],
        )?;
        Ok(())
    }

    /// Bucket expression + formatting per granularity. Minute/hour/day are
    /// integer floors of the epoch-second timestamp; month uses strftime.
    fn bucket_expr(g: Granularity) -> &'static str {
        match g {
            Granularity::Minute => "(minute_ts)",
            Granularity::Hour => "((minute_ts / 3600) * 3600)",
            Granularity::Day => "((minute_ts / 86400) * 86400)",
            // Bucket key is a month string; rendered to ts on read.
            Granularity::Month => "strftime('%Y-%m', minute_ts, 'unixepoch')",
        }
    }

    fn bucket_ts_ms(g: Granularity, raw: rusqlite::types::Value) -> u64 {
        match (g, raw) {
            (Granularity::Month, rusqlite::types::Value::Text(month)) => {
                // 'YYYY-MM' → epoch ms of that month's first day, UTC.
                let s = format!("{month}-01T00:00:00Z");
                chrono_parse_month(&s).unwrap_or(0)
            }
            (_, rusqlite::types::Value::Integer(ts)) => u64::try_from(ts).unwrap_or(0) * 1000,
            _ => 0,
        }
    }

    fn query_history_sync(conn: &Connection, query: HistoryQuery) -> rusqlite::Result<HistoryData> {
        let since = i64::try_from(query.since_ts_ms / 1000).unwrap_or(0);
        let until = i64::try_from(query.until_ts_ms / 1000).unwrap_or(i64::MAX);
        let bucket = Self::bucket_expr(query.granularity);

        let mut series = Vec::new();
        {
            let mut stmt = conn.prepare(&format!(
                "SELECT {bucket} AS b, SUM(rx), SUM(tx)
                 FROM usage_minute WHERE minute_ts >= ?1 AND minute_ts < ?2
                 GROUP BY b ORDER BY b"
            ))?;
            let rows = stmt.query_map(rusqlite::params![since, until], |row| {
                Ok((
                    row.get::<_, rusqlite::types::Value>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            for r in rows.flatten() {
                series.push(HistoryPoint {
                    ts_ms: Self::bucket_ts_ms(query.granularity, r.0),
                    rx: u64::try_from(r.1).unwrap_or(0),
                    tx: u64::try_from(r.2).unwrap_or(0),
                });
            }
        }

        // Top-N processes by total volume in the window, then their rows.
        let mut per_process = Vec::new();
        {
            let mut stmt = conn.prepare(&format!(
                "WITH top AS (
                    SELECT pid, SUM(rx + tx) AS total
                    FROM usage_minute WHERE minute_ts >= ?1 AND minute_ts < ?2
                    GROUP BY pid ORDER BY total DESC LIMIT {TOP_PROCESSES}
                 )
                 SELECT {bucket} AS b, u.pid, u.name, SUM(u.rx), SUM(u.tx)
                 FROM usage_minute u JOIN top ON top.pid = u.pid
                 WHERE u.minute_ts >= ?1 AND u.minute_ts < ?2
                 GROUP BY b, u.pid ORDER BY b, u.pid"
            ))?;
            let rows = stmt.query_map(rusqlite::params![since, until], |row| {
                Ok((
                    row.get::<_, rusqlite::types::Value>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?;
            for r in rows.flatten() {
                per_process.push(ProcessHistoryPoint {
                    ts_ms: Self::bucket_ts_ms(query.granularity, r.0),
                    pid: r.1,
                    name: r.2,
                    rx: u64::try_from(r.3).unwrap_or(0),
                    tx: u64::try_from(r.4).unwrap_or(0),
                });
            }
        }

        Ok(HistoryData { query, series, per_process })
    }

    // ---- async API ----

    async fn with_conn<T: Send + 'static>(
        self: Arc<Self>,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> rusqlite::Result<T> {
        // The owned Arc makes the guard 'static; blocking_lock runs inside
        // the blocking thread, so the async runtime never stalls on SQLite.
        tokio::task::spawn_blocking(move || {
            let guard = self.conn.blocking_lock();
            f(&guard)
        })
        .await
        .expect("spawn_blocking panicked")
    }

    pub async fn record_minute(self: Arc<Self>, minute_ts: i64, rows: &[(u32, String, u64, u64)]) {
        let rows = rows.to_vec();
        let this = Arc::clone(&self);
        if let Err(e) = this
            .with_conn(move |c| Self::record_minute_sync(c, minute_ts, &rows))
            .await
        {
            tracing::warn!(error = %e, "recording minute rollup failed");
        }
    }

    pub async fn query_history(self: Arc<Self>, query: HistoryQuery) -> Option<HistoryData> {
        match Arc::clone(&self).with_conn(move |c| Self::query_history_sync(c, query)).await {
            Ok(data) => Some(data),
            Err(e) => {
                tracing::warn!(error = %e, "history query failed");
                None
            }
        }
    }

    pub async fn prune(self: Arc<Self>, older_than_ts: i64) {
        match Arc::clone(&self)
            .with_conn(move |c| Self::prune_sync(c, older_than_ts))
            .await
        {
            Ok(n) if n > 0 => tracing::debug!(pruned = n, "history pruned"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "pruning failed"),
        }
    }

    pub async fn get_settings_raw(self: Arc<Self>) -> HashMap<String, String> {
        match Arc::clone(&self)
            .with_conn(|c| Self::get_settings_raw_sync(c))
            .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "settings read failed");
                HashMap::new()
            }
        }
    }

    pub async fn set_setting(self: Arc<Self>, key: &str, value: String) {
        let key = key.to_string();
        let _ = Arc::clone(&self)
            .with_conn(move |c| Self::set_setting_sync(c, &key, &value))
            .await;
    }

    pub async fn month_and_day_totals(
        self: Arc<Self>,
        month_start_ts: i64,
        day_start_ts: i64,
    ) -> (f64, HashMap<String, f64>) {
        match Arc::clone(&self)
            .with_conn(move |c| Self::period_totals_sync(c, month_start_ts, day_start_ts))
            .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, "period totals query failed");
                (0.0, HashMap::new())
            }
        }
    }

    pub async fn retention_days(self: Arc<Self>) -> u32 {
        Arc::clone(&self)
            .with_conn(|c| Ok(Self::retention_sync(c)))
            .await
            .unwrap_or(DEFAULT_RETENTION_DAYS)
    }

    pub async fn set_retention(self: Arc<Self>, days: u32) -> bool {
        let days = days.clamp(1, 3650);
        Arc::clone(&self)
            .with_conn(move |c| Self::set_retention_sync(c, days))
            .await
            .is_ok()
    }
}

/// 'YYYY-MM-01T00:00:00Z' → epoch ms. Minimal parser to avoid a chrono dep.
fn chrono_parse_month(s: &str) -> Option<u64> {
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    // days since epoch via civil-date algorithm (Howard Hinnant's days_from_civil)
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400) as u64 * 1000)
}

// ---- minute flusher ----

/// Accumulates per-process deltas from Snapshot events into minute buckets.
/// The delta math is pure and unit-tested; I/O happens on flush.
pub struct MinuteAccumulator {
    current_minute: i64,
    last_totals: HashMap<u32, (u64, u64)>,
    /// pid → (name, accumulated rx, accumulated tx)
    pending: HashMap<u32, (String, u64, u64)>,
}

impl MinuteAccumulator {
    pub fn new(minute_ts: i64) -> Self {
        Self {
            current_minute: minute_ts,
            last_totals: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    /// epoch seconds → floor-to-minute key.
    pub fn minute_floor(epoch_s: i64) -> i64 {
        epoch_s.div_euclid(60) * 60
    }

    /// Ingest a snapshot's per-process cumulative totals.
    /// Returns `Some((minute_ts, rows))` when the minute rolled over and the
    /// previous bucket must be written.
    pub fn ingest(
        &mut self,
        minute_ts: i64,
        rows: &[(u32, String, u64, u64)],
    ) -> Option<(i64, Vec<(u32, String, u64, u64)>)> {
        // Deltas between snapshot N and N+1 belong to snapshot N's minute
        // bucket, so rows are accumulated BEFORE the rollover flush.
        for (pid, name, rx_total, tx_total) in rows {
            let (rx, tx) = match self.last_totals.get(pid) {
                Some((prev_rx, prev_tx)) => (
                    rx_total.saturating_sub(*prev_rx),
                    tx_total.saturating_sub(*prev_tx),
                ),
                None => (0, 0), // new process: no delta attribution
            };
            self.last_totals.insert(*pid, (*rx_total, *tx_total));
            let entry = self.pending.entry(*pid).or_insert_with(|| (name.clone(), 0, 0));
            entry.0 = name.clone();
            entry.1 += rx;
            entry.2 += tx;
        }
        let mut flushed = None;
        if minute_ts != self.current_minute {
            flushed = Some((self.current_minute, self.take_pending()));
            self.current_minute = minute_ts;
        }
        flushed
    }

    fn take_pending(&mut self) -> Vec<(u32, String, u64, u64)> {
        self.pending
            .drain()
            .filter(|(_, (_, rx, tx))| *rx > 0 || *tx > 0)
            .map(|(pid, (name, rx, tx))| (pid, name, rx, tx))
            .collect()
    }
}

/// 1 Hz snapshot consumer that writes one rollup row-set per minute.
pub async fn run_flusher(
    mut events: broadcast::Receiver<Event>,
    store: Arc<Store>,
) {
    let mut acc = MinuteAccumulator::new(minute_floor_now());
    loop {
        match events.recv().await {
            Ok(Event::Snapshot(s)) => {
                let minute_ts = MinuteAccumulator::minute_floor((s.ts_ms / 1000) as i64);
                let rows: Vec<(u32, String, u64, u64)> = s
                    .processes
                    .iter()
                    .map(|p| (p.pid, p.name.clone(), p.rx_bytes_total, p.tx_bytes_total))
                    .collect();
                if let Some((flush_minute, flushed)) = acc.ingest(minute_ts, &rows) {
                    if !flushed.is_empty() {
                        Arc::clone(&store).record_minute(flush_minute, &flushed).await;
                    }
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::debug!(skipped = n, "flusher fell behind");
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

fn minute_floor_now() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    MinuteAccumulator::minute_floor(now.as_secs() as i64)
}

/// Daily prune task.
pub async fn run_pruner(store: Arc<Store>) {
    let mut interval = tokio::time::interval(PRUNE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let retention = Arc::clone(&store).retention_days().await;
        let cutoff = minute_floor_now() - (retention as i64) * 86_400;
        Arc::clone(&store).prune(cutoff).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minute(n: i64) -> i64 {
        n * 60 + 60 // arbitrary non-aligned epoch minute start
    }

    #[test]
    fn minute_floor_math() {
        assert_eq!(MinuteAccumulator::minute_floor(0), 0);
        assert_eq!(MinuteAccumulator::minute_floor(59), 0);
        assert_eq!(MinuteAccumulator::minute_floor(60), 60);
        assert_eq!(MinuteAccumulator::minute_floor(-1), -60);
    }

    #[test]
    fn first_snapshot_attributes_nothing() {
        let mut acc = MinuteAccumulator::new(minute(1));
        let flushed = acc.ingest(minute(1), &[(7, "app".into(), 1000, 500)]);
        assert!(flushed.is_none());
        // Same-minute writes never flush early.
        let flushed = acc.ingest(minute(1), &[(7, "app".into(), 2000, 900)]);
        assert!(flushed.is_none());
    }

    #[test]
    fn rollover_flushes_delta() {
        let mut acc = MinuteAccumulator::new(minute(1));
        acc.ingest(minute(1), &[(7, "app".into(), 1000, 500)]);
        let flushed = acc
            .ingest(minute(2), &[(7, "app".into(), 3000, 1200)])
            .expect("rollover");
        assert_eq!(flushed.0, minute(1));
        assert_eq!(flushed.1, vec![(7, "app".into(), 2000, 700)]);
    }

    #[test]
    fn counter_reset_yields_zero_not_huge() {
        let mut acc = MinuteAccumulator::new(minute(1));
        acc.ingest(minute(1), &[(7, "app".into(), 5000, 5000)]);
        let flushed = acc
            .ingest(minute(2), &[(7, "app".into(), 10, 10)])
            .expect("rollover");
        // Restarted process: totals dropped → saturate to zero, and a
        // zero-delta row is not worth writing.
        assert!(flushed.1.is_empty());
    }

    #[test]
    fn minute_flooring_in_ingest_key() {
        // The flusher floors snapshot timestamps; a floored key must be
        // stable across all 60 seconds of one minute (regression: raw
        // epoch seconds caused per-second flushes).
        let base = 1_795_941_240; // a true minute floor (…240 % 60 == 0)
        let mut acc = MinuteAccumulator::new(MinuteAccumulator::minute_floor(base));
        assert!(acc.ingest(MinuteAccumulator::minute_floor(base), &[(1, "a".into(), 100, 10)]).is_none());
        // Same minute, different second: still no flush.
        assert!(acc.ingest(MinuteAccumulator::minute_floor(base + 59), &[(1, "a".into(), 200, 20)]).is_none());
        // Next minute: exactly one flush.
        let flushed = acc.ingest(MinuteAccumulator::minute_floor(base + 60), &[(1, "a".into(), 300, 30)]);
        assert_eq!(flushed.unwrap().0, MinuteAccumulator::minute_floor(base));
    }

    #[test]
    fn silent_processes_are_not_written() {
        let mut acc = MinuteAccumulator::new(minute(1));
        acc.ingest(minute(1), &[(7, "idle".into(), 1000, 100)]);
        let flushed = acc
            .ingest(minute(2), &[(7, "idle".into(), 1000, 100)])
            .expect("rollover");
        assert!(flushed.1.is_empty(), "no traffic → no row");
    }

    #[tokio::test]
    async fn store_roundtrip_and_queries() {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let conn = store.conn.lock().await;
        // 3 minutes of traffic across two processes, one hour apart — all
        // inside one UTC day so the Day-granularity query sees 1 bucket.
        Store::record_minute_sync(&conn, 1_764_000_060, &[(1, "a".into(), 100, 10)]).unwrap();
        Store::record_minute_sync(&conn, 1_764_000_120, &[(1, "a".into(), 200, 20)]).unwrap();
        Store::record_minute_sync(&conn, 1_764_003_660, &[(2, "b".into(), 500, 50)]).unwrap();
        drop(conn);

        let q = HistoryQuery {
            since_ts_ms: 1_764_000_000_000,
            until_ts_ms: 1_764_999_999_000,
            granularity: Granularity::Hour,
        };
        let data = store.clone().query_history(q).await.unwrap();
        assert_eq!(data.series.len(), 2, "two distinct hour buckets");
        assert_eq!(data.series[0].rx, 300); // a: 100+200 in hour 0
        assert_eq!(data.series[0].tx, 30);
        assert_eq!(data.series[1].rx, 500);
        assert_eq!(data.per_process.len(), 2);
        // Rows are bucket-ordered (chart-friendly); the top-N clause only
        // decides WHICH processes appear, not row order.
        assert_eq!(data.per_process[0].name, "a"); // hour 0, pid 1
        let b = data
            .per_process
            .iter()
            .find(|r| r.name == "b")
            .expect("top-volume process must be present");
        assert_eq!(b.rx, 500);

        let q_day = HistoryQuery {
            since_ts_ms: 1_764_000_000_000,
            until_ts_ms: 1_764_999_999_000,
            granularity: Granularity::Day,
        };
        let data = store.clone().query_history(q_day).await.unwrap();
        assert_eq!(data.series.len(), 1);
        assert_eq!(data.series[0].rx, 800);
    }

    #[tokio::test]
    async fn month_bucket_renders_and_parses() {
        let store = Arc::new(Store::open_in_memory().unwrap());
        let conn = store.conn.lock().await;
        Store::record_minute_sync(&conn, 1_753_200_000, &[(1, "a".into(), 42, 0)]).unwrap(); // 2025-07-22
        drop(conn);
        let q = HistoryQuery {
            since_ts_ms: 0,
            until_ts_ms: u64::MAX / 2,
            granularity: Granularity::Month,
        };
        let data = store.clone().query_history(q).await.unwrap();
        assert_eq!(data.series.len(), 1);
        assert_eq!(data.series[0].rx, 42);
        // 2025-07-01T00:00:00Z
        assert_eq!(data.series[0].ts_ms, 1_751_328_000_000); // 2025-07-01T00:00:00Z
    }

    #[tokio::test]
    async fn pruner_respects_retention() {
        let store = Arc::new(Store::open_in_memory().unwrap());
        {
            let conn = store.conn.lock().await;
            Store::record_minute_sync(&conn, 100, &[(1, "old".into(), 1, 1)]).unwrap();
            Store::record_minute_sync(&conn, 9_999_999_999, &[(1, "new".into(), 1, 1)]).unwrap();
        }
        store.clone().prune(5_000_000_000).await;
        let conn = store.conn.lock().await;
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM usage_minute", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "only the new row survives");
    }

    #[tokio::test]
    async fn retention_settings_roundtrip() {
        let store = Arc::new(Store::open_in_memory().unwrap());
        assert_eq!(store.clone().retention_days().await, 90, "default");
        store.clone().set_retention(30).await;
        assert_eq!(store.clone().retention_days().await, 30);
        store.clone().set_retention(0).await; // clamped
        assert_eq!(store.clone().retention_days().await, 1);
        store.clone().set_retention(999_999).await;
        assert_eq!(store.clone().retention_days().await, 3650);
    }
}
