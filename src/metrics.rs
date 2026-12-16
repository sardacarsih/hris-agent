//! One synchronous worker per job. SQLx futures are polled by block_on on that worker.
use std::{cell::RefCell, time::Instant};
#[derive(Default)]
struct Trace {
    started: Option<Instant>,
    samples: Vec<Sample>,
}
#[derive(Default, serde::Serialize)]
struct Sample {
    stage: &'static str,
    us: u128,
    sql: u64,
    read: u64,
    written: u64,
    skipped: u64,
}
thread_local! { static TRACE:RefCell<Trace> = RefCell::default(); }

pub fn reset() {
    TRACE.with_borrow_mut(|t| *t = Trace::default());
    stage("source");
}
pub fn stage(name: &'static str) {
    TRACE.with_borrow_mut(|t| {
        if let Some(start) = t.started.take() {
            t.samples.last_mut().unwrap().us = start.elapsed().as_micros();
        }
        if !name.is_empty() {
            t.started = Some(Instant::now());
            t.samples.push(Sample {
                stage: name,
                ..Default::default()
            });
        }
    });
}
pub fn record(sql: u64, read: usize, written: u64, skipped: usize) {
    TRACE.with_borrow_mut(|t| {
        if let Some(s) = t.samples.last_mut() {
            s.sql += sql;
            s.read += read as u64;
            s.written += written;
            s.skipped += skipped as u64;
        }
    });
}
pub fn finish() -> String {
    stage("");
    TRACE.with_borrow(|t| serde_json::to_string(&t.samples).unwrap_or_default())
}
