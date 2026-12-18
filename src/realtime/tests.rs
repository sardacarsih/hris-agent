use super::*;
use crate::realtime::queue::backoff;
use sqlx::postgres::PgPoolOptions;

#[test]
fn lock_syntax_matches_postgres_version() {
    let legacy = queue::claim_sql(90303);
    assert!(legacy.contains("FOR UPDATE OF o"));
    assert!(!legacy.contains("SKIP LOCKED"));
    assert_eq!(legacy, queue::claim_sql(90426));
    assert!(queue::claim_sql(90500).contains("FOR UPDATE OF o SKIP LOCKED"));
}

#[test]
fn defaults_and_schedules() -> Result<()> {
    let cfg = Config::fixture(&[]);
    let opts = cfg.settings()?;
    assert!(
        Config::fixture(&[("HRIS_SYNC_MODE", "polling")])
            .settings()
            .is_err()
    );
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
    execute(
        "REVOKE USAGE ON SEQUENCE hris_agent.attendance_outbox_event_id_seq FROM agent_reader",
    )?;
    assert!(q.verify().is_err());
    execute("GRANT USAGE ON SEQUENCE hris_agent.attendance_outbox_event_id_seq TO agent_reader")?;
    q.verify()?;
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
    // Both workers wake for the same committed statement. Only one can own the batch.
    let gate = std::sync::Barrier::new(2);
    let race = || {
        gate.wait();
        q.claim()
    };
    let (a, b) = thread::scope(|scope| {
        let other = scope.spawn(race);
        (race(), other.join().unwrap())
    });
    let (a, b) = (a?, b?);
    assert_ne!(a.token, b.token);
    assert!(a.events.is_empty() || b.events.is_empty());
    let claim = if a.events.is_empty() { b } else { a };
    assert_eq!(db::timed(q.renew(&claim.token))?, 500);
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
    assert_eq!(db::timed(q.renew(&lost.token))?, 0);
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
    // One group the claim no longer owns rolls back the whole ACK.
    let stale = [&ids[250..], &[next.events[0].id]].concat();
    assert!(
        q.finish_all(
            &retry.token,
            &[(&ids[..250], "PUBLISHED"), (&stale, "UNCHANGED")],
            "DONE",
            0
        )
        .is_err()
    );
    assert_eq!(stats()?.processing, 500);
    q.finish(&retry.token, &ids, "DONE", "PUBLISHED", 0)?;
    let last = q.claim()?;
    assert_eq!(last.events.len(), 1);
    q.finish(&last.token, &[last.events[0].id], "DONE", "UNCHANGED", 0)?;
    assert_eq!(stats()?.done, 1002);
    execute("UPDATE checkinout SET checktype='D' WHERE userid='501'")?;
    execute("DELETE FROM checkinout WHERE userid='2' AND checktype='B'")?;
    assert_eq!(stats()?.failed, 2);
    let month = Plan::month(
        Mode::Monthly,
        "KANPUS",
        Utc::now().with_timezone(&wib()).date_naive(),
    );
    assert!(!q.month_clear(&month)?);
    // IDs the monthly import skips by itself do not hold the month; corrections do.
    let code = |c: &str| {
        execute(&format!(
            "UPDATE hris_agent.attendance_outbox SET error_code='{c}' WHERE status='FAILED'"
        ))
    };
    code(db::DUPLICATE_OWNER)?;
    assert!(q.month_clear(&month)?);
    code(db::INVALID_OWNER)?;
    assert!(q.month_clear(&month)?);
    code("CORRECTION_REVIEW")?;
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
    let woowtime: bool = db::timed(async {
        Ok(sqlx::query_scalar(
            "SELECT atttypid='varchar'::regtype FROM pg_attribute
            WHERE attrelid='checkinout'::regclass AND attname='userid'",
        )
        .fetch_one(&admin)
        .await?)
    })?;
    if woowtime {
        execute("INSERT INTO checkinout VALUES('00017','2026-01-01 00:00:00.123456',NULL)")?;
        execute("UPDATE checkinout SET checktype=NULL WHERE userid='00017'")?;
        let batch = q.claim()?;
        assert_eq!(batch.events.len(), 2);
        let event = &batch.events[1];
        assert_eq!(event.punch.id, "00017");
        assert_eq!(event.punch.at.to_string(), "2026-01-01 00:00:00.123456");
        assert!(event.punch.device.is_empty());
        assert!(!event.correction);
        q.finish(&batch.token, &[event.id], "DONE", "PUBLISHED", 0)?;
        q.finish(&batch.token, &[batch.events[0].id], "RETRY", "TEST", 0)?;
    }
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
    if std::env::var("HRIS_FIXTURE_BENCHMARK").as_deref() == Ok("1") {
        db::timed(benchmark_capture(&admin))?;
    }
    Ok(())
}

