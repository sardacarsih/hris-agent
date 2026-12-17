use crate::{config::Config, metrics, model::*, state};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDateTime, Timelike, Weekday};
use oracle::{Connection, sql_type::ToSql};
use sqlx::{Connection as _, MySqlConnection};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
mod mysql;
mod postgres;
pub(crate) use mysql::publish_changes;
pub use mysql::{check_mysql, publish};
pub use postgres::*;

const BATCH: usize = 500;
type Pools<P> = Mutex<Option<HashMap<Mode, (String, P)>>>;
fn pooled<P: Clone>(
    pools: &Pools<P>,
    mode: Mode,
    url: &str,
    create: impl FnOnce() -> sqlx::Result<P>,
) -> Result<P> {
    let key = state::hash(url);
    let mut guard = pools.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    if let Some((old, pool)) = map.get(&mode)
        && *old == key
    {
        return Ok(pool.clone());
    }
    let pool = create()?;
    map.insert(mode, (key, pool.clone()));
    Ok(pool)
}
pub(crate) fn io() -> Result<&'static tokio::runtime::Runtime> {
    static IO: LazyLock<std::io::Result<tokio::runtime::Runtime>> = LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
    });
    IO.as_ref()
        .map_err(|_| anyhow::anyhow!("Runtime database gagal"))
}
pub(crate) fn timed<T>(f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    io()?.block_on(async {
        tokio::time::timeout(Duration::from_secs(180), f)
            .await
            .context("Batas waktu database terlampaui")?
    })
}
pub fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

type Columns = Arc<Mutex<HashMap<&'static str, HashSet<String>>>>;
pub struct Oracle {
    conn: Connection,
    columns: Columns,
}
impl std::ops::Deref for Oracle {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}
impl Oracle {
    fn has(&self, table: &'static str, column: &str) -> Result<bool> {
        let mut cache = self.columns.lock().unwrap();
        if let Some(names) = cache.get(table) {
            return Ok(names.contains(column));
        }
        metrics::record(1, 0, 0, 0);
        let cursor = self.query(&format!("SELECT * FROM {table} WHERE 1=0"), &[])?;
        let names: HashSet<_> = cursor
            .column_info()
            .iter()
            .map(|col| col.name().to_owned())
            .collect();
        let found = names.contains(column);
        cache.insert(table, names);
        Ok(found)
    }
}
pub fn oracle(cfg: &Config) -> Result<Oracle> {
    static CACHE: Mutex<Option<(String, Columns)>> = Mutex::new(None);
    let user = cfg.need("HRIS_ORACLE_USER")?;
    let pass = cfg.need("HRIS_ORACLE_PASSWORD")?;
    let dsn = cfg.need("HRIS_ORACLE_DSN")?;
    let key = state::hash(serde_json::to_vec(&[&user, &pass, &dsn])?);
    let conn = Connection::connect(user, pass, dsn)
        .context("Gagal membuka Oracle. Periksa OCI x64 dan .env")?;
    conn.set_call_timeout(Some(Duration::from_secs(120)))?;
    let mut cache = CACHE.lock().unwrap();
    if cache.as_ref().is_none_or(|(k, _)| *k != key) {
        *cache = Some((key, Default::default()));
    }
    Ok(Oracle {
        conn,
        columns: cache.as_ref().unwrap().1.clone(),
    })
}

