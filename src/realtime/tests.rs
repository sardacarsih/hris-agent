use super::*;
use crate::realtime::queue::backoff;
use sqlx::postgres::PgPoolOptions;

#[test]
fn defaults_and_schedules() -> Result<()> {
    let cfg = Config::fixture(&[]);
    let opts = cfg.settings()?;
    assert!(!opts.trigger);
    assert_eq!(
        [0, 1, 2, 3, 4, 5].map(|i| backoff(i, opts.retry_max)),
        [1, 2, 5, 10, 30, 30]
    );
    assert_eq!(backoff(5, 8), 8);
    assert!(
        Config::fixture(&[("HRIS_QUEUE_BATCH_SIZE", "501")])
            .settings()
            .is_err()
    );
    assert!(
        Config::fixture(&[("HRIS_PG_CHANNEL", "bad channel")])
            .settings()
            .is_err()
    );
    let day = "2027-01-01".parse()?;
    assert!(targets(day, NaiveTime::MIN, &opts).is_empty());
    let due = targets(day, opts.previous, &opts);
    assert_eq!(due, [("previous", "2026-12-31".parse()?)]);
    assert_eq!(targets(day, opts.monthly, &opts).len(), 2);
    assert_eq!(
        targets(day.succ_opt().unwrap(), opts.monthly, &opts).len(),
        1
    );
    assert!(Monitor::start(Config::fixture(&[("HRIS_LIVE", "NO")]), Mode::Daily).is_err());
    let mut p = Panel::default();
    for n in 1..=1000 {
        p.record(n)
    }
    assert_eq!(p.percentiles(), Some((500, 950)));
    Ok(())
}