// PostgreSQL 9.3 cannot commit inside a DO block. Measure each full SQLx round
// trip on one connection, including implicit commit, on every server version.
async fn benchmark_capture(admin: &sqlx::PgPool) -> Result<()> {
    let mut conn = admin.acquire().await?;
    let disposable: bool = sqlx::query_scalar(
        "SELECT current_database()='outbox_test'
        AND current_user='demo' AND inet_server_addr()='127.0.0.1'::inet",
    )
    .fetch_one(&mut *conn)
    .await?;
    ensure!(disposable);
    let count = "SELECT count(*) FROM hris_agent.attendance_outbox";
    let mut total: i64 = sqlx::query_scalar(count).fetch_one(&mut *conn).await?;
    for action in ["DISABLE", "ENABLE"] {
        sqlx::query(&format!(
            "ALTER TABLE public.checkinout {action} TRIGGER trg_hris_attendance"
        ))
        .execute(&mut *conn)
        .await?;
        let mut samples = Vec::with_capacity(1000);
        for i in 0..1010 {
            let start = Instant::now();
            sqlx::query(
                "INSERT INTO public.checkinout(userid,checktime,checktype)
                VALUES($1::int,clock_timestamp(),'A')",
            )
            .bind(20000 + i)
            .execute(&mut *conn)
            .await?;
            if i >= 10 {
                samples.push(start.elapsed().as_micros());
            }
        }
        if action == "ENABLE" {
            total += 1010;
        }
        assert_eq!(
            sqlx::query_scalar::<_, i64>(count)
                .fetch_one(&mut *conn)
                .await?,
            total
        );
        samples.sort_unstable();
        println!(
            "Trigger {action}: n=1000 p50_us={} p95_us={}",
            samples[499], samples[949]
        );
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
    fn invalid(
        &self,
        _: &Plan,
        ids: &[String],
    ) -> Result<std::collections::BTreeMap<String, &'static str>> {
        Ok(ids
            .iter()
            .filter_map(|id| match id.as_str() {
                "12000" => Some((id.clone(), db::INVALID_OWNER)),
                "12002" => Some((id.clone(), db::DUPLICATE_OWNER)),
                "12003" => Some((id.clone(), db::INVALID_OWNER)),
                _ => None,
            })
            .collect())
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
        // 12003 is ignored; 12002 is listed too but DUPLICATE_OWNER is never ignored.
        ("HRIS_IGNORE_IDS", "12003, 12002"),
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
        sqlx::query("INSERT INTO checkinout SELECT i,'2024-02-29 07:00:00+07','A' FROM (VALUES(12000),(12001),(12002),(12003),(10001))v(i)").execute(admin).await?;
        Ok(())
    })?;
    // Simulate a post-Oracle crash for one new row and post-MySQL/pre-ACK
    // for an already published row, then reclaim the batch with a new token.
    let interrupted = w.queue.claim()?;
    let ids: Vec<_> = interrupted
        .events
        .iter()
        .filter(|e| !["12000", "12002", "12003"].contains(&e.punch.id.as_str()))
        .map(|e| e.id)
        .collect();
    let route = crate::state::route(&cfg, &Plan::today(Mode::Daily, "KANPUS"))?;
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
    // 12000 is not an employee and 12002 is held by two rows: both FAILED, the rest published.
    assert_eq!(db::timed(w.queue.stats())?.failed, 4);
    // The fixture has no userinfo table, so names stay empty but the list still loads.
    let failures = db::timed(w.queue.failures())?;
    assert_eq!(failures.iter().map(|f| f.events).sum::<i64>(), 4);
    assert!(
        failures
            .iter()
            .any(|f| f.id == "12002" && f.reason == db::DUPLICATE_OWNER)
    );
    assert!(
        failures
            .iter()
            .all(|f| !f.reason.is_empty() && f.name.is_empty())
    );
    let ignored: Vec<(String, Option<String>)> = db::timed(async {
        Ok(sqlx::query_as(
            "SELECT status,outcome FROM hris_agent.attendance_outbox WHERE userid::text='12003'",
        )
        .fetch_all(admin)
        .await?)
    })?;
    assert_eq!(ignored, [("DONE".into(), Some("IGNORED".into()))]);
    // Listing 12000 later closes its held INVALID_OWNER backlog; DUPLICATE_OWNER stays.
    let later = ["12000".to_string(), "12002".to_string()];
    assert!(w.queue.review_ignored(&later)? > 0);
    assert_eq!(w.queue.review_ignored(&later)?, 0);
    let held: Vec<(String, String, Option<String>)> = db::timed(async {
        Ok(sqlx::query_as(
            "SELECT userid::text,status,outcome FROM hris_agent.attendance_outbox
             WHERE userid::text IN ('12000','12002') GROUP BY 1,2,3 ORDER BY 1",
        )
        .fetch_all(admin)
        .await?)
    })?;
    assert_eq!(
        held,
        [
            ("12000".into(), "DONE".into(), Some("REVIEWED".into())),
            ("12002".into(), "FAILED".into(), None)
        ]
    );
    assert!(!w.drain_one()?);
    Ok(())
}

