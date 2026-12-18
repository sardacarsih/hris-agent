use crate::{
    config::Config,
    engine::{self, Job, Output},
    model::*,
    realtime::{Monitor, Snapshot, next_monthly, wib},
    scheduler::{Period, Scheduler},
    service,
    state::{Status, Store},
};
use chrono::{DateTime, Local, Utc};
use eframe::egui::{self, *};
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Seek, SeekFrom},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};
use windows_service::service::ServiceState;

const INK: Color32 = Color32::from_rgb(20, 42, 60);
const NAV: Color32 = Color32::from_rgb(18, 40, 57);
const GRAY: Color32 = Color32::from_rgb(86, 108, 127);
const TEAL: Color32 = Color32::from_rgb(0, 112, 100);
const BG: Color32 = Color32::from_rgb(241, 246, 249);
const RULE: Color32 = Color32::from_rgb(213, 224, 230);
const RED: Color32 = Color32::from_rgb(169, 53, 37);
const WHITE: Color32 = Color32::WHITE;
const AMBER: Color32 = Color32::from_rgb(176, 112, 0);
/// The service writes status every second; older than this means it is not responding.
const STALE_SECS: i64 = 5;

/// Service status read once per second for the Kanpus-only screen.
#[derive(Default)]
struct Sync {
    state: Option<ServiceState>,
    snap: Option<Snapshot>,
    log: Vec<String>,
    checked: Option<Instant>,
}
/// Headline for the service: colour and sentence.
fn service_line(
    state: Option<ServiceState>,
    snap: Option<&Snapshot>,
    now: DateTime<Utc>,
) -> (Color32, String) {
    let fresh = snap.filter(|s| (now - s.updated).num_seconds() <= STALE_SECS);
    match state {
        None => (GRAY, "Service belum dipasang".into()),
        Some(ServiceState::Running) => match fresh {
            Some(s) if s.warning.is_some() => (
                AMBER,
                format!(
                    "Berjalan dengan gangguan · {}",
                    s.warning.as_deref().unwrap_or_default()
                ),
            ),
            Some(s) => (
                TEAL,
                format!(
                    "Berjalan sejak {}",
                    s.since.with_timezone(&wib()).format("%d-%m %H:%M")
                ),
            ),
            None => (RED, "Service berjalan tetapi tidak merespons".into()),
        },
        Some(ServiceState::StartPending) => (AMBER, "Service sedang dimulai".into()),
        Some(ServiceState::StopPending) => {
            (AMBER, "Service sedang berhenti, menyelesaikan batch".into())
        }
        Some(_) => (RED, "Service berhenti".into()),
    }
}
/// Last service and error lines of sync.log, without the per-batch metrics.
fn log_tail(path: &std::path::Path) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(path) else {
        return vec![];
    };
    let len = f.metadata().map_or(0, |m| m.len());
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(32 * 1024)));
    let mut text = String::new();
    let _ = f.read_to_string(&mut text);
    text.lines()
        .filter(|l| !l.contains("metrics="))
        .rev()
        .take(6)
        .map(condense)
        .collect()
}
/// `2026-12-16T21:10:17…+07:00 Daily KANPUS … Poll service: berjalan berhasil=0 …` to `21:10:17  service: berjalan`.
fn condense(line: &str) -> String {
    let time = line.get(11..19).unwrap_or_default();
    let text = line.split_once(" Poll ").map_or(line, |(_, t)| t);
    let text = text.split(" berhasil=").next().unwrap_or(text);
    format!("{time}  {}", text.chars().take(140).collect::<String>())
}
fn outcome(o: &str) -> (&'static str, Color32) {
    match o {
        "PUBLISHED" => ("Terkirim", TEAL),
        "UNCHANGED" => ("Tidak berubah", GRAY),
        "DUPLICATE" => ("Duplikat", GRAY),
        "EXCLUDED" => ("Di luar rekap", GRAY),
        "IGNORED" => ("Dikecualikan", GRAY),
        "INVALID_OWNER" => ("Bukan karyawan", RED),
        "DUPLICATE_OWNER" => ("ID ganda di HRD", RED),
        _ => ("Lainnya", GRAY),
    }
}
/// ID, Woowtime name, reason, count and last punch, shared by the review panels.
fn failure_grid(
    ui: &mut egui::Ui,
    id: &str,
    list: &[crate::realtime::Failure],
    count: &str,
    tone: Color32,
) {
    Grid::new(id)
        .striped(true)
        .num_columns(5)
        .min_col_width(90.)
        .show(ui, |ui| {
            for h in [
                "ID absen",
                "Nama di Woowtime",
                "Alasan",
                count,
                "Tap terakhir",
            ] {
                ui.label(label(h, 12., TEAL).strong());
            }
            ui.end_row();
            for f in list {
                ui.label(&f.id);
                ui.label(if f.name.is_empty() { "—" } else { &f.name });
                ui.colored_label(tone, reason(&f.reason));
                ui.label(f.events.to_string());
                ui.label(f.last.format("%d-%m %H:%M").to_string());
                ui.end_row();
            }
        });
}
fn reason(code: &str) -> &'static str {
    match code {
        "INVALID_OWNER" => "Bukan karyawan HRD",
        "DUPLICATE_OWNER" => "ID ganda di HRD",
        "CORRECTION_REVIEW" => "Koreksi/hapus tap",
        "INVALID_ROW" => "Data tap tidak valid",
        _ => "Lainnya",
    }
}
/// 180 ms, 1,2 dtk, 3 mnt 5 dtk, 2 jam 4 mnt.
fn duration(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match ms.max(0) {
        ms if ms < 1000 => format!("{ms} ms"),
        ms if ms < 60_000 => format!("{},{} dtk", ms / 1000, ms % 1000 / 100),
        _ if s < 3600 => format!("{} mnt {} dtk", s / 60, s % 60),
        _ => format!("{} jam {} mnt", s / 3600, s % 3600 / 60),
    }
}
fn wib_time(t: DateTime<Utc>) -> String {
    t.with_timezone(&wib()).format("%H:%M:%S").to_string()
}
enum Message {
    Progress(String),
    End(Result<Output, String>),
}
struct Task {
    plan: Plan,
    job: Job,
    rx: Receiver<Message>,
    stage: String,
}
#[derive(Default)]
struct View {
    rows: Vec<Vec<String>>,
    report: bool,
    title: String,
}
pub struct App {
    mode: Mode,
    site: String,
    estate: Period,
    inbox: Period,
    task: Option<Task>,
    timers: Scheduler,
    office: HashMap<Mode, Monitor>,
    status: Status,
    views: HashMap<Mode, View>,
    log: VecDeque<(String, bool)>,
    search: String,
    confirm: Option<(Plan, Job, bool)>,
    snapshot: Option<Config>,
    live: bool,
    simple: bool,
    sync: Sync,
}
fn panel() -> Frame {
    Frame::new()
        .fill(WHITE)
        .stroke(Stroke::new(1.0_f32, RULE))
        .corner_radius(9)
        .inner_margin(16)
}
fn label(t: impl Into<String>, size: f32, c: Color32) -> RichText {
    RichText::new(t).size(size).color(c)
}
fn button(ui: &mut Ui, text: &str, primary: bool) -> bool {
    ui.add(
        Button::new(label(text, 14., if primary { WHITE } else { INK }).strong())
            .min_size(vec2(0., 34.))
            .fill(if primary { TEAL } else { WHITE })
            .corner_radius(6)
            .stroke(Stroke::new(1.0_f32, if primary { TEAL } else { RULE })),
    )
    .clicked()
}
impl App {
    pub fn new(ctx: &Context) -> Self {
        let mut style = Style {
            visuals: Visuals::light(),
            ..Default::default()
        };
        style.visuals.override_text_color = Some(INK);
        style.visuals.selection.bg_fill = TEAL;
        style.visuals.widgets.inactive.weak_bg_fill = WHITE;
        style.spacing.button_padding = vec2(12., 6.);
        style.spacing.item_spacing = vec2(8., 7.);
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(14.));
        ctx.set_style(style);
        let cfg = Config::load();
        let mut app = Self {
            mode: Mode::Daily,
            site: SITES[0].into(),
            estate: Period::default(),
            inbox: Period::default(),
            task: None,
            timers: Scheduler::default(),
            office: HashMap::new(),
            status: Status::default(),
            views: HashMap::new(),
            log: VecDeque::new(),
            search: String::new(),
            confirm: None,
            snapshot: cfg.as_ref().ok().cloned(),
            live: cfg.as_ref().is_ok_and(Config::live),
            simple: cfg.as_ref().is_ok_and(Config::kanpus_only),
            sync: Sync::default(),
        };
        if let Err(e) = cfg {
            app.note(e.to_string(), true)
        } else if app.simple {
            app.note("Status dibaca dari service HRISAgent.".into(), false)
        } else {
            app.note("Siap. Pemantauan belum dimulai.".into(), false)
        }
        app.refresh();
        app
    }
    fn refresh(&mut self) {
        if let Some(cfg) = &self.snapshot {
            match Store::status(cfg) {
                Ok(status) => {
                    for p in &status.pending {
                        if p.mode != Mode::Estate || self.site == p.site {
                            self.timers.stop(p.mode);
                        }
                        if !self.status.pending.contains(p) {
                            self.note(format!("{} / {} · Kiriman tertunda. Periksa tujuan sebelum memulihkan.",p.mode.label(),p.site),true)
                        }
                    }
                    self.status = status
                }
                Err(e) => self.note(format!("Tidak dapat membaca status: {e}"), true),
            }
        }
    }
    fn note(&mut self, s: String, error: bool) {
        self.log
            .push_front((format!("{}    {s}", Local::now().format("%H:%M:%S")), error));
        self.log.truncate(100)
    }
    fn period(&self) -> &Period {
        if self.mode == Mode::Inbox {
            &self.inbox
        } else {
            &self.estate
        }
    }
    fn plan(&self) -> anyhow::Result<Plan> {
        self.period().plan(self.mode, &self.site)
    }
    fn request(&mut self, job: Job, watch: bool) {
        match self.plan() {
            Err(_) => self.note(
                "Gunakan DD-MM-YYYY dalam satu bulan yang sama.".into(),
                true,
            ),
            Ok(plan) if job.writes() => {
                self.confirm = Some((plan, job, watch));
            }
            Ok(plan) => self.launch(plan, job),
        }
    }
    fn launch(&mut self, plan: Plan, job: Job) {
        let (tx, rx) = channel();
        let p = plan.clone();

        let expected = self.snapshot.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(|| {
                let cfg = Config::load()?;
                if job.writes() {
                    anyhow::ensure!(
                        expected.as_ref() == Some(&cfg),
                        "Konfigurasi berubah. Buka ulang aplikasi."
                    );
                }
                engine::execute(cfg, &p, job, &|s| {
                    let _ = tx.send(Message::Progress(s));
                })
            })
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Proses gagal")))
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Message::End(result));
        });
        self.task = Some(Task {
            plan,
            job,
            rx,
            stage: "Menyiapkan proses".into(),
        })
    }
    fn watching(&self, mode: Mode) -> bool {
        self.office.contains_key(&mode) || self.timers.remaining(mode).is_some()
    }
    fn schedule_label(&self, mode: Mode) -> String {
        if mode.office()
            && let Some(cfg) = &self.snapshot
        {
            return match cfg.settings() {
                Ok(opt) if mode == Mode::Monthly => format!(
                    "{} WIB · bulan lalu tgl 1 {} WIB",
                    opt.monthly.format("%H:%M"),
                    opt.previous.format("%H:%M")
                ),
                Ok(opt) if opt.trigger => "Trigger PostgreSQL · LISTEN".into(),
                Ok(opt) => format!("Polling · {} ms", opt.poll),
                Err(e) => e.to_string(),
            };
        }
        format!("Interval {} dtk", mode.interval())
    }
    fn start_office(&mut self, mode: Mode) {
        if let Some(cfg) = self.snapshot.clone() {
            match Monitor::start(cfg, mode) {
                Ok(m) => {
                    self.office.insert(mode, m);
                    self.note(
                        format!("Memulai {} · {}", mode.label(), self.schedule_label(mode)),
                        false,
                    );
                }
                Err(e) => self.note(e.to_string(), true),
            }
        }
    }
    fn tick(&mut self, ctx: &Context) {
        if !self.office.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(500));
            for mode in [Mode::Daily, Mode::Monthly] {
                if self.office.get(&mode).is_some_and(Monitor::finished) {
                    let result = self.office.remove(&mode).unwrap().result();
                    match result {
                        Ok(()) => self.note(format!("{} dihentikan", mode.label()), false),
                        Err(e) => self.note(format!("{} · {}", mode.label(), e), true),
                    }
                    self.refresh();
                }
            }
        }
        if let Some(t) = &mut self.task {
            ctx.request_repaint_after(Duration::from_millis(120));
            while let Ok(event) = t.rx.try_recv() {
                match event {
                    Message::Progress(s) => t.stage = s,
                    Message::End(result) => {
                        let t = self.task.take().unwrap();
                        let mode = t.plan.mode;
                        self.timers.completed(mode);
                        if t.job.writes()
                            && (t.job != Job::Poll
                                || !result.as_ref().is_ok_and(|o| o.rows.is_empty()))
                        {
                            self.refresh();
                        }
                        match result {
                            Err(s) => self.note(format!("{}  /  {s}", mode.label()), true),
                            Ok(out) => {
                                if t.job != Job::Poll || !out.rows.is_empty() {
                                    self.note(
                                        format!("{}  /  {}", mode.label(), out.message),
                                        false,
                                    )
                                }
                                if !out.rows.is_empty()
                                    || matches!(
                                        t.job,
                                        Job::Preview
                                            | Job::Report
                                            | Job::ViewLog
                                            | Job::Start
                                            | Job::Publish
                                    )
                                {
                                    let title = if t.job == Job::Demo {
                                        "Contoh lokal".into()
                                    } else {
                                        format!(
                                            "{}  /  {}  /  {}",
                                            if out.report { "Rekap" } else { "Sumber" },
                                            t.plan.site,
                                            Local::now().format("%H:%M:%S")
                                        )
                                    };
                                    self.views.insert(
                                        mode,
                                        View {
                                            rows: out.rows,
                                            report: out.report,
                                            title,
                                        },
                                    );
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }
        if self.timers.len() > 0 {
            ctx.request_repaint_after(Duration::from_secs(1));
            if self.task.is_none()
                && self.confirm.is_none()
                && let Some(p) = self.timers.due(Local::now().date_naive())
            {
                self.launch(p, Job::Poll)
            }
        }
    }
    fn sidebar(&mut self, ctx: &Context) {
        SidePanel::left("modes")
            .exact_width(211.)
            .resizable(false)
            .frame(Frame::new().fill(NAV).inner_margin(16))
            .show(ctx, |ui| {
                ui.add_space(9.);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(31., 31.), Sense::hover());
                    ui.painter().rect_filled(r, 8, TEAL);
                    for (i, h) in [9., 17., 12.].into_iter().enumerate() {
                        ui.painter().rect_filled(
                            Rect::from_center_size(
                                r.center() + vec2((i as f32 - 1.) * 6., 0.),
                                vec2(3., h),
                            ),
                            2,
                            WHITE,
                        );
                    }
                    ui.label(label("HRIS Trigger", 21., WHITE).strong());
                });
                ui.add_space(26.);
                for mode in Mode::ALL {
                    if mode == Mode::Daily || mode == Mode::Estate {
                        ui.add_space(10.);
                        ui.label(
                            label(
                                if mode.office() {
                                    "KANTOR PUSAT"
                                } else {
                                    "OPERASIONAL KEBUN"
                                },
                                11.,
                                Color32::from_rgb(144, 180, 197),
                            )
                            .strong(),
                        );
                        ui.add_space(2.);
                    }
                    let active = self.mode == mode;
                    let (r, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 39.), Sense::click());
                    if active || response.hovered() {
                        ui.painter().rect_filled(
                            r,
                            7,
                            if active {
                                TEAL
                            } else {
                                Color32::from_rgb(33, 64, 84)
                            },
                        );
                    }
                    ui.painter().text(
                        r.left_center() + vec2(12., 0.),
                        Align2::LEFT_CENTER,
                        mode.label(),
                        FontId::proportional(15.),
                        WHITE,
                    );
                    if self.watching(mode) {
                        ui.painter().circle_filled(
                            r.right_center() - vec2(14., 0.),
                            4.,
                            Color32::LIGHT_GREEN,
                        );
                    }
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        self.mode = mode;
                        self.search.clear();
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(label(
                        concat!("HRIS Trigger   /   ", env!("CARGO_PKG_VERSION")),
                        12.,
                        Color32::LIGHT_GRAY,
                    ));
                    ui.add_space(6.);
                    ui.label(label(
                        format!("{} pemantauan aktif", self.timers.len() + self.office.len()),
                        14.,
                        WHITE,
                    ));
                });
            });
    }
    fn controls(&mut self, ui: &mut Ui) {
        let mode = self.mode;
        let watching = self.watching(mode);
        let idle = self.task.is_none() && self.confirm.is_none();
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if mode == Mode::Estate {
                    ui.add_enabled_ui(!watching, |ui| {
                        ComboBox::from_id_salt("site")
                            .width(143.)
                            .selected_text(&self.site)
                            .show_ui(ui, |ui| {
                                for site in SITES {
                                    ui.selectable_value(&mut self.site, site.to_string(), site);
                                }
                            });
                    });
                } else {
                    ui.label(
                        label(if mode.office() { "KANPUS" } else { "KSKPKS" }, 14., TEAL).strong(),
                    );
                }
                if matches!(mode, Mode::Estate | Mode::Inbox) {
                    ui.add_enabled_ui(!watching, |ui| {
                        let period = if mode == Mode::Inbox {
                            &mut self.inbox
                        } else {
                            &mut self.estate
                        };
                        ui.checkbox(&mut period.auto, "Bulan ini");
                        if period.auto {
                            (period.start, period.end) = Plan::today(mode, &self.site).dates();
                        }
                        ui.add_enabled_ui(!period.auto, |ui| {
                            ui.add(TextEdit::singleline(&mut period.start).desired_width(92.));
                            ui.label("–");
                            ui.add(TextEdit::singleline(&mut period.end).desired_width(92.));
                        });
                    });
                } else {
                    let (a, b) = Plan::today(mode, &self.site).dates();
                    ui.label(label(
                        match mode {
                            Mode::Daily => a,
                            Mode::Monthly => format!("{a}  –  {b}"),
                            _ => "Hari ini dan kemarin".to_owned(),
                        },
                        14.,
                        GRAY,
                    ));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let s = if let Some(remaining) = self.timers.remaining(mode) {
                        format!("Cek dalam {} dtk", remaining)
                    } else {
                        self.schedule_label(mode)
                    };
                    ui.label(label(s, 13., GRAY));
                });
            });
            ui.add_space(4.);
            ui.separator();
            ui.add_space(4.);
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(idle, |ui| {
                    if button(ui, "Pratinjau", !self.live) {
                        self.request(Job::Preview, false)
                    }
                    if button(ui, "Tes sumber", false) {
                        self.request(Job::Test, false)
                    }
                    if mode != Mode::Client && button(ui, "Rekap", false) {
                        self.request(Job::Report, false)
                    }
                });
                ui.add_enabled_ui(idle && self.live && !watching, |ui| {
                    if button(ui, "Sinkron sekali", false) {
                        self.request(Job::Start, false)
                    }
                });
                if watching {
                    if button(ui, "Hentikan", true) {
                        self.timers.stop(mode);
                        if let Some(m)=self.office.get_mut(&mode){m.stop();}
                        self.note(
                            "Pemantauan dihentikan. Proses yang sedang berjalan akan diselesaikan."
                                .into(),
                            false,
                        );
                    }
                } else {
                    ui.add_enabled_ui(idle && self.live, |ui| {
                        if button(ui, "Mulai otomatis", true) {
                            self.request(Job::Start, true)
                        }
                    });
                }
                ui.add_enabled_ui(idle, |ui| {
                    ui.menu_button("Lainnya", |ui| {
                        if ui.button("Contoh lokal").clicked() {
                            self.request(Job::Demo, false);
                            ui.close_menu();
                        }
                        if !mode.office() && ui.button("Lihat log").clicked() {
                            self.request(Job::ViewLog, false);
                            ui.close_menu();
                        }
                        if ui.button("Periksa tujuan").clicked() {
                            self.request(Job::Check, false);
                            ui.close_menu();
                        }
                        if ui
                            .add_enabled(self.live, Button::new("Reset penghitung"))
                            .clicked()
                        {
                            self.request(Job::Reset, false);
                            ui.close_menu();
                        }
                        if mode != Mode::Client {
                            ui.add_enabled_ui(self.live && !watching, |ui| {
                                if ui.button("Impor ke Oracle saja").clicked() {
                                    self.request(Job::Import, false);
                                    ui.close_menu();
                                }
                                if ui.button("Kirim rekap saja").clicked() {
                                    self.request(Job::Publish, false);
                                    ui.close_menu();
                                }
                            });
                        }
                    });
                });
            });
            if let Some(p) = self
                .status
                .pending
                .iter()
                .find(|p| p.mode == mode && (mode != Mode::Estate || self.site == p.site))
                .cloned()
            {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        RED,
                        format!("Tertunda · {} · {} – {}", p.site, p.start, p.end),
                    );
                    if ui
                        .add_enabled(self.live && idle, Button::new("Pulihkan"))
                        .clicked()
                    {
                        self.confirm = Some((p.clone(), Job::Retry, false));
                    }
                    if ui
                        .add_enabled(self.live && idle, Button::new("Sudah diterima"))
                        .clicked()
                    {
                        self.confirm = Some((p, Job::Acknowledge, false));
                    }
                });
            } else if let Ok(p) = self.plan()
                && let Some((_, time)) = self.status.recent.iter().find(|(q, _)| p == *q)
            {
                ui.label(label(format!("Sinkronisasi terakhir · {time}"), 13., GRAY));
            }
            if let Some(m)=self.office.get(&mode){
                let p=m.panel.lock().unwrap();
                if m.stopping{ui.label("Menunggu pekerjaan selesai…");}
                if !p.message.is_empty(){ui.label(&p.message);}
                if let Some(w)=&p.warning{ui.colored_label(RED,w);}
                if mode==Mode::Daily && self.snapshot.as_ref().is_some_and(|cfg|cfg.settings().is_ok_and(|s|s.trigger)){
                    let n=&p.counts;
                    let health=|v|match v{Some(true)=>"OK",Some(false)=>"gagal",None=>"belum diuji"};
                    let stamp=|t:Option<chrono::DateTime<chrono::Utc>>|t.map_or_else(||"—".to_string(),|v|v.with_timezone(&chrono::FixedOffset::east_opt(25200).unwrap()).format("%H:%M:%S%.3f").to_string());
                    ui.separator();
                    ui.horizontal_wrapped(|ui|{
                        ui.colored_label(if p.listener{TEAL}else{RED},if p.listener{"● LISTEN aktif"}else{"● LISTEN belum terhubung"});
                        ui.label(format!("Oracle {}   MySQL {}   Event {}   Commit {} WIB",health(p.oracle),health(p.mysql),stamp(n.last),stamp(p.commit)));
                    });
                    ui.horizontal_wrapped(|ui|{
                        ui.label(format!("Menunggu {}   Diproses {}   Coba lagi {}   Selesai hari ini {}",n.pending,n.processing,n.retry,n.done));
                        ui.colored_label(if n.failed>0{RED}else{GRAY},format!("Gagal {}",n.failed));
                        ui.colored_label(if p.age()>5{RED}else{GRAY},format!("Tertua {} dtk",p.age()));
                    });
                    if let Some((median,tail))=p.percentiles(){
                        ui.label(format!("Woowtime ke MySQL   p50 {}   p95 {}    ·    Event ke commit terakhir {}",duration(median),duration(tail),duration(p.processing_ms.unwrap_or_default())));
                    }
                }
            }
            if let Some(t) = &self.task {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("{}   /   {}", t.plan.mode.label(), t.stage));
                });
            }
        });
    }
    fn poll_service(&mut self, ctx: &Context) {
        ctx.request_repaint_after(Duration::from_secs(1));
        if self
            .sync
            .checked
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        let first = self.sync.checked.is_none();
        self.sync.checked = Some(Instant::now());
        self.sync.state = service::state();
        if let Some(cfg) = &self.snapshot {
            let dir = cfg.state_dir();
            self.sync.snap = Snapshot::read(&dir);
            self.sync.log = log_tail(&dir.join("sync.log"));
        }
        if first || Local::now().timestamp() % 5 == 0 {
            self.refresh();
        }
    }
    fn sync_screen(&mut self, ctx: &Context) {
        self.poll_service(ctx);
        let now = Utc::now();
        let running = self.sync.state == Some(ServiceState::Running);
        let stopped = matches!(self.sync.state, None | Some(ServiceState::Stopped));
        let snap = self
            .sync
            .snap
            .clone()
            .filter(|s| running && (now - s.updated).num_seconds() <= STALE_SECS);
        let (tone, headline) = service_line(self.sync.state, self.sync.snap.as_ref(), now);
        let trigger = self
            .snapshot
            .as_ref()
            .is_some_and(|c| c.settings().is_ok_and(|o| o.trigger));
        CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(22))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(label("HRIS Trigger", 24., INK).strong());
                    ui.label(label("·  Sinkronisasi Kanpus", 18., GRAY));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(label(concat!("v", env!("CARGO_PKG_VERSION")), 12., GRAY));
                        let (s, c) = if self.live { ("LIVE", RED) } else { ("HANYA BACA", TEAL) };
                        ui.label(label(s, 13., c).strong())
                            .on_hover_text("Atur HRIS_LIVE di .env lalu restart service");
                    });
                });
                ui.label(label("Woowtime  /  Oracle HRD  /  MySQL hrisdb  ·  Windows service", 13., GRAY));
                ui.add_space(10.);
                panel().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(18., 18.), Sense::hover());
                        ui.painter().circle_filled(r.center(), 8., tone);
                        ui.label(label(&headline, 18., INK).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if self.sync.state.is_some() {
                                let (text, start) = if stopped {
                                    ("Mulai service", true)
                                } else {
                                    ("Hentikan service", false)
                                };
                                let enabled = (stopped && self.live) || running;
                                if ui.add_enabled_ui(enabled, |ui| button(ui, text, start)).inner {
                                    match service::control(start) {
                                        Ok(()) => self.note(format!("{text} diminta"), false),
                                        Err(e) => self.note(
                                            format!("{text} gagal: {e:#}. Jalankan aplikasi sebagai administrator."),
                                            true,
                                        ),
                                    }
                                    self.sync.checked = None;
                                }
                            }
                            ui.add_enabled_ui(self.task.is_none() && self.confirm.is_none(), |ui| {
                                ui.menu_button("Lainnya", |ui| {
                                    if ui.button("Tes sumber Woowtime").clicked() {
                                        self.request(Job::Test, false);
                                        ui.close_menu();
                                    }
                                    if ui.button("Periksa tujuan").clicked() {
                                        self.request(Job::Check, false);
                                        ui.close_menu();
                                    }
                                });
                            });
                        });
                    });
                    if self.sync.state.is_none() {
                        ui.label(label(
                            "Pasang service sebagai Administrator, lihat README bagian Windows service.",
                            13.,
                            GRAY,
                        ));
                    }
                    if let Some(t) = &self.task {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(&t.stage);
                        });
                    }
                });
                ui.add_space(8.);
                let health = |v: Option<bool>| match v {
                    Some(true) => (TEAL, "Terhubung"),
                    Some(false) => (RED, "Gagal"),
                    None => (GRAY, "Belum diuji"),
                };
                let cards = snap.as_ref().map_or_else(
                    || {
                        [
                            ("Woowtime", (GRAY, "—"), String::new()),
                            ("Oracle HRD", (GRAY, "—"), String::new()),
                            ("MySQL hrisdb", (GRAY, "—"), String::new()),
                        ]
                    },
                    |s| {
                        [
                            (
                                "Woowtime",
                                match (trigger, s.listener) {
                                    (false, _) => (TEAL, "Mode polling"),
                                    (true, true) => (TEAL, "LISTEN aktif"),
                                    (true, false) => (RED, "LISTEN terputus"),
                                },
                                s.counts.last.map_or("Belum ada event".into(), |t| format!("Event terakhir {}", wib_time(t))),
                            ),
                            (
                                "Oracle HRD",
                                health(s.oracle),
                                s.commit.map_or("Belum ada commit".into(), |t| format!("Commit terakhir {}", wib_time(t))),
                            ),
                            (
                                "MySQL hrisdb",
                                health(s.mysql),
                                match (s.p50, s.p95) {
                                    (Some(a), Some(b)) => format!("Woowtime ke MySQL p50 {} · p95 {}", duration(a), duration(b)),
                                    _ => "Belum ada kiriman".into(),
                                },
                            ),
                        ]
                    },
                );
                ui.columns(3, |cols| {
                    for (ui, (title, (c, state), detail)) in cols.iter_mut().zip(cards) {
                        panel().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(label(title, 13., GRAY).strong());
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(10., 10.), Sense::hover());
                                ui.painter().circle_filled(r.center(), 5., c);
                                ui.label(label(state, 16., INK).strong());
                            });
                            ui.label(label(detail, 12., GRAY));
                        });
                    }
                });
                ui.add_space(8.);
                panel().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let n = snap.as_ref().map(|s| (&s.counts, s.age));
                    let queued = n.map(|(c, _)| c.pending + c.retry + c.processing);
                    let num = |v: Option<i64>| v.map_or("—".to_string(), |v| v.to_string());
                    ui.columns(4, |cols| {
                        let stat = |ui: &mut Ui, title: &str, value: String, c: Color32, sub: String| {
                            ui.label(label(title, 12., GRAY));
                            ui.label(label(value, 24., c).strong());
                            ui.label(label(sub, 12., GRAY));
                        };
                        let age = n.map_or(0, |(_, a)| a);
                        stat(
                            &mut cols[0],
                            "Antrean",
                            num(queued),
                            if age > 5 { RED } else { INK },
                            format!("Tertua {age} dtk"),
                        );
                        let failed = n.map(|(c, _)| c.failed);
                        stat(
                            &mut cols[1],
                            "Gagal",
                            num(failed),
                            if failed.unwrap_or(0) > 0 { RED } else { INK },
                            match snap.as_ref().map_or(0, |s| s.failed.len()) {
                                0 => "Perlu ditinjau di outbox".into(),
                                ids => format!("{ids} ID, lihat Perlu ditinjau"),
                            },
                        );
                        stat(&mut cols[2], "Selesai hari ini", num(n.map(|(c, _)| c.done)), INK, "Event Woowtime".into());
                        let enabled = self.snapshot.as_ref().is_some_and(Config::monthly_configured);
                        let next = self
                            .snapshot
                            .as_ref()
                            .filter(|_| enabled)
                            .and_then(|c| c.settings().ok())
                            .map(|o| next_monthly(now.with_timezone(&wib()), &o));
                        stat(
                            &mut cols[3],
                            "Bulanan berikutnya",
                            next.map_or(
                                if enabled { "—" } else { "Tidak aktif" }.into(),
                                |t| t.format("%H:%M").to_string(),
                            ),
                            if enabled { INK } else { GRAY },
                            next.map_or(
                                if enabled { String::new() } else { "Isi koneksi *_MONTHLY di .env".into() },
                                |t| format!("{} WIB", t.format("%d-%m-%Y")),
                            ),
                        );
                    });
                    if let Some(s) = &snap {
                        if let Some(w) = &s.monthly_warning {
                            ui.colored_label(AMBER, format!("Bulanan · {w}"));
                        } else if !s.monthly_message.is_empty() {
                            ui.label(label(format!("Bulanan · {}", s.monthly_message), 12., GRAY));
                        }
                    }
                });
                if let Some(p) = self.status.pending.first().cloned() {
                    ui.add_space(8.);
                    panel().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(RED, format!("Kiriman tertunda · {} · {} – {}", p.mode.label(), p.start, p.end));
                            let ok = self.live && stopped && self.task.is_none();
                            if ui.add_enabled(ok, Button::new("Pulihkan")).clicked() {
                                self.confirm = Some((p.clone(), Job::Retry, false));
                            }
                            if ui.add_enabled(ok, Button::new("Sudah diterima")).clicked() {
                                self.confirm = Some((p.clone(), Job::Acknowledge, false));
                            }
                            if !stopped {
                                ui.label(label("Hentikan service dulu untuk memulihkan.", 12., GRAY));
                            }
                        });
                    });
                }
                if let Some(list) = snap.as_ref().map(|s| &s.failed).filter(|l| !l.is_empty()) {
                    ui.add_space(8.);
                    panel().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(label("Perlu ditinjau", 15., RED).strong());
                        ui.label(label("Event ini tidak masuk Oracle. ID bukan karyawan atau ganda dibetulkan HR di HRD_KARYAWAN; koreksi tap menahan rekap bulanan sampai ditinjau DBA.", 12., GRAY));
                        ui.separator();
                        failure_grid(ui, "failed-grid", list, "Event", RED);
                    });
                }
                if let Some(list) = snap.as_ref().map(|s| &s.monthly_skipped).filter(|l| !l.is_empty()) {
                    ui.add_space(8.);
                    panel().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(label("Dilewati bulanan", 15., AMBER).strong());
                        ui.label(label("Tap ini tidak diimpor job bulanan. HR membetulkan HRD_KARYAWAN; job bulanan berikutnya mengambilnya otomatis.", 12., GRAY));
                        ui.separator();
                        failure_grid(ui, "skipped-grid", list, "Tap", AMBER);
                    });
                }
                ui.add_space(8.);
                panel().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(label("Terakhir diproses", 15., INK).strong());
                    ui.separator();
                    let rows = snap.as_ref().map_or(&[][..], |s| &s.recent[..]);
                    let height = (ui.available_height() - 150.).max(120.);
                    if rows.is_empty() {
                        ui.label(label("Belum ada absensi yang diproses sejak service dimulai.", 13., GRAY));
                    }
                    ScrollArea::vertical().id_salt("recent").max_height(height).show(ui, |ui| {
                        Grid::new("recent-grid").striped(true).num_columns(5).min_col_width(90.).show(ui, |ui| {
                            for h in ["Jam (WIB)", "ID absen", "Nama", "Tap", "Hasil"] {
                                ui.label(label(h, 12., TEAL).strong());
                            }
                            ui.end_row();
                            for a in rows {
                                let (text, c) = outcome(&a.outcome);
                                ui.label(wib_time(a.at));
                                ui.label(&a.id);
                                ui.label(if a.name.is_empty() { "—" } else { &a.name });
                                ui.label(a.taps.to_string());
                                ui.colored_label(c, text);
                                ui.end_row();
                            }
                        });
                    });
                });
                ui.add_space(8.);
                ui.label(label("Catatan", 13., INK).strong());
                for (text, bad) in self.log.iter().take(3) {
                    ui.label(label(text, 12., if *bad { RED } else { GRAY }));
                }
                for line in &self.sync.log {
                    ui.label(label(line, 12., if line.contains("berhenti karena") { RED } else { GRAY }));
                }
            });
    }
    fn table(&mut self, ui: &mut Ui) {
        let height = (ui.available_height() - 35.).max(100.);
        panel().show(ui, |ui| {
            ui.set_min_size(vec2(ui.available_width(), height));
            let view = self.views.entry(self.mode).or_default();
            ui.horizontal(|ui| {
                ui.label(
                    label(
                        if view.title.is_empty() {
                            "Catatan absensi"
                        } else {
                            &view.title
                        },
                        16.,
                        INK,
                    )
                    .strong(),
                );
                ui.label(label(format!("{} baris", view.rows.len()), 13., GRAY));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.search)
                            .hint_text("Cari ID atau nama")
                            .desired_width(183.),
                    );
                });
            });
            ui.separator();
            if view.rows.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(((height - 153.) * 0.45).max(1.));
                    ui.label(label("Belum ada catatan", 19., INK).strong());
                    ui.label(label(
                        "Pilih Pratinjau untuk membaca sumber tanpa mengubah data.",
                        14.,
                        GRAY,
                    ));
                    ui.add_space(6.);
                    if ui
                        .add_enabled(
                            self.task.is_none(),
                            Button::new(label("Lihat contoh lokal", 14., TEAL).strong()).fill(BG),
                        )
                        .clicked()
                    {
                        self.request(Job::Demo, false);
                    }
                });
                return;
            }
            let columns: &[&str] = if view.report {
                &[
                    "ID",
                    "Nama",
                    "Tanggal",
                    "Hari",
                    "Bulan",
                    "Libur",
                    "Keterangan",
                    "Masuk",
                    "Terlambat",
                    "Istirahat",
                    "Kembali",
                    "Telat kembali",
                    "Pulang",
                ]
            } else {
                &["ID", "Waktu", "Mesin", "Verifikasi", "Nama"]
            };
            let widths: &[f32] = if view.report {
                &[
                    175., 200., 112., 105., 110., 135., 180., 98., 98., 98., 98., 120., 98.,
                ]
            } else {
                &[127., 204., 107., 100., 240.]
            };
            let term = self.search.to_lowercase();
            let filtered: Vec<_> = view
                .rows
                .iter()
                .filter(|r| term.is_empty() || r.iter().any(|s| s.to_lowercase().contains(&term)))
                .collect();
            ScrollArea::horizontal().id_salt("columns").show(ui, |ui| {
                ui.set_min_width(widths.iter().sum());
                let draw = |ui: &mut Ui, cells: &[&str], header: bool, even: bool| {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
                    if even {
                        ui.painter().rect_filled(rect, 3, BG);
                    }
                    let mut x = rect.min.x;
                    for (cell, width) in cells.iter().zip(widths) {
                        let clip = Rect::from_min_size(pos2(x, rect.min.y), vec2(*width - 3., 26.));
                        ui.painter()
                            .with_clip_rect(clip.intersect(ui.clip_rect()))
                            .text(
                                pos2(x + 6., rect.center().y),
                                Align2::LEFT_CENTER,
                                cell,
                                FontId::proportional(if header { 13. } else { 14. }),
                                if header { TEAL } else { INK },
                            );
                        x += width;
                    }
                };
                draw(ui, columns, true, true);
                ScrollArea::vertical()
                    .id_salt("data")
                    .max_height((height - 86.).max(30.))
                    .show_rows(ui, 26., filtered.len(), |ui, range| {
                        for idx in range {
                            draw(
                                ui,
                                &filtered[idx].iter().map(String::as_str).collect::<Vec<_>>(),
                                false,
                                idx % 2 == 1,
                            )
                        }
                    });
            });
        });
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
        if (self.task.is_some() || !self.office.is_empty())
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.timers.clear();
            for m in self.office.values_mut() {
                m.stop();
            }
            self.note(
                "Tunggu proses selesai sebelum menutup aplikasi.".into(),
                true,
            );
        }
        if self.simple {
            self.sync_screen(ctx);
        } else {
            self.classic(ctx);
        }
        self.dialog(ctx);
    }
}
impl App {
    fn classic(&mut self, ctx: &Context) {
        self.sidebar(ctx);
        TopBottomPanel::bottom("activity")
            .exact_height(124.)
            .frame(
                Frame::new()
                    .fill(WHITE)
                    .inner_margin(Margin::symmetric(24, 12)),
            )
            .show(ctx, |ui| {
                ui.label(label("Aktivitas", 15., INK).strong());
                ScrollArea::vertical().show(ui, |ui| {
                    for (text, bad) in &self.log {
                        ui.label(label(text, 13., if *bad { RED } else { GRAY }));
                    }
                });
            });
        CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(22))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(label(self.mode.label(), 27., INK).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (s, c) = if self.live {
                            ("Mode tulis", RED)
                        } else {
                            ("Hanya baca", TEAL)
                        };
                        ui.label(label(s, 14., c).strong())
                            .on_hover_text("Atur HRIS_LIVE di .env lalu buka ulang aplikasi");
                    });
                });
                ui.label(label(self.mode.route(), 14., GRAY));
                ui.add_space(10.);
                self.controls(ui);
                ui.add_space(8.);
                self.table(ui)
            });
    }
    fn dialog(&mut self, ctx: &Context) {
        if let Some((plan, job, watch)) = self.confirm.clone() {
            egui::Modal::new(Id::new("confirm")).show(ctx,|ui|{
                ui.set_width(390.);
                ui.heading("Konfirmasi sinkronisasi");
                ui.label(format!("{}   /   {}",plan.mode.label(),plan.site));
                let (a,b)=plan.dates();
                ui.label(format!("Periode {a} – {b}"));
                ui.label(match job{
                    Job::Acknowledge=>"Tandai selesai tanpa mengirim ulang. Lanjutkan hanya setelah memverifikasi seluruh data di tujuan.",
                    Job::Retry=>"Pulihkan pekerjaan tersimpan. Pastikan kiriman belum diterima agar tidak terkirim dua kali.",
                    Job::Reset=>"Terima posisi sekarang tanpa mengimpor atau mengirim data.",
                    Job::Import=>"Simpan data sumber di Oracle.",
                    Job::Publish=>"Kirim rekap Oracle ke tujuan.",
                    _=>plan.mode.route()
                });
                if watch{
                    ui.label(self.schedule_label(plan.mode));
                    if plan.mode==Mode::Daily && self.snapshot.as_ref().is_some_and(|c|c.settings().is_ok_and(|v|v.trigger)){
                        ui.label("Proses antrean Woowtime, termasuk tanggal sebelumnya. Koreksi masuk pemeriksaan.");
                    }
                }
                if plan.mode==Mode::Monthly && !matches!(job,Job::Import|Job::Reset|Job::Acknowledge){
                    ui.colored_label(RED,"Rekap MySQL KANPUS pada periode ini akan diganti.");
                }
                ui.horizontal(|ui|{
                    if button(ui,"Batal",false){self.confirm=None}
                    if button(ui,"Lanjutkan",true){
                        self.confirm=None;
                        if watch && plan.mode.office(){self.start_office(plan.mode);}
                        else{
                            if watch{self.timers.start(plan.clone(),self.period().auto);}
                            self.launch(plan,if watch{Job::Poll}else{job});
                        }
                    }
                });
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn period_does_not_leak_between_modes() {
        let mut app = App::new(&Context::default());
        app.mode = Mode::Estate;
        app.estate = Period {
            auto: false,
            start: "02-02-2024".into(),
            end: "10-02-2024".into(),
        };
        let estate = app.plan().unwrap();
        app.mode = Mode::Inbox;
        assert!(app.period().auto);
        app.inbox = Period {
            auto: false,
            start: "01-06-2025".into(),
            end: "15-06-2025".into(),
        };
        assert_eq!(app.plan().unwrap().period(), "202506");
        app.mode = Mode::Estate;
        assert_eq!(app.plan().unwrap(), estate);
    }
    #[test]
    fn service_headline_reflects_scm_and_status_freshness() {
        let now = Utc::now();
        let snap = Snapshot {
            updated: now,
            since: now,
            ..Default::default()
        };
        let stale = Snapshot {
            updated: now - chrono::Duration::seconds(STALE_SECS + 1),
            ..snap.clone()
        };
        let warn = Snapshot {
            warning: Some("Gangguan ORACLE_INSERT".into()),
            ..snap.clone()
        };
        assert_eq!(service_line(None, None, now).1, "Service belum dipasang");
        assert_eq!(
            service_line(Some(ServiceState::Running), Some(&snap), now).0,
            TEAL
        );
        assert_eq!(
            service_line(Some(ServiceState::Running), Some(&stale), now).0,
            RED
        );
        assert_eq!(service_line(Some(ServiceState::Running), None, now).0, RED);
        assert_eq!(
            service_line(Some(ServiceState::Running), Some(&warn), now).0,
            AMBER
        );
        assert_eq!(
            service_line(Some(ServiceState::Stopped), Some(&snap), now).1,
            "Service berhenti"
        );
    }
    #[test]
    fn durations_read_in_human_units() {
        assert_eq!(duration(180), "180 ms");
        assert_eq!(duration(1_250), "1,2 dtk");
        assert_eq!(duration(185_000), "3 mnt 5 dtk");
        assert_eq!(duration(28_947_395), "8 jam 2 mnt");
        assert_eq!(duration(-5), "0 ms");
    }
    #[test]
    fn failure_codes_read_as_reasons() {
        assert_eq!(reason("INVALID_OWNER"), "Bukan karyawan HRD");
        assert_eq!(reason("DUPLICATE_OWNER"), "ID ganda di HRD");
        assert_eq!(reason("CORRECTION_REVIEW"), "Koreksi/hapus tap");
        assert_eq!(reason("X"), "Lainnya");
    }
    #[test]
    fn log_lines_are_condensed() {
        let line = "2026-12-16T21:10:17.681761900+07:00 Daily KANPUS 2026-12-16..2026-12-16 Poll service: dihentikan berhasil=0 gagal_atau_belum_terkonfirmasi=0";
        assert_eq!(condense(line), "21:10:17  service: dihentikan");
    }
    #[test]
    fn kanpus_only_needs_other_routes_empty() {
        // Empty values in .env win over process env, which the CI fixture run fills.
        let routes = [
            "HRIS_MDB",
            "HRIS_UPLOAD_URL",
            "HRIS_INBOX",
            "HRIS_API_URL",
            "HRIS_LEGACY_URL",
        ];
        let with = |key: &str, val: &'static str| {
            let items: Vec<_> = routes
                .iter()
                .map(|&k| (k, if k == key { val } else { "" }))
                .collect();
            Config::fixture(&items).kanpus_only()
        };
        assert!(with("", ""));
        assert!(!with("HRIS_MDB", r"D:\att.mdb"));
        assert!(!with("HRIS_INBOX", r"D:\inbox"));
    }
}
