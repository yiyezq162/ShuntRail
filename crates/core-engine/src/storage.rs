use std::{
    path::Path,
    time::{Duration, SystemTime},
};

use core_cdn::PersistedScore;
use core_model::{
    AlternativeGroup, AutoPaySettings, CoreError, NotifySettings, OrderIntent, OrderIntentStatus,
    Passenger, PayOrderTarget, Station, TaskRecord, TaskState, WaitlistState, unix_time_ms,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("SQLite operation failed")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Stored JSON is invalid")]
    Json(#[from] serde_json::Error),
    #[error("SQLite could not enable WAL mode")]
    WalUnavailable,
    #[error("{0}")]
    Conflict(&'static str),
    #[error(transparent)]
    Railway(#[from] CoreError),
}

pub type Result<T> = std::result::Result<T, StorageError>;

pub struct Storage {
    connection: Connection,
}

impl Storage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let mut storage = Self {
            connection: Connection::open(path)?,
        };
        let connection = &storage.connection;
        connection.busy_timeout(Duration::from_secs(5))?;
        if path != Path::new(":memory:") {
            let mode: String =
                connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
            if !mode.eq_ignore_ascii_case("wal") {
                return Err(StorageError::WalUnavailable);
            }
        }
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        storage.migrate()?;
        Ok(storage)
    }

    fn migrate(&mut self) -> Result<()> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at INTEGER NOT NULL
            );",
        )?;
        let version: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        let applied_at = unix_time_ms(SystemTime::now());
        if version == 0 {
            transaction.execute_batch(include_str!("migration_v1.sql"))?;
            transaction.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (1, ?1)",
                [applied_at],
            )?;
        }
        if version < 2 {
            if version == 1 {
                transaction.execute_batch(include_str!("migration_v2.sql"))?;
            }
            transaction.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (2, ?1)",
                [applied_at],
            )?;
        }
        if version < 3 {
            transaction.execute_batch(include_str!("migration_v3.sql"))?;
            transaction.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (3, ?1)",
                [applied_at],
            )?;
        }
        if version < 4 {
            transaction.execute_batch(include_str!("migration_v4.sql"))?;
            for (column, definition) in [
                (
                    "waitlist_state",
                    "waitlist_state TEXT NOT NULL DEFAULT 'None'",
                ),
                ("last_waitlist_no", "last_waitlist_no TEXT"),
            ] {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name=?1)",
                    [column],
                    |row| row.get(0),
                )?;
                if !exists {
                    transaction
                        .execute_batch(&format!("ALTER TABLE tasks ADD COLUMN {definition}"))?;
                }
            }
            transaction.execute("INSERT INTO schema_migrations VALUES (4, ?1)", [applied_at])?;
        }
        if version < 5 {
            transaction.execute_batch(include_str!("migration_v5.sql"))?;
            transaction.execute("INSERT INTO schema_migrations VALUES (5, ?1)", [applied_at])?;
        }
        if version < 6 {
            transaction.execute_batch(include_str!("migration_v6.sql"))?;
            transaction.execute("INSERT INTO schema_migrations VALUES (6, ?1)", [applied_at])?;
        }
        if version < 7 {
            transaction
                .execute_batch("ALTER TABLE tasks ADD COLUMN last_waitlist_success_rate TEXT;")?;
            transaction.execute("INSERT INTO schema_migrations VALUES (7, ?1)", [applied_at])?;
        }
        if version < 8 {
            transaction.execute_batch(include_str!("migration_v8.sql"))?;
            transaction.execute("INSERT INTO schema_migrations VALUES (8, ?1)", [applied_at])?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn load_cdn_scores(&self) -> Result<Vec<PersistedScore>> {
        let mut statement = self.connection.prepare(
            "SELECT ip, ewma_ms, success_count, fail_count, circuit_until, last_checked_at,
             consecutive_failures, cooldown_level FROM cdn_scores",
        )?;
        let rows = statement.query_map([], |row| {
            let ip: String = row.get(0)?;
            let latency: f64 = row.get(1)?;
            let score = ip
                .parse()
                .ok()
                .map(|ip| -> rusqlite::Result<PersistedScore> {
                    Ok(PersistedScore {
                        ip,
                        ewma_ms: (latency.is_finite() && latency > 0.0).then_some(latency),
                        success_count: row.get::<_, i64>(2)?.max(0) as u64,
                        fail_count: row.get::<_, i64>(3)?.max(0) as u64,
                        circuit_until_ms: row.get(4)?,
                        last_checked_at_ms: Some(row.get(5)?),
                        consecutive_failures: row.get(6)?,
                        cooldown_level: row.get(7)?,
                    })
                });
            score.transpose()
        })?;
        let scores: rusqlite::Result<Vec<_>> = rows.collect();
        Ok(scores?.into_iter().flatten().collect())
    }

    pub fn save_cdn_scores(&mut self, scores: &[PersistedScore]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut write = transaction.prepare(
                "INSERT INTO cdn_scores (
                    ip, ewma_ms, success_count, fail_count, circuit_until, last_checked_at,
                    consecutive_failures, cooldown_level
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(ip) DO UPDATE SET ewma_ms=excluded.ewma_ms,
                 success_count=excluded.success_count, fail_count=excluded.fail_count,
                 circuit_until=excluded.circuit_until, last_checked_at=excluded.last_checked_at,
                 consecutive_failures=excluded.consecutive_failures, cooldown_level=excluded.cooldown_level",
            )?;
            for score in scores {
                if let Some(at) = score.last_checked_at_ms {
                    write.execute(params![
                        score.ip.to_string(),
                        score.ewma_ms.unwrap_or(0.0),
                        i64::try_from(score.success_count).unwrap_or(i64::MAX),
                        i64::try_from(score.fail_count).unwrap_or(i64::MAX),
                        score.circuit_until_ms,
                        at,
                        score.consecutive_failures,
                        score.cooldown_level,
                    ])?;
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn save_stations(&mut self, stations: &[Station], updated_at: i64) -> Result<()> {
        let transaction = self.connection.transaction()?;
        transaction.execute("DELETE FROM stations_cache", [])?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO stations_cache (telecode, name, phonetic_full, phonetic_initials, code, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(telecode) DO UPDATE SET
                    name = excluded.name,
                    phonetic_full = excluded.phonetic_full,
                    phonetic_initials = excluded.phonetic_initials,
                    code = excluded.code",
            )?;
            for station in stations {
                insert.execute(params![
                    station.telecode,
                    station.name,
                    station.phonetic_full,
                    station.phonetic_initials,
                    station.code,
                    updated_at
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn load_stations(&self) -> Result<Vec<Station>> {
        let mut select = self.connection.prepare(
            "SELECT name, telecode, phonetic_full, phonetic_initials, code FROM stations_cache ORDER BY telecode",
        )?;
        let stations = select.query_map([], |row| {
            Ok(Station {
                name: row.get(0)?,
                telecode: row.get(1)?,
                phonetic_full: row.get(2)?,
                phonetic_initials: row.get(3)?,
                code: row.get(4)?,
            })
        })?;
        Ok(stations.collect::<rusqlite::Result<_>>()?)
    }

    pub fn station_count(&self) -> Result<u32> {
        Ok(self
            .connection
            .query_row("SELECT COUNT(*) FROM stations_cache", [], |row| row.get(0))?)
    }

    pub fn stations_updated_at(&self) -> Result<Option<i64>> {
        Ok(self
            .connection
            .query_row("SELECT MAX(updated_at) FROM stations_cache", [], |row| {
                row.get(0)
            })?)
    }

    pub fn search_stations(&self, query: &str, limit: usize) -> Result<Vec<Station>> {
        Ok(core_12306::search_stations(
            &self.load_stations()?,
            query,
            limit,
        ))
    }

    pub fn get_kv(&self, key: &str) -> Result<Option<Value>> {
        get_kv(&self.connection, key)
    }

    pub(crate) fn cached_passengers(&self, account_id: &str) -> Result<Vec<Passenger>> {
        Ok(self
            .get_kv(&format!("cached_passengers:{account_id}"))?
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default())
    }

    pub(crate) fn save_cached_passengers(
        &self,
        account_id: &str,
        passengers: &[Passenger],
    ) -> Result<()> {
        self.set_kv(
            &format!("cached_passengers:{account_id}"),
            &serde_json::to_value(passengers)?,
            now(),
        )
    }

    pub fn set_kv(&self, key: &str, value: &Value, updated_at: i64) -> Result<()> {
        self.connection.execute(
            "INSERT INTO app_kv (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, serde_json::to_string(value)?, updated_at],
        )?;
        Ok(())
    }
}

fn get_kv(connection: &Connection, key: &str) -> Result<Option<Value>> {
    let json: Option<String> = connection
        .query_row(
            "SELECT value_json FROM app_kv WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json.as_deref().map(serde_json::from_str).transpose()?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn file_database_uses_wal_and_reopens_idempotently() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("phase1.db");
        let db = Storage::open(&path).unwrap();
        let pragma = |sql| {
            db.connection
                .query_row(sql, [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(
            db.connection
                .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "wal"
        );
        assert_eq!(pragma("PRAGMA synchronous"), 1);
        assert_eq!(pragma("PRAGMA foreign_keys"), 1);
        assert_eq!(pragma("PRAGMA busy_timeout"), 5000);
        let applied_at = pragma("SELECT applied_at FROM schema_migrations WHERE version = 8");
        db.set_kv("persisted", &json!("yes"), 30).unwrap();
        drop(db);

        let db = Storage::open(&path).unwrap();
        let version_count: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        let reopened_at: i64 = db
            .connection
            .query_row(
                "SELECT applied_at FROM schema_migrations WHERE version = 8",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version_count, 8);
        assert_eq!(reopened_at, applied_at);
        assert_eq!(db.get_kv("persisted").unwrap(), Some(json!("yes")));
    }

    #[test]
    fn migrates_existing_station_spellings_without_losing_data() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("legacy.db");
        let old = Connection::open(&path).unwrap();
        let old_schema = include_str!("migration_v1.sql")
            .replace("phonetic_full", "legacy_full")
            .replace("phonetic_initials", "legacy_initials");
        old.execute_batch(&old_schema).unwrap();
        old.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);
             INSERT INTO schema_migrations VALUES (1, 100);
             INSERT INTO stations_cache VALUES ('VNP', '北京南', 'beijingnan', 'bjn', '2', 123);
             INSERT INTO app_kv VALUES ('preserved', 'true', 100);",
        ).unwrap();
        drop(old);

        for _ in 0..2 {
            let db = Storage::open(&path).unwrap();
            let stations = db.search_stations("bjn", 1).unwrap();
            assert_eq!(stations[0].name, "北京南");
            assert_eq!(stations[0].phonetic_full, "beijingnan");
            assert_eq!(stations[0].phonetic_initials, "bjn");
            assert_eq!(db.stations_updated_at().unwrap(), Some(123));
            assert_eq!(db.get_kv("preserved").unwrap(), Some(json!(true)));
            let version: i64 = db
                .connection
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(version, 8);
        }
    }

    #[test]
    fn saves_searches_and_replaces_station_dictionary() {
        let mut db = Storage::open(":memory:").unwrap();
        let stations = [
            Station {
                name: "北京南".to_owned(),
                telecode: "VNP".to_owned(),
                phonetic_full: "beijingnan".to_owned(),
                phonetic_initials: "bjn".to_owned(),
                code: "2".to_owned(),
            },
            Station {
                name: "北京".to_owned(),
                telecode: "BJP".to_owned(),
                phonetic_full: "beijing".to_owned(),
                phonetic_initials: "bj".to_owned(),
                code: "1".to_owned(),
            },
        ];
        assert_eq!(db.stations_updated_at().unwrap(), None);
        db.save_stations(&stations, 123).unwrap();
        assert_eq!(db.station_count().unwrap(), 2);
        assert_eq!(db.stations_updated_at().unwrap(), Some(123));
        assert_eq!(
            db.load_stations().unwrap(),
            [stations[1].clone(), stations[0].clone()]
        );
        assert_eq!(
            db.search_stations("北京", 1).unwrap(),
            [stations[1].clone()]
        );
        assert_eq!(db.search_stations("bjn", 1).unwrap(), [stations[0].clone()]);

        db.save_stations(&stations[..1], 456).unwrap();
        assert_eq!(db.load_stations().unwrap(), [stations[0].clone()]);
        assert_eq!(db.stations_updated_at().unwrap(), Some(456));
    }

    #[test]
    fn migrates_phase_two_task_and_persists_notification_settings() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("phase-two.db");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(include_str!("migration_v1.sql"))
            .unwrap();
        connection
            .execute_batch(include_str!("migration_v3.sql"))
            .unwrap();
        connection.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);
             INSERT INTO schema_migrations VALUES (3, 100);"
        ).unwrap();
        let legacy_config = json!({
            "name":"旧版本任务","train_dates":["2026-12-02"],"from_station":"VNP","from_station_name":"北京南",
            "to_station":"AOH","to_station_name":"上海虹桥","train_codes":[],"seat_priorities":["SecondClass"],
            "passengers":[],"purpose_code":"Adult","reject_no_seat":true
        });
        connection.execute(
            "INSERT INTO tasks (id,config_json,state,created_at,updated_at) VALUES ('legacy',?1,'Idle',100,100)",
            [legacy_config.to_string()],
        ).unwrap();
        drop(connection);
        let storage = Storage::open(&path).unwrap();
        let task = storage.get_task("legacy").unwrap().unwrap();
        assert_eq!(task.waitlist_state, WaitlistState::None);
        assert!(task.last_waitlist_no.is_none() && task.config.group_id.is_none());
        assert!(
            !task.config.waitlist.enabled
                && !task.config.multi_station.enabled
                && !task.config.partial_submit.enabled
        );
        assert_eq!(task.config.waitlist.deadline_minutes_before_departure, 120);

        let mut settings = storage.get_notify_settings().unwrap();
        assert!(settings.sound_enabled && settings.os_native_enabled);
        settings.timeout_secs = 9;
        settings.bark.device_key = "synthetic".into();
        storage.save_notify_settings(&settings).unwrap();
        drop(storage);
        let stored = Storage::open(&path).unwrap().get_notify_settings().unwrap();
        assert!(stored.bark.device_key.is_empty());
        drop(settings.take_secrets());
        assert!(stored == settings);
    }

    #[test]
    fn kv_round_trips_and_updates_values() {
        let db = Storage::open(":memory:").unwrap();
        assert_eq!(db.get_kv("ui").unwrap(), None);
        db.set_kv("ui", &json!({"compact": false}), 100).unwrap();
        db.set_kv("ui", &json!({"compact": true}), 200).unwrap();
        assert_eq!(db.get_kv("ui").unwrap(), Some(json!({"compact": true})));
    }
}

const TASK_COLUMNS: &str = "id, group_id, config_json, state, generation, last_order_no, last_message, attempts, created_at, updated_at, waitlist_state, last_waitlist_no, last_waitlist_success_rate";
pub(crate) const WAITLIST_INTENT: &str = "waitlist";
const ACTIVE: &str = "status IN ('ConfirmSent', 'Queued', 'UnknownResult')";
const RECOVERED: &str = "进程重启前存在待确认的下单记录，已进入防重保护态";
pub(crate) const ACCOUNT_PAUSED: &str = "同账号已有任务锁票待支付，已自动暂停防重复下单";

fn now() -> i64 {
    unix_time_ms(SystemTime::now())
}

fn enum_text<T: serde::Serialize>(value: T) -> Result<String> {
    let Value::String(name) = serde_json::to_value(value)? else {
        return Err(StorageError::Conflict("状态编码无效"));
    };
    Ok(name)
}

fn read_task(row: &rusqlite::Row<'_>) -> Result<TaskRecord> {
    Ok(TaskRecord {
        id: row.get(0)?,
        group_id: row.get(1)?,
        config: serde_json::from_str(&row.get::<_, String>(2)?)?,
        state: serde_json::from_value(Value::String(row.get(3)?))?,
        generation: u64::try_from(row.get::<_, i64>(4)?)
            .map_err(|_| StorageError::Conflict("任务代次无效"))?,
        last_order_no: row.get(5)?,
        last_message: row.get(6)?,
        attempts: u64::try_from(row.get::<_, i64>(7)?)
            .map_err(|_| StorageError::Conflict("任务尝试次数无效"))?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
        waitlist_state: serde_json::from_value(Value::String(row.get(10)?))?,
        last_waitlist_no: row.get(11)?,
        last_waitlist_success_rate: row.get(12)?,
    })
}

fn get_task(connection: &Connection, id: &str) -> Result<Option<TaskRecord>> {
    let mut select =
        connection.prepare(&format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id=?1"))?;
    let mut rows = select.query([id])?;
    rows.next()?.map(read_task).transpose()
}

fn account_has_locked_task(connection: &Connection, account: &str) -> Result<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE state='LockedPendingPay'
         AND COALESCE(json_extract(config_json, '$.account_id'), 'default')=?1)",
        [account],
        |row| row.get(0),
    )?)
}

fn save_task(connection: &Connection, task: &TaskRecord) -> Result<()> {
    connection.execute(
        "INSERT INTO tasks (id, group_id, config_json, state, generation, last_order_no, last_message, attempts, created_at, updated_at, waitlist_state, last_waitlist_no, last_waitlist_success_rate)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
         ON CONFLICT(id) DO UPDATE SET group_id=excluded.group_id, config_json=excluded.config_json,
            state=excluded.state, generation=excluded.generation, last_order_no=excluded.last_order_no,
            last_message=excluded.last_message, attempts=excluded.attempts, updated_at=excluded.updated_at,
            waitlist_state=excluded.waitlist_state, last_waitlist_no=excluded.last_waitlist_no,
            last_waitlist_success_rate=excluded.last_waitlist_success_rate",
        params![task.id, task.group_id, serde_json::to_string(&task.config)?, enum_text(task.state)?,
            i64::try_from(task.generation).map_err(|_| StorageError::Conflict("任务代次超过存储范围"))?, task.last_order_no, task.last_message, i64::try_from(task.attempts).map_err(|_| StorageError::Conflict("任务尝试次数超过存储范围"))?, task.created_at_ms, task.updated_at_ms, enum_text(task.waitlist_state)?, task.last_waitlist_no, task.last_waitlist_success_rate],
    )?;
    Ok(())
}

fn insert_intent(connection: &Connection, intent: &OrderIntent) -> Result<()> {
    connection.execute(
        "INSERT INTO order_intents (id,task_id,account_id,intent_type,status,order_no,payload_json,created_at,updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![intent.id, intent.task_id, intent.account_id, intent.intent_type, enum_text(intent.status)?,
            intent.order_no, serde_json::to_string(intent)?, intent.created_at_ms, intent.updated_at_ms],
    )?;
    Ok(())
}