#[test]
fn activity_feed_groups_by_id_and_keeps_newest_fifty() {
    let mut p = Panel::default();
    let t = Utc::now();
    let names = HashMap::from([("3000031".to_string(), "Budi".to_string())]);
    p.feed(
        t,
        "PUBLISHED",
        [
            ("3000031", "Lobby", "Lt.1"),
            ("3000031", "Lt3 Timur", "Lt.3"),
            ("1100131", "", ""),
        ],
        &names,
    );
    assert_eq!(p.recent.len(), 2);
    assert_eq!((p.recent[1].id.as_str(), p.recent[1].taps), ("3000031", 2));
    assert_eq!(
        (p.recent[1].name.as_str(), p.recent[0].name.as_str()),
        ("Budi", "")
    );
    assert_eq!(
        (p.recent[1].machine.as_str(), p.recent[1].floor.as_str()),
        ("Lobby, Lt3 Timur", "Lt.1, Lt.3")
    );
    assert_eq!(
        (p.recent[0].machine.as_str(), p.recent[0].floor.as_str()),
        ("", "")
    );
    assert_eq!(p.recent[0].outcome, "PUBLISHED");
    let old: Activity = serde_json::from_str(
        r#"{"at":"2026-12-18T05:56:10Z","id":"1","name":"","taps":1,"outcome":"PUBLISHED"}"#,
    )
    .unwrap();
    assert!(old.machine.is_empty() && old.floor.is_empty());
    for i in 0..60 {
        p.feed(t, "UNCHANGED", [(i.to_string().as_str(), "", "")], &names);
    }
    assert_eq!(p.recent.len(), RECENT);
    assert_eq!(p.recent[0].id, "59");
}

#[test]
fn snapshot_round_trips_through_status_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(Snapshot::read(dir.path()).is_none());
    let mut daily = Panel {
        listener: true,
        oracle: Some(true),
        warning: Some("uji".into()),
        ..Default::default()
    };
    daily.record(180);
    daily.feed(
        Utc::now(),
        "PUBLISHED",
        [("3000031", "Lobby", "Lt.1")],
        &HashMap::new(),
    );
    daily.failed.push(Failure {
        id: "8000003".into(),
        name: "Jay CS Lt.3".into(),
        reason: "INVALID_OWNER".into(),
        events: 3,
        last: "2026-12-16T05:55:52".parse()?,
    });
    let monthly = Panel {
        message: "Sinkronisasi 202612".into(),
        failed: vec![Failure {
            id: "1000326".into(),
            name: "Contoh Nama".into(),
            reason: "DUPLICATE_OWNER".into(),
            events: 104,
            last: "2026-12-16T16:46:53".parse()?,
        }],
        ..Default::default()
    };
    let snap = Snapshot::capture(&daily, Some(&monthly), Utc::now());
    assert!(!Snapshot::capture(&daily, None, Utc::now()).monthly);
    snap.write(dir.path())?;
    snap.write(dir.path())?;
    assert_eq!(Snapshot::read(dir.path()), Some(snap.clone()));
    assert_eq!((snap.p50, snap.p95), (Some(180), Some(180)));
    assert_eq!(snap.monthly_message, "Sinkronisasi 202612");
    assert_eq!(snap.failed[0].name, "Jay CS Lt.3");
    assert_eq!(snap.monthly_skipped[0].events, 104);
    // A status file from a build without the review list still reads.
    let mut old = serde_json::to_value(&snap)?;
    old.as_object_mut().unwrap().remove("failed");
    old.as_object_mut().unwrap().remove("monthly_skipped");
    std::fs::write(dir.path().join(STATUS_FILE), old.to_string())?;
    assert!(
        Snapshot::read(dir.path())
            .is_some_and(|s| s.failed.is_empty() && s.monthly_skipped.is_empty())
    );
    Ok(())
}

#[test]
fn next_monthly_run_in_wib() -> Result<()> {
    let opts = Config::fixture(&[]).settings()?;
    let at = |s: &str| {
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
            .unwrap()
            .and_local_timezone(wib())
            .unwrap()
    };
    let hm = |t: DateTime<FixedOffset>| t.format("%Y-%m-%d %H:%M").to_string();
    assert_eq!(
        hm(next_monthly(at("2026-12-16 20:00"), &opts)),
        "2026-12-16 22:00"
    );
    assert_eq!(
        hm(next_monthly(at("2026-12-16 22:30"), &opts)),
        "2026-12-17 22:00"
    );
    assert_eq!(
        hm(next_monthly(at("2027-01-01 00:05"), &opts)),
        "2027-01-01 00:15"
    );
    assert_eq!(
        hm(next_monthly(at("2027-01-01 08:00"), &opts)),
        "2027-01-01 22:00"
    );
    assert_eq!(
        hm(next_monthly(at("2026-12-31 23:00"), &opts)),
        "2027-01-01 00:15"
    );
    Ok(())
}
