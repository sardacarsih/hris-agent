//! Only compiled with --features staging. No connection fallback to application credentials.
use super::mysql::{Layout, write_mysql};
use super::*;
use chrono::NaiveDate;
use std::env;

#[test]
#[ignore = "dedicated MySQL staging server"]
fn mysql_transaction() -> Result<()> {
    let url = env::var("HRIS_TEST_MYSQL")?;
    timed(async {
        let mut db = MySqlConnection::connect(&url).await?;
        // The temporary table shadows any persistent table for this one connection.
        sqlx::query(
            "CREATE TEMPORARY TABLE hrd_absensi(
            ABSENID VARCHAR(80), NAMA VARCHAR(80), TANGGAL VARCHAR(20), NAMAHARI VARCHAR(20),
            NAMABULAN VARCHAR(20), INFOLIBUR VARCHAR(80), INFOLIBUR2 VARCHAR(80),
            JAMMASUK VARCHAR(20), JAMTERLAMBAT VARCHAR(20), JAMISTIRAHAT VARCHAR(20),
            JAMKEMBALIISTIRAHAT VARCHAR(20), TERLAMBATISTIRAHAT VARCHAR(20), JAMPULANG VARCHAR(20),
            IDDATA VARCHAR(20), PRIMARY KEY(ABSENID,TANGGAL,IDDATA)) ENGINE=InnoDB",
        )
        .execute(&mut db)
        .await?;
        sqlx::query("INSERT INTO hrd_absensi (ABSENID,TANGGAL,IDDATA) VALUES ('1','01-02-2024','KEBUN'),('2','01-01-2024','KANPUS'),('old','02-02-2024','KANPUS')").execute(&mut db).await?;
        let date = NaiveDate::from_ymd_opt(2024, 2, 2).unwrap();
        let row = Summary {
            absenid: "1-KANPUS".into(),
            tanggal: "02-02-2024".into(),
            jam_masuk: "07:01:00".into(),
            ..Default::default()
        };
        let month = Plan::month(Mode::Monthly, "KANPUS", date);
        let layout = Layout {
            native: false,
            upsert: true,
            packet: 1 << 20,
        };
        let duplicate = [row.clone(), row.clone()];
        assert!(
            write_mysql(&mut db, layout, &month, &duplicate, &|_| {})
                .await
                .is_err()
        );
        sqlx::query("SET SESSION sql_mode='STRICT_ALL_TABLES'")
            .execute(&mut db)
            .await?;
        let mut many: Vec<_> = (0..=BATCH)
            .map(|i| Summary {
                absenid: format!("X{i}-KANPUS"),
                ..row.clone()
            })
            .collect();
        many[BATCH].nama = "X".repeat(100);
        let sent = std::cell::Cell::new(0);
        assert!(
            write_mysql(&mut db, layout, &month, &many, &|_| sent
                .set(sent.get() + 1))
            .await
            .is_err()
        );
        assert_eq!(
            sent.get(),
            1,
            "First batch must have completed before rollback"
        );
        let old: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM hrd_absensi WHERE ABSENID='old'")
            .fetch_one(&mut db)
            .await?;
        assert_eq!(old, 1);
        for mode in [Mode::Monthly, Mode::Monthly, Mode::Daily, Mode::Daily] {
            write_mysql(
                &mut db,
                layout,
                &Plan::month(mode, "KANPUS", date),
                std::slice::from_ref(&row),
                &|_| {},
            )
            .await?;
        }
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT ABSENID FROM hrd_absensi ORDER BY ABSENID")
                .fetch_all(&mut db)
                .await?;
        assert_eq!(ids, ["1", "1-KANPUS", "2"]);
        let daily = Plan::month(Mode::Daily, "KANPUS", date);
        many[BATCH].nama = "ok".into();
        write_mysql(&mut db, layout, &daily, &many, &|_| {}).await?;
        many[0].nama = "updated".into();
        write_mysql(&mut db, layout, &daily, &many, &|_| {}).await?;
        let name: String =
            sqlx::query_scalar("SELECT NAMA FROM hrd_absensi WHERE ABSENID='X0-KANPUS'")
                .fetch_one(&mut db)
                .await?;
        assert_eq!(name, "updated");
        assert!(
            mysql::publish_on(&mut db, layout, &daily, &many, async || Ok(()))
                .await?
                .is_empty()
        );
        many[0].jam_pulang = "17:12:00".into();
        let expired = mysql::publish_on(&mut db, layout, &daily, &many, async || {
            anyhow::bail!("expired")
        })
        .await;
        assert!(expired.is_err());
        let changed = mysql::publish_on(&mut db, layout, &daily, &many, async || Ok(())).await?;
        assert_eq!(changed, HashSet::from(["X0-KANPUS".into()]));
        // Simulate a lost outbox ACK. A replay should issue no more writes.
        assert!(
            mysql::publish_on(&mut db, layout, &daily, &many, async || Ok(()))
                .await?
                .is_empty()
        );
        if env::var_os("HRIS_TEST_BENCHMARK").is_some() {
            benchmark_mysql(&mut db, layout, &daily, &many[..500]).await?;
        }
        let fallback = Layout {
            upsert: false,
            ..layout
        };
        write_mysql(&mut db, fallback, &daily, &many, &|_| {}).await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM hrd_absensi")
            .fetch_one(&mut db)
            .await?;
        assert_eq!(count, BATCH as i64 + 4);
        sqlx::query(
            "INSERT INTO hrd_absensi(ABSENID,IDDATA,TANGGAL) VALUES ('bad','KANPUS','2-2-2024')",
        )
        .execute(&mut db)
        .await?;
        assert!(
            write_mysql(&mut db, layout, &month, &many, &|_| {})
                .await
                .is_err()
        );
        sqlx::query("DELETE FROM hrd_absensi")
            .execute(&mut db)
            .await?;
        sqlx::query("ALTER TABLE hrd_absensi MODIFY TANGGAL DATE NOT NULL")
            .execute(&mut db)
            .await?;
        let native = Layout {
            native: true,
            ..layout
        };
        write_mysql(&mut db, native, &month, &many, &|_| {}).await?;
        write_mysql(&mut db, native, &daily, &many, &|_| {}).await?;
        write_mysql(&mut db, native, &month, &many, &|_| {}).await?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM hrd_absensi")
            .fetch_one(&mut db)
            .await?;
        assert_eq!(count, many.len() as i64);
        assert!(
            mysql::publish_on(&mut db, native, &daily, &many, async || Ok(()))
                .await?
                .is_empty()
        );
        Ok(())
    })
}