#[test]
fn sqlite_progress_survives_claim_regrouping() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let mut store = Store::open(folder.path())?;
    let day = "2026-12-16".parse()?;
    assert!(!store.scheduled("monthly", day, false)?);
    store.scheduled("monthly", day, true)?;
    let ids: Vec<_> = (0..500).collect();
    assert!(store.queue_resume("s", "route", &ids)?.is_empty());
    store.queue_checkpoint("s", &ids[..499], false)?;
    drop(store);
    let mut reopened = Store::open(folder.path())?;
    assert!(reopened.scheduled("monthly", day, false)?);
    assert!(reopened.queue_resume("s", "wrong", &ids).is_err());
    assert!(reopened.queue_resume("s2", "route", &ids)?.is_empty());
    let retry = reopened.queue_resume("s", "route", &[499, 4, 1])?;
    assert_eq!(retry.len(), 2);
    assert!(!retry.contains(&499));
    reopened.queue_checkpoint("s", &ids, true)?;
    assert!(reopened.queue_resume("s", "route", &ids)?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires tests/fixtures.ps1 disposable PostgreSQL cluster"]
fn postgres_outbox() -> Result<()> {
    let url = std::env::var("HRIS_FIXTURE_OUTBOX")?;
    ensure!(
        url.starts_with("postgresql://demo:")
            && url.contains("@127.0.0.1:")
            && url.ends_with("/outbox_test")
    );
    let agent = url.replacen("//demo:", "//agent_reader:", 1);
    let cfg = Config::fixture(&[("HRIS_POSTGRES", &agent), ("HRIS_SYNC_MODE", "trigger")]);
    let q = Queue::open(&cfg)?;
    let admin = db::timed(async { Ok(PgPoolOptions::new().connect(&url).await?) })?;
    let execute = |sql: &str| {
        db::timed(async { Ok(sqlx::query(sql).execute(&admin).await?.rows_affected()) })
    };
    let stats = || db::timed(q.stats());
    let (tx, rx) = mpsc::sync_channel(1);
    let panel = Shared::default();
    let listener = spawn_listener(agent.clone(), q.settings.channel.clone(), panel.clone(), tx)?;
    rx.recv_timeout(Duration::from_secs(6))?;
    assert!(panel.lock().unwrap().listener);
    db::timed(async {
        let mut t = admin.begin().await?;
        sqlx::query("INSERT INTO checkinout VALUES(1,now(),'A')")
            .execute(&mut *t)
            .await?;
        t.rollback().await?;
        Ok(())
    })?;
    assert_eq!(stats()?.pending, 0);
    assert!(rx.recv_timeout(Duration::from_millis(120)).is_err());
    execute(
        "INSERT INTO checkinout SELECT n,'2024-02-29 23:59:59.123456+07','A' FROM generate_series(1,500)n",
    )?;
    rx.recv_timeout(Duration::from_secs(5))?;
    assert_eq!(stats()?.pending, 500);
    let claim = q.claim()?;
    let first = &claim.events[0];
    assert_eq!(first.punch.at.to_string(), "2024-02-29 23:59:59.123456");
    assert_eq!(claim.events.len(), 500);
    let ids: Vec<_> = claim.events.iter().map(|e| e.id).collect();
    assert!(q.claim()?.events.is_empty());
    q.owns(&claim.token, &ids)?;
    q.finish(&claim.token, &ids, "DONE", "PUBLISHED", 0)?;
    assert_eq!(stats()?.done, 500);
    assert!(
        q.finish(&claim.token, &ids, "DONE", "PUBLISHED", 0)
            .is_err()
    );

    // Force the dedicated LISTEN backend to disconnect without touching worker sessions.
    execute(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname=current_database()
        AND usename='agent_reader' AND query ILIKE 'LISTEN%'",
    )?;
    rx.recv_timeout(Duration::from_secs(6))?;
    rx.recv_timeout(Duration::from_secs(6))?;
    assert!(panel.lock().unwrap().listener);
    drop(listener);
    execute("INSERT INTO checkinout SELECT n,now(),'B' FROM generate_series(1,500)n")?;
    execute(
        "UPDATE hris_agent.attendance_outbox SET created_at=now()-interval '30 minutes' WHERE status='PENDING'",
    )?;
    assert!(stats()?.age >= 1799);
    let q = Queue::open(&cfg)?;
    let lost = q.claim()?;
    assert_eq!(lost.events.len(), 500);
    execute(
        "UPDATE hris_agent.attendance_outbox SET claimed_at=now()-interval '121 seconds' WHERE status='PROCESSING'",
    )?;
    assert!(q.owns(&lost.token, &[lost.events[0].id]).is_err());
    let resumed = q.claim()?;
    assert_ne!(resumed.token, lost.token);
    let ids: Vec<_> = resumed.events.iter().map(|e| e.id).collect();
    assert!(q.finish(&lost.token, &ids, "DONE", "PUBLISHED", 0).is_err());
    q.retry(&resumed.token, &resumed.events, "MYSQL_PUBLISH")?;
    assert_eq!(stats()?.retry, 500);
    execute(
        "UPDATE hris_agent.attendance_outbox SET available_at=now()+interval '30 seconds' WHERE status='RETRY'",
    )?;
    execute("INSERT INTO checkinout VALUES(1,now(),'C'),(501,now(),'C')")?;
    let next = q.claim()?;
    assert_eq!(next.events.len(), 1);
    assert_eq!(next.events[0].punch.id, "501");
    q.finish(&next.token, &[next.events[0].id], "DONE", "PUBLISHED", 0)?;
    execute(
        "UPDATE hris_agent.attendance_outbox SET available_at=now()-interval '1 second' WHERE status='RETRY'",
    )?;
    let retry = q.claim()?;
    assert_eq!(retry.events.len(), 500);
    q.finish(&retry.token, &ids, "DONE", "PUBLISHED", 0)?;
    let last = q.claim()?;
    assert_eq!(last.events.len(), 1);
    q.finish(&last.token, &[last.events[0].id], "DONE", "UNCHANGED", 0)?;
    assert_eq!(stats()?.done, 1002);
    execute("UPDATE checkinout SET checktype='D' WHERE userid=501")?;
    execute("DELETE FROM checkinout WHERE userid=2 AND checktype='B'")?;
    assert_eq!(stats()?.failed, 2);
    let month = Plan::month(
        Mode::Monthly,
        "",
        Utc::now().with_timezone(&wib()).date_naive(),
    );
    assert!(!q.month_clear(&month)?);
    assert_eq!(q.reconcile()?, 0);
    let old: i64 = db::timed(async {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM hris_agent.attendance_outbox WHERE old_userid IS NOT NULL AND status='FAILED'").fetch_one(&admin).await?)
    })?;
    assert_eq!(old, 2);
    execute("ALTER TABLE checkinout DISABLE TRIGGER trg_hris_attendance")?;
    assert!(q.verify().is_err());
    execute("INSERT INTO checkinout VALUES(502,now(),'E')")?;
    execute("ALTER TABLE checkinout ENABLE TRIGGER trg_hris_attendance")?;
    assert_eq!(q.reconcile()?, 1);
    assert_eq!(q.reconcile()?, 0);
    execute(
        "UPDATE hris_agent.attendance_outbox SET processed_at=now()-interval '31 days' WHERE status='DONE'",
    )?;
    assert_eq!(q.cleanup()?, 1002);
    assert_eq!(stats()?.failed, 2);
    assert_eq!(stats()?.pending, 1);
    if let Ok(target) = std::env::var("HRIS_FIXTURE_OUTBOX_MYSQL") {
        let pending = q.claim()?;
        q.finish(
            &pending.token,
            &[pending.events[0].id],
            "DONE",
            "PUBLISHED",
            0,
        )?;
        integration(&cfg, &agent, &target, &admin)?;
    }
    Ok(())
}
// Optional two-database exercise. The synthetic Oracle adapter checks which
// rows were re-imported. No Oracle credentials are read by this test.
struct SyntheticOffice;
static IMPORTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
impl worker::Office for SyntheticOffice {
    fn connect(_: &Config) -> Result<Self> {
        Ok(Self)
    }
    fn healthy(&self) -> bool {
        true
    }
    fn invalid(&self, _: &Plan, ids: &[String]) -> Result<std::collections::HashSet<String>> {
        Ok(ids.iter().filter(|id| *id == "12000").cloned().collect())
    }
    fn insert(&self, _: &Plan, rows: &[Punch]) -> Result<()> {
        IMPORTED.fetch_add(rows.len(), std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
    fn report(&self, plan: &Plan, keys: &[String]) -> Result<Vec<Summary>> {
        Ok(keys
            .iter()
            .map(|id| Summary {
                absenid: format!("{id}-KANPUS"),
                tanggal: plan.dates().0,
                jam_masuk: "07:00:00".to_owned(),
                nama: "Synthetic".to_owned(),
                ..Default::default()
            })
            .collect())
    }
    fn commit_office(&self) -> Result<()> {
        Ok(())
    }
    fn rollback_office(&self) {}
}
fn integration(base: &Config, agent: &str, url: &str, admin: &sqlx::PgPool) -> Result<()> {
    use sqlx::Connection;
    let target = reqwest::Url::parse(url)?;
    ensure!(target.host_str() == Some("127.0.0.1") && target.path() == "/hris_outbox_fixture");
    let mut read = db::timed(async { Ok(sqlx::MySqlConnection::connect(url).await?) })?;
    let count = |c: &mut sqlx::MySqlConnection| {
        db::timed(async {
            Ok(
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM hrd_absensi")
                    .fetch_one(c)
                    .await?,
            )
        })
    };
    ensure!(
        count(&mut read)? == 0,
        "Disposable MySQL table must be empty"
    );
    let tmp = tempfile::tempdir()?;
    let cfg = Config::fixture(&[
        ("TEST_STATE", tmp.path().to_str().unwrap()),
        ("HRIS_LIVE", "YES"),
        ("HRIS_POSTGRES", agent),
        ("HRIS_MYSQL", url),
        ("HRIS_SYNC_MODE", "trigger"),
        ("HRIS_ORACLE_DSN", "synthetic"),
        ("HRIS_ORACLE_USER", "fixture"),
    ]);
    let queue = Queue::open(base)?;
    let mut w = worker::Worker::<SyntheticOffice> {
        cfg: &cfg,
        status: Shared::default(),
        store: Store::open(tmp.path())?,
        queue,
        oracle: None,
    };
    for start in [10001, 10501] {
        let started = Instant::now();
        db::timed(async {
            sqlx::query("INSERT INTO checkinout SELECT i,'2024-02-29 07:00:00+07','A' FROM generate_series($1::int,$2::int)i")
                .bind(start).bind(start+499).execute(admin).await?;
            Ok(())
        })?;
        assert!(w.drain_one()?);
        assert_eq!(count(&mut read)?, i64::from(start - 10001 + 500));
        println!(
            "500 events PostgreSQL to separate MySQL reader, synthetic Oracle, elapsed_ms={}",
            started.elapsed().as_millis()
        );
    }
    assert_eq!(IMPORTED.load(std::sync::atomic::Ordering::Relaxed), 1000);
    db::timed(async {
        sqlx::query("INSERT INTO checkinout SELECT i,'2024-02-29 07:00:00+07','A' FROM (VALUES(12000),(12001),(10001))v(i)").execute(admin).await?;
        Ok(())
    })?;
    // Simulate a post-Oracle crash for one new row and post-MySQL/pre-ACK
    // for an already published row, then reclaim the batch with a new token.
    let interrupted = w.queue.claim()?;
    let ids: Vec<_> = interrupted
        .events
        .iter()
        .filter(|e| e.punch.id != "12000")
        .map(|e| e.id)
        .collect();
    let route = crate::state::route(&cfg, &Plan::today(Mode::Daily, ""))?;
    w.store.queue_resume(&w.queue.stream, &route, &ids)?;
    w.store.queue_checkpoint(&w.queue.stream, &ids, false)?;
    drop(w.store);
    w.store = Store::open(tmp.path())?;
    db::timed(async {
        sqlx::query("UPDATE hris_agent.attendance_outbox SET claimed_at=now()-interval '5 minutes' WHERE status='PROCESSING'").execute(admin).await?;
        Ok(())
    })?;
    assert!(w.drain_one()?);
    assert_eq!(count(&mut read)?, 1001);
    assert_eq!(IMPORTED.load(std::sync::atomic::Ordering::Relaxed), 1000);
    assert_eq!(db::timed(w.queue.stats())?.failed, 3);
    assert!(!w.drain_one()?);
    Ok(())
}
