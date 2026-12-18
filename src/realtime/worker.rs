use super::*;
use crate::{
    metrics,
    state::{self, Store, Writer},
};
use queue::{Event, Lease, Queue};
use std::collections::{BTreeMap, HashMap, HashSet};

// The Oracle transaction boundary is explicit so recovery tests can interrupt
// the delivery between Oracle COMMIT and the independent MySQL transaction.
pub(super) trait Office: Sized {
    fn connect(cfg: &Config) -> Result<Self>;
    fn healthy(&self) -> bool;
    /// IDs to hold back as FAILED, with the outbox error code.
    fn invalid(&self, plan: &Plan, keys: &[String]) -> Result<BTreeMap<String, &'static str>>;
    fn insert(&self, plan: &Plan, rows: &[Punch]) -> Result<()>;
    fn report(&self, plan: &Plan, keys: &[String]) -> Result<Vec<Summary>>;
    fn commit_office(&self) -> Result<()>;
    fn rollback_office(&self);
}
impl Office for db::Oracle {
    fn connect(cfg: &Config) -> Result<Self> {
        db::oracle(cfg)
    }
    fn healthy(&self) -> bool {
        self.ping().is_ok()
    }
    fn invalid(&self, plan: &Plan, keys: &[String]) -> Result<BTreeMap<String, &'static str>> {
        // Same rule as the monthly import: an Oracle driver error is returned for retry,
        // never misclassified as an invalid employee.
        db::invalid_owners(self, plan, keys)
    }
    fn insert(&self, plan: &Plan, rows: &[Punch]) -> Result<()> {
        db::insert(self, plan, rows, &|_| {})?;
        Ok(())
    }
    fn report(&self, plan: &Plan, keys: &[String]) -> Result<Vec<Summary>> {
        db::report_scope(self, plan, Some(keys))
    }
    fn commit_office(&self) -> Result<()> {
        Ok(self.commit()?)
    }
    fn rollback_office(&self) {
        let _ = self.rollback();
    }
}
fn row_error(error: &anyhow::Error) -> bool {
    if let Some(e) = error.downcast_ref::<oracle::Error>() {
        return matches!(e.oci_code(), Some(12899 | 1438 | 1722 | 1400));
    }
    if let Some(sqlx::Error::Database(e)) = error.downcast_ref::<sqlx::Error>() {
        return matches!(e.code().as_deref(), Some("22001" | "22003" | "22007"));
    }
    false
}
pub(super) struct Worker<'a, T: Office = db::Oracle> {
    pub cfg: &'a Config,
    pub queue: Queue,
    pub status: Shared,
    pub store: Store,
    pub oracle: Option<T>,
}
fn ids(events: &[Event]) -> Vec<i64> {
    events.iter().map(|e| e.id).collect()
}