#[test]
#[ignore = "empty HRIS_TRIGGER_TEST schema from tests/oracle.sql"]
fn oracle_reports() -> Result<()> {
    let conn = Connection::connect(
        "HRIS_TRIGGER_TEST",
        env::var("HRIS_TEST_ORACLE_PASSWORD")?,
        env::var("HRIS_TEST_ORACLE_DSN")?,
    )?;
    let conn = Oracle {
        conn,
        columns: Default::default(),
    };
    let tables:i64=conn.query_row_as("SELECT COUNT(*) FROM user_tables WHERE table_name IN ('HRD_KARYAWAN','HRD_FINGER','HRD_LIBURNASIONAL','HRD_IZIN','HRD_JADWAL_SATPAM') AND SYS_CONTEXT('USERENV','CURRENT_SCHEMA')='HRIS_TRIGGER_TEST'",&[])?;
    ensure!(tables == 5, "Gunakan skema HRIS_TRIGGER_TEST terisolasi");
    let n: i64 = conn.query_row_as("SELECT COUNT(*) FROM HRD_KARYAWAN", &[])?;
    ensure!(n == 0, "Skema uji harus kosong");
    let result = (|| -> Result<()> {
        for (id, site, status) in [
            ("1", "KANPUS", "1"),
            ("2", "KSKPKS", "1"),
            ("3", "KSKPKS", "2"),
            ("4", "FBNPAHLAWAN", "1"),
        ] {
            conn.execute("INSERT INTO HRD_KARYAWAN (NIK,NOABSEN,ABSENID,NAMA,IDDATA,AKTIF,NONAKTIF,STATUS_KARYAWAN) VALUES (:1,:2,:3,'Demo',:4,'Y','T',:5)", &[&id,&id,&id,&site,&status])?;
        }
        let friday = NaiveDate::from_ymd_opt(2024, 2, 2).unwrap();
        let daily = Plan::month(Mode::Daily, "KANPUS", friday);
        let rows = read_log(
            "1\t2024-02-02 07:00:00\t1\t1\n1\t2024-02-02 11:15:00\t1\t1\n1\t2024-02-03 13:00:00\t1\t1",
            false,
        )?;
        let month = Plan::month(Mode::Monthly, "KANPUS", friday);
        verify_unit(&conn, &month, &rows)?;
        // Unknown cards and IDs of another unit are skipped by the monthly import.
        let ids = ["1", "2", "8000003"].map(String::from);
        assert_eq!(
            invalid_owners(&conn, &month, &ids)?,
            std::collections::BTreeMap::from([
                ("2".to_owned(), INVALID_OWNER),
                ("8000003".to_owned(), INVALID_OWNER)
            ])
        );
        assert_eq!(insert(&conn, &month, &rows, &|_| {})?, 3);
        assert_eq!(insert(&conn, &month, &rows, &|_| {})?, 0);
        // The same ID and time at another unit is a separate tap.
        let other = Plan {
            site: "KSKPKS".into(),
            ..month.clone()
        };
        assert_eq!(insert(&conn, &other, &rows, &|_| {})?, 3);
        let kanpus: i64 = conn.query_row_as(
            "SELECT COUNT(*) FROM HRD_FINGER WHERE IDKARYAWAN='1' AND IDDATA='KANPUS'",
            &[],
        )?;
        assert_eq!(kanpus, 3);
        // Legacy baselines below do not filter IDDATA.
        conn.execute("DELETE FROM HRD_FINGER WHERE IDDATA='KSKPKS'", &[])?;
        conn.execute("INSERT INTO HRD_FINGER(IDKARYAWAN,ABSENSI,NO_IZIN) VALUES ('1',DATE '2024-02-05','P1')",&[])?;
        conn.execute(
            "INSERT INTO HRD_FINGER(IDKARYAWAN,ABSENSI,NO_CUTI) VALUES ('1',DATE '2024-02-06','C')",
            &[],
        )?;
        conn.execute("INSERT INTO HRD_LIBURNASIONAL(TGLLIBUR,IDDATA,INFOLIBUR) VALUES (DATE '2024-02-02','KSKPKS','KEBUN')",&[])?;
        conn.execute("INSERT INTO HRD_LIBURNASIONAL(TGLLIBUR,IDDATA,INFOLIBUR) VALUES (DATE '2024-02-02'+0.5,'KANPUS','LIBUR')",&[])?;
        conn.execute("INSERT INTO HRD_IZIN(DARI,NOABSEN,IDDATA,KETERANGAN) VALUES (DATE '2024-02-02'+0.5,'1','KANPUS','INFO')",&[])?;
        conn.execute("INSERT INTO HRD_FINGER(IDKARYAWAN,ABSENSI,NO_IZIN) VALUES ('1',DATE '2024-02-02','P1')",&[])?;
        let day = report(&conn, &daily)?;
        assert_eq!(
            day,
            query_report(
                &conn,
                &daily,
                include_str!("../tests/baseline/daily.sql"),
                &[]
            )?
        );
        assert_eq!(day, report_scope(&conn, &daily, Some(&["1".into()]))?);
        assert!(report_scope(&conn, &daily, Some(&["2".into()]))?.is_empty());
        assert_eq!(day[0].info_libur2, "INFO");
        assert!(day.iter().all(|r| r.info_libur != "KEBUN"));
        assert_eq!(day.len(), 1);
        assert_eq!(day[0].jam_istirahat, "11:15:00");
        let office = report(&conn, &month)?;
        assert_eq!(
            office,
            query_report(
                &conn,
                &month,
                include_str!("../tests/baseline/monthly.sql"),
                &[]
            )?
        );
        assert!(
            office
                .iter()
                .all(|r| r.absenid == "1-KANPUS" && r.tanggal != "04-02-2024")
        );
        assert!(
            office
                .iter()
                .any(|r| r.tanggal == "03-02-2024" && r.jam_pulang == "13:00:00")
        );
        assert!(office.iter().any(|r| r.info_libur == "IZIN"));
        assert!(office.iter().any(|r| r.info_libur == "CUTI"));
        let estate = Plan::month(Mode::Estate, "KSKPKS", friday);
        let punches = read_log(
            "2\t2024-02-02 07:01:00\t1\t1\n3\t2024-02-29 22:00:00\t1\t1\n3\t2024-03-01 08:00:00\t1\t1",
            false,
        )?;
        verify_unit(&conn, &estate, &punches)?;
        insert(&conn, &estate, &punches, &|_| {})?;
        conn.execute("INSERT INTO HRD_JADWAL_SATPAM(NIK,PERIODE,IDDATA,TGL29) VALUES ('3','202402','KSKPKS','MALAM')",&[])?;
        conn.execute(
            "INSERT INTO HRD_FINGER(IDKARYAWAN,ABSENSI,NO_BA) VALUES ('2',DATE '2024-02-05','BA')",
            &[],
        )?;
        let result = report(&conn, &estate)?;
        assert!(
            result
                .iter()
                .any(|r| r.jam_masuk == "07:01:00" && r.jam_terlambat == "07:01:00")
        );
        assert!(result.iter().any(|r| r.info_libur == "BA"));
        assert!(
            result
                .iter()
                .any(|r| r.tanggal == "29-02-2024" && r.jam_pulang == "08:00")
        );
        assert!(!report(&conn, &Plan::month(Mode::Estate, "FBNPAHLAWAN", friday))?.is_empty());
        conn.execute(
            "INSERT INTO HRD_KARYAWAN(NIK,ABSENID,NOABSEN,IDDATA) VALUES ('9','9','1','OTHER')",
            &[],
        )?;
        // Another unit reusing ID 1 no longer blocks KANPUS.
        assert_eq!(verify_ids(&conn, &daily, &["1".into()])?, 1);
        let mut batch: Vec<_> = (0..=BATCH)
            .map(|i| Punch {
                at: rows[0].at + chrono::Duration::seconds(100 + i as i64),
                ..rows[0].clone()
            })
            .collect();
        conn.rollback()?;
        batch[BATCH].device = "X".repeat(100);
        assert!(insert(&conn, &month, &batch, &|_| {}).is_err());
        let left: i64 =
            conn.query_row_as("SELECT COUNT(*) FROM HRD_FINGER WHERE IDKARYAWAN='1'", &[])?;
        assert_eq!(left, 0);
        Ok(())
    })();
    conn.rollback()?;
    result
}
#[test]
#[ignore = "read-only inspection of a dedicated staging table"]
fn mysql_preflight() -> Result<()> {
    let url = env::var("HRIS_TEST_MYSQL")?;
    let cfg = Config::fixture(&[("HRIS_MYSQL", &url)]);
    check_mysql(&cfg, Mode::Daily)
}

