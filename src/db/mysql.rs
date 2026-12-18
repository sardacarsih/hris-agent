use super::*;
use chrono::NaiveDate;
use sqlx::{MySql, MySqlPool, QueryBuilder, mysql::MySqlPoolOptions, pool::PoolConnection};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub native: bool,
    pub upsert: bool,
    pub packet: usize,
}
async fn mysql(cfg: &Config, mode: Mode) -> Result<(PoolConnection<MySql>, Layout)> {
    static POOLS: Pools<MySqlPool> = Mutex::new(None);
    let url = cfg.database("HRIS_MYSQL", mode)?;
    let pool = pooled(&POOLS, mode, &url, || {
        MySqlPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(15))
            .connect_lazy(&url)
    })?;
    let mut db = pool
        .acquire()
        .await
        .context("Gagal membuka MySQL. Periksa HRIS_MYSQL.")?;
    // shortcut: a schema change on hrd_absensi is seen within 60 s; drop the entry on error if that matters.
    static LAYOUTS: Mutex<Option<HashMap<String, (std::time::Instant, Layout)>>> = Mutex::new(None);
    let key = state::hash(&url);
    let cached = LAYOUTS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .get(&key)
        .filter(|(at, _)| at.elapsed() < Duration::from_secs(60))
        .map(|(_, layout)| *layout);
    if let Some(layout) = cached {
        return Ok((db, layout));
    }
    let layout = inspect(&mut db).await?;
    LAYOUTS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key, (std::time::Instant::now(), layout));
    Ok((db, layout))
}
async fn inspect(db: &mut MySqlConnection) -> Result<Layout> {
    metrics::record(1, 0, 0, 0);
    let (engine,kind,packet):(String,String,u64)=sqlx::query_as(
        "SELECT CAST(t.ENGINE AS CHAR CHARACTER SET utf8mb4),
                CAST(c.DATA_TYPE AS CHAR CHARACTER SET utf8mb4),CAST(@@max_allowed_packet AS UNSIGNED)
         FROM information_schema.TABLES t JOIN information_schema.COLUMNS c
           ON c.TABLE_SCHEMA=t.TABLE_SCHEMA AND c.TABLE_NAME=t.TABLE_NAME
         WHERE t.TABLE_SCHEMA=DATABASE() AND t.TABLE_NAME='hrd_absensi' AND c.COLUMN_NAME='TANGGAL'")
        .fetch_one(&mut *db).await?;
    ensure!(
        engine.eq_ignore_ascii_case("InnoDB"),
        "hrd_absensi harus memakai InnoDB"
    );
    let native = match kind.to_ascii_lowercase().as_str() {
        "date" => true,
        "char" | "varchar" | "text" => false,
        _ => anyhow::bail!("Tipe TANGGAL tidak didukung"),
    };
    metrics::record(1, 1, 0, 0);
    let keys: Vec<(String, Option<String>, Option<u64>)> = sqlx::query_as(
        "SELECT CAST(INDEX_NAME AS CHAR CHARACTER SET utf8mb4),
                CAST(COLUMN_NAME AS CHAR CHARACTER SET utf8mb4),CAST(SUB_PART AS UNSIGNED)
         FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=DATABASE()
         AND TABLE_NAME='hrd_absensi' AND NON_UNIQUE=0",
    )
    .fetch_all(&mut *db)
    .await?;
    metrics::record(0, keys.len(), 0, 0);
    Ok(Layout {
        native,
        upsert: exact_key(&keys),
        packet: packet as usize,
    })
}
fn exact_key(keys: &[(String, Option<String>, Option<u64>)]) -> bool {
    keys.len() == 3
        && keys
            .iter()
            .all(|(index, _, prefix)| *index == keys[0].0 && prefix.is_none())
        && ["ABSENID", "TANGGAL", "IDDATA"].iter().all(|name| {
            keys.iter()
                .any(|(_, c, _)| c.as_ref().is_some_and(|v| v.eq_ignore_ascii_case(name)))
        })
}
pub fn check_mysql(cfg: &Config, mode: Mode) -> Result<()> {
    timed(async {
        mysql(cfg, mode).await?;
        Ok(())
    })
}
pub fn publish(
    cfg: &Config,
    plan: &Plan,
    rows: &[Summary],
    progress: &dyn Fn(String),
) -> Result<()> {
    timed(async {
        let (mut db, layout) = mysql(cfg, plan.mode).await?;
        write_mysql(&mut db, layout, plan, rows, progress).await
    })
}
// A replay after COMMIT but before the outbox ACK must not issue duplicate
// DML. Compare all 13 business fields on the same MySQL target.
pub(crate) fn publish_changes(
    cfg: &Config,
    plan: &Plan,
    rows: &[Summary],
    fence: impl AsyncFn() -> Result<()>,
) -> Result<HashSet<String>> {
    timed(async {
        let (mut db, layout) = mysql(cfg, plan.mode).await?;
        publish_on(&mut db, layout, plan, rows, fence).await
    })
}
pub(super) async fn publish_on(
    db: &mut MySqlConnection,
    layout: Layout,
    plan: &Plan,
    rows: &[Summary],
    fence: impl AsyncFn() -> Result<()>,
) -> Result<HashSet<String>> {
    use sqlx::Row;
    ensure!(
        plan.mode == Mode::Daily && !rows.is_empty(),
        "Rekap harian kosong"
    );
    plan.validate()?;
    let mut seen = HashSet::new();
    for r in rows {
        ensure!(
            in_scope(plan, r)? && seen.insert(&r.absenid),
            "Identitas rekap tidak valid"
        );
    }
    let mut changes = Vec::new();
    let mut offset = 0;
    while offset < rows.len() {
        let size = batch_len(&rows[offset..], layout.packet)?;
        let chunk = &rows[offset..offset + size];
        let mut q = QueryBuilder::new("SELECT ABSENID,NAMA,");
        q.push(if layout.native {
            "DATE_FORMAT(TANGGAL,'%d-%m-%Y')"
        } else {
            "TANGGAL"
        });
        q.push(",NAMAHARI,NAMABULAN,INFOLIBUR,INFOLIBUR2,JAMMASUK,JAMTERLAMBAT,JAMISTIRAHAT,JAMKEMBALIISTIRAHAT,TERLAMBATISTIRAHAT,JAMPULANG FROM hrd_absensi");
        day_filter(&mut q, &plan.site, chunk, plan.start, layout.native);
        let mut existing = HashMap::new();
        for r in q.build().fetch_all(&mut *db).await? {
            let fields = (0..13)
                .map(|i| {
                    r.try_get::<Option<String>, _>(i)
                        .map(Option::unwrap_or_default)
                })
                .collect::<sqlx::Result<Vec<_>>>()?;
            ensure!(
                existing.insert(fields[0].clone(), fields).is_none(),
                "Duplikasi rekap MySQL"
            );
        }
        metrics::record(1, existing.len(), 0, 0);
        changes.extend(
            chunk
                .iter()
                .filter(|row| {
                    existing
                        .get(&row.absenid)
                        .is_none_or(|v| v.as_slice() != row.fields())
                })
                .cloned(),
        );
        offset += size;
    }
    metrics::record(0, 0, 0, rows.len() - changes.len());
    if !changes.is_empty() {
        write_fenced(db, layout, plan, &changes, &|_| {}, fence).await?;
    }
    Ok(changes.into_iter().map(|r| r.absenid).collect())
}
fn batch_len(rows: &[Summary], packet: usize) -> Result<usize> {
    // Allow room for the statement, parameter types and length-encoded strings.
    let mut bytes = 768;
    let mut count = 0;
    for row in rows.iter().take(BATCH) {
        bytes += 256 + row.fields().iter().map(|s| s.len()).sum::<usize>();
        if bytes > packet {
            break;
        }
        count += 1;
    }
    ensure!(count > 0, "Rekap melebihi max_allowed_packet");
    Ok(count)
}
// Sundays are left alone: office.sql never rebuilds them, and another process
// fills them with "Libur Minggu" rows that the mobile app shows.
fn period_filter(q: &mut QueryBuilder<MySql>, plan: &Plan, native: bool) {
    q.push(" WHERE IDDATA=")
        .push_bind(plan.site.clone())
        .push(" AND TANGGAL ");
    if native {
        q.push(">= ")
            .push_bind(plan.start)
            .push(" AND TANGGAL < ")
            .push_bind(plan.end.succ_opt().unwrap())
            .push(" AND DAYOFWEEK(TANGGAL)<>1");
    } else {
        q.push("IN (");
        let mut days = q.separated(",");
        for d in plan
            .start
            .iter_days()
            .take_while(|d| *d <= plan.end)
            .filter(|d| d.weekday() != chrono::Weekday::Sun)
        {
            days.push_bind(d.format("%d-%m-%Y").to_string());
        }
        q.push(")");
    }
}
fn day_filter<'a>(
    q: &mut QueryBuilder<'a, MySql>,
    site: &'a str,
    chunk: &'a [Summary],
    day: NaiveDate,
    native: bool,
) {
    q.push(" WHERE IDDATA=")
        .push_bind(site)
        .push(" AND TANGGAL=");
    if native {
        q.push_bind(day);
    } else {
        q.push_bind(&chunk[0].tanggal);
    }
    q.push(" AND ABSENID IN (");
    let mut ids = q.separated(",");
    for row in chunk {
        ids.push_bind(&row.absenid);
    }
    q.push(")");
}
fn insert_query<'a>(
    rows: &'a [Summary],
    site: &'a str,
    native: bool,
    upsert: bool,
) -> QueryBuilder<'a, MySql> {
    let mut q=QueryBuilder::new("INSERT INTO hrd_absensi
        (ABSENID,NAMA,TANGGAL,NAMAHARI,NAMABULAN,INFOLIBUR,INFOLIBUR2,JAMMASUK,JAMTERLAMBAT,JAMISTIRAHAT,JAMKEMBALIISTIRAHAT,TERLAMBATISTIRAHAT,JAMPULANG,IDDATA) ");
    q.push_values(rows, |mut args, row| {
        for (i, field) in row.fields().into_iter().enumerate() {
            if i == 2 && native {
                args.push_bind(
                    NaiveDate::parse_from_str(field, "%d-%m-%Y").expect("validated date"),
                );
            } else {
                args.push_bind(field);
            }
        }
        args.push_bind(site);
    });
    if upsert {
        q.push(" ON DUPLICATE KEY UPDATE NAMA=VALUES(NAMA),NAMAHARI=VALUES(NAMAHARI),
            NAMABULAN=VALUES(NAMABULAN),INFOLIBUR=VALUES(INFOLIBUR),INFOLIBUR2=VALUES(INFOLIBUR2),
            JAMMASUK=VALUES(JAMMASUK),JAMTERLAMBAT=VALUES(JAMTERLAMBAT),JAMISTIRAHAT=VALUES(JAMISTIRAHAT),
            JAMKEMBALIISTIRAHAT=VALUES(JAMKEMBALIISTIRAHAT),TERLAMBATISTIRAHAT=VALUES(TERLAMBATISTIRAHAT),
            JAMPULANG=VALUES(JAMPULANG)");
    }
    q
}
async fn check_history(db: &mut MySqlConnection, site: &str) -> Result<()> {
    metrics::record(1, 0, 0, 0);
    let dates: Vec<Option<String>> =
        sqlx::query_scalar("SELECT DISTINCT TANGGAL FROM hrd_absensi WHERE IDDATA=?")
            .bind(site)
            .fetch_all(db)
            .await?;
    metrics::record(0, dates.len(), 0, 0);
    for date in dates {
        let text = date.context("TANGGAL historis kosong")?;
        let parsed = NaiveDate::parse_from_str(&text, "%d-%m-%Y")
            .context("Format TANGGAL historis tidak valid")?;
        ensure!(
            parsed.format("%d-%m-%Y").to_string() == text,
            "TANGGAL historis harus DD-MM-YYYY"
        );
    }
    Ok(())
}
pub(super) async fn write_mysql(
    db: &mut MySqlConnection,
    layout: Layout,
    plan: &Plan,
    rows: &[Summary],
    progress: &dyn Fn(String),
) -> Result<()> {
    write_fenced(db, layout, plan, rows, progress, async || Ok(())).await
}
async fn write_fenced(
    db: &mut MySqlConnection,
    layout: Layout,
    plan: &Plan,
    rows: &[Summary],
    progress: &dyn Fn(String),
    fence: impl AsyncFn() -> Result<()>,
) -> Result<()> {
    plan.validate()?;
    ensure!(
        plan.mode.office() && !rows.is_empty(),
        "Rekap kosong atau bukan Kanpus"
    );
    let mut expected: HashMap<&str, HashSet<&str>> = HashMap::new();
    for row in rows {
        ensure!(
            in_scope(plan, row)?
                && row.tanggal.len() == 10
                && expected
                    .entry(&row.absenid)
                    .or_default()
                    .insert(&row.tanggal),
            "Rekap duplikat atau di luar cakupan"
        );
    }
    let daily = plan.mode == Mode::Daily;
    let mut tx = db.begin().await?;
    if !daily {
        if !layout.native {
            check_history(&mut tx, &plan.site).await?;
        }
        let mut delete = QueryBuilder::new("DELETE FROM hrd_absensi");
        period_filter(&mut delete, plan, layout.native);
        metrics::record(1, 0, 0, 0);
        delete.build().execute(&mut *tx).await?;
    }
    let mut offset = 0;
    while offset < rows.len() {
        let size = batch_len(&rows[offset..], layout.packet)?;
        let chunk = &rows[offset..offset + size];
        if daily && !layout.upsert {
            let mut delete = QueryBuilder::new("DELETE FROM hrd_absensi");
            day_filter(&mut delete, &plan.site, chunk, plan.start, layout.native);
            metrics::record(1, 0, 0, 0);
            delete.build().execute(&mut *tx).await?;
        }
        metrics::record(1, 0, 0, 0);
        insert_query(chunk, &plan.site, layout.native, daily && layout.upsert)
            .build()
            .execute(&mut *tx)
            .await?;
        offset += size;
        progress(format!("MySQL  ·  {} / {}", offset, rows.len()));
    }
    if !daily {
        let mut verify = QueryBuilder::new(if layout.native {
            "SELECT ABSENID,DATE_FORMAT(TANGGAL,'%d-%m-%Y') FROM hrd_absensi"
        } else {
            "SELECT ABSENID,TANGGAL FROM hrd_absensi"
        });
        period_filter(&mut verify, plan, layout.native);
        metrics::record(1, 0, 0, 0);
        use futures_util::TryStreamExt;
        let mut cursor = verify.build_query_as::<(String, String)>().fetch(&mut *tx);
        while let Some((id, date)) = cursor.try_next().await? {
            metrics::record(0, 1, 0, 0);
            ensure!(
                expected
                    .get_mut(id.as_str())
                    .is_some_and(|dates| dates.remove(date.as_str())),
                "Identitas rekap MySQL tidak sesuai"
            );
        }
        ensure!(
            expected.values().all(HashSet::is_empty),
            "Rekap MySQL tidak lengkap"
        );
    }
    fence().await?;
    tx.commit().await?;
    metrics::record(0, 0, rows.len() as u64, 0);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_packets_and_placeholders() -> Result<()> {
        let rows = vec![Summary::default(); BATCH + 2];
        assert_eq!(batch_len(&rows, 1 << 20)?, 500);
        assert_eq!(batch_len(&rows, 1280)?, 2);
        assert!(batch_len(&rows, 999).is_err());
        let query = insert_query(&rows[..BATCH], "KANPUS", false, true);
        assert_eq!(query.sql().matches('?').count(), 14 * BATCH);
        assert!(query.sql().contains("ON DUPLICATE KEY UPDATE"));
        Ok(())
    }
    #[test]
    fn calendar_filters() -> Result<()> {
        // Days in the month minus Sundays.
        for (date, n) in [
            ("2024-02-01", 25),
            ("2026-02-01", 24),
            ("2026-12-31", 27),
            ("2025-04-01", 26),
        ] {
            let plan = Plan::month(Mode::Monthly, "KANPUS", date.parse()?);
            for native in [true, false] {
                let mut q = QueryBuilder::new("DELETE FROM hrd_absensi");
                period_filter(&mut q, &plan, native);
                assert_eq!(q.sql().matches('?').count(), if native { 3 } else { n + 1 });
                assert!(q.sql().contains("WHERE IDDATA=?"));
                assert!(!q.sql().contains("'KANPUS'"));
                assert!(!q.sql().contains("STR_TO_DATE"));
                assert_eq!(native, q.sql().contains("DAYOFWEEK(TANGGAL)<>1"));
            }
        }
        Ok(())
    }
    #[test]
    fn reject_ambiguous_upsert_keys() {
        let mut keys =
            ["IDDATA", "TANGGAL", "ABSENID"].map(|c| ("PRIMARY".into(), Some(c.into()), None));
        assert!(exact_key(&keys));
        assert!(!exact_key(&keys[..2]));
        keys[0].2 = Some(1);
        assert!(!exact_key(&keys));
        keys[0].2 = None;
        keys[1].0 = "other".into();
        assert!(!exact_key(&keys));
    }
}