fn save_intent(connection: &Connection, intent: &OrderIntent) -> Result<()> {
    connection.execute(
        "UPDATE order_intents SET status=?2, order_no=?3, payload_json=?4, updated_at=?5 WHERE id=?1",
        params![intent.id, enum_text(intent.status)?, intent.order_no, serde_json::to_string(intent)?, intent.updated_at_ms],
    )?;
    Ok(())
}

fn read_intents<P: rusqlite::Params>(
    connection: &Connection,
    sql: &str,
    params: P,
) -> Result<Vec<OrderIntent>> {
    let mut query = connection.prepare(sql)?;
    let rows = query.query_map(params, |row| row.get::<_, String>(0))?;
    rows.map(|value| Ok(serde_json::from_str(&value?)?))
        .collect()
}

fn active_for_account(connection: &Connection, account: &str) -> Result<bool> {
    let sql =
        format!("SELECT EXISTS(SELECT 1 FROM order_intents WHERE account_id=?1 AND {ACTIVE})");
    Ok(connection.query_row(&sql, [account], |row| row.get(0))?)
}

fn active_for_task(connection: &Connection, task: &str) -> Result<Vec<OrderIntent>> {
    read_intents(
        connection,
        &format!("SELECT payload_json FROM order_intents WHERE task_id=?1 AND {ACTIVE}"),
        [task],
    )
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BeginConfirm {
    Ready,
    StaleTask,
    AccountBlocked,
    AccountLocked,
}

impl Storage {
    pub fn save_task(&self, task: &TaskRecord) -> Result<()> {
        save_task(&self.connection, task)
    }

    pub fn get_task(&self, task_id: &str) -> Result<Option<TaskRecord>> {
        get_task(&self.connection, task_id)
    }

    pub(crate) fn has_monitoring_tasks(&self) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE state='Monitoring')",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn has_locked_task(&self, account: &str) -> Result<bool> {
        account_has_locked_task(&self.connection, account)
    }

    pub(crate) fn pause_account_tasks(&mut self, account: &str) -> Result<Vec<TaskRecord>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let tasks = {
            let mut select = tx.prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks WHERE state = 'Monitoring'
                 AND COALESCE(json_extract(config_json, '$.account_id'), 'default')=?1"
            ))?;
            let mut rows = select.query([account])?;
            let mut tasks = Vec::new();
            while let Some(row) = rows.next()? {
                tasks.push(read_task(row)?);
            }
            tasks
        };
        let mut paused = Vec::with_capacity(tasks.len());
        for mut task in tasks {
            if task.has_live_waitlist() || !active_for_task(&tx, &task.id)?.is_empty() {
                continue;
            }
            task.state = TaskState::Paused;
            task.generation += 1;
            task.last_message = Some(ACCOUNT_PAUSED.into());
            task.updated_at_ms = now();
            if task.waitlist_state == WaitlistState::Preparing {
                task.waitlist_state = WaitlistState::None;
            }
            save_task(&tx, &task)?;
            paused.push(task);
        }
        tx.commit()?;
        Ok(paused)
    }

    pub fn list_tasks(&self) -> Result<Vec<TaskRecord>> {
        let mut select = self.connection.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM tasks ORDER BY created_at,id"
        ))?;
        let mut rows = select.query([])?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next()? {
            tasks.push(read_task(row)?);
        }
        Ok(tasks)
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        self.connection
            .execute("DELETE FROM tasks WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn record_order_intent(&self, intent: &OrderIntent) -> Result<()> {
        insert_intent(&self.connection, intent)
    }

    pub fn get_order_intent(&self, id: &str) -> Result<Option<OrderIntent>> {
        let raw: Option<String> = self
            .connection
            .query_row(
                "SELECT payload_json FROM order_intents WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(raw.as_deref().map(serde_json::from_str).transpose()?)
    }

    pub fn delete_order_intent(&self, id: &str) -> Result<()> {
        let deleted = self.connection.execute(
            &format!("DELETE FROM order_intents WHERE id=?1 AND NOT ({ACTIVE})"),
            [id],
        )?;
        if deleted == 0 {
            return Err(StorageError::Conflict("只能删除已关闭的下单记录"));
        }
        Ok(())
    }

    pub fn list_order_intents(&self, limit: u32) -> Result<Vec<OrderIntent>> {
        read_intents(
            &self.connection,
            "SELECT payload_json FROM order_intents ORDER BY created_at DESC, rowid DESC LIMIT ?1",
            [limit],
        )
    }

    pub(crate) fn list_account_order_intents(
        &self,
        account: &str,
        limit: u32,
    ) -> Result<Vec<OrderIntent>> {
        read_intents(
            &self.connection,
            "SELECT payload_json FROM order_intents WHERE account_id=?1
            ORDER BY created_at DESC, rowid DESC LIMIT ?2",
            rusqlite::params![account, limit],
        )
    }

    pub fn active_order_intents(&self, account: &str) -> Result<Vec<OrderIntent>> {
        read_intents(
            &self.connection,
            &format!(
                "SELECT payload_json FROM order_intents WHERE account_id=?1 AND {ACTIVE} ORDER BY created_at,id"
            ),
            [account],
        )
    }

    pub fn has_active_intents(&self, account: &str) -> Result<bool> {
        active_for_account(&self.connection, account)
    }

    pub(crate) fn begin_confirm(
        &mut self,
        generation: u64,
        intent: &OrderIntent,
    ) -> Result<BeginConfirm> {
        // This one transaction must be durable before posting the irreversible request.
        self.connection.pragma_update(None, "synchronous", "FULL")?;
        let result = (|| {
            let transaction = self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut task) = get_task(&transaction, &intent.task_id)? else {
                return Ok(BeginConfirm::StaleTask);
            };
            if task.generation != generation
                || task.state != TaskState::Monitoring
                || task.config.account_id != intent.account_id
            {
                return Ok(BeginConfirm::StaleTask);
            }
            if account_has_locked_task(&transaction, &intent.account_id)? {
                return Ok(BeginConfirm::AccountLocked);
            }
            if active_for_account(&transaction, &intent.account_id)? {
                return Ok(BeginConfirm::AccountBlocked);
            }
            insert_intent(&transaction, intent)?;
            task.attempts += 1;
            task.updated_at_ms = now();
            save_task(&transaction, &task)?;
            transaction.commit()?;
            Ok(BeginConfirm::Ready)
        })();
        self.connection
            .pragma_update(None, "synchronous", "NORMAL")?;
        result
    }

    pub(crate) fn apply_booking_result(
        &mut self,
        intent: &mut OrderIntent,
        generation: u64,
        status: OrderIntentStatus,
        order_no: Option<String>,
        reason: Option<String>,
    ) -> Result<Option<TaskRecord>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut task) = get_task(&tx, &intent.task_id)? else {
            return Ok(None);
        };
        if task.generation != generation || task.state != TaskState::Monitoring {
            return Ok(None);
        }
        let active: bool = tx.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM order_intents WHERE id=?1 AND {ACTIVE})"),
            [&intent.id],
            |row| row.get(0),
        )?;
        if !active {
            return Ok(None);
        }
        intent.status = status;
        intent.order_no = order_no.clone();
        intent.reason = reason.clone();
        intent.updated_at_ms = now();
        if intent.intent_type == WAITLIST_INTENT {
            match status {
                OrderIntentStatus::ConfirmedOrder => {
                    task.state = TaskState::WaitlistActive;
                    task.waitlist_state = WaitlistState::SubmittedPendingPrepay;
                    task.last_waitlist_no = order_no;
                }
                OrderIntentStatus::UnknownResult => {
                    task.state = TaskState::UnknownResult;
                    task.waitlist_state = WaitlistState::PrepayUnknown;
                }
                OrderIntentStatus::FailedTerminal => task.waitlist_state = WaitlistState::Failed,
                _ => {}
            }
        } else {
            task.state = match status {
                OrderIntentStatus::ConfirmedOrder => TaskState::LockedPendingPay,
                OrderIntentStatus::UnknownResult => TaskState::UnknownResult,
                _ => TaskState::Monitoring,
            };
            task.last_order_no = order_no;
        }
        task.last_message = reason;
        task.updated_at_ms = intent.updated_at_ms;
        save_intent(&tx, intent)?;
        save_task(&tx, &task)?;
        tx.commit()?;
        Ok(Some(task))
    }

    pub(crate) fn stop_task(&mut self, id: &str) -> Result<TaskRecord> {
        self.stop_task_with_reason(id, None)
    }

    pub(crate) fn stop_task_with_reason(
        &mut self,
        id: &str,
        reason: Option<&str>,
    ) -> Result<TaskRecord> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut task = get_task(&tx, id)?.ok_or(StorageError::Conflict("任务不存在"))?;
        let active = active_for_task(&tx, id)?;
        if !active.is_empty() {
            let reason = "已停止任务，提交结果仍需核对";
            for mut intent in active {
                if intent.intent_type == WAITLIST_INTENT {
                    task.waitlist_state = WaitlistState::PrepayUnknown;
                }
                intent.status = OrderIntentStatus::UnknownResult;
                intent.reason = Some(reason.to_owned());
                intent.updated_at_ms = now();
                save_intent(&tx, &intent)?;
            }
            task.state = TaskState::UnknownResult;
            task.last_message = Some(reason.to_owned());
        } else if task.state == TaskState::Monitoring {
            task.state = TaskState::Idle;
            if let Some(reason) = reason {
                task.last_message = Some(reason.into());
            }
            if task.config.waitlist.enabled || task.waitlist_state == WaitlistState::Preparing {
                task.waitlist_state = WaitlistState::Cancelled;
            }
        }
        task.generation += 1;
        task.updated_at_ms = now();
        save_task(&tx, &task)?;
        tx.commit()?;
        Ok(task)
    }

    pub fn recover_on_startup(&mut self) -> Result<u32> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let intents = read_intents(
            &tx,
            &format!("SELECT payload_json FROM order_intents WHERE {ACTIVE}"),
            [],
        )?;
        let count = u32::try_from(intents.len()).unwrap_or(u32::MAX);
        for mut intent in intents {
            if intent.status != OrderIntentStatus::UnknownResult {
                intent.status = OrderIntentStatus::UnknownResult;
                intent.reason = Some(RECOVERED.to_owned());
                intent.updated_at_ms = now();
                save_intent(&tx, &intent)?;
            }
            if let Some(mut task) = get_task(&tx, &intent.task_id)?
                && (task.state != TaskState::UnknownResult
                    || (intent.intent_type == WAITLIST_INTENT
                        && task.waitlist_state != WaitlistState::PrepayUnknown))
            {
                task.state = TaskState::UnknownResult;
                if intent.intent_type == WAITLIST_INTENT {
                    task.waitlist_state = WaitlistState::PrepayUnknown;
                }
                task.last_message = intent.reason;
                task.generation += 1;
                task.updated_at_ms = now();
                save_task(&tx, &task)?;
            }
        }
        tx.execute("UPDATE tasks SET state='Idle', generation=generation+1, updated_at=?1,
            waitlist_state=CASE WHEN waitlist_state='Preparing' THEN 'None' ELSE waitlist_state END WHERE state='Monitoring'", [now()])?;
        tx.commit()?;
        Ok(count)
    }

    pub(crate) fn apply_reconciliation(
        &mut self,
        intents: &[(OrderIntent, Option<WaitlistState>, bool)],
    ) -> Result<Vec<TaskRecord>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut tasks = Vec::new();
        for (intent, waitlist_state, paid) in intents {
            let unknown: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM order_intents WHERE id=?1 AND status='UnknownResult')",
                [&intent.id],
                |row| row.get(0),
            )?;
            if !unknown {
                return Err(StorageError::Conflict("下单记录已变化，请重新核对"));
            }
            if intent.status == OrderIntentStatus::ConfirmedOrder && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM order_intents
                 WHERE account_id=?1 AND intent_type=?2 AND order_no=?3 AND status='ConfirmedOrder')",
                params![intent.account_id, intent.intent_type, intent.order_no],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(StorageError::Conflict("铁路订单已关联其他下单记录，请人工核对"));
            }
            save_intent(&tx, intent)?;
            if let Some(mut task) = get_task(&tx, &intent.task_id)? {
                if intent.status == OrderIntentStatus::ConfirmedOrder {
                    if let Some(waitlist_state) = waitlist_state {
                        task.waitlist_state = *waitlist_state;
                        task.last_waitlist_no.clone_from(&intent.order_no);
                        task.state = if *waitlist_state == WaitlistState::Fulfilled {
                            TaskState::Completed
                        } else {
                            TaskState::WaitlistActive
                        };
                    } else {
                        task.state = if *paid {
                            TaskState::Completed
                        } else {
                            TaskState::LockedPendingPay
                        };
                        task.last_order_no.clone_from(&intent.order_no);
                    }
                } else if !matches!(
                    task.state,
                    TaskState::LockedPendingPay | TaskState::WaitlistActive | TaskState::Completed
                ) && active_for_task(&tx, &intent.task_id)?.is_empty()
                {
                    task.state = TaskState::Idle;
                    if intent.intent_type == WAITLIST_INTENT {
                        task.waitlist_state = waitlist_state.unwrap_or(WaitlistState::None);
                        task.last_waitlist_no.clone_from(&intent.order_no);
                    }
                }
                task.generation += 1;
                task.last_message.clone_from(&intent.reason);
                task.updated_at_ms = intent.updated_at_ms;
                save_task(&tx, &task)?;
                tasks.push(task);
            }
        }
        tx.commit()?;
        Ok(tasks)
    }
}