async fn benchmark_mysql(
    db: &mut MySqlConnection,
    layout: Layout,
    plan: &Plan,
    rows: &[Summary],
) -> Result<()> {
    use std::time::Instant;
    let mut samples = [vec![], vec![]];
    for round in 0..=20 {
        for (case, times) in samples.iter_mut().enumerate() {
            let started = Instant::now();
            if case == 0 {
                let mut tx = db.begin().await?;
                for row in rows {
                    sqlx::query(
                        "DELETE FROM hrd_absensi WHERE ABSENID=? AND TANGGAL=? AND IDDATA='KANPUS'",
                    )
                    .bind(&row.absenid)
                    .bind(&row.tanggal)
                    .execute(&mut *tx)
                    .await?;
                    let mut insert=sqlx::query("INSERT INTO hrd_absensi
                        (ABSENID,NAMA,TANGGAL,NAMAHARI,NAMABULAN,INFOLIBUR,INFOLIBUR2,JAMMASUK,JAMTERLAMBAT,JAMISTIRAHAT,JAMKEMBALIISTIRAHAT,TERLAMBATISTIRAHAT,JAMPULANG,IDDATA)
                        VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,'KANPUS')");
                    for field in row.fields() {
                        insert = insert.bind(field);
                    }
                    insert.execute(&mut *tx).await?;
                }
                tx.commit().await?;
            } else {
                write_mysql(db, layout, plan, rows, &|_| {}).await?;
            }
            if round > 0 {
                times.push(started.elapsed().as_micros());
            }
        }
    }
    for (case, times) in samples.iter_mut().enumerate() {
        times.sort_unstable();
        println!(
            "MySQL {} repeated rows={} DML={} n={} p50_us={} p95_us={}",
            ["baseline", "upsert"][case],
            rows.len(),
            [2 * rows.len(), 1][case],
            times.len(),
            times[9],
            times[18]
        );
    }
    Ok(())
}