// A few fixed bind counts keep Oracle from hard-parsing a new cursor for every batch size.
fn padded(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    [8, 32, 128, BATCH]
        .into_iter()
        .find(|&size| size >= n)
        .unwrap_or(n)
}
fn id_names(ids: &[String]) -> Vec<String> {
    (0..padded(ids.len())).map(|i| format!("id{i}")).collect()
}
fn id_filter(column: &str, names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }
    format!(
        " AND TRIM(CAST({column} AS VARCHAR2(128))) IN (:{})",
        names.join(",:")
    )
}
/// A string bound as VARCHAR2. The driver binds `String` as NVARCHAR2, which makes
/// Oracle wrap the VARCHAR2 column in SYS_OP_C2C and so ignore an index on it.
struct Text<'a>(&'a str);
impl ToSql for Text<'_> {
    fn oratype(&self, _: &Connection) -> oracle::Result<oracle::sql_type::OracleType> {
        // One buffer size for all short values keeps a single child cursor.
        Ok(oracle::sql_type::OracleType::Varchar2(
            self.0.len().max(128) as u32,
        ))
    }
    fn to_sql(&self, val: &mut oracle::SqlValue) -> oracle::Result<()> {
        ToSql::to_sql(&self.0, val)
    }
}
fn texts(ids: &[String]) -> Vec<Text<'_>> {
    ids.iter().map(|id| Text(id)).collect()
}
fn id_binds<'a>(names: &'a [String], ids: &'a [Text<'a>]) -> Vec<(&'a str, &'a dyn ToSql)> {
    // Padding repeats the last ID; a duplicate in IN (...) matches no extra rows.
    let fill = ids.iter().chain(std::iter::repeat(ids.last()).flatten());
    names
        .iter()
        .zip(fill)
        .map(|(n, id)| (n.as_str(), id as &dyn ToSql))
        .collect()
}
pub fn affected(rows: &[Punch]) -> Vec<String> {
    let mut ids: Vec<_> = rows
        .iter()
        .map(|r| r.id.as_str())
        .collect::<HashSet<_>>()
        .into_iter()
        .map(String::from)
        .collect();
    ids.sort_unstable();
    ids
}
pub fn verify_unit(conn: &Oracle, plan: &Plan, rows: &[Punch]) -> Result<usize> {
    verify_owners(conn, plan, &affected(rows), true)
}
// No owner cache. The alternate key on another unit can also collide with HRD_FINGER.
pub fn verify_ids(conn: &Oracle, plan: &Plan, ids: &[String]) -> Result<usize> {
    verify_owners(conn, plan, ids, false)
}
/// (ID, unit) rows of HRD_KARYAWAN for these IDs; an empty `ids` reads every row.
fn owners(conn: &Oracle, plan: &Plan, ids: &[String]) -> Result<Vec<(String, String)>> {
    let (key, other) = if plan.mode.office() || plan.site == "FBNPAHLAWAN" {
        ("ABSENID", "NOABSEN")
    } else {
        ("NOABSEN", "ABSENID")
    };
    let has_other = conn.has("HRD_KARYAWAN", other)?;
    let mut owners = Vec::new();
    let site = Text(&plan.site);
    for chunk in ids.chunks(BATCH).chain(ids.is_empty().then_some(ids)) {
        let names = id_names(chunk);
        let values = texts(chunk);
        let mut binds = id_binds(&names, &values);
        let select = |col: &str| {
            format!(
                "SELECT TRIM(CAST({col} AS VARCHAR2(128))),TRIM(IDDATA)
            FROM HRD_KARYAWAN WHERE {col} IS NOT NULL {}",
                id_filter(col, &names)
            )
        };
        let mut sql = select(key);
        if has_other {
            // The other column only counts for other units.
            sql.push_str(&format!(
                " UNION ALL {} AND (TRIM(IDDATA) IS NULL OR TRIM(IDDATA) <> :site)",
                select(other)
            ));
            binds.push(("site", &site));
        }
        metrics::record(1, 0, 0, 0);
        for record in conn
            .query_named(&sql, &binds)
            .context("Tidak bisa memverifikasi kolom unit Oracle")?
        {
            let record = record?;
            metrics::record(0, 1, 0, 0);
            if let Some(id) = record.get::<_, Option<String>>(0)? {
                owners.push((id, record.get::<_, Option<String>>(1)?.unwrap_or_default()));
            }
        }
    }
    Ok(owners)
}
fn verify_owners(conn: &Oracle, plan: &Plan, ids: &[String], full: bool) -> Result<usize> {
    // An empty scope explicitly requests a full integrity check.
    let scope = if full { &[][..] } else { ids };
    let mut owners = HashMap::new();
    for (id, unit) in self::owners(conn, plan, scope)? {
        check_owner(&mut owners, id, unit, &plan.site)?;
    }
    let count = owners.values().filter(|v| **v == plan.site).count();
    ensure!(count > 0, "Unit tidak ditemukan di HRD_KARYAWAN");
    ensure!(
        ids.iter().all(|id| owners.get(id) == Some(&plan.site)),
        "ID sumber tidak terdaftar untuk unit ini"
    );
    Ok(count)
}
/// Outbox code for an attendance ID held by several HRD_KARYAWAN rows of the unit.
pub const DUPLICATE_OWNER: &str = "DUPLICATE_OWNER";
/// Outbox code for an ID that is unknown, of another unit, or shared across units.
pub const INVALID_OWNER: &str = "INVALID_OWNER";

