use super::*;
use futures_util::TryStreamExt;
use sqlx::{PgPool, postgres::PgPoolOptions};

fn woowtime(cfg: &Config, mode: Mode) -> Result<PgPool> {
    static POOLS: Pools<PgPool> = Mutex::new(None);
    let url = cfg.database("HRIS_POSTGRES", mode)?;
    pooled(&POOLS, mode, &url, || {
        PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(15))
            .connect_lazy(&url)
    })
    .context("Konfigurasi Woowtime tidak valid")
}
pub fn server_time(cfg: &Config, mode: Mode) -> Result<String> {
    timed(async {
        Ok(sqlx::query_scalar::<_, String>("SELECT NOW()::text")
            .fetch_one(&woowtime(cfg, mode)?)
            .await?)
    })
}
pub fn office(cfg: &Config, plan: &Plan) -> Result<Vec<Punch>> {
    office_from(cfg, plan, plan.start.and_hms_opt(0, 0, 0).unwrap())
}
pub fn office_from(cfg: &Config, plan: &Plan, start: NaiveDateTime) -> Result<Vec<Punch>> {
    let end = plan.end.succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap();
    ensure!(
        start.date() == plan.start && plan.mode.office(),
        "Rentang Woowtime tidak sesuai"
    );
    timed(async {
        let pool = woowtime(cfg, plan.mode)?;
        metrics::record(1, 0, 0, 0);
        let mut cursor = sqlx::query_as::<_, (String, NaiveDateTime, String)>(
            "SELECT c.userid::text,c.checktime::timestamp,COALESCE(c.checktype::text,'')
             FROM checkinout c WHERE c.checktime >= $1 AND c.checktime < $2
             ORDER BY c.checktime,c.userid",
        )
        .bind(start)
        .bind(end)
        .fetch(&pool);
        let mut rows: Vec<Punch> = Vec::new();
        while let Some((id, at, device)) = cursor.try_next().await? {
            ensure!(!id.trim().is_empty(), "Woowtime mengembalikan ID kosong");
            rows.push(Punch {
                id,
                at,
                device,
                name: String::new(),
                code: String::new(),
            });
        }
        // Keep the index order in PostgreSQL. Only equal-time ties need a
        // deterministic order for hashing and first-device selection.
        for tied in rows.chunk_by_mut(|a, b| a.at == b.at) {
            if tied.len() > 1 {
                tied.sort_unstable_by(|a, b| (&a.id, &a.device).cmp(&(&b.id, &b.device)));
            }
        }
        metrics::record(0, rows.len(), 0, 0);
        Ok(rows)
    })
}
pub fn total(cfg: &Config, plan: &Plan) -> Result<i64> {
    timed(async {
        metrics::record(1, 1, 0, 0);
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM checkinout WHERE checktime >= $1 AND checktime < $2",
        )
        .bind(plan.start.and_hms_opt(0, 0, 0).unwrap())
        .bind(plan.end.succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap())
        .fetch_one(&woowtime(cfg, plan.mode)?)
        .await?)
    })
}
