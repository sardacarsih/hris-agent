//! Kanpus sync as a native Windows service (`hristrigger.exe --service`).
use crate::{
    config::Config,
    engine::Job,
    model::{Mode, Plan},
    realtime::{Monitor, Snapshot},
    state,
};
use anyhow::{Result, ensure};
use chrono::Utc;
use std::{ffi::OsString, sync::mpsc, time::Duration};
use windows_service::{
    define_windows_service,
    service::{
        ServiceAccess, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState,
        ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

pub const NAME: &str = "HRISAgent";

define_windows_service!(ffi_main, service_main);

pub fn run() -> windows_service::Result<()> {
    service_dispatcher::start(NAME, ffi_main)
}

fn note(cfg: Option<&Config>, text: &str, failed: bool) {
    let dir = cfg.map_or_else(|| crate::config::beside("state"), Config::state_dir);
    let _ = state::log(
        &dir,
        &Plan::today(
            Mode::Daily,
            &cfg.and_then(|c| c.office_site().ok())
                .unwrap_or_else(|| "KANPUS".into()),
        ),
        Job::Poll,
        &format!("service: {text}"),
        0,
        u64::from(failed),
    );
}

fn service_main(_: Vec<OsString>) {
    let (tx, rx) = mpsc::channel();
    let Ok(handle) = service_control_handler::register(NAME, move |c| match c {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        return;
    };
    let report = |state, checkpoint, exit: u32| {
        let _ = handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            },
            exit_code: if exit == 0 {
                ServiceExitCode::Win32(0)
            } else {
                ServiceExitCode::ServiceSpecific(exit)
            },
            checkpoint,
            wait_hint: Duration::from_secs(if state == ServiceState::Running {
                0
            } else {
                60
            }),
            process_id: None,
        });
    };
    report(ServiceState::StartPending, 1, 0);
    let result = supervise(&rx, &report);
    if let Err(e) = &result {
        note(
            Config::load().ok().as_ref(),
            &format!("berhenti karena {e:#}"),
            true,
        );
    }
    // A non-zero exit lets the SCM failure actions restart the service.
    report(ServiceState::Stopped, 0, u32::from(result.is_err()));
}

fn supervise(stop: &mpsc::Receiver<()>, report: &dyn Fn(ServiceState, u32, u32)) -> Result<()> {
    let cfg = Config::load()?;
    ensure!(cfg.live(), "Service butuh HRIS_LIVE=YES");
    ensure!(
        cfg.kanpus_only(),
        "Service hanya untuk Kanpus; kosongkan konfigurasi Kebun/Client/Inbox"
    );
    let dir = cfg.state_dir();
    let since = Utc::now();
    // Index 0 is always the daily monitor; the monthly one is optional.
    let mut monitors = vec![Monitor::start(cfg.clone(), Mode::Daily)?];
    if cfg.monthly_configured() {
        monitors.push(Monitor::start(cfg.clone(), Mode::Monthly)?);
    }
    let snapshot = |m: &[Monitor]| {
        let daily = m[0].panel.lock().unwrap();
        let monthly = m.get(1).map(|x| x.panel.lock().unwrap());
        let _ = Snapshot::capture(&daily, monthly.as_deref(), since).write(&dir);
    };
    report(ServiceState::Running, 0, 0);
    note(
        Some(&cfg),
        if monitors.len() == 2 {
            "berjalan, harian dan bulanan"
        } else {
            "berjalan, harian saja (koneksi bulanan kosong)"
        },
        false,
    );
    let mut crashed = false;
    loop {
        snapshot(&monitors);
        if monitors.iter().any(Monitor::finished) {
            crashed = true;
            break;
        }
        match stop.recv_timeout(Duration::from_secs(1)) {
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            _ => break,
        }
    }
    for m in &mut monitors {
        m.stop();
    }
    let mut checkpoint = 1;
    while !monitors.iter().all(Monitor::finished) {
        report(ServiceState::StopPending, checkpoint, 0);
        checkpoint += 1;
        snapshot(&monitors);
        std::thread::sleep(Duration::from_millis(500));
    }
    snapshot(&monitors);
    let results: Vec<_> = monitors.into_iter().map(Monitor::result).collect();
    for r in results {
        r?;
    }
    ensure!(!crashed, "Worker Kanpus berhenti tanpa diminta");
    note(Some(&cfg), "dihentikan", false);
    Ok(())
}

/// SCM state of the service for the UI; `None` when it is not installed.
pub fn state() -> Option<ServiceState> {
    let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).ok()?;
    let svc = scm.open_service(NAME, ServiceAccess::QUERY_STATUS).ok()?;
    Some(svc.query_status().ok()?.current_state)
}

/// Starts or stops the service; needs an elevated UI.
pub fn control(start: bool) -> Result<()> {
    let scm = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let svc = scm.open_service(
        NAME,
        if start {
            ServiceAccess::START
        } else {
            ServiceAccess::STOP
        },
    )?;
    if start {
        svc.start::<&str>(&[])?;
    } else {
        svc.stop()?;
    }
    Ok(())
}
