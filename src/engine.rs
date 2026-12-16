use crate::{
    config::{Config, beside},
    db, http,
    model::*,
    state::{self, Mark, Pending, Stage, Store, Writer},
};
use anyhow::{Context, Result, ensure};
use chrono::Local;
use std::{
    fs,
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Job {
    Preview,
    Start,
    Poll,
    Reset,
    Test,
    Check,
    Report,
    Import,
    Publish,
    Retry,
    Acknowledge,
    Demo,
    ViewLog,
}
impl Job {
    pub fn writes(self) -> bool {
        matches!(
            self,
            Self::Start
                | Self::Poll
                | Self::Import
                | Self::Publish
                | Self::Retry
                | Self::Acknowledge
                | Self::Reset
        )
    }
}
#[derive(Default)]
pub struct Output {
    pub message: String,
    pub rows: Vec<Vec<String>>,
    pub report: bool,
}
impl Output {
    fn punches(rows: &[Punch]) -> Self {
        Self {
            message: format!("{} catatan sumber", rows.len()),
            rows: rows.iter().map(Punch::display).collect(),
            report: false,
        }
    }
    fn report(rows: Vec<Summary>) -> Self {
        Self {
            message: format!("{} baris rekap", rows.len()),
            rows: rows
                .iter()
                .map(|r| r.fields().map(String::from).into())
                .collect(),
            report: true,
        }
    }
    fn status(s: &str) -> Self {
        Self {
            message: s.into(),
            ..Default::default()
        }
    }
}
fn run_reader(cmd: &mut Command, timeout: Duration) -> Result<String> {
    let mut child = cmd
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("Tidak bisa menjalankan pembaca Access")?;
    let mut stdout = child
        .stdout
        .take()
        .context("Keluaran Access tidak tersedia")?;
    // Drain concurrently so an export larger than a pipe buffer cannot stall the child.
    let reader = thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text)?;
        Ok::<_, std::io::Error>(text)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let data = reader
                    .join()
                    .map_err(|_| anyhow::anyhow!("Pembaca Access gagal"))??;
                ensure!(
                    status.success(),
                    "Access gagal. Periksa MDB, izin dan driver ODBC x86."
                );
                return Ok(data);
            }
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(30)),
            state => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                state?;
                anyhow::bail!("Batas waktu pembaca Access terlampaui");
            }
        }
    }
}
fn access(cfg: &Config, op: &str) -> Result<String> {
    let path = cfg.get("HRIS_MDB", r"D:\Komar\Database\att2000.mdb");
    run_reader(
        Command::new(beside("hris-access.exe")).arg(path).arg(op),
        Duration::from_secs(60),
    )
}
fn parse_access(text: &str) -> Result<Vec<Punch>> {
    text.lines()
        .map(|line| Punch::from_fields(serde_json::from_str(line)?))
        .collect()
}
fn access_op(mode: Mode) -> &'static str {
    if mode == Mode::Client {
        "client"
    } else {
        "estate"
    }
}
fn count(cfg: &Config, p: &Plan) -> Result<i64> {
    if p.mode.office() {
        db::total(cfg, p)
    } else {
        Ok(access(cfg, &format!("count-{}", access_op(p.mode)))?
            .trim()
            .parse()?)
    }
}
fn read_source(cfg: &Config, p: &Plan) -> Result<Vec<Punch>> {
    match p.mode {
        Mode::Daily | Mode::Monthly => db::office(cfg, p),
        Mode::Estate | Mode::Client => parse_access(&access(cfg, access_op(p.mode))?),
        Mode::Inbox => read_log(
            &fs::read_to_string(cfg.log(p.mode)).context("Gagal membaca log klien")?,
            true,
        ),
    }
}
fn fingerprint(rows: &[Punch]) -> Result<String> {
    let mut keys = rows
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()?;
    keys.sort_unstable();
    Ok(state::hash(keys.join("\n")))
}
fn row_key(row: &Punch) -> String {
    state::hash(format!("{}\t{}\t{}", row.id, row.at, row.device))
}
fn reconcile(
    mode: Mode,
    rows: &mut Vec<Punch>,
    mark: &mut Mark,
    previous: Option<&Mark>,
) -> Result<()> {
    if !mode.office() && mode != Mode::Estate {
        return Ok(());
    }
    mark.keys = rows.iter().map(row_key).collect();
    let Some(old) = previous else { return Ok(()) };
    // Access has a sliding five-day window, so old records can expire at midnight.
    if mode.office() || mark.day == old.day {
        let missing = old.keys.difference(&mark.keys).count();
        ensure!(
            missing == 0,
            "{missing} catatan sumber berubah atau dihapus. Hentikan pemantauan, periksa Oracle, lalu jalankan Sinkron sekali."
        );
    }
    if mode == Mode::Daily {
        rows.retain(|r| !old.keys.contains(&row_key(r)));
    }
    Ok(())
}
fn destination(cfg: &Config, p: &Plan) -> Result<()> {
    if p.mode.office() {
        db::check_mysql(cfg, p.mode)
    } else {
        http::check(cfg, p)
    }
}
fn read_job(cfg: &Config, p: &Plan, job: Job) -> Result<Output> {
    use Job::*;
    let mode = p.mode;
    match job {
        Demo => {
            let mut out = Output::punches(&demo()?);
            out.message = "Contoh lokal · tidak ada koneksi".into();
            Ok(out)
        }
        Test => {
            let message = match mode {
                Mode::Daily | Mode::Monthly => {
                    format!("Woowtime terhubung · {}", db::server_time(cfg, mode)?)
                }
                Mode::Estate | Mode::Client => format!(
                    "Access terhubung · {} catatan dalam rentang impor",
                    count(cfg, p)?
                ),
                Mode::Inbox => {
                    format!("Berkas masuk · {} byte", fs::metadata(cfg.log(mode))?.len())
                }
            };
            Ok(Output::status(&message))
        }
        Check => {
            let mut message = String::new();
            if mode != Mode::Client {
                let conn = db::oracle(cfg)?;
                let n = db::verify_unit(&conn, p, &[])?;
                message = format!("Oracle · {n} ID unit {} · ", p.site);
            }
            destination(cfg, p)?;
            Ok(Output::status(&format!("{message}Tujuan terhubung")))
        }
        Preview => Ok(Output::punches(&read_source(cfg, p)?)),
        ViewLog => Ok(Output::punches(&read_log(
            &fs::read_to_string(cfg.log(mode))?,
            false,
        )?)),
        Report => {
            ensure!(mode != Mode::Client, "Mode klien tanpa Oracle");
            let conn = db::oracle(cfg)?;
            db::verify_unit(&conn, p, &[])?;
            Ok(Output::report(db::report(&conn, p)?))
        }
        _ => anyhow::bail!("Operasi tidak dikenali"),
    }
}

