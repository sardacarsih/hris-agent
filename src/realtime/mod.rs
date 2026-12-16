//! Kanpus monitoring runs independently of the egui frame clock.
mod queue;
mod worker;
use crate::{
    config::{Config, Settings},
    db,
    engine::{self, Job},
    model::*,
    state::Store,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveTime, Utc};
use queue::Queue;
use sqlx::postgres::PgListener;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

pub fn preflight(cfg: &Config) -> Result<()> {
    Queue::open(cfg)
        .map_err(|_| anyhow::anyhow!("Periksa koneksi, trigger, channel dan hak akses Woowtime"))?;
    Ok(())
}
fn wib() -> FixedOffset {
    FixedOffset::east_opt(7 * 3600).unwrap()
}
type Shared = Arc<Mutex<Panel>>;
#[derive(Default, Clone)]
pub struct Counts {
    pub pending: i64,
    pub processing: i64,
    pub retry: i64,
    pub failed: i64,
    pub done: i64,
    pub age: i64,
    pub last: Option<DateTime<Utc>>,
    next: Option<DateTime<Utc>>,
}
#[derive(Default)]
pub struct Panel {
    pub listener: bool,
    pub oracle: Option<bool>,
    pub mysql: Option<bool>,
    pub warning: Option<String>,
    pub commit: Option<DateTime<Utc>>,
    pub counts: Counts,
    pub processing_ms: Option<i64>,
    pub latency: VecDeque<i64>,
    pub updated: Option<Instant>,
    pub message: String,
}
impl Panel {
    fn record(&mut self, ms: i64) {
        if ms >= 0 {
            if self.latency.len() == 1000 {
                self.latency.pop_front();
            }
            self.latency.push_back(ms);
        }
    }
    pub fn percentiles(&self) -> Option<(i64, i64)> {
        if self.latency.is_empty() {
            return None;
        }
        let mut v: Vec<_> = self.latency.iter().copied().collect();
        v.sort_unstable();
        Some((
            v[v.len().div_ceil(2) - 1],
            v[(v.len() * 95).div_ceil(100) - 1],
        ))
    }
    pub fn age(&self) -> i64 {
        let n = &self.counts;
        if n.pending + n.retry + n.processing == 0 {
            return 0;
        }
        n.age + self.updated.map_or(0, |t| t.elapsed().as_secs() as i64)
    }
}
pub struct Monitor {
    pub panel: Shared,
    pub stopping: bool,
    stop: SyncSender<()>,
    job: thread::JoinHandle<Result<()>>,
}
impl Monitor {
    pub fn start(cfg: Config, mode: Mode) -> Result<Self> {
        ensure!(
            cfg.live() && mode.office(),
            "Periksa HRIS_LIVE dan mode Kanpus"
        );
        let opts = cfg.settings()?;
        let panel = Shared::default();
        let status = panel.clone();
        let (stop, rx) = mpsc::sync_channel(1);
        let job = thread::spawn(move || {
            check_config(&cfg)?;
            if mode == Mode::Monthly {
                monthly(&cfg, &opts, &rx, &status)
            } else if opts.trigger {
                monitor(&cfg, &opts, &rx, status)
            } else {
                poll(&cfg, &opts, &rx, &status)
            }
        });
        Ok(Self {
            panel,
            stopping: false,
            stop,
            job,
        })
    }
    pub fn finished(&self) -> bool {
        self.job.is_finished()
    }
    pub fn stop(&mut self) {
        self.stopping = true;
        let _ = self.stop.try_send(());
    }
    pub fn result(self) -> Result<()> {
        self.job
            .join()
            .map_err(|_| anyhow::anyhow!("Worker Kanpus berhenti"))?
    }
}
fn check_config(cfg: &Config) -> Result<()> {
    ensure!(
        cfg.live() && Config::load().is_ok_and(|v| v == *cfg),
        "Konfigurasi berubah. Buka ulang aplikasi"
    );
    Ok(())
}
fn stopped(rx: &Receiver<()>, wait: Duration) -> bool {
    !matches!(rx.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
}
fn poll(cfg: &Config, opts: &Settings, stop: &Receiver<()>, panel: &Shared) -> Result<()> {
    loop {
        let start = Instant::now();
        check_config(cfg)?;
        let plan = Plan::today(Mode::Daily, "");
        match engine::execute(cfg.clone(), &plan, Job::Poll, &|_| {}) {
            Ok(out) => {
                let mut p = panel.lock().unwrap();
                p.warning = None;
                if !out.rows.is_empty() || p.message.is_empty() {
                    p.message = out.message;
                }
            }
            Err(_) => {
                if Store::open(&cfg.state_dir())?.pending(&plan)?.is_some() {
                    anyhow::bail!("Kiriman Kanpus tertunda. Gunakan Pulihkan")
                }
                panel.lock().unwrap().warning =
                    Some("Polling gagal, periksa koneksi dan sumber".into());
            }
        }
        let interval = Duration::from_millis(opts.poll);
        let wait = interval.checked_sub(start.elapsed()).unwrap_or(interval);
        if stopped(stop, wait) {
            return Ok(());
        }
    }
}

fn targets(day: NaiveDate, time: NaiveTime, opts: &Settings) -> Vec<(&'static str, NaiveDate)> {
    let mut jobs = vec![];
    if day.day() == 1 && time >= opts.previous {
        jobs.push(("previous", day.pred_opt().unwrap()));
    }
    if time >= opts.monthly {
        jobs.push(("month", day));
    }
    jobs
}
fn monthly(cfg: &Config, opts: &Settings, stop: &Receiver<()>, panel: &Shared) -> Result<()> {
    ensure!(!cfg.replace(), "Penggantian Oracle dinonaktifkan");
    let mut store = Store::open(&cfg.state_dir())?;
    let base = Plan::today(Mode::Monthly, "");
    let route = crate::state::route(cfg, &base).context("Konfigurasi bulanan belum lengkap")?;
    cfg.database("HRIS_POSTGRES", Mode::Monthly)?;
    let queue = if opts.trigger {
        Some(Queue::open(cfg).context("Verifikasi antrean harian gagal")?)
    } else {
        None
    };
    loop {
        check_config(cfg)?;
        let now = Utc::now().with_timezone(&wib());
        for (name, date) in targets(now.date_naive(), now.time(), opts) {
            let key = format!("{route}-{name}");
            if store.scheduled(&key, now.date_naive(), false)? {
                continue;
            }
            let plan = Plan::month(Mode::Monthly, "", date);
            if store.pending(&plan)?.is_some() {
                anyhow::bail!("Kiriman Kanpus tertunda. Gunakan Pulihkan")
            }
            if let Some(q) = &queue
                && !q.month_clear(&plan).unwrap_or(false)
            {
                panel.lock().unwrap().warning =
                    Some("Bulanan menunggu verifikasi antrean dan koreksi periode ini".into());
                continue;
            }
            panel.lock().unwrap().message = format!("Sinkronisasi {}", plan.period());
            match engine::execute(cfg.clone(), &plan, Job::Start, &|_| {}) {
                Ok(out) => {
                    store.scheduled(&key, now.date_naive(), true)?;
                    let mut p = panel.lock().unwrap();
                    p.message = out.message;
                    p.warning = None;
                }
                Err(_) => {
                    panel.lock().unwrap().warning =
                        Some("Bulanan tertunda, periksa antrean dan tujuan".into())
                }
            }
            if stopped(stop, Duration::ZERO) {
                return Ok(());
            }
        }
        if stopped(stop, Duration::from_secs(30)) {
            return Ok(());
        }
    }
}

struct Listener(tokio::task::JoinHandle<()>);
impl Drop for Listener {
    fn drop(&mut self) {
        self.0.abort()
    }
}
async fn listen(url: &str, channel: &str, wake: &SyncSender<()>, panel: &Shared) -> Result<()> {
    let mut listener = PgListener::connect(url).await?;
    listener.eager_reconnect(false);
    listener.listen(channel).await?;
    panel.lock().unwrap().listener = true;
    // LISTEN is committed before the initial queue drain, including on reconnect.
    let _ = wake.try_send(());
    loop {
        match tokio::time::timeout(Duration::from_secs(30), listener.try_recv()).await {
            Ok(Ok(Some(_))) => {
                let _ = wake.try_send(());
            }
            Ok(_) => anyhow::bail!("Listener terputus"),
            Err(_) => {
                tokio::time::timeout(
                    Duration::from_secs(5),
                    sqlx::query("SELECT 1").execute(&mut listener),
                )
                .await??;
            }
        }
    }
}
fn spawn_listener(
    url: String,
    channel: String,
    panel: Shared,
    wake: SyncSender<()>,
) -> Result<Listener> {
    Ok(Listener(db::io()?.spawn(async move {
        loop {
            let _ = listen(&url, &channel, &wake, &panel).await;
            panel.lock().unwrap().listener = false;
            if wake
                .try_send(())
                .is_err_and(|e| matches!(e, mpsc::TrySendError::Disconnected(_)))
            {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })))
}
fn monitor(cfg: &Config, opts: &Settings, stop: &Receiver<()>, status: Shared) -> Result<()> {
    let queue = Queue::open(cfg)
        .map_err(|_| anyhow::anyhow!("Periksa koneksi, trigger, channel dan hak akses Woowtime"))?;
    let mut store = Store::open(&cfg.state_dir())?;
    ensure!(
        store.pending(&Plan::today(Mode::Daily, ""))?.is_none(),
        "Pulihkan pekerjaan Kanpus sebelumnya"
    );
    crate::state::route(cfg, &Plan::today(Mode::Daily, ""))
        .context("Konfigurasi tujuan tidak lengkap")?;
    cfg.need("HRIS_ORACLE_PASSWORD")?;
    let (tx, rx) = mpsc::sync_channel(1);
    let _listener = spawn_listener(
        cfg.database("HRIS_POSTGRES", Mode::Daily)?,
        opts.channel.clone(),
        status.clone(),
        tx,
    )?;
    let mut worker = worker::Worker::<db::Oracle> {
        cfg,
        queue,
        status: status.clone(),
        store,
        oracle: None,
    };
    let mut next = Instant::now() + Duration::from_secs(opts.recovery);
    let mut reconcile = Instant::now() + Duration::from_secs(opts.reconcile);
    let mut cleanup = Instant::now();
    let mut deadline = None;
    loop {
        if stopped(stop, Duration::ZERO) {
            return Ok(());
        }
        let now = Instant::now();
        if now >= reconcile || now >= cleanup {
            check_config(cfg)?;
            if let Ok(_writer) = crate::state::Writer::acquire() {
                if now >= reconcile {
                    match worker.queue.reconcile() {
                        Ok(n) if n > 0 => next = now,
                        Ok(_) => (),
                        Err(_) => {
                            status.lock().unwrap().warning =
                                Some("Rekonsiliasi gagal, periksa trigger dan koneksi".into())
                        }
                    }
                    reconcile = now + Duration::from_secs(opts.reconcile);
                }
                if now >= cleanup {
                    let local = Utc::now().with_timezone(&wib());
                    let key = format!("cleanup-{}", worker.queue.stream);
                    if local.time() >= NaiveTime::from_hms_opt(1, 0, 0).unwrap()
                        && !worker.store.scheduled(&key, local.date_naive(), false)?
                    {
                        if worker.queue.cleanup().is_ok() {
                            worker.store.scheduled(&key, local.date_naive(), true)?;
                        } else {
                            status.lock().unwrap().warning = Some("Retensi antrean gagal".into());
                        }
                    }
                    cleanup = now + Duration::from_secs(30);
                }
            }
        }
        if now >= next || deadline.is_some_and(|t| now >= t) {
            check_config(cfg)?;
            deadline = None;
            let mut wait = Duration::from_secs(opts.recovery);
            match worker.drain_one() {
                Ok(true) => wait = Duration::ZERO,
                Ok(false) => (),
                Err(_) => {
                    status.lock().unwrap().warning = Some(
                        "Antrean tertahan, periksa proses lain, koneksi atau pekerjaan tertunda"
                            .into(),
                    );
                    wait = Duration::from_secs(1);
                }
            }
            if let Ok(counts) = db::timed(worker.queue.stats()) {
                if let Some(t) = counts.next {
                    wait = wait.min(
                        (t - Utc::now())
                            .to_std()
                            .unwrap_or_default()
                            .max(Duration::from_millis(100)),
                    );
                }
                let mut p = status.lock().unwrap();
                p.counts = counts;
                p.updated = Some(Instant::now());
            }
            next = Instant::now() + wait;
            continue;
        }
        let wake = deadline
            .unwrap_or(next)
            .min(next)
            .saturating_duration_since(Instant::now());
        if rx
            .recv_timeout(wake.min(Duration::from_millis(200)))
            .is_ok()
            && deadline.is_none()
        {
            deadline = Some(Instant::now() + Duration::from_millis(opts.debounce));
        }
    }
}
#[cfg(test)]
mod tests;
