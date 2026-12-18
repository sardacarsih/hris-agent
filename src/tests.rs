use crate::state::{self, Mark, Pending, Stage, Store, Writer};
use crate::{
    config::Config,
    db,
    engine::{self, Job},
    http,
    model::*,
};
use anyhow::Result;
static WRITER_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
use chrono::{Local, NaiveDate};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

fn date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2024, 2, 11).unwrap()
}
fn sample(site: &str) -> Summary {
    Summary {
        absenid: format!("001-{site}"),
        nama: "Ayu".into(),
        tanggal: "11-02-2024".into(),
        jam_masuk: "06:59:20".into(),
        ..Default::default()
    }
}
#[test]
fn scope() {
    let plan = Plan::month(Mode::Daily, "KANPUS", date());
    let mut row = sample("KANPUS");
    assert!(in_scope(&plan, &row).unwrap());
    row.jam_masuk.clear();
    assert!(!in_scope(&plan, &row).unwrap());
    assert!(in_scope(&Plan::month(Mode::Monthly, "KANPUS", date()), &row).unwrap());
    row.tanggal = "12-02-2024".into();
    row.jam_masuk = "06:45".into();
    assert!(!in_scope(&plan, &row).unwrap());
    assert!(in_scope(&plan, &sample("KSKBBL")).is_err());
}
#[test]
fn period_and_routes() {
    for site in SITES {
        let mut plan = Plan::month(Mode::Estate, site, date());
        assert_eq!(plan.end.to_string(), "2024-02-29");
        assert_eq!(plan.period(), "202402");
        assert_eq!(plan.modern(), site == "FSKPKS" || site == "FBNPAHLAWAN");
        plan.end = plan.end.succ_opt().unwrap();
        assert!(plan.validate().is_err());
    }
    assert_eq!(Plan::month(Mode::Inbox, "", date()).site, "KSKPKS");
}
#[test]
fn dat_contract() -> Result<()> {
    let line = "   00017\t2026-12-14 07:15:12\t3\t 1\tWidi é\r\n";
    let rows = read_log(line, true)?;
    assert_eq!(rows[0].line(), line);
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("nested/log.dat");
    save_log(&path, &rows)?;
    save_log(&path, &rows)?;
    assert!(save_log(&path, &[]).is_err());
    assert_eq!(fs::read(path)?, line.as_bytes());
    Ok(())
}
#[test]
fn filter_code() {
    let line = "\u{feff}7\t2025-02-17 01:02:03\t2\t 0\r\n";
    assert_eq!(read_log(line, false).unwrap().len(), 1);
    assert!(read_log(line, true).unwrap().is_empty());
    assert!(read_log("bad", false).is_err());
    assert!(read_log("7\t2026-02-29 00:00:00\t2\t1", false).is_err());
}
#[test]
fn offline() {
    for mode in Mode::ALL {
        let output = engine::execute(
            Config::fixture(&[]),
            &Plan::today(mode, if mode.office() { "KANPUS" } else { SITES[0] }),
            Job::Demo,
            &|_| {},
        )
        .unwrap();
        assert_eq!(output.rows.len(), 5);
    }
    assert!(!Job::Preview.writes() && !Job::Report.writes() && Job::Reset.writes());
    assert!(
        Job::Import.writes() && Job::Poll.writes() && Job::Start.writes() && Job::Publish.writes()
    );
}
#[test]
fn wire_contract() -> Result<()> {
    for (mode, site) in [
        (Mode::Client, "KSKPKS"),
        (Mode::Estate, "KSKBBL"),
        (Mode::Estate, "FBNPAHLAWAN"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/fixture", listener.local_addr()?);
        let cfg = Config::fixture(&[
            ("HRIS_UPLOAD_URL", &url),
            ("HRIS_API_URL", &url),
            ("HRIS_LEGACY_URL", &url),
            ("HRIS_KEY_KSKBBL", "dummy"),
            ("HRIS_UPLOAD_KEY", "dummy"),
            ("HRIS_API_KEY", "dummy"),
        ]);
        let server = receiver(listener);
        let plan = Plan::month(mode, site, date());
        http::send(
            &cfg,
            &plan,
            &[sample(site)],
            (mode == Mode::Client).then(|| b"test upload".to_vec()),
        )?;
        let request = server.join().unwrap();
        assert!(request.to_ascii_lowercase().contains("x-api-key: dummy"));
        if mode == Mode::Client {
            assert!(request.contains("name=\"file\"; filename=\"lognewclient.dat\""));
            assert!(request.contains("test upload"));
        } else {
            let body: serde_json::Value =
                serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1)?;
            assert_eq!(body["iddata"], site);
            assert_eq!(body["tglakhir"], "29-02-2024");
            let row = &body["data"][0];
            assert_eq!(row.as_object().unwrap().len(), 13);
            assert_eq!(row["jamMasuk"], "06:59:20");
            assert_eq!(row["jamPulang"], "");
        }
    }
    Ok(())
}
#[test]
#[ignore = "requires tests/fixtures.ps1"]
fn woowtime_fixture() -> Result<()> {
    let url = std::env::var("HRIS_FIXTURE_POSTGRES")?;
    assert!(url.contains("@127.0.0.1:"));
    let cfg = Config::fixture(&[("HRIS_POSTGRES", &url), ("HRIS_POSTGRES_MONTHLY", &url)]);
    let today = Local::now().date_naive();
    assert_eq!(
        db::total(&cfg, &Plan::month(Mode::Monthly, "KANPUS", today))?,
        3
    );
    let plan = Plan::month(Mode::Daily, "KANPUS", today);
    let data = db::office(&cfg, &plan)?;
    assert_eq!(data.len(), 2);
    assert_eq!(data[0].id, "17");
    assert_eq!(data[1].device, "B");
    assert_eq!(
        db::office_from(&cfg, &plan, today.and_hms_opt(7, 15, 0).unwrap())?,
        data[1..]
    );
    assert!(db::office_from(&cfg, &plan, today.and_hms_opt(7, 15, 1).unwrap())?.is_empty());
    let monthly = db::office(&cfg, &Plan::month(Mode::Monthly, "KANPUS", today))?;
    assert_eq!(monthly.len(), 3);
    let tied = db::office(
        &cfg,
        &Plan::month(Mode::Daily, "KANPUS", "2001-01-01".parse()?),
    )?;
    assert_eq!(
        tied.iter()
            .map(|p| (&*p.id, &*p.device))
            .collect::<Vec<_>>(),
        [("31", "A"), ("31", "B"), ("32", "")]
    );
    Ok(())
}

