use super::*;
use crate::{
    metrics,
    state::{self, Store, Writer},
};
use queue::{Event, Lease, Queue};
use std::collections::{HashMap, HashSet};

// The Oracle transaction boundary is explicit so recovery tests can interrupt
// the delivery between Oracle COMMIT and the independent MySQL transaction.
pub(super) trait Office: Sized {
    fn connect(cfg: &Config) -> Result<Self>;
    fn healthy(&self) -> bool;
    fn invalid(&self, plan: &Plan, keys: &[String]) -> Result<HashSet<String>>;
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
    fn invalid(&self, plan: &Plan, keys: &[String]) -> Result<HashSet<String>> {
        let mut bad = HashSet::new();
        invalid_ids(self, plan, keys, &mut bad)?;
        Ok(bad)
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

// A failed ownership check is isolated to the specific IDs. A driver failure
// must be retried as a whole, never misclassified as an invalid employee.
fn invalid_ids(
    conn: &db::Oracle,
    plan: &Plan,
    keys: &[String],
    bad: &mut HashSet<String>,
) -> Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    match db::verify_ids(conn, plan, keys) {
        Ok(_) => Ok(()),
        Err(e) if e.is::<oracle::Error>() => Err(e),
        Err(_) if keys.len() == 1 => {
            bad.insert(keys[0].clone());
            Ok(())
        }
        Err(_) => {
            let (left, right) = keys.split_at(keys.len() / 2);
            invalid_ids(conn, plan, left, bad)?;
            invalid_ids(conn, plan, right, bad)
        }
    }
}
impl<T: Office> Worker<'_, T> {
    pub fn drain_one(&mut self) -> Result<bool> {
        let _writer = Writer::acquire()?;
        ensure!(
            self.store.pending(&Plan::today(Mode::Daily, ""))?.is_none(),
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
            let plan = Plan::month(Mode::Daily, "", day);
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
        if !bad.is_empty() {
            let invalid: Vec<_> = events
                .iter()
                .filter(|e| bad.contains(&e.punch.id))
                .map(|e| e.id)
                .collect();
            q.finish(token, &invalid, "FAILED", "INVALID_OWNER", 0)?;
            self.status.lock().unwrap().feed(
                Utc::now(),
                "INVALID_OWNER",
                events
                    .iter()
                    .filter(|e| bad.contains(&e.punch.id))
                    .map(|e| e.punch.id.as_str()),
            );
            events.retain(|e| !bad.contains(&e.punch.id));
            keys.retain(|id| !bad.contains(id));
        }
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
        lease.check()?;
        q.owns(token, &batch)?;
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
            let key = format!("{}-KANPUS", e.punch.id);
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
        for (list, outcome) in [
            (&written, "PUBLISHED"),
            (&unchanged, "UNCHANGED"),
            (&duplicates, "DUPLICATE"),
            (&excluded, "EXCLUDED"),
        ] {
            q.finish(token, list, "DONE", outcome, 0)?;
            events.retain(|e| !list.contains(&e.id));
            self.store.queue_checkpoint(&q.stream, list, true)?;
        }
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
                    .filter_map(|id| owner.get(id).map(String::as_str)),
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
