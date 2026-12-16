use crate::model::{Mode, Plan};
use chrono::NaiveDate;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

struct Timer {
    plan: Plan,
    next: Instant,
    auto: bool,
}
#[derive(Default)]
pub struct Scheduler(HashMap<Mode, Timer>);
impl Scheduler {
    pub fn start(&mut self, plan: Plan, auto: bool) {
        let mode = plan.mode;
        self.0.insert(
            mode,
            Timer {
                plan,
                next: Instant::now(),
                auto: auto || mode.office() || mode == Mode::Client,
            },
        );
    }
    pub fn stop(&mut self, mode: Mode) {
        self.0.remove(&mode);
    }
    pub fn clear(&mut self) {
        self.0.clear()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn remaining(&self, mode: Mode) -> Option<u64> {
        self.0
            .get(&mode)
            .map(|t| t.next.saturating_duration_since(Instant::now()).as_secs())
    }
    pub fn completed(&mut self, mode: Mode) {
        if let Some(t) = self.0.get_mut(&mode) {
            t.next = Instant::now() + Duration::from_secs(mode.interval())
        }
    }
    pub fn due(&self, day: NaiveDate) -> Option<Plan> {
        let t = self
            .0
            .values()
            .min_by_key(|t| t.next)
            .filter(|t| t.next <= Instant::now())?;
        Some(if t.auto {
            Plan::month(t.plan.mode, &t.plan.site, day)
        } else {
            t.plan.clone()
        })
    }
}
#[derive(Clone)]
pub struct Period {
    pub auto: bool,
    pub start: String,
    pub end: String,
}
impl Default for Period {
    fn default() -> Self {
        let (start, end) = Plan::today(Mode::Inbox, "").dates();
        Self {
            auto: true,
            start,
            end,
        }
    }
}
impl Period {
    pub fn plan(&self, mode: Mode, site: &str) -> anyhow::Result<Plan> {
        let mut p = Plan::today(mode, site);
        if !self.auto && matches!(mode, Mode::Estate | Mode::Inbox) {
            p.start = NaiveDate::parse_from_str(&self.start, "%d-%m-%Y")?;
            p.end = NaiveDate::parse_from_str(&self.end, "%d-%m-%Y")?;
        }
        p.validate()?;
        Ok(p)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollover_and_fixed_period() {
        let old = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let day = old.succ_opt().unwrap();
        for mode in Mode::ALL {
            let mut s = Scheduler::default();
            s.start(Plan::month(mode, "KSKINTI", old), true);
            assert_eq!(s.due(day).unwrap(), Plan::month(mode, "KSKINTI", day));
            s.completed(mode);
            assert!(s.due(day).is_none());
        }
        let mut s = Scheduler::default();
        let p = Plan::month(Mode::Inbox, "", old);
        s.start(p.clone(), false);
        assert_eq!(s.due(day), Some(p));
    }
}