fn receiver(listener: TcpListener) -> thread::JoinHandle<String> {
    reply(listener, r#"{"status":true}"#)
}
fn reply(listener: TcpListener, body: &'static str) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut socket = loop {
            let (mut s, _) = listener.accept().unwrap();
            let mut method = [0u8; 4];
            s.peek(&mut method).unwrap();
            if &method != b"HEAD" {
                break s;
            }
            let mut buf = [0; 1024];
            s.read_exact(&mut method).unwrap();
            let _ = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = [0u8; 4096];
        let mut request = String::new();
        loop {
            let n = socket.read(&mut buf).unwrap();
            assert!(n > 0);
            request.push_str(std::str::from_utf8(&buf[..n]).unwrap());
            if let Some((headers, body)) = request.split_once("\r\n\r\n") {
                let len: usize = headers
                    .to_lowercase()
                    .lines()
                    .find_map(|s| {
                        s.strip_prefix("content-length: ")
                            .map(|x| x.parse().unwrap())
                    })
                    .unwrap();
                if body.len() == len {
                    break;
                }
            }
        }
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        request
    })
}
#[test]
#[ignore = "requires tests/fixtures.ps1"]
fn client_to_server_fixture() -> Result<()> {
    let _guard = WRITER_TEST.lock().unwrap();
    let path = std::env::var("HRIS_MDB")?;
    assert!(path.ends_with("demo.mdb") && std::env::var("HRIS_FIXTURE").is_ok());
    let folder = tempfile::tempdir()?;
    let log = folder.path().join("lognewclient.dat");
    let name = log.to_str().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/fixture", listener.local_addr()?);
    let cfg = Config::fixture(&[
        ("HRIS_LIVE", "YES"),
        ("TEST_STATE", folder.path().to_str().unwrap()),
        ("HRIS_MDB", &path),
        ("HRIS_CLIENT_LOG", name),
        ("HRIS_INBOX", name),
        ("HRIS_UPLOAD_URL", &url),
        ("HRIS_UPLOAD_KEY", "test-only"),
    ]);
    let client = Plan::today(Mode::Client, "");
    let server = receiver(listener);
    let out = engine::execute(cfg.clone(), &client, Job::Start, &|_| {})?;
    assert_eq!(out.rows.len(), 2);
    let req = server.join().unwrap();
    let text = fs::read_to_string(&log)?;
    assert!(req.contains(&text));
    let poll = engine::execute(cfg.clone(), &client, Job::Poll, &|_| {})?;
    assert!(poll.rows.is_empty());
    let inbox = engine::execute(cfg, &Plan::today(Mode::Inbox, ""), Job::Preview, &|_| {})?;
    assert_eq!(inbox.rows, out.rows);
    Ok(())
}

