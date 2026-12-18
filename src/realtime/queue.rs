use super::*;
use chrono::{DateTime, NaiveDateTime, Utc};
use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::task::JoinHandle;

// The DBA verification script uses the same query with psql's single-row terminator.
fn check_sql() -> &'static str {
    include_str!("../../sql/outbox_check.sql")
        .trim_end()
        .trim_end_matches(r"\gset")
}

pub(super) fn claim_sql(version: i32) -> &'static str {
    const QUERY: &str = include_str!("../../sql/outbox_claim.sql");
    // Agents serialize on the same transaction lock on every version.
    // On 9.3/9.4 a competing external lock is bounded by lock_timeout.
    static LEGACY: LazyLock<String> = LazyLock::new(|| QUERY.replace(" SKIP LOCKED", ""));
    if version < 90500 { &LEGACY } else { QUERY }
}

#[derive(Clone)]
pub(super) struct Queue {
    pub pool: PgPool,
    pub stream: String,
    pub settings: Settings,
    claim_sql: &'static str,
}
#[derive(Clone, Debug)]
pub(super) struct Event {
    pub id: i64,
    pub punch: Punch,
    pub retries: i32,
    pub created: DateTime<Utc>,
    /// When the event became claimable: insert, retry backoff or a manual requeue.
    pub ready: DateTime<Utc>,
    pub correction: bool,
}
pub(super) struct Claim {
    pub token: String,
    pub events: Vec<Event>,
}
pub(super) struct Lease {
    handle: JoinHandle<()>,
    lost: Arc<AtomicBool>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.handle.abort();
    }
}
impl Lease {
    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.handle.is_finished() && !self.lost.load(Ordering::Acquire),
            "Ulangi klaim antrean"
        );
        Ok(())
    }
}
pub(super) fn backoff(retries: i32, max: i32) -> i32 {
    match retries {
        0 => 1,
        1 => 2,
        2 => 5,
        3 => 10,
        _ => 30,
    }
    .min(max)
}
impl Queue {
    pub fn open(cfg: &Config) -> Result<Self> {
        let settings = cfg.settings()?;
        let url = cfg.database("HRIS_POSTGRES", Mode::Daily)?;
        db::timed(async {
            let pool=PgPoolOptions::new().max_connections(4).acquire_timeout(Duration::from_secs(8))
             .after_connect(|c,_|Box::pin(async move {
                sqlx::query("SELECT set_config('TimeZone','Asia/Jakarta',false),set_config('statement_timeout','15s',false),set_config('lock_timeout','3s',false)").execute(c).await?;
                Ok(())
             })).connect(&url).await?;
            let (stream, channel, version): (String, String, i32) =
                sqlx::query_as(check_sql()).fetch_one(&pool).await?;
            ensure!(
                settings.channel == channel,
                "Channel PostgreSQL tidak sesuai"
            );
            Ok(Self {
                pool,
                stream,
                settings,
                claim_sql: claim_sql(version),
            })
        })
    }
    pub fn verify(&self) -> Result<()> {
        let (stream, channel, version): (String, String, i32) =
            db::timed(async { Ok(sqlx::query_as(check_sql()).fetch_one(&self.pool).await?) })?;
        ensure!(
            stream == self.stream
                && channel == self.settings.channel
                && self.claim_sql == claim_sql(version),
            "Sumber antrean berubah"
        );
        Ok(())
    }
    pub fn claim(&self) -> Result<Claim> {
        db::timed(async {
            let mut tx = self.pool.begin().await?;
            // Serialize selection across agents, never hold this lock across Oracle/MySQL.
            sqlx::query("SELECT pg_advisory_xact_lock(721637801,1) FROM hris_agent.source WHERE stream_id=$1::text::uuid")
                .bind(&self.stream).fetch_one(&mut *tx).await?;
            let mut random = [0u8; 16];
            getrandom::fill(&mut random)
                .map_err(|_| anyhow::anyhow!("Gagal membuat token klaim"))?;
            let token = format!("{:032x}", u128::from_be_bytes(random));
            sqlx::query(
                "UPDATE hris_agent.attendance_outbox SET status='RETRY',available_at=now(),
                claim_token=NULL,claimed_at=NULL,error_code='EXPIRED'
                WHERE status='PROCESSING' AND claimed_at<=now()-($1::int * interval '1 second')",
            )
            .bind(self.settings.lease)
            .execute(&mut *tx)
            .await?;
            let rows = sqlx::query(self.claim_sql)
                .bind(self.settings.batch)
                .bind(&token)
                .fetch_all(&mut *tx)
                .await?;
            let mut events = Vec::with_capacity(rows.len());
            for r in rows {
                events.push(Event {
                    id: r.try_get(0)?,
                    punch: Punch {
                        id: r.try_get(1)?,
                        at: r.try_get::<NaiveDateTime, _>(2)?,
                        device: r.try_get(3)?,
                        name: String::new(),
                        code: String::new(),
                    },
                    retries: r.try_get(4)?,
                    created: r.try_get(5)?,
                    correction: r.try_get(6)?,
                    ready: r.try_get(7)?,
                });
            }
            tx.commit().await?;
            Ok(Claim { token, events })
        })
    }
    pub fn heartbeat(&self, token: &str) -> Result<Lease> {
        let lost = Arc::new(AtomicBool::new(false));
        let failed = lost.clone();
        let queue = self.clone();
        let key = token.to_owned();
        let handle = db::io()?.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if !matches!(queue.renew(&key).await,Ok(n) if n>0) {
                    failed.store(true, Ordering::Release);
                    break;
                }
            }
        });
        Ok(Lease { handle, lost })
    }
    pub(super) async fn renew(&self, token: &str) -> Result<u64> {
        Ok(sqlx::query("UPDATE hris_agent.attendance_outbox SET claimed_at=clock_timestamp()
          WHERE status='PROCESSING' AND claim_token=$1::text::uuid AND claimed_at>now()-($2::int * interval '1 second')")
          .bind(token).bind(self.settings.lease).execute(&self.pool).await?.rows_affected())
    }
    pub fn owns(&self, token: &str, ids: &[i64]) -> Result<()> {
        db::timed(self.owns_async(token, ids))
    }
    pub async fn owns_async(&self, token: &str, ids: &[i64]) -> Result<()> {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM hris_agent.attendance_outbox o
            WHERE status='PROCESSING' AND claim_token=$1::text::uuid AND event_id=ANY($2)
              AND claimed_at>now()-($3::int * interval '1 second')
              AND NOT EXISTS (SELECT 1 FROM hris_agent.attendance_outbox x
                WHERE x.operation<>'INSERT' AND x.status='FAILED'
                AND ((x.old_userid=o.userid AND x.old_checktime::date=o.event_day)
                     OR (x.userid=o.userid AND x.event_day=o.event_day)))",
        )
        .bind(token)
        .bind(ids)
        .bind(self.settings.lease)
        .fetch_one(&self.pool)
        .await?;
        ensure!(n == ids.len() as i64, "Klaim kedaluwarsa");
        Ok(())
    }
    pub fn finish(
        &self,
        token: &str,
        ids: &[i64],
        state: &str,
        code: &str,
        delay: i32,
    ) -> Result<()> {
        self.finish_all(token, &[(ids, code)], state, delay)
    }
    /// One transaction for several outcome groups; all are acked or none.
    pub fn finish_all(
        &self,
        token: &str,
        groups: &[(&[i64], &str)],
        state: &str,
        delay: i32,
    ) -> Result<()> {
        if groups.iter().all(|(ids, _)| ids.is_empty()) {
            return Ok(());
        }
        db::timed(async {
            let mut tx = self.pool.begin().await?;
            for (ids, code) in groups.iter().filter(|(ids, _)| !ids.is_empty()) {
                let updated=sqlx::query("UPDATE hris_agent.attendance_outbox SET status=$3,
                retry_count=retry_count+CASE WHEN $3='RETRY' THEN 1 ELSE 0 END,
                available_at=now()+($5::int * interval '1 second'),claim_token=NULL,claimed_at=NULL,
                processed_at=CASE WHEN $3='DONE' THEN clock_timestamp() END,
                outcome=CASE WHEN $3='DONE' THEN $4::text END,error_code=CASE WHEN $3<>'DONE' THEN $4::text END
              WHERE event_id=ANY($1) AND status='PROCESSING' AND claim_token=$2::text::uuid
                AND claimed_at>now()-($6::int * interval '1 second')")
               .bind(*ids).bind(token).bind(state).bind(*code).bind(delay).bind(self.settings.lease)
               .execute(&mut *tx).await?.rows_affected();
                ensure!(updated == ids.len() as u64, "ACK ditolak, klaim berubah");
            }
            tx.commit().await?;
            Ok(())
        })
    }
    pub fn retry(&self, token: &str, events: &[Event], code: &str) -> Result<()> {
        let mut groups = BTreeMap::<i32, Vec<i64>>::new();
        for e in events {
            let delay = backoff(e.retries, self.settings.retry_max);
            groups.entry(delay).or_default().push(e.id);
        }
        for (delay, ids) in groups {
            self.finish(
                token,
                &ids,
                if self.settings.retry {
                    "RETRY"
                } else {
                    "FAILED"
                },
                code,
                delay,
            )?;
        }
        Ok(())
    }
    pub fn month_clear(&self, plan: &Plan) -> Result<bool> {
        self.verify()?;
        db::timed(async {
            // The monthly import skips IDs that are not unique to the unit by itself, so their
            // FAILED events do not hold the month back; corrections and bad rows still do.
            Ok(sqlx::query_scalar(
                "SELECT NOT EXISTS(SELECT 1 FROM hris_agent.attendance_outbox
                WHERE status<>'DONE'
                  AND NOT (status='FAILED' AND coalesce(error_code,'') IN ($3,$4))
                  AND (event_day BETWEEN $1 AND $2 OR old_checktime::date BETWEEN $1 AND $2))",
            )
            .bind(plan.start)
            .bind(plan.end)
            .bind(db::INVALID_OWNER)
            .bind(db::DUPLICATE_OWNER)
            .fetch_one(&self.pool)
            .await?)
        })
    }
    pub fn reconcile(&self) -> Result<u64> {
        self.verify()?;
        db::timed(async {
            Ok(sqlx::query(include_str!("../../sql/outbox_reconcile.sql"))
                .execute(&self.pool)
                .await?
                .rows_affected())
        })
    }
    /// Closes the FAILED INVALID_OWNER backlog of cards in `HRIS_IGNORE_IDS` as REVIEWED,
    /// so listing an ID also clears taps held before it was listed. `error_code` stays for audit.
    pub fn review_ignored(&self, ids: &[String]) -> Result<u64> {
        if ids.is_empty() {
            return Ok(0);
        }
        db::timed(async {
            Ok(sqlx::query(
                "UPDATE hris_agent.attendance_outbox
                SET status='DONE',outcome='REVIEWED',processed_at=clock_timestamp()
              WHERE status='FAILED' AND error_code=$1
                AND coalesce(userid,old_userid)::text=ANY($2)",
            )
            .bind(db::INVALID_OWNER)
            .bind(ids)
            .execute(&self.pool)
            .await?
            .rows_affected())
        })
    }
    pub fn cleanup(&self) -> Result<u64> {
        db::timed(async {
            Ok(sqlx::query(
                "DELETE FROM hris_agent.attendance_outbox
            WHERE status='DONE' AND processed_at<now()-($1::int * interval '1 day')",
            )
            .bind(self.settings.retention)
            .execute(&self.pool)
            .await?
            .rows_affected())
        })
    }
    /// FAILED events per punch ID, newest first, with names when `userinfo` is readable.
    pub async fn failures(&self) -> Result<Vec<super::Failure>> {
        let rows: Vec<(String, String, i64, NaiveDateTime)> = sqlx::query_as(
            "SELECT coalesce(userid,old_userid)::text,coalesce(max(error_code),''),count(*),
                max(coalesce(checktime,old_checktime))::timestamp
             FROM hris_agent.attendance_outbox WHERE status='FAILED'
             GROUP BY 1 ORDER BY 4 DESC,1 LIMIT 20",
        )
        .fetch_all(&self.pool)
        .await?;
        let ids: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
        let names = self.names(&ids).await;
        Ok(rows
            .into_iter()
            .map(|(id, reason, events, last)| super::Failure {
                name: names.get(&id).cloned().unwrap_or_default(),
                id,
                reason,
                events,
                last,
            })
            .collect())
    }
    /// Woowtime `userinfo` names by ID. Names need a column grant on the vendor table;
    /// without it the map is empty and lists still show.
    pub async fn names(&self, ids: &[&str]) -> HashMap<String, String> {
        sqlx::query_as(
            "SELECT userid::text,coalesce(name,'') FROM userinfo WHERE userid::text = ANY($1)",
        )
        .bind(ids)
        .fetch_all(&self.pool)
        .await
        .map(|v: Vec<(String, String)>| v.into_iter().collect())
        .unwrap_or_default()
    }
    /// (machine, floor) per tap: `checkinout.sn`, then `iclock.alias` and
    /// `personnel_area.areaname`. Those two need column grants; without them the
    /// machine falls back to the serial and the floor is empty.
    pub async fn devices(
        &self,
        taps: &[(&str, NaiveDateTime)],
    ) -> HashMap<(String, NaiveDateTime), (String, String)> {
        let (Some(from), Some(to)) = (
            taps.iter().map(|t| t.1).min(),
            taps.iter().map(|t| t.1).max(),
        ) else {
            return HashMap::new();
        };
        let ids: Vec<&str> = taps.iter().map(|t| t.0).collect();
        // No multi-argument unnest on PostgreSQL 9.3: fetch the range, filter here.
        let rows: Vec<(String, NaiveDateTime, String)> = sqlx::query_as(
            "SELECT userid::text,checktime::timestamp,coalesce(trim(sn),'') FROM checkinout
             WHERE userid::text = ANY($1) AND checktime >= $2 AND checktime <= $3",
        )
        .bind(&ids)
        .bind(from)
        .bind(to)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();
        let mut serial: HashMap<(String, NaiveDateTime), String> = HashMap::new();
        for (id, at, sn) in rows {
            if taps.iter().any(|t| t.0 == id && t.1 == at) {
                serial.entry((id, at)).or_insert(sn);
            }
        }
        let sns: Vec<&str> = serial.values().map(String::as_str).collect();
        let names: HashMap<String, (String, String)> = sqlx::query_as(
            "SELECT i.sn,coalesce(nullif(trim(i.alias),''),i.sn),
                    coalesce(nullif(trim(a.areaname),''),i.areaid,'')
             FROM iclock i LEFT JOIN personnel_area a ON a.areaid=i.areaid WHERE i.sn = ANY($1)",
        )
        .bind(&sns)
        .fetch_all(&self.pool)
        .await
        .map(|v: Vec<(String, String, String)>| {
            v.into_iter().map(|(sn, m, f)| (sn, (m, f))).collect()
        })
        .unwrap_or_default();
        serial
            .into_iter()
            .map(|(k, sn)| {
                let v = names.get(&sn).cloned().unwrap_or((sn, String::new()));
                (k, v)
            })
            .collect()
    }
    pub async fn stats(&self) -> Result<Counts> {
        let r=sqlx::query("SELECT count(CASE WHEN status='PENDING' THEN 1 END),
                count(CASE WHEN status='PROCESSING' THEN 1 END),count(CASE WHEN status='RETRY' THEN 1 END),
                count(CASE WHEN status='FAILED' THEN 1 END),
                (SELECT count(*) FROM hris_agent.attendance_outbox WHERE status='DONE' AND processed_at>=current_date),
                COALESCE(extract(epoch from now()-min(CASE WHEN status<>'FAILED' THEN created_at END))::bigint,0),
                (SELECT max(created_at) FROM hris_agent.attendance_outbox),
                min(CASE WHEN status='RETRY' THEN available_at END)
                FROM hris_agent.attendance_outbox WHERE status<>'DONE'").fetch_one(&self.pool).await?;
        Ok(Counts {
            pending: r.try_get(0)?,
            processing: r.try_get(1)?,
            retry: r.try_get(2)?,
            failed: r.try_get(3)?,
            done: r.try_get(4)?,
            age: r.try_get(5)?,
            last: r.try_get(6)?,
            next: r.try_get(7)?,
        })
    }
}