impl<T: Office> Worker<'_, T> {
    pub fn drain_one(&mut self) -> Result<bool> {
        let _writer = Writer::acquire()?;
        ensure!(
            self.store
                .pending(&Plan::today(Mode::Daily, &self.cfg.office_site()?))?
                .is_none(),
            "Pulihkan pekerjaan Kanpus sebelumnya"
        );
        let claim = self.queue.claim()?;
        if claim.events.is_empty() {
            return Ok(false);
        }
        let token = &claim.token;
        let lease = self.queue.heartbeat(token)?;
        {
            let mut view = self.status.lock().unwrap();
            view.counts.processing = claim.events.len() as i64;
            view.counts.last = claim.events.iter().map(|e| e.created).max();
            view.counts.age = claim
                .events
                .iter()
                .map(|e| (Utc::now() - e.created).num_seconds())
                .max()
                .unwrap_or_default();
            view.updated = Some(Instant::now());
        }
        let mut days = BTreeMap::<NaiveDate, Vec<Event>>::new();
        for event in claim.events {
            days.entry(event.punch.at.date()).or_default().push(event);
        }
        let mut jobs: VecDeque<_> = days.into_iter().collect();
        while let Some((day, mut events)) = jobs.pop_front() {
            let plan = Plan::month(Mode::Daily, &self.cfg.office_site()?, day);
            metrics::reset();
            let mut phase = "VALIDATION";
            let result = self.process(token, &lease, &plan, &mut events, &mut phase);
            let trace = metrics::finish();
            let _ = state::log(
                &self.cfg.state_dir(),
                &plan,
                Job::Poll,
                &format!("metrics={trace}"),
                0,
                u64::from(result.is_err()),
            );
            if let Err(error) = result {
                if let Some(conn) = self.oracle.take() {
                    conn.rollback_office();
                }
                if row_error(&error) && matches!(phase, "ORACLE_INSERT" | "MYSQL_PUBLISH") {
                    if events.len() > 1 {
                        let tail = events.split_off(events.len() / 2);
                        jobs.push_front((day, tail));
                        jobs.push_front((day, events));
                    } else {
                        self.queue
                            .finish(token, &ids(&events), "FAILED", "INVALID_ROW", 0)?;
                    }
                    continue;
                }
                let mut status = self.status.lock().unwrap();
                status.warning = Some(format!("Gangguan {phase} · periksa antrean"));
                if phase.starts_with("ORACLE") {
                    status.oracle = Some(false);
                }
                if phase.starts_with("MYSQL") {
                    status.mysql = Some(false);
                }
                drop(status);
                self.queue.retry(token, &events, phase)?;
            }
        }
        Ok(true)
    }
    fn process(
        &mut self,
        token: &str,
        lease: &Lease,
        plan: &Plan,
        events: &mut Vec<Event>,
        phase: &mut &'static str,
    ) -> Result<()> {
        let q = &self.queue;
        let corrections: Vec<_> = events
            .iter()
            .filter(|e| e.correction)
            .map(|e| e.id)
            .collect();
        q.finish(token, &corrections, "FAILED", "CORRECTION_REVIEW", 0)?;
        events.retain(|e| !e.correction);
        if events.is_empty() {
            return Ok(());
        }
        let devices = woowtime_devices(q, events);
        *phase = "ORACLE_IDS";
        metrics::stage("oracle_ids");
        if self.oracle.as_ref().is_none_or(|conn| !conn.healthy()) {
            self.oracle = Some(T::connect(self.cfg)?);
        }
        let conn = self.oracle.as_ref().unwrap();
        self.status.lock().unwrap().oracle = Some(true);
        let mut keys: Vec<_> = events.iter().map(|e| e.punch.id.clone()).collect();
        keys.sort_unstable();
        keys.dedup();
        let bad = conn.invalid(plan, &keys)?;
        let bad_names = woowtime_names(q, bad.keys().map(String::as_str));
        // Known non-employee cards (HRIS_IGNORE_IDS) are closed instead of held for review;
        // once HR registers the ID it is no longer INVALID_OWNER and imports normally.
        let ignore: HashSet<String> = ignore_ids(self.cfg).into_iter().collect();
        let skip = |e: &&Event| {
            bad.get(&e.punch.id) == Some(&db::INVALID_OWNER) && ignore.contains(&e.punch.id)
        };
        let ignored: Vec<_> = events.iter().filter(skip).map(|e| e.id).collect();
        if !ignored.is_empty() {
            q.finish(token, &ignored, "DONE", "IGNORED", 0)?;
            self.status.lock().unwrap().feed(
                Utc::now(),
                "IGNORED",
                events
                    .iter()
                    .filter(skip)
                    .map(|e| tap(&devices, e.id, &e.punch.id)),
                &bad_names,
            );
        }
        for code in [db::INVALID_OWNER, db::DUPLICATE_OWNER] {
            let held = |e: &&Event| bad.get(&e.punch.id) == Some(&code) && !skip(e);
            let failed: Vec<_> = events.iter().filter(held).map(|e| e.id).collect();
            if failed.is_empty() {
                continue;
            }
            q.finish(token, &failed, "FAILED", code, 0)?;
            self.status.lock().unwrap().feed(
                Utc::now(),
                code,
                events
                    .iter()
                    .filter(held)
                    .map(|e| tap(&devices, e.id, &e.punch.id)),
                &bad_names,
            );
        }
        events.retain(|e| !bad.contains_key(&e.punch.id));
        keys.retain(|id| !bad.contains_key(id));
        if events.is_empty() {
            return Ok(());
        }
        let batch = ids(events);
        *phase = "SQLITE";
        let route = state::route(self.cfg, plan)?;
        let already = self.store.queue_resume(&q.stream, &route, &batch)?;
        let raw: Vec<_> = events
            .iter()
            .filter(|e| !already.contains(&e.id))
            .map(|e| e.punch.clone())
            .collect();
        *phase = "MYSQL_CHECK";
        metrics::stage("destination");
        db::check_mysql(self.cfg, Mode::Daily)?;
        self.status.lock().unwrap().mysql = Some(true);
        *phase = "ORACLE_INSERT";
        // Claim ownership is checked once, before COMMIT; a lost claim here only rolls back.
        lease.check()?;
        if !raw.is_empty() {
            metrics::stage("oracle_insert");
            conn.insert(plan, &raw)?;
        }
        *phase = "ORACLE_REPORT";
        metrics::stage("oracle_report");
        let summary = conn.report(plan, &keys)?;
        let reported = summary
            .iter()
            .map(|r| r.absenid.as_str())
            .collect::<HashSet<_>>();
        *phase = "ORACLE_COMMIT";
        metrics::stage("oracle_commit");
        lease.check()?;
        q.owns(token, &batch)?;
        conn.commit_office()?;
        *phase = "SQLITE";
        self.store.queue_checkpoint(&q.stream, &batch, false)?;
        *phase = "MYSQL_PUBLISH";
        metrics::stage("mysql");
        let changed = if summary.is_empty() {
            HashSet::new()
        } else {
            db::publish_changes(self.cfg, plan, &summary, async || {
                lease.check()?;
                q.owns_async(token, &batch).await
            })?
        };
        let committed = Utc::now();
        let samples: Vec<_> = events.iter().map(|e| (e.id, e.created, e.ready)).collect();
        let mut written = Vec::new();
        let mut seen = HashSet::new();
        let mut duplicates = Vec::new();
        let mut unchanged = Vec::new();
        let mut excluded = Vec::new();
        for e in events.iter() {
            let key = format!("{}-{}", e.punch.id, plan.site);
            if !seen.insert((key.clone(), e.punch.at.and_utc().timestamp())) {
                duplicates.push(e.id);
            } else if changed.contains(&key) {
                written.push(e.id)
            } else if reported.contains(key.as_str()) {
                unchanged.push(e.id)
            } else {
                excluded.push(e.id)
            }
        }
        *phase = "ACK";
        lease.check()?;
        let owner: HashMap<i64, String> =
            events.iter().map(|e| (e.id, e.punch.id.clone())).collect();
        q.finish_all(
            token,
            &[
                (&written[..], "PUBLISHED"),
                (&unchanged[..], "UNCHANGED"),
                (&duplicates[..], "DUPLICATE"),
                (&excluded[..], "EXCLUDED"),
            ],
            "DONE",
            0,
        )?;
        let acked = ids(events);
        let suffix = format!("-{}", plan.site);
        let mut names: HashMap<String, String> = summary
            .iter()
            .filter_map(|r| Some((r.absenid.strip_suffix(&suffix)?.to_owned(), r.nama.clone())))
            .collect();
        let missing: HashSet<&str> = owner
            .values()
            .map(String::as_str)
            .filter(|id| !names.contains_key(*id))
            .collect();
        names.extend(woowtime_names(q, missing));
        events.clear();
        self.store.queue_checkpoint(&q.stream, &acked, true)?;
        let mut status = self.status.lock().unwrap();
        status.warning = None;
        status.mysql = Some(true);
        for (list, outcome) in [
            (&written, "PUBLISHED"),
            (&unchanged, "UNCHANGED"),
            (&duplicates, "DUPLICATE"),
            (&excluded, "EXCLUDED"),
        ] {
            status.feed(
                committed,
                outcome,
                list.iter()
                    .filter_map(|id| owner.get(id).map(|p| tap(&devices, *id, p))),
                &names,
            );
        }
        if !written.is_empty() {
            status.commit = Some(committed);
            // Measured from when the event became claimable, so requeued or late
            // events don't report the hours since the tap itself.
            for (id, created, ready) in samples {
                if written.contains(&id) {
                    status.processing_ms = Some((committed - created).num_milliseconds());
                    status.record((committed - ready).num_milliseconds());
                }
            }
        }
        Ok(())
    }
}
/// Display names for the status panel; best effort, never fails the batch.
fn tap<'a>(
    devices: &'a HashMap<i64, (String, String)>,
    id: i64,
    punch: &'a str,
) -> (&'a str, &'a str, &'a str) {
    let (m, f) = devices
        .get(&id)
        .map_or(("", ""), |(m, f)| (m.as_str(), f.as_str()));
    (punch, m, f)
}
/// Event ID -> (machine, floor), best-effort like the names.
fn woowtime_devices(q: &Queue, events: &[Event]) -> HashMap<i64, (String, String)> {
    let taps: Vec<(&str, chrono::NaiveDateTime)> = events
        .iter()
        .map(|e| (e.punch.id.as_str(), e.punch.at))
        .collect();
    if taps.is_empty() {
        return HashMap::new();
    }
    let found = db::timed(async { Ok(q.devices(&taps).await) }).unwrap_or_default();
    events
        .iter()
        .filter_map(|e| {
            let v = found.get(&(e.punch.id.clone(), e.punch.at))?;
            Some((e.id, v.clone()))
        })
        .collect()
}
fn woowtime_names<'a>(
    q: &Queue,
    ids: impl IntoIterator<Item = &'a str>,
) -> HashMap<String, String> {
    let ids: Vec<&str> = ids.into_iter().collect();
    if ids.is_empty() {
        return HashMap::new();
    }
    db::timed(async { Ok(q.names(&ids).await) }).unwrap_or_default()
}