/// Source IDs Kanpus must hold back, with their outbox code: an attendance ID has to
/// belong to exactly one HRD_KARYAWAN row, of this unit. Unknown cards (PJT, CS, visitors),
/// IDs of another unit and IDs shared by several rows are returned so the rest of the
/// batch or month is still processed.
pub fn invalid_owners(
    conn: &Oracle,
    plan: &Plan,
    ids: &[String],
) -> Result<BTreeMap<String, &'static str>> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    Ok(invalid_from(&owners(conn, plan, ids)?, ids, &plan.site))
}
fn invalid_from(
    owners: &[(String, String)],
    ids: &[String],
    site: &str,
) -> BTreeMap<String, &'static str> {
    ids.iter()
        .filter_map(|id| {
            let units: Vec<_> = owners
                .iter()
                .filter(|(o, _)| o == id)
                .map(|(_, u)| u)
                .collect();
            let code = match units[..] {
                [unit] if unit == site => return None,
                [_, _, ..] if units.iter().all(|u| *u == site) => DUPLICATE_OWNER,
                _ => INVALID_OWNER,
            };
            Some((id.clone(), code))
        })
        .collect()
}
fn check_owner(
    owners: &mut HashMap<String, String>,
    id: String,
    unit: String,
    site: &str,
) -> Result<()> {
    if let Some(previous) = owners.get(&id) {
        ensure!(
            previous == &unit || (previous != site && unit != site),
            "ID absensi {id} dipakai lintas unit ({previous} dan {unit}). Proses dibatalkan."
        );
    }
    owners.insert(id, unit);
    Ok(())
}