#[test]
fn read_only_blocks_writes() {
    for mode in Mode::ALL {
        let plan = Plan::today(mode, if mode.office() { "KANPUS" } else { SITES[0] });
        for job in [
            Job::Import,
            Job::Publish,
            Job::Start,
            Job::Poll,
            Job::Retry,
            Job::Acknowledge,
            Job::Reset,
        ] {
            let result =
                engine::execute(Config::fixture(&[("HRIS_LIVE", "NO")]), &plan, job, &|_| {
                    panic!("started")
                });
            assert!(result.err().unwrap().to_string().contains("baca saja"));
        }
    }
}

#[test]
fn packaged_config() -> Result<()> {
    let vars = dotenvy::from_read_iter(include_bytes!("../.env.example").as_slice())
        .collect::<Result<std::collections::HashMap<_, _>, _>>()?;
    assert_eq!(vars["HRIS_LIVE"], "NO");
    assert_eq!(vars["HRIS_REPLACE_MONTH"], "NO");
    assert_eq!(vars["HRIS_MDB"], "D:/Komar/Database/att2000.mdb");
    assert_eq!(vars["HRIS_ORACLE_PASSWORD"], "");
    assert_eq!(vars["HRIS_UPLOAD_KEY"], "");
    for key in ["HRIS_API_URL", "HRIS_UPLOAD_URL", "HRIS_LEGACY_URL"] {
        assert!(vars[key].is_empty());
    }
    Ok(())
}
#[test]
fn restart_and_delivery_failure() -> Result<()> {
    let _guard = WRITER_TEST.lock().unwrap();
    let folder = tempfile::tempdir()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/upload", listener.local_addr()?);
    let config = |url: &str| {
        Config::fixture(&[
            ("HRIS_LIVE", "YES"),
            ("HRIS_UPLOAD_URL", url),
            ("HRIS_UPLOAD_KEY", "test-only"),
            ("TEST_STATE", folder.path().to_str().unwrap()),
        ])
    };
    let cfg = config(&url);
    let p = Plan::month(Mode::Client, "", date());
    let route = state::route(&cfg, &p)?;
    let work = Pending {
        affected: None,
        plan: p.clone(),
        route: route.clone(),
        mark: Some(Mark {
            window: None,
            day: date(),
            count: 1,
            digest: "source".into(),
            checked: 20,
            keys: Default::default(),
        }),
        stage: Stage::Upload("1\t2024-02-11 06:00:00\t2\t1\tDemo\r\n".into()),
    };
    Store::open(folder.path())?.save(&work)?;
    let rejected = reply(listener.try_clone()?, r#"{"error":"failed"}"#);
    assert!(engine::execute(cfg.clone(), &p, Job::Retry, &|_| {}).is_err());
    assert!(rejected.join().unwrap().contains("Demo"));
    assert!(Store::open(folder.path())?.mark(&p, &route)?.is_none());
    assert_eq!(Store::status(&cfg)?.pending, vec![p.clone()]);
    let next = Plan::month(Mode::Client, "", p.end.succ_opt().unwrap());
    assert!(engine::execute(cfg.clone(), &next, Job::Retry, &|_| {}).is_err());
    assert!(engine::execute(config("http://127.0.0.1:1/other"), &p, Job::Retry, &|_| {}).is_err());
    assert!(engine::execute(cfg.clone(), &next, Job::Reset, &|_| {}).is_err());
    let accepted = receiver(listener);
    let out = engine::execute(cfg.clone(), &p, Job::Retry, &|_| {})?;
    assert_eq!(out.rows.len(), 1);
    assert!(accepted.join().unwrap().contains("Demo"));
    let status = Store::status(&cfg)?;
    assert!(status.pending.is_empty());
    assert_eq!(status.recent[0].0, p);
    assert!(engine::execute(cfg, &p, Job::Retry, &|_| {}).is_err());
    let mut store = Store::open(folder.path())?;
    assert_eq!(store.mark(&p, &route)?.unwrap().digest, "source");
    assert!(store.mark(&next, &route)?.is_none());
    let log = fs::read_to_string(folder.path().join("sync.log"))?;
    assert!(!log.contains("test-only") && !log.contains("Demo"));
    assert!(log.contains("gagal_atau_belum_terkonfirmasi=1"));
    Ok(())
}
#[test]
fn recovery_phases_and_lock() -> Result<()> {
    let _guard = WRITER_TEST.lock().unwrap();
    let first = Writer::acquire()?;
    assert!(Writer::acquire().is_err());
    drop(first);
    let dir = tempfile::tempdir()?;
    let cfg = Config::fixture(&[
        ("HRIS_LIVE", "YES"),
        ("TEST_STATE", dir.path().to_str().unwrap()),
        ("HRIS_ORACLE_DSN", "fixture"),
        ("HRIS_ORACLE_USER", "test"),
        ("HRIS_MYSQL_MONTHLY", "mysql://localhost/db"),
        ("HRIS_REPLACE_MONTH", "YES"),
    ]);
    let plan = Plan::month(Mode::Monthly, "KANPUS", date());
    let failure = engine::execute(cfg.clone(), &plan, Job::Start, &|_| {})
        .err()
        .unwrap();
    assert!(format!("{failure:#}").contains("dinonaktifkan"));
    let mut pending = Pending {
        affected: None,
        plan: plan.clone(),
        route: state::route(&cfg, &plan)?,
        mark: None,
        stage: Stage::Prepared(vec![]),
    };
    Store::open(dir.path())?.save(&pending)?;
    assert!(engine::execute(cfg.clone(), &plan, Job::Acknowledge, &|_| {}).is_err());
    pending.stage = Stage::Publish;
    Store::open(dir.path())?.save(&pending)?;
    assert!(matches!(
        Store::open(dir.path())?.pending(&plan)?.unwrap().stage,
        Stage::Publish
    ));
    engine::execute(cfg.clone(), &plan, Job::Acknowledge, &|_| {})?;
    assert!(Store::status(&cfg)?.pending.is_empty());
    Ok(())
}
#[test]
fn reconciliation_window() {
    let mark = Mark {
        window: None,
        day: date(),
        count: 5,
        digest: "test".into(),
        checked: 100,
        keys: Default::default(),
    };
    assert!(mark.can_skip(date(), 5, 399));
    assert!(!mark.can_skip(date(), 5, 400));
    assert!(!mark.can_skip(date(), 6, 101));
    assert!(!mark.can_skip(date().succ_opt().unwrap(), 5, 101));
    assert!(!mark.can_skip(date(), 5, 99));
}
#[test]
fn log_rotation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for _ in 0..5 {
        fs::File::create(dir.path().join("sync.log"))?.set_len(1_048_576)?;
        state::log(
            dir.path(),
            &Plan::today(Mode::Daily, "KANPUS"),
            Job::Start,
            "selesai",
            2,
            0,
        )?;
    }
    assert!(dir.path().join("sync.log.3").exists());
    assert!(!dir.path().join("sync.log.4").exists());
    Ok(())
}
#[test]
fn pending_scope_survives_restart_and_legacy_entries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let plan = Plan::month(Mode::Daily, "KANPUS", date());
    let ids = vec!["001".to_string(), "002".to_string()];
    let mut pending = Pending {
        plan: plan.clone(),
        route: "fixture".into(),
        mark: None,
        affected: Some(ids.clone()),
        stage: Stage::Prepared(vec![]),
    };
    for stage in [Stage::Prepared(vec![]), Stage::Publish] {
        pending.stage = stage;
        Store::open(dir.path())?.save(&pending)?;
        let read = Store::open(dir.path())?.pending(&plan)?.unwrap();
        assert_eq!(read.affected.as_ref(), Some(&ids));
    }
    let mut legacy = serde_json::to_value(&pending)?;
    legacy.as_object_mut().unwrap().remove("affected");
    assert!(
        serde_json::from_value::<Pending>(legacy)?
            .affected
            .is_none()
    );
    Ok(())
}
#[test]
#[ignore = "requires tests/fixtures.ps1"]
fn daily_poll_after_restart() -> Result<()> {
    let _guard = WRITER_TEST.lock().unwrap();
    let url = std::env::var("HRIS_FIXTURE_POSTGRES")?;
    assert!(url.contains("@127.0.0.1:"));
    let dir = tempfile::tempdir()?;
    let cfg = Config::fixture(&[
        ("HRIS_LIVE", "YES"),
        ("TEST_STATE", dir.path().to_str().unwrap()),
        ("HRIS_POSTGRES", &url),
        ("HRIS_ORACLE_DSN", "fixture"),
        ("HRIS_ORACLE_USER", "test"),
        ("HRIS_MYSQL", "mysql://127.0.0.1:1/fixture"),
    ]);
    let plan = Plan::today(Mode::Daily, "KANPUS");
    let route = state::route(&cfg, &plan)?;
    engine::execute(cfg.clone(), &plan, Job::Reset, &|_| {})?;
    let previous = Store::open(dir.path())?.mark(&plan, &route)?.unwrap();
    assert_eq!(previous.count, 2);
    let out = engine::execute(cfg.clone(), &plan, Job::Poll, &|_| {})?;
    assert_eq!(out.message, "Belum ada perubahan");
    let log = fs::read_to_string(dir.path().join("sync.log"))?;
    assert!(log.contains(r#""stage":"window""#));
    assert!(!log.contains("fixture") && !log.contains("postgresql://"));
    let mut expired = previous;
    expired.checked = 0;
    expired.keys.insert("missing".into());
    Store::open(dir.path())?.finish(&plan, &route, Some(&expired), false)?;
    let failure = engine::execute(cfg, &plan, Job::Poll, &|_| {})
        .err()
        .unwrap();
    assert!(format!("{failure:#}").contains("dihapus"));
    let saved = Store::open(dir.path())?.mark(&plan, &route)?.unwrap();
    assert_eq!(saved.checked, 0);
    Ok(())
}
#[test]
fn office_site_from_env() -> Result<()> {
    assert_eq!(Config::fixture(&[]).office_site()?, "KANPUS");
    let cfg = Config::fixture(&[("HRIS_OFFICE_SITE", " kanpus2 ")]);
    assert_eq!(cfg.office_site()?, "KANPUS2");
    for bad in ["kanpus pusat", "KSKPKS", "K-1", &"A".repeat(21)] {
        assert!(
            Config::fixture(&[("HRIS_OFFICE_SITE", bad)])
                .office_site()
                .is_err()
        );
    }
    let plan = Plan::month(Mode::Daily, "KANPUS2", date());
    assert_eq!(plan.site, "KANPUS2");
    plan.validate()?;
    for bad in ["", "KSKPKS"] {
        assert!(Plan::month(Mode::Monthly, bad, date()).validate().is_err());
    }
    Ok(())
}
#[test]
fn office_site_change_needs_clean_state() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cfg = Config::fixture(&[
        ("TEST_STATE", dir.path().to_str().unwrap()),
        ("HRIS_ORACLE_DSN", "fixture"),
        ("HRIS_ORACLE_USER", "test"),
        ("HRIS_MYSQL", "mysql://localhost/db"),
    ]);
    let old = Plan::month(Mode::Daily, "KANPUS", date());
    let new = Plan::month(Mode::Daily, "KANPUS2", date());
    // KANPUS keeps the route of earlier releases; another unit is another destination.
    assert_eq!(
        state::route(&cfg, &old)?,
        state::hash(serde_json::to_vec(&[
            "fixture",
            "test",
            "mysql://localhost/db"
        ])?)
    );
    assert_ne!(state::route(&cfg, &old)?, state::route(&cfg, &new)?);
    let mut store = Store::open(dir.path())?;
    store.save(&Pending {
        affected: None,
        plan: old.clone(),
        route: state::route(&cfg, &old)?,
        mark: None,
        stage: Stage::Publish,
    })?;
    store.save(&Pending {
        affected: None,
        plan: Plan::month(Mode::Estate, "KSKBBL", date()),
        route: "estate".into(),
        mark: None,
        stage: Stage::Publish,
    })?;
    assert!(store.pending(&old)?.is_some());
    let err = store.pending(&new).unwrap_err().to_string();
    assert!(err.contains("unit KANPUS") && err.contains("HRIS_OFFICE_SITE"));
    Ok(())
}