struct Sync<'a> {
    cfg: &'a Config,
    p: &'a Plan,
    job: Job,
    progress: &'a dyn Fn(String),
    store: Store,
    stage: &'static str,
    attempted: u64,
    completed: u64,
}
impl Sync<'_> {
    fn log(&self, stage: &str, ok: u64, failed: u64) -> Result<()> {
        state::log(&self.cfg.state_dir(), self.p, self.job, stage, ok, failed)
    }
    fn run(&mut self) -> Result<Output> {
        use Job::*;
        let (p, cfg, job) = (self.p, self.cfg, self.job);
        let mode = p.mode;
        let pending = self.store.pending(p)?;
        if matches!(job, Retry | Acknowledge) {
            let work = pending.context("Tidak ada kiriman tertunda")?;
            ensure!(
                work.plan == *p && work.route == state::route(cfg, p)?,
                "Periode atau tujuan berbeda dari kiriman tertunda"
            );
            if job == Acknowledge {
                ensure!(
                    !matches!(work.stage, Stage::Prepared(_)),
                    "Hasil commit Oracle belum diketahui. Gunakan Pulihkan."
                );
                self.store
                    .finish(p, &work.route, work.mark.as_ref(), true)?;
                self.log("dikonfirmasi_operator", 0, 0)?;
                return Ok(Output::status(
                    "Penerimaan dikonfirmasi operator tanpa mengirim ulang",
                ));
            }
            return self.deliver(work);
        }
        ensure!(
            pending.is_none(),
            "Ada kiriman tertunda. Periksa tujuan lalu pilih Pulihkan."
        );
        if mode == Mode::Monthly && cfg.replace() && matches!(job, Start | Poll | Import) {
            anyhow::bail!("Penggantian Oracle dinonaktifkan. Atur HRIS_REPLACE_MONTH=NO.")
        }
        let route = if job == Import {
            String::new()
        } else {
            state::route(cfg, p)?
        };
        if job == Publish {
            ensure!(mode != Mode::Client, "Klien hanya mengirim berkas");
            return self.deliver(Pending {
                plan: p.clone(),
                route,
                mark: None,
                stage: Stage::Publish,
            });
        }
        let day = Local::now().date_naive();
        let now = Local::now().timestamp();
        let previous = if job == Poll {
            self.store.mark(p, &route)?
        } else {
            None
        };
        (self.progress)("Membaca sumber".into());
        if let Some(old) = &previous
            && matches!(mode, Mode::Monthly | Mode::Estate)
            && old.can_skip(day, count(cfg, p)?, now)
        {
            return Ok(Output::status("Belum ada perubahan"));
        }
        let mut rows = read_source(cfg, p)?;
        let mut mark = Mark {
            keys: Default::default(),
            day,
            checked: now,
            count: rows.len() as i64,
            digest: fingerprint(&rows)?,
        };
        let unchanged = previous
            .as_ref()
            .is_some_and(|old| old.digest == mark.digest);
        if unchanged && !matches!(mode, Mode::Monthly | Mode::Estate) {
            return Ok(Output::status("Belum ada perubahan"));
        }
        if job != Import {
            self.stage = "rekonsiliasi";
            self.attempted = rows.len() as u64;
            reconcile(mode, &mut rows, &mut mark, previous.as_ref())?;
            self.attempted = 0;
        }
        if job == Reset || unchanged || rows.is_empty() {
            if job != Import {
                self.store.finish(p, &route, Some(&mark), false)?;
            }
            return Ok(Output::status(if job == Reset {
                "Posisi pemantauan diperbarui"
            } else if rows.is_empty() {
                "Sumber kosong"
            } else {
                "Belum ada perubahan"
            }));
        }
        self.attempted = rows.len() as u64;
        if matches!(mode, Mode::Estate | Mode::Client) {
            (self.progress)("Menyimpan log".into());
            let bytes = save_log(&cfg.log(mode), &rows)?;
            if mode == Mode::Client {
                ensure!(job != Import, "Klien hanya mengirim berkas");
                return self.deliver(Pending {
                    plan: p.clone(),
                    route,
                    mark: Some(mark),
                    stage: Stage::Upload(String::from_utf8(bytes)?),
                });
            }
        }
        if job == Import {
            let conn = db::oracle(cfg)?;
            db::verify_unit(&conn, p, &rows)?;
            let inserted = db::insert(&conn, p, &rows, self.progress)?;
            conn.commit()?;
            self.completed = inserted;
            let mut out = Output::punches(&rows);
            out.message = format!(
                "{inserted} ditambahkan ke Oracle · {} sudah ada",
                rows.len() as u64 - inserted
            );
            return Ok(out);
        }
        self.deliver(Pending {
            plan: p.clone(),
            route,
            mark: Some(mark),
            stage: Stage::Prepared(rows),
        })
    }

    fn deliver(&mut self, mut work: Pending) -> Result<Output> {
        let (cfg, p) = (self.cfg, self.p);
        (self.progress)("Memeriksa tujuan".into());
        self.stage = "tujuan";
        destination(cfg, p)?;
        let output = if let Stage::Upload(text) = &work.stage {
            ensure!(p.mode == Mode::Client, "Mode unggah tidak sesuai");
            let rows = read_log(text, false)?;
            self.attempted = rows.len() as u64;
            self.store.save(&work)?;
            self.stage = "unggah";
            (self.progress)("Mengunggah berkas".into());
            http::send(cfg, p, &[], Some(text.as_bytes().to_vec()))?;
            let mut out = Output::punches(&rows);
            out.message = format!("{} catatan berhasil diunggah", rows.len());
            out
        } else {
            ensure!(p.mode != Mode::Client, "Mode rekap tidak sesuai");
            self.stage = "oracle";
            (self.progress)("Membuka Oracle".into());
            let conn = db::oracle(cfg)?;
            let mut inserted = 0;
            let importing = matches!(work.stage, Stage::Prepared(_));
            if let Stage::Prepared(rows) = &work.stage {
                self.attempted = rows.len() as u64;
                db::verify_unit(&conn, p, rows)?;
                inserted = db::insert(&conn, p, rows, self.progress)?;
            } else {
                db::verify_unit(&conn, p, &[])?;
            }
            (self.progress)("Menyusun rekap Oracle".into());
            let summary = db::report(&conn, p).context("Rekap Oracle gagal")?;
            ensure!(
                !summary.is_empty() || (importing && p.mode == Mode::Daily),
                "Rekap kosong, pengiriman dibatalkan"
            );
            if importing {
                // Persist the recovery intent before committing the independent Oracle transaction.
                if let Stage::Prepared(raw) = &mut work.stage {
                    for punch in raw {
                        punch.name.clear();
                        punch.code.clear();
                    }
                }
                self.store.save(&work)?;
                conn.commit()?;
                self.log("oracle_commit", inserted, 0)?;
                work.stage = Stage::Publish;
            }
            drop(conn);
            self.attempted = summary.len() as u64;
            if !summary.is_empty() {
                self.store.save(&work)?;
                self.stage = "publikasi";
                if p.mode.office() {
                    (self.progress)("Menyimpan ke MySQL".into());
                    db::publish(cfg, p, &summary, self.progress)?;
                } else {
                    (self.progress)("Mengirim rekap ke API".into());
                    http::send(cfg, p, &summary, None)?;
                }
            }
            let mut out = Output::report(summary);
            out.message = format!("{inserted} masuk Oracle · {} rekap dikirim", out.rows.len());
            out
        };
        self.completed = self.attempted;
        self.stage = "posisi";
        self.store
            .finish(p, &work.route, work.mark.as_ref(), true)?;
        Ok(output)
    }
}
pub fn execute(cfg: Config, p: &Plan, job: Job, progress: &dyn Fn(String)) -> Result<Output> {
    p.validate()?;
    if !job.writes() {
        return read_job(&cfg, p, job);
    }
    ensure!(cfg.live(), "Mode baca saja. Periksa HRIS_LIVE.");
    let _writer = Writer::acquire()?;
    let mut sync = Sync {
        cfg: &cfg,
        p,
        job,
        progress,
        store: Store::open(&cfg.state_dir())?,
        stage: "sumber",
        attempted: 0,
        completed: 0,
    };
    let result = sync.run();
    if let Err(e) = result {
        let _ = sync.log(
            sync.stage,
            sync.completed,
            sync.attempted.saturating_sub(sync.completed),
        );
        let failed = sync.attempted.saturating_sub(sync.completed);
        return Err(e.context(format!(
            "{} · {failed} baris belum terkonfirmasi",
            sync.stage
        )));
    }
    let mut out = result?;
    if (job != Job::Poll || sync.attempted > 0) && sync.log("selesai", sync.completed, 0).is_err() {
        out.message.push_str(" · log gagal disimpan");
    }
    Ok(out)
}
fn demo() -> Result<Vec<Punch>> {
    let today = Local::now().format("%Y-%m-%d");
    read_log(
        &format!(
            "    1001\t{today} 06:57:12\t01\t 1\tAyu Demo\n    1002\t{today} 07:04:10\t02\t 1\tBima Demo\n    1001\t{today} 11:35:40\t01\t 1\tAyu Demo\n    1001\t{today} 12:32:01\t01\t 1\tAyu Demo\n    1002\t{today} 16:48:20\t02\t 1\tBima Demo"
        ),
        false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_changes() -> Result<()> {
        let mut rows = demo()?;
        let first = fingerprint(&rows)?;
        rows.reverse();
        assert_eq!(first, fingerprint(&rows)?);
        rows[0].device = "other".into();
        let corrected = fingerprint(&rows)?;
        assert_ne!(first, corrected);
        let mut late = rows.last().unwrap().clone();
        late.id = "new".into();
        rows.push(late);
        assert_ne!(corrected, fingerprint(&rows)?);
        Ok(())
    }
    #[test]
    fn late_daily_rows_and_corrections() -> Result<()> {
        let mut rows = demo()?;
        let mut old = Mark {
            day: rows[0].at.date(),
            count: 5,
            digest: String::new(),
            checked: 0,
            keys: Default::default(),
        };
        reconcile(Mode::Daily, &mut rows, &mut old, None)?;
        let mut next = old.clone();
        let mut corrected = rows.clone();
        corrected[0].device = "corrected".into();
        assert!(reconcile(Mode::Daily, &mut corrected, &mut next, Some(&old)).is_err());
        let mut late = rows[0].clone();
        late.id = "new".into();
        rows.push(late.clone());
        reconcile(Mode::Daily, &mut rows, &mut next, Some(&old))?;
        assert_eq!(rows, vec![late]);
        Ok(())
    }
    #[test]
    fn reader_timeout() {
        if std::env::var_os("HRIS_SLOW_CHILD").is_some() {
            thread::sleep(Duration::from_secs(30));
            return;
        }
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "engine::tests::reader_timeout"])
            .env("HRIS_SLOW_CHILD", "1");
        let start = Instant::now();
        assert!(
            run_reader(&mut cmd, Duration::from_millis(200))
                .unwrap_err()
                .to_string()
                .contains("Batas waktu")
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }
    #[test]
    #[ignore = "requires tests/fixtures.ps1"]
    fn real_mdb_fixture() -> Result<()> {
        ensure!(std::env::var("HRIS_FIXTURE").is_ok());
        let cfg = Config::load()?;

        for (op, n) in [("client", 2), ("estate", 4)] {
            assert_eq!(access(&cfg, &format!("count-{op}"))?.trim(), n.to_string());
            let rows = parse_access(&access(&cfg, op)?)?;
            assert_eq!(rows.len(), n);
            assert_eq!(rows[0].id, "00017");
            assert_eq!(read_log(&rows[0].line(), false)?, rows[..1]);
        }
        Ok(())
    }
}