fn unique_punches(rows: &[Punch]) -> Vec<(&Punch, NaiveDateTime)> {
    let mut seen = HashSet::new();
    rows.iter()
        .filter_map(|p| {
            let at = p.at.with_nanosecond(0).unwrap();
            seen.insert((&p.id, at)).then_some((p, at))
        })
        .collect()
}
pub fn insert(
    conn: &Connection,
    plan: &Plan,
    rows: &[Punch],
    progress: &dyn Fn(String),
) -> Result<u64> {
    ensure!(!rows.is_empty(), "Sumber kosong, Oracle tidak diubah");
    ensure!(!conn.autocommit(), "Autocommit Oracle harus nonaktif");
    let (extra, value) = if plan.mode.office() {
        ("", "")
    } else {
        (", KETERANGAN", ",'HRIS TRIGGER'")
    };
    let sql=format!("INSERT INTO HRD_FINGER(IDKARYAWAN, ABSENSI, IDMESIN{extra})
        SELECT s.pid,s.stamp,s.device{value} FROM
        (SELECT :1 AS pid,:2 AS stamp,:3 AS device FROM dual) s
        WHERE NOT EXISTS (SELECT 1 FROM HRD_FINGER f WHERE f.IDKARYAWAN=s.pid AND f.ABSENSI=s.stamp)");
    let unique = unique_punches(rows);
    let result = (|| -> Result<u64> {
        // The driver auto-executes a full buffer. Keep one spare slot for explicit flushes.
        let mut stmt = conn.batch(&sql, BATCH + 1).with_row_counts().build()?;
        let mut inserted = 0;
        for (i, chunk) in unique.chunks(BATCH).enumerate() {
            for (p, at) in chunk {
                stmt.append_row(&[&p.id, at, &p.device])?;
            }
            metrics::record(1, 0, 0, 0);
            stmt.execute()?;
            let counts = stmt.row_counts()?;
            ensure!(
                counts.len() == chunk.len() && counts.iter().all(|&n| n <= 1),
                "Hasil batch Oracle tidak sesuai"
            );
            inserted += counts.iter().sum::<u64>();
            progress(format!(
                "Oracle  ·  {} / {}",
                i * BATCH + chunk.len(),
                unique.len()
            ));
        }
        Ok(inserted)
    })();
    if result.is_err() {
        conn.rollback()?;
    }
    let inserted = result?;
    metrics::record(0, 0, inserted, rows.len() - inserted as usize);
    Ok(inserted)
}
pub fn report(conn: &Oracle, plan: &Plan) -> Result<Vec<Summary>> {
    report_scope(conn, plan, None)
}
pub fn report_scope(conn: &Oracle, plan: &Plan, scope: Option<&[String]>) -> Result<Vec<Summary>> {
    let template = if plan.mode.office() {
        include_str!("../sql/office.sql")
    } else if plan.mode == Mode::Estate && plan.site == "FBNPAHLAWAN" {
        include_str!("../sql/fbn.sql")
    } else {
        include_str!("../sql/estate.sql")
    };
    if let Some(ids) = scope {
        ensure!(
            plan.mode == Mode::Daily && !ids.is_empty(),
            "Cakupan ID tidak valid"
        );
        let mut rows = Vec::new();
        for chunk in ids.chunks(BATCH) {
            let partial = query_report(conn, plan, template, chunk)?;
            let mut seen = HashSet::new();
            for row in &partial {
                let id = row
                    .absenid
                    .strip_suffix("-KANPUS")
                    .context("Unit rekap harian salah")?
                    .trim();
                ensure!(
                    chunk.iter().any(|expected| expected == id) && seen.insert(id),
                    "ID rekap harian di luar cakupan atau duplikat"
                );
            }
            rows.extend(partial);
        }
        return Ok(rows);
    }
    let rows = query_report(conn, plan, template, &[])?;
    if plan.mode == Mode::Monthly {
        metrics::record(1, 0, 0, 0);
        let roster = conn
            .query_as::<String>(
                "SELECT ABSENID || '-' || :1 FROM HRD_KARYAWAN
            WHERE NONAKTIF='T' AND IDDATA=:2",
                &[&Text(&plan.site), &Text(&plan.site)],
            )?
            .collect::<oracle::Result<Vec<_>>>()?;
        metrics::record(0, roster.len(), 0, 0);
        validate_month(plan, &rows, &roster)?;
    }
    Ok(rows)
}
fn validate_month(plan: &Plan, rows: &[Summary], roster: &[String]) -> Result<()> {
    let employees: HashSet<_> = roster.iter().collect();
    let days = plan
        .start
        .iter_days()
        .take_while(|d| *d <= plan.end)
        .filter(|d| d.weekday() != Weekday::Sun)
        .count();
    ensure!(
        !employees.is_empty()
            && employees.len() == roster.len()
            && rows.len() == employees.len() * days,
        "Jumlah rekap tidak sesuai karyawan aktif dan hari kerja"
    );
    let mut seen = HashSet::new();
    for row in rows {
        let day = chrono::NaiveDate::parse_from_str(&row.tanggal, "%d-%m-%Y")?;
        ensure!(
            employees.contains(&row.absenid)
                && (plan.start..=plan.end).contains(&day)
                && day.weekday() != Weekday::Sun
                && seen.insert((&row.absenid, day)),
            "Identitas rekap bulanan tidak sesuai"
        );
    }
    Ok(())
}
fn query_report(
    conn: &Oracle,
    plan: &Plan,
    template: &str,
    ids: &[String],
) -> Result<Vec<Summary>> {
    let (start, end) = plan.dates();
    let period = plan.period();
    let names = id_names(ids);
    let values = texts(ids);
    let (site, start, end, period) = (Text(&plan.site), Text(&start), Text(&end), Text(&period));
    let mut binds = id_binds(&names, &values);
    binds.push(("site", &site));
    binds.push(("tglawal", &start));
    binds.push(("tglakhir", &end));
    let mut sql = template.to_owned();
    if plan.mode.office() || (plan.mode == Mode::Estate && plan.site == "FBNPAHLAWAN") {
        let office = sql.contains("/*employee_scope*/");
        ensure!(office || ids.is_empty(), "Filter ID tidak tersedia");
        sql = sql
            .replace("/*employee_scope*/", &id_filter("B.ABSENID", &names))
            .replace(
                "/*daily_filter*/",
                if plan.mode == Mode::Daily {
                    "AND P.JAM_MASUK IS NOT NULL"
                } else {
                    ""
                },
            );
        for (table, alias, marker, legacy) in [
            (
                "HRD_LIBURNASIONAL",
                "LI",
                "/*holiday_unit*/",
                "TRUNC(LI.TGLLIBUR) = DN.Tanggal",
            ),
            (
                "HRD_IZIN",
                "IZ",
                "/*permission_unit*/",
                "IZ.NOABSEN = B.ABSENID",
            ),
        ] {
            if conn.has(table, "IDDATA")? {
                let join = if office { marker } else { legacy };
                ensure!(
                    sql.matches(join).count() == 1,
                    "Kondisi unit rekap tidak dapat dipasang"
                );
                sql = sql.replace(join, &format!("{join} AND {alias}.IDDATA = :site"));
            }
        }
    } else {
        binds.push(("periode", &period));
    }
    metrics::record(1, 0, 0, 0);
    let cursor = conn.query_named(&sql, &binds)?;
    let mut rows = vec![];
    for record in cursor {
        let record = record?;
        metrics::record(0, 1, 0, 0);
        let field = |name: &str| {
            record
                .get::<_, Option<String>>(name)
                .map(Option::unwrap_or_default)
        };
        let row = Summary {
            absenid: field("IDKARYAWAN")?,
            nama: field("NAMA")?,
            tanggal: field("TANGGAL")?,
            nama_hari: field("NAMA_HARI")?,
            nama_bulan: field("NAMABULAN")?,
            info_libur: field("INFOLIBUR")?,
            info_libur2: field("INFOLIBUR2")?,
            jam_masuk: field("JAM_MASUK")?,
            jam_terlambat: field("JAM_TERLAMBAT")?,
            jam_istirahat: field("JAM_ISTIRAHAT")?,
            jam_kembali_istirahat: field("JAM_KEMBALI_ISTIRAHAT")?,
            terlambat_istirahat: field("TL_KEMBALI")?,
            jam_pulang: field("JAM_PULANG")?,
        };
        if in_scope(plan, &row)? {
            rows.push(row)
        }
    }
    Ok(rows)
}
#[cfg(all(test, feature = "staging"))]
#[path = "staging.rs"]
mod staging;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dedup_seconds_across_batches() -> Result<()> {
        let mut rows = read_log("1\t2024-02-02 07:00:00\t1\t1", false)?;
        let first = rows[0].clone();
        for i in 1..=BATCH {
            let mut row = first.clone();
            row.at += chrono::Duration::seconds(i as i64);
            rows.push(row);
        }
        let mut duplicate = first.clone();
        duplicate.device = "B".into();
        duplicate.at += chrono::Duration::milliseconds(500);
        rows.push(duplicate);
        let mut other = first.clone();
        other.id = "2".into();
        rows.push(other);
        let unique = unique_punches(&rows);
        assert_eq!(unique.len(), BATCH + 2);
        assert_eq!(unique[0].0.device, first.device);
        assert_eq!(affected(&rows), ["1", "2"]);
        Ok(())
    }
    #[test]
    fn bind_counts_are_padded() {
        for (n, size) in [
            (0, 0),
            (1, 8),
            (8, 8),
            (9, 32),
            (129, BATCH),
            (BATCH, BATCH),
        ] {
            assert_eq!(padded(n), size);
        }
        let ids = ["a", "b", "c"].map(String::from);
        let names = id_names(&ids);
        let values = texts(&ids);
        let binds = id_binds(&names, &values);
        assert_eq!(binds.len(), 8);
        assert_eq!(id_filter("X", &names).matches(':').count(), 8);
    }
    #[test]
    fn complete_month_requires_each_employee_and_workday() -> Result<()> {
        for date in ["2024-02-01", "2025-02-01", "2026-12-01"] {
            let plan = Plan::month(Mode::Monthly, "", date.parse()?);
            let ids = vec!["1-KANPUS".to_owned(), "2-KANPUS".to_owned()];
            let mut rows = Vec::new();
            for day in plan
                .start
                .iter_days()
                .take_while(|d| *d <= plan.end)
                .filter(|d| d.weekday() != Weekday::Sun)
            {
                for id in &ids {
                    rows.push(Summary {
                        absenid: id.clone(),
                        tanggal: day.format("%d-%m-%Y").to_string(),
                        ..Default::default()
                    });
                }
            }
            validate_month(&plan, &rows, &ids)?;
            assert!(validate_month(&plan, &rows[1..], &ids).is_err());
            rows[0] = rows[1].clone();
            assert!(validate_month(&plan, &rows, &ids).is_err());
            rows[0].absenid = "3-KANPUS".into();
            assert!(validate_month(&plan, &rows, &ids).is_err());
        }
        Ok(())
    }
    #[test]
    fn monthly_skips_ids_that_are_not_unique_to_the_unit() {
        let own = |id: &str, unit: &str| (id.to_owned(), unit.to_owned());
        let owners = [
            own("1", "KANPUS"),
            own("2", "FSLKEBUN"),
            own("3", "KANPUS"),
            own("3", "FSLKEBUN"),
            own("4", "KANPUS"),
            own("4", "KANPUS"),
        ];
        let ids = ["1", "2", "3", "4", "5"].map(String::from);
        let bad = invalid_from(&owners, &ids, "KANPUS");
        let code = |id: &str, c: &'static str| (id.to_owned(), c);
        assert_eq!(
            bad,
            BTreeMap::from([
                code("2", INVALID_OWNER),
                code("3", INVALID_OWNER),
                code("4", DUPLICATE_OWNER),
                code("5", INVALID_OWNER),
            ])
        );
    }
    #[test]
    fn reject_shared_ids_in_either_order() {
        for (a, b) in [("KANPUS", "XYZ"), ("XYZ", "KANPUS")] {
            let mut owners = HashMap::new();
            check_owner(&mut owners, "17".into(), a.into(), "KANPUS").unwrap();
            let err = check_owner(&mut owners, "17".into(), b.into(), "KANPUS").unwrap_err();
            assert!(
                err.to_string()
                    .contains("ID absensi 17 dipakai lintas unit")
            );
        }
    }
}
