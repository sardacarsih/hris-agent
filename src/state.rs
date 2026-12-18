use crate::{config::Config, db, model::*};
use anyhow::{Context, Result, ensure};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteSynchronous},
};
use std::{fs, io::Write, path::Path};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    System::Threading::CreateMutexW,
};

// The named object lives while our handle is open, including across Windows sessions.
pub struct Writer(HANDLE);
impl Writer {
    pub fn acquire() -> Result<Self> {
        let name: Vec<u16> = r"Global\HRIS-Trigger-Writer-v1"
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: name is NUL terminated and alive for the call. The guard owns the returned handle.
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            let err = GetLastError();
            ensure!(!h.is_null(), "Tidak bisa mengunci penulis HRIS ({err})");
            let guard = Self(h);
            ensure!(
                err != ERROR_ALREADY_EXISTS,
                "Proses HRIS lain sedang menulis"
            );
            Ok(guard)
        }
    }
}
impl Drop for Writer {
    fn drop(&mut self) {
        // SAFETY: Writer is never cloned and only wraps a valid owned handle.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub fn hash(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}
pub fn group(p: &Plan) -> &str {
    if p.mode == Mode::Client {
        "upload"
    } else {
        &p.site
    }
}
pub fn route(cfg: &Config, p: &Plan) -> Result<String> {
    let mut target = vec![];
    if p.mode != Mode::Client {
        target.extend([cfg.need("HRIS_ORACLE_DSN")?, cfg.need("HRIS_ORACLE_USER")?]);
    }
    if p.mode.office() {
        let mut url = reqwest::Url::parse(&cfg.database("HRIS_MYSQL", p.mode)?)?;
        let _ = url.set_password(None);
        target.push(url.to_string());
        // Another office unit is another destination: queue progress and marks of the
        // old unit then no longer match. KANPUS keeps the route of earlier releases.
        if p.site != "KANPUS" {
            target.push(p.site.clone());
        }
    } else {
        target.push(cfg.need(if p.mode == Mode::Client {
            "HRIS_UPLOAD_URL"
        } else if p.modern() {
            "HRIS_API_URL"
        } else {
            "HRIS_LEGACY_URL"
        })?);
    }
    Ok(hash(serde_json::to_vec(&target)?))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mark {
    pub day: NaiveDate,
    pub count: i64,
    pub digest: String,
    pub checked: i64,
    #[serde(default)]
    pub keys: std::collections::HashSet<String>,
    #[serde(default)]
    pub window: Option<std::collections::HashMap<String, chrono::NaiveDateTime>>,
}
impl Mark {
    pub fn can_skip(&self, day: NaiveDate, count: i64, now: i64) -> bool {
        self.day == day && self.count == count && (0..300).contains(&(now - self.checked))
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Stage {
    // Before commit, even a crash with unknown commit outcome can be replayed via NOT EXISTS.
    Prepared(Vec<Punch>),
    Publish,
    Upload(String),
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Pending {
    pub plan: Plan,
    pub route: String,
    pub mark: Option<Mark>,
    #[serde(default)]
    pub affected: Option<Vec<String>>,
    pub stage: Stage,
}
#[derive(Default)]
pub struct Status {
    pub pending: Vec<Plan>,
    pub recent: Vec<(Plan, String)>,
}
pub struct Store {
    db: SqliteConnection,
    rt: tokio::runtime::Runtime,
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let options = SqliteConnectOptions::new()
            .filename(dir.join("sync.sqlite"))
            .create_if_missing(true)
            .pragma("secure_delete", "ON")
            .synchronous(SqliteSynchronous::Full);
        let rt = db::runtime()?;
        let db = rt.block_on(async {
            let mut db = SqliteConnection::connect_with(&options).await?;
            sqlx::raw_sql(
                "CREATE TABLE IF NOT EXISTS position(
                    plan TEXT NOT NULL, route TEXT NOT NULL, mark TEXT, success TEXT,
                    PRIMARY KEY(plan,route)
                );
                CREATE TABLE IF NOT EXISTS queue_progress(
                    stream TEXT NOT NULL, event_id INTEGER NOT NULL, route TEXT NOT NULL,
                    oracle_committed INTEGER NOT NULL, PRIMARY KEY(stream,event_id)
                );
                CREATE TABLE IF NOT EXISTS schedule(
                    task TEXT PRIMARY KEY, day TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS pending(
                    dest TEXT PRIMARY KEY, plan TEXT NOT NULL, work TEXT NOT NULL
                );",
            )
            .execute(&mut db)
            .await?;
            Ok::<_, anyhow::Error>(db)
        })?;
        Ok(Self { db, rt })
    }
    pub fn status(cfg: &Config) -> Result<Status> {
        let dir = cfg.state_dir();
        if !dir.join("sync.sqlite").exists() {
            return Ok(Status::default());
        }
        let mut store = Self::open(&dir)?;
        store.rt.block_on(async {
            let mut status = Status::default();
            let plans = sqlx::query_scalar::<_, String>("SELECT plan FROM pending")
                .fetch_all(&mut store.db)
                .await?;
            for plan in plans {
                status.pending.push(serde_json::from_str(&plan)?);
            }
            let recent = sqlx::query_as::<_, (String, String, String)>(
                "SELECT plan,route,success FROM position
                 WHERE success IS NOT NULL ORDER BY success DESC",
            )
            .fetch_all(&mut store.db)
            .await?;
            for (plan, target, time) in recent {
                let plan = serde_json::from_str(&plan)?;
                if route(cfg, &plan).is_ok_and(|r| r == target) {
                    status.recent.push((plan, time));
                }
            }
            Ok(status)
        })
    }
    pub fn scheduled(&mut self, key: &str, day: NaiveDate, complete: bool) -> Result<bool> {
        self.rt.block_on(async {
            if complete {
                sqlx::query("INSERT OR REPLACE INTO schedule VALUES (?,?)")
                    .bind(key)
                    .bind(day)
                    .execute(&mut self.db)
                    .await?;
                return Ok(true);
            }
            Ok(
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM schedule WHERE task=? AND day=?",
                )
                .bind(key)
                .bind(day)
                .fetch_one(&mut self.db)
                .await?
                    != 0,
            )
        })
    }
    // Each event can be reclaimed in a different batch after a crash. Never
    // rely on the previous token or on getting the same batch boundaries.
    pub fn queue_resume(
        &mut self,
        stream: &str,
        route: &str,
        ids: &[i64],
    ) -> Result<std::collections::HashSet<i64>> {
        self.rt.block_on(async {
            let mut tx = self.db.begin().await?;
            let mut builder = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "INSERT OR IGNORE INTO queue_progress(stream,event_id,route,oracle_committed) ",
            );
            builder.push_values(ids, |mut b, id| {
                b.push_bind(stream).push_bind(id).push_bind(route).push("0");
            });
            builder.build().execute(&mut *tx).await?;
            let mut q = sqlx::QueryBuilder::new(
                "SELECT event_id,route,oracle_committed FROM queue_progress WHERE stream=",
            );
            q.push_bind(stream).push(" AND event_id IN (");
            let mut list = q.separated(",");
            for id in ids {
                list.push_bind(id);
            }
            q.push(")");
            let rows = q
                .build_query_as::<(i64, String, bool)>()
                .fetch_all(&mut *tx)
                .await?;
            ensure!(
                rows.len() == ids.len() && rows.iter().all(|(_, r, _)| r == route),
                "Tujuan pemulihan antrean berbeda"
            );
            tx.commit().await?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, _, committed)| committed.then_some(id))
                .collect())
        })
    }
    pub fn queue_checkpoint(&mut self, stream: &str, ids: &[i64], done: bool) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.rt.block_on(async {
            let mut q = sqlx::QueryBuilder::new(if done {
                "DELETE FROM queue_progress WHERE stream="
            } else {
                "UPDATE queue_progress SET oracle_committed=1 WHERE stream="
            });
            q.push_bind(stream).push(" AND event_id IN (");
            let mut list = q.separated(",");
            for id in ids {
                list.push_bind(id);
            }
            q.push(")");
            q.build().execute(&mut self.db).await?;
            Ok(())
        })
    }
    pub fn mark(&mut self, p: &Plan, route: &str) -> Result<Option<Mark>> {
        let text: Option<String> = self.rt.block_on(
            sqlx::query_scalar(
                "SELECT mark FROM position WHERE plan=? AND route=? AND mark IS NOT NULL",
            )
            .bind(serde_json::to_string(p)?)
            .bind(route)
            .fetch_optional(&mut self.db),
        )?;
        Ok(text.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    pub fn pending(&mut self, p: &Plan) -> Result<Option<Pending>> {
        if p.mode.office() {
            let dests: Vec<String> = self
                .rt
                .block_on(sqlx::query_scalar("SELECT dest FROM pending").fetch_all(&mut self.db))?;
            if let Some(old) = dests
                .iter()
                .find(|d| *d != "upload" && *d != &p.site && !SITES.contains(&d.as_str()))
            {
                anyhow::bail!(
                    "Selesaikan pekerjaan tertunda unit {old} sebelum mengganti HRIS_OFFICE_SITE"
                );
            }
        }
        let text: Option<String> = self.rt.block_on(
            sqlx::query_scalar("SELECT work FROM pending WHERE dest=?")
                .bind(group(p))
                .fetch_optional(&mut self.db),
        )?;
        Ok(text.map(|s| serde_json::from_str(&s)).transpose()?)
    }
    pub fn save(&mut self, work: &Pending) -> Result<()> {
        self.rt.block_on(
            sqlx::query("INSERT OR REPLACE INTO pending VALUES(?,?,?)")
                .bind(group(&work.plan))
                .bind(serde_json::to_string(&work.plan)?)
                .bind(serde_json::to_string(work)?)
                .execute(&mut self.db),
        )?;
        Ok(())
    }
    pub fn finish(&mut self, p: &Plan, route: &str, mark: Option<&Mark>, sent: bool) -> Result<()> {
        self.rt.block_on(async {
            let mut tx = self.db.begin().await?;
            sqlx::query(
                "INSERT INTO position VALUES(?,?,?,?)
                 ON CONFLICT(plan,route) DO UPDATE SET
                    mark=COALESCE(excluded.mark,position.mark),
                    success=COALESCE(excluded.success,position.success)",
            )
            .bind(serde_json::to_string(p)?)
            .bind(route)
            .bind(mark.map(serde_json::to_string).transpose()?)
            .bind(sent.then(|| Local::now().format("%Y-%m-%d %H:%M:%S").to_string()))
            .execute(&mut *tx)
            .await?;
            if sent {
                sqlx::query("DELETE FROM pending WHERE dest=?")
                    .bind(group(p))
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(())
        })
    }
}

// Only structured counters and validated identifiers go to disk. Never log error chains or payloads.
pub fn log(
    dir: &Path,
    plan: &Plan,
    job: crate::engine::Job,
    stage: &str,
    ok: u64,
    failed: u64,
) -> Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join("sync.log");
    if path.metadata().is_ok_and(|m| m.len() >= 1_048_576) {
        for n in (1..=3).rev() {
            let old = if n == 1 {
                path.clone()
            } else {
                dir.join(format!("sync.log.{}", n - 1))
            };
            if old.exists() {
                fs::rename(old, dir.join(format!("sync.log.{n}")))?;
            }
        }
    }
    let mut f = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .context("Log tidak dapat dibuka")?;
    writeln!(
        f,
        "{} {:?} {} {}..{} {:?} {} berhasil={} gagal_atau_belum_terkonfirmasi={}",
        Local::now().to_rfc3339(),
        plan.mode,
        plan.site,
        plan.start,
        plan.end,
        job,
        stage,
        ok,
        failed
    )?;
    Ok(())
}
