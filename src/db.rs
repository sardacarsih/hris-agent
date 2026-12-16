use crate::{config::Config, model::*};
use anyhow::{Context, Result, ensure};
use chrono::{NaiveDateTime, Timelike};
use oracle::Connection;
use sqlx::{Connection as _, MySqlConnection, PgConnection};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
fn timed<T>(f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    runtime()?.block_on(async {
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
async fn woowtime(cfg: &Config, mode: Mode) -> Result<PgConnection> {
    let url = cfg.database("HRIS_POSTGRES", mode)?;
    tokio::time::timeout(Duration::from_secs(15), PgConnection::connect(&url))
        .await?
        .map_err(|_| anyhow::anyhow!("Koneksi Woowtime gagal. Periksa tunnel dan HRIS_POSTGRES."))
}
pub fn server_time(cfg: &Config, mode: Mode) -> Result<String> {
    timed(async {
        Ok(sqlx::query_scalar::<_, String>("SELECT NOW()::text")
            .fetch_one(&mut woowtime(cfg, mode).await?)
            .await?)
    })
}
pub fn office(cfg: &Config, plan: &Plan) -> Result<Vec<Punch>> {
    let start = plan.start.and_hms_opt(0, 0, 0).unwrap();
    let end = plan.end.succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap();
    let rows = timed(async {
        let mut conn = woowtime(cfg, plan.mode).await?;
        let query = sqlx::query_as::<_, (String, NaiveDateTime, String)>(
            "SELECT userid::text, checktime::timestamp, coalesce(checktype::text,'')
             FROM checkinout WHERE checktime >= $1 AND checktime < $2 ORDER BY checktime, userid",
        )
        .bind(start)
        .bind(end);
        Ok::<_, anyhow::Error>(query.fetch_all(&mut conn).await?)
    })?;
    rows.into_iter()
        .map(|(id, at, device)| {
            ensure!(!id.trim().is_empty(), "Woowtime mengembalikan ID kosong");
            Ok(Punch {
                id,
                at,
                device,
                name: String::new(),
                code: String::new(),
            })
        })
        .collect()
}
pub fn oracle(cfg: &Config) -> Result<Connection> {
    let user = cfg.need("HRIS_ORACLE_USER")?;
    let pass = cfg.need("HRIS_ORACLE_PASSWORD")?;
    let dsn = cfg.need("HRIS_ORACLE_DSN")?;
    let conn = Connection::connect(user, pass, dsn)
        .context("Gagal membuka Oracle. Periksa OCI x64 dan .env")?;
    conn.set_call_timeout(Some(Duration::from_secs(120)))?;
    Ok(conn)
}
// HRD_FINGER menyimpan ID tanpa unit. Tolak kunci yang merujuk dua unit.
pub fn verify_unit(conn: &Connection, plan: &Plan, rows: &[Punch]) -> Result<usize> {
    let key = if plan.mode.office() || plan.site == "FBNPAHLAWAN" {
        "ABSENID"
    } else {
        "NOABSEN"
    };
    // In a shared schema the other units may use a different ID column.
    let other = if key == "ABSENID" {
        "NOABSEN"
    } else {
        "ABSENID"
    };
    let columns = conn.query("SELECT * FROM HRD_KARYAWAN WHERE 1=0", &[])?;
    let has_other = columns.column_info().iter().any(|c| c.name() == other);
    let mut sql = format!(
        "SELECT DISTINCT TRIM(CAST({key} AS VARCHAR2(128))), TRIM(IDDATA) FROM HRD_KARYAWAN WHERE {key} IS NOT NULL"
    );
    if has_other {
        sql.push_str(&format!(" UNION SELECT TRIM(CAST({other} AS VARCHAR2(128))), TRIM(IDDATA)
            FROM HRD_KARYAWAN WHERE {other} IS NOT NULL AND (TRIM(IDDATA) IS NULL OR TRIM(IDDATA) <> :site)"));
    }
    let mut owners = HashMap::new();
    let records = if has_other {
        conn.query_named(&sql, &[("site", &plan.site)])
    } else {
        conn.query(&sql, &[])
    };
    for record in records.context("Tidak bisa memverifikasi kolom unit Oracle")? {
        let record = record?;
        let Some(id) = record.get::<_, Option<String>>(0)? else {
            continue;
        };
        let unit = record.get::<_, Option<String>>(1)?.unwrap_or_default();
        check_owner(&mut owners, id, unit, &plan.site)?;
    }
    let count = owners.values().filter(|v| **v == plan.site).count();
    ensure!(count > 0, "Unit tidak ditemukan di HRD_KARYAWAN");
    ensure!(
        rows.iter().all(|p| owners.get(&p.id) == Some(&plan.site)),
        "ID sumber tidak terdaftar untuk unit ini"
    );
    Ok(count)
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
            "ID absensi dipakai lintas unit. Proses dibatalkan."
        );
    }
    owners.insert(id, unit);
    Ok(())
}

pub fn insert(
    conn: &Connection,
    plan: &Plan,
    rows: &[Punch],
    progress: &dyn Fn(String),
) -> Result<u64> {
    ensure!(!rows.is_empty(), "Sumber kosong, Oracle tidak diubah");
    let sql = if plan.mode.office() {
        "INSERT INTO HRD_FINGER(IDKARYAWAN, ABSENSI, IDMESIN)
         SELECT :id,:atime,:device FROM dual
         WHERE NOT EXISTS (SELECT 1 FROM HRD_FINGER WHERE IDKARYAWAN=:id AND ABSENSI=:atime)"
    } else {
        "INSERT INTO HRD_FINGER(IDKARYAWAN, ABSENSI, IDMESIN, KETERANGAN)
         SELECT :id,:atime,:device,'HRIS TRIGGER' FROM dual
         WHERE NOT EXISTS (SELECT 1 FROM HRD_FINGER WHERE IDKARYAWAN=:id AND ABSENSI=:atime)"
    };
    let mut stmt = conn.statement(sql).build()?;
    let mut inserted = 0;
    for (n, p) in rows.iter().enumerate() {
        let at = p.at.with_nanosecond(0).unwrap();
        stmt.execute_named(&[("id", &p.id), ("atime", &at), ("device", &p.device)])?;
        inserted += stmt.row_count()?;
        if n % 500 == 0 {
            progress(format!("Oracle  ·  {} / {}", n + 1, rows.len()))
        }
    }
    Ok(inserted)
}
pub fn report(conn: &Connection, plan: &Plan) -> Result<Vec<Summary>> {
    let (start, end) = plan.dates();
    let period = plan.period();
    let mut template;
    let cursor = match plan.mode {
        Mode::Daily | Mode::Monthly | Mode::Estate
            if plan.mode.office() || plan.site == "FBNPAHLAWAN" =>
        {
            template = match plan.mode {
                Mode::Daily => include_str!("../sql/daily.sql"),
                Mode::Monthly => include_str!("../sql/monthly.sql"),
                _ => include_str!("../sql/fbn.sql"),
            }
            .to_string();
            // Holidays can be global or unit-specific depending on the Oracle schema.
            for (table, alias, join) in [
                ("HRD_LIBURNASIONAL", "LI", "TRUNC(LI.TGLLIBUR) = DN.Tanggal"),
                ("HRD_IZIN", "IZ", "IZ.NOABSEN = B.ABSENID"),
            ] {
                let columns = conn.query(&format!("SELECT * FROM {table} WHERE 1=0"), &[])?;
                if columns
                    .column_info()
                    .iter()
                    .any(|col| col.name() == "IDDATA")
                {
                    ensure!(
                        template.matches(join).count() == 1,
                        "Kondisi unit rekap tidak dapat dipasang"
                    );
                    template =
                        template.replace(join, &format!("{join} AND {alias}.IDDATA = :site"));
                }
            }
            conn.query_named(
                &template,
                &[
                    ("site", &plan.site),
                    ("tglawal", &start),
                    ("tglakhir", &end),
                ],
            )?
        }
        _ => conn.query_named(
            include_str!("../sql/estate.sql"),
            &[
                ("site", &plan.site),
                ("tglawal", &start),
                ("tglakhir", &end),
                ("periode", &period),
            ],
        )?,
    };
    let mut rows = vec![];
    for record in cursor {
        let record = record?;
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
async fn mysql(cfg: &Config, mode: Mode) -> Result<MySqlConnection> {
    let url = cfg.database("HRIS_MYSQL", mode)?;
    let mut conn = tokio::time::timeout(Duration::from_secs(15), MySqlConnection::connect(&url))
        .await?
        .map_err(|_| anyhow::anyhow!("Gagal membuka MySQL. Periksa HRIS_MYSQL."))?;
    let engine:String=sqlx::query_scalar("SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='hrd_absensi'").fetch_one(&mut conn).await?;
    ensure!(
        engine.eq_ignore_ascii_case("InnoDB"),
        "hrd_absensi harus memakai InnoDB"
    );
    Ok(conn)
}
pub fn check_mysql(cfg: &Config, mode: Mode) -> Result<()> {
    timed(async {
        mysql(cfg, mode).await?.close().await?;
        Ok(())
    })
}
pub fn publish(
    cfg: &Config,
    plan: &Plan,
    rows: &[Summary],
    progress: &dyn Fn(String),
) -> Result<()> {
    ensure!(
        !rows.is_empty() && plan.mode.office(),
        "Rekap kosong atau bukan Kanpus"
    );
    let mut unique = HashSet::new();
    for r in rows {
        ensure!(
            in_scope(plan, r)? && unique.insert((&r.absenid, &r.tanggal)),
            "Rekap duplikat atau di luar cakupan"
        );
    }
    timed(async {
        let mut db = mysql(cfg, plan.mode).await?;
        write_mysql(&mut db, plan, rows, progress).await
    })
}
async fn write_mysql(
    db: &mut MySqlConnection,
    plan: &Plan,
    rows: &[Summary],
    progress: &dyn Fn(String),
) -> Result<()> {
    let mut tx = db.begin().await?;
    if plan.mode == Mode::Monthly {
        sqlx::query("DELETE FROM hrd_absensi WHERE DATE_FORMAT(STR_TO_DATE(TANGGAL,'%d-%m-%Y'),'%Y%m')=? AND IDDATA='KANPUS'")
                .bind(plan.period()).execute(&mut *tx).await?;
    }
    for (i, row) in rows.iter().enumerate() {
        if plan.mode == Mode::Daily {
            sqlx::query(
                "DELETE FROM hrd_absensi WHERE ABSENID=? AND TANGGAL=? AND IDDATA='KANPUS'",
            )
            .bind(&row.absenid)
            .bind(&row.tanggal)
            .execute(&mut *tx)
            .await?;
        }
        let mut insert=sqlx::query("INSERT INTO hrd_absensi
                (ABSENID,NAMA,TANGGAL,NAMAHARI,NAMABULAN,INFOLIBUR,INFOLIBUR2,JAMMASUK,JAMTERLAMBAT,JAMISTIRAHAT,JAMKEMBALIISTIRAHAT,TERLAMBATISTIRAHAT,JAMPULANG,IDDATA)
                VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,'KANPUS')");
        for field in row.fields() {
            insert = insert.bind(field);
        }
        insert.execute(&mut *tx).await?;
        if i % 500 == 0 {
            progress(format!("MySQL  ·  {} / {}", i + 1, rows.len()))
        }
    }
    tx.commit().await?;
    Ok(())
}

pub fn total(cfg: &Config, plan: &Plan) -> Result<i64> {
    timed(async {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM checkinout WHERE checktime >= $1 AND checktime < $2",
        )
        .bind(plan.start.and_hms_opt(0, 0, 0).unwrap())
        .bind(plan.end.succ_opt().unwrap().and_hms_opt(0, 0, 0).unwrap())
        .fetch_one(&mut woowtime(cfg, plan.mode).await?)
        .await?)
    })
}

#[cfg(all(test, feature = "staging"))]
#[path = "staging.rs"]
mod staging;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_shared_ids_in_either_order() {
        for (a, b) in [("KANPUS", "XYZ"), ("XYZ", "KANPUS")] {
            let mut owners = HashMap::new();
            check_owner(&mut owners, "17".into(), a.into(), "KANPUS").unwrap();
            assert!(check_owner(&mut owners, "17".into(), b.into(), "KANPUS").is_err());
        }
    }
}
