//! Only compiled with --features staging. No connection fallback to application credentials.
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
        let month = Plan::month(Mode::Monthly, "", date);
        let duplicate = [row.clone(), row.clone()];
        assert!(
            write_mysql(&mut db, &month, &duplicate, &|_| {})
                .await
                .is_err()
        );
        let old: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM hrd_absensi WHERE ABSENID='old'")
            .fetch_one(&mut db)
            .await?;
        assert_eq!(old, 1);
        for mode in [Mode::Monthly, Mode::Monthly, Mode::Daily, Mode::Daily] {
            write_mysql(
                &mut db,
                &Plan::month(mode, "", date),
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
        let daily = Plan::month(Mode::Daily, "", friday);
        let rows = read_log(
            "1\t2024-02-02 07:00:00\t1\t1\n1\t2024-02-02 11:15:00\t1\t1\n1\t2024-02-03 13:00:00\t1\t1",
            false,
        )?;
        let month = Plan::month(Mode::Monthly, "", friday);
        verify_unit(&conn, &month, &rows)?;
        assert_eq!(insert(&conn, &month, &rows, &|_| {})?, 3);
        assert_eq!(insert(&conn, &month, &rows, &|_| {})?, 0);
        conn.execute("INSERT INTO HRD_FINGER(IDKARYAWAN,ABSENSI,NO_IZIN) VALUES ('1',DATE '2024-02-05','P1')",&[])?;
        conn.execute(
            "INSERT INTO HRD_FINGER(IDKARYAWAN,ABSENSI,NO_CUTI) VALUES ('1',DATE '2024-02-06','C')",
            &[],
        )?;
        conn.execute("INSERT INTO HRD_LIBURNASIONAL(TGLLIBUR,IDDATA,INFOLIBUR) VALUES (DATE '2024-02-02','KSKPKS','KEBUN')",&[])?;
        let day = report(&conn, &daily)?;
        assert!(day.iter().all(|r| r.info_libur != "KEBUN"));
        assert_eq!(day.len(), 1);
        assert_eq!(day[0].jam_istirahat, "11:15:00");
        let office = report(&conn, &month)?;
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
        Ok(())
    })();
    conn.rollback()?;
    result
}