const GROUP_COLUMNS: &str =
    "id, name, stop_siblings_on_lock, stop_siblings_on_waitlist, created_at";

fn read_group(row: &rusqlite::Row<'_>) -> rusqlite::Result<AlternativeGroup> {
    Ok(AlternativeGroup {
        id: row.get(0)?,
        name: row.get(1)?,
        stop_siblings_on_lock: row.get(2)?,
        stop_siblings_on_waitlist: row.get(3)?,
        created_at_ms: row.get(4)?,
    })
}

impl Storage {
    pub fn list_alternative_groups(&self) -> Result<Vec<AlternativeGroup>> {
        let mut select = self.connection.prepare(&format!(
            "SELECT {GROUP_COLUMNS} FROM alternative_groups ORDER BY created_at,id"
        ))?;
        Ok(select
            .query_map([], read_group)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_alternative_group(&self, id: &str) -> Result<Option<AlternativeGroup>> {
        let sql = format!("SELECT {GROUP_COLUMNS} FROM alternative_groups WHERE id=?1");
        Ok(self
            .connection
            .query_row(&sql, [id], read_group)
            .optional()?)
    }

    pub fn save_alternative_group(&self, group: &AlternativeGroup) -> Result<()> {
        self.connection.execute(
            "INSERT INTO alternative_groups (id,name,stop_siblings_on_lock,stop_siblings_on_waitlist,created_at)
             VALUES (?1,?2,?3,?4,?5)",
            params![group.id, group.name, group.stop_siblings_on_lock, group.stop_siblings_on_waitlist, group.created_at_ms],
        )?;
        Ok(())
    }

    pub fn delete_alternative_group(&mut self, group_id: &str) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut members = Vec::new();
        {
            let mut select = tx.prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks WHERE group_id=?1"
            ))?;
            let mut rows = select.query([group_id])?;
            while let Some(row) = rows.next()? {
                members.push(read_task(row)?);
            }
        }
        for mut task in members {
            if task.state == TaskState::Monitoring || !active_for_task(&tx, &task.id)?.is_empty() {
                return Err(StorageError::Conflict("请先停止组内监控并核对未确认订单"));
            }
            task.group_id = None;
            task.config.group_id = None;
            task.generation += 1;
            task.updated_at_ms = now();
            save_task(&tx, &task)?;
        }
        tx.execute("DELETE FROM alternative_groups WHERE id=?1", [group_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_notify_settings(&self) -> Result<NotifySettings> {
        Ok(self
            .get_kv("notify_settings")?
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default())
    }

    pub fn save_notify_settings(&self, settings: &NotifySettings) -> Result<()> {
        let mut settings = settings.clone();
        drop(settings.take_secrets());
        self.set_kv("notify_settings", &serde_json::to_value(settings)?, now())
    }

    pub fn scrub_legacy_notify_settings(&self, settings: &NotifySettings) -> Result<()> {
        let previous: i64 = self
            .connection
            .pragma_query_value(None, "secure_delete", |row| row.get(0))?;
        self.connection.pragma_update(None, "secure_delete", true)?;
        let saved = self.save_notify_settings(settings);
        self.connection
            .pragma_update(None, "secure_delete", previous)?;
        saved?;
        self.connection
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(())
    }

    pub(crate) fn set_waitlist_state(
        &self,
        id: &str,
        generation: u64,
        state: WaitlistState,
        message: Option<&str>,
    ) -> Result<Option<TaskRecord>> {
        let Some(mut task) = self.get_task(id)? else {
            return Ok(None);
        };
        if task.generation != generation || task.state != TaskState::Monitoring {
            return Ok(None);
        }
        task.waitlist_state = state;
        task.last_message = message.map(str::to_owned);
        task.updated_at_ms = now();
        self.save_task(&task)?;
        Ok(Some(task))
    }

    pub(crate) fn set_waitlist_success_rate(
        &self,
        id: &str,
        generation: u64,
        label: Option<&str>,
    ) -> Result<Option<TaskRecord>> {
        let Some(mut task) = self.get_task(id)? else {
            return Ok(None);
        };
        if task.generation != generation || task.state != TaskState::Monitoring {
            return Ok(None);
        }
        if task.last_waitlist_success_rate.as_deref() == label {
            return Ok(None);
        }
        task.last_waitlist_success_rate = label.map(str::to_owned);
        task.updated_at_ms = now();
        self.save_task(&task)?;
        Ok(Some(task))
    }
}

impl Storage {
    pub fn get_auto_pay_settings(&self) -> Result<AutoPaySettings> {
        auto_pay_settings(&self.connection)
    }

    pub fn save_auto_pay_settings(&self, settings: &AutoPaySettings) -> Result<()> {
        self.set_kv("auto_pay_settings", &serde_json::to_value(settings)?, now())
    }

    pub(crate) fn confirmed_normal_order(
        &self,
        account: &str,
        order_no: &str,
    ) -> Result<Option<OrderIntent>> {
        let mut intents = read_intents(
            &self.connection,
            "SELECT payload_json FROM order_intents
             WHERE account_id=?1 AND order_no=?2 AND status='ConfirmedOrder'
             AND intent_type='normal_booking' LIMIT 2",
            params![account, order_no],
        )?;
        if intents.len() > 1 {
            return Err(StorageError::Conflict(
                "同一铁路订单关联多条下单记录，请人工核对",
            ));
        }
        Ok(intents.pop())
    }

    pub(crate) fn payment_status(&self, account: &str, order_no: &str) -> Result<Option<String>> {
        Ok(self
            .connection
            .query_row(
                "SELECT status FROM payment_attempts WHERE account_id=?1 AND order_no=?2",
                params![account, order_no],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn payment_spent_minor(&self, account: &str, task: &str) -> Result<i64> {
        Ok(self.connection.query_row(
            "SELECT COALESCE(SUM(amount_minor),0) FROM payment_attempts
             WHERE account_id=?1 AND task_id=?2 AND status IN ('Submitted','Verified')",
            params![account, task],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn observe_payment(
        &self,
        account: &str,
        order_no: &str,
        task: Option<&str>,
        minor: i64,
    ) -> Result<()> {
        let changed = self.connection.execute(
            "INSERT INTO payment_attempts VALUES (?1, ?2, ?3, ?4, 'Observed')
             ON CONFLICT(account_id,order_no) DO UPDATE SET task_id=excluded.task_id,
             amount_minor=excluded.amount_minor WHERE status='Observed'",
            params![account, order_no, task, minor],
        )?;
        if changed == 0 {
            return Err(StorageError::Conflict(
                "此订单已有支付提交记录，请先核对结果",
            ));
        }
        Ok(())
    }

    pub(crate) fn reserve_payment(
        &mut self,
        order: &PayOrderTarget,
        settings: &AutoPaySettings,
    ) -> Result<()> {
        use crate::payment::minor_units;

        let amount = order
            .amount_yuan
            .and_then(minor_units)
            .ok_or(StorageError::Conflict("缺少有效的订单金额"))?;
        let cap = minor_units(settings.max_task_total_yuan)
            .ok_or(StorageError::Conflict("任务累计支付上限无效"))?;
        // Commit the irreversible boundary with FULL synchronization.
        self.connection.pragma_update(None, "synchronous", "FULL")?;
        let result = (|| {
            let tx = self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if auto_pay_settings(&tx)? != *settings || active_for_account(&tx, &order.account_id)? {
                return Err(StorageError::Conflict("支付授权条件已变化，请重新核对"));
            }
            let changed = tx.execute(
                "UPDATE payment_attempts SET status='Submitted'
                 WHERE account_id=?1 AND order_no=?2 AND status='Observed' AND amount_minor=?3 AND task_id IS ?4
                 AND ?3 + (SELECT COALESCE(SUM(amount_minor),0) FROM payment_attempts
                           WHERE account_id=?1 AND task_id=?4 AND status IN ('Submitted','Verified')) <= ?5",
                params![order.account_id, order.order_no, amount, order.task_id, cap],
            )?;
            if changed != 1 {
                return Err(StorageError::Conflict(
                    "此订单已提交，或任务累计支付额度不足",
                ));
            }
            tx.commit()?;
            Ok(())
        })();
        self.connection
            .pragma_update(None, "synchronous", "NORMAL")?;
        result
    }

    pub(crate) fn complete_payment(
        &mut self,
        account: &str,
        order_no: &str,
        intent: Option<OrderIntent>,
        message: &str,
    ) -> Result<Option<TaskRecord>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE payment_attempts SET status='Verified'
             WHERE account_id=?1 AND order_no=?2
               AND status IN ('Observed','Submitted','Verified','Cancelled')",
            params![account, order_no],
        )?;
        // A legacy/manual order may have no local attempt row. Its confirmed
        // intent is still sufficient for a positive railway result, while a
        // payment-only lookup with no row remains a conflict.
        if changed != 1 && intent.is_none() {
            return Err(StorageError::Conflict("缺少支付提交记录，无法确认支付结果"));
        }
        let mut updated_task = None;
        if let Some(mut intent) = intent {
            if let Some(mut task) = get_task(&tx, &intent.task_id)?
                && task.last_order_no.as_deref() == Some(order_no)
                && task.state == TaskState::LockedPendingPay
            {
                task.state = TaskState::Completed;
                task.last_message = Some(message.to_owned());
                task.updated_at_ms = now();
                save_task(&tx, &task)?;
                updated_task = Some(task);
            }
            intent.reason = Some(message.to_owned());
            intent.updated_at_ms = now();
            save_intent(&tx, &intent)?;
        }
        tx.commit()?;
        Ok(updated_task)
    }

    pub(crate) fn cancel_normal_order(
        &mut self,
        mut intent: OrderIntent,
        reason: &str,
        task_message: &str,
    ) -> Result<Option<TaskRecord>> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_intent = read_intents(
            &tx,
            "SELECT payload_json FROM order_intents
             WHERE id=?1 AND account_id=?2 AND order_no=?3 AND status='ConfirmedOrder'",
            params![intent.id, intent.account_id, intent.order_no],
        )?
        .pop()
        .ok_or(StorageError::Conflict("下单记录已变化，请重新核对"))?;
        if current_intent != intent {
            return Err(StorageError::Conflict("下单记录已变化，请重新核对"));
        }
        let payment_status: Option<String> = tx
            .query_row(
                "SELECT status FROM payment_attempts WHERE account_id=?1 AND order_no=?2",
                params![intent.account_id, intent.order_no],
                |row| row.get(0),
            )
            .optional()?;
        if payment_status.as_deref() == Some("Verified") {
            return Err(StorageError::Conflict("订单已有支付成功记录，请人工核对"));
        }
        tx.execute(
            "UPDATE payment_attempts SET status='Cancelled'
             WHERE account_id=?1 AND order_no=?2 AND status IN ('Observed','Submitted')",
            params![intent.account_id, intent.order_no],
        )?;
        let mut task = get_task(&tx, &intent.task_id)?.filter(|task| {
            task.state == TaskState::LockedPendingPay && task.last_order_no == intent.order_no
        });
        let at = now();
        if let Some(task) = &mut task {
            task.state = TaskState::Idle;
            task.generation += 1;
            task.last_order_no = None;
            task.last_message = Some(task_message.to_owned());
            task.updated_at_ms = at;
            save_task(&tx, task)?;
        }
        intent.status = OrderIntentStatus::FailedTerminal;
        intent.reason = Some(reason.to_owned());
        intent.updated_at_ms = at;
        save_intent(&tx, &intent)?;
        tx.commit()?;
        Ok(task)
    }
}

fn auto_pay_settings(connection: &Connection) -> Result<AutoPaySettings> {
    get_kv(connection, "auto_pay_settings")?
        .map(serde_json::from_value)
        .transpose()
        .map(|value| value.unwrap_or_default())
        .map_err(Into::into)
}

#[cfg(test)]
mod payment_tests {
    use super::*;

    #[test]
    fn independent_connections_cannot_reserve_beyond_the_same_task_cap() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("payment.db");
        let mut first = Storage::open(&path).unwrap();
        let mut second = Storage::open(&path).unwrap();
        let settings = AutoPaySettings {
            enabled: true,
            auto_trigger_on_lock: true,
            max_task_total_yuan: 1000.0,
            ..Default::default()
        };
        first.save_auto_pay_settings(&settings).unwrap();
        assert_eq!(second.get_auto_pay_settings().unwrap(), settings);
        let target = |order_no: &str| PayOrderTarget {
            order_no: order_no.to_owned(),
            account_id: "default".into(),
            task_id: Some("task".into()),
            seat_type: Some(core_model::SeatType::SecondClass),
            seat_label: "二等座".into(),
            amount_yuan: Some(553.0),
            explicit_user_selected: false,
        };
        first
            .observe_payment("default", "E-FIRST", Some("task"), 55_300)
            .unwrap();
        second
            .observe_payment("default", "E-SECOND", Some("task"), 55_300)
            .unwrap();
        first
            .reserve_payment(&target("E-FIRST"), &settings)
            .unwrap();
        assert!(
            second
                .reserve_payment(&target("E-SECOND"), &settings)
                .is_err()
        );
        assert_eq!(
            second.payment_spent_minor("default", "task").unwrap(),
            55_300
        );
        assert_eq!(
            second
                .payment_status("default", "E-SECOND")
                .unwrap()
                .as_deref(),
            Some("Observed")
        );
        first
            .connection
            .execute(
                "UPDATE payment_attempts SET status='Cancelled'
                 WHERE account_id='default' AND order_no='E-FIRST'",
                [],
            )
            .unwrap();
        assert_eq!(
            first
                .payment_status("default", "E-FIRST")
                .unwrap()
                .as_deref(),
            Some("Cancelled")
        );
        assert_eq!(first.payment_spent_minor("default", "task").unwrap(), 0);
    }
}
