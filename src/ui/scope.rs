use super::theme::*;
use crate::{
    c3c::{End, Receipt},
    c3e2a::Combined,
    scope::{
        energy::{correlations, Energy, COUNT, LABELS},
        frame::{peaks, Stats},
        session::Session,
    },
};
use eframe::egui;
use std::{
    io,
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    sync::Arc,
    thread,
};
struct View {
    s: Session,
    stats: Option<Stats>,
    energy: Energy,
    means: [Option<f64>; COUNT],
    obs: Vec<String>,
    chart: Vec<f64>,
    watts: Vec<f64>,
}
impl View {
    fn new(s: Session) -> Self {
        let stats = s.stats();
        let energy = s.energy();
        let means = std::array::from_fn(|i| {
            let mut n = 0;
            let mut total = 0.;
            for v in s.rows.iter().filter_map(|p| p.data[i]) {
                n += 1;
                total += v
            }
            (n > 0).then(|| total / n as f64)
        });
        let obs = stats
            .as_ref()
            .filter(|_| !s.rows.is_empty())
            .map(|v| correlations(&s.rows, &s.frames, v))
            .unwrap_or_default();
        let chart = peaks(&s.frames, 240);
        let watts = s
            .rows
            .chunks(s.rows.len().div_ceil(240).max(1))
            .map(|chunk| {
                chunk
                    .iter()
                    .filter_map(|p| p.data[7])
                    .reduce(f64::max)
                    .unwrap_or(-1.)
            })
            .collect();
        Self {
            s,
            stats,
            energy,
            means,
            obs,
            chart,
            watts,
        }
    }
    fn metrics(&self) -> [Option<f64>; 11] {
        let f = self.stats.as_ref();
        let m = self.means;
        [
            f.map(|v| v.fps),
            f.and_then(|v| v.low1),
            f.and_then(|v| v.low01),
            f.map(|v| v.p99),
            m[6],
            self.energy.mean(),
            (self.energy.seconds > 0.).then_some(self.energy.joules),
            m[5],
            m[0],
            m[9],
            self.energy.efficiency(),
        ]
    }
}
fn val(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.3}")).unwrap_or_else(|| "—".into())
}
fn graph(ui: &mut egui::Ui, points: &[f64], color: egui::Color32) {
    let top = points.iter().copied().fold(0., f64::max);
    if top <= 0. {
        return;
    }
    let (r, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 96.), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 4., PANEL);
    let w = r.width() / points.len() as f32;
    for (i, &y) in points.iter().enumerate() {
        if y >= 0. {
            let x = r.left() + w * (i as f32 + 0.5);
            p.line_segment(
                [
                    egui::pos2(x, r.bottom()),
                    egui::pos2(x, r.bottom() - r.height() * (y / top) as f32),
                ],
                egui::Stroke::new(w.clamp(1., 4.), color),
            );
        }
    }
}
type Job = Receiver<io::Result<Option<Arc<View>>>>;
#[derive(Default)]
pub struct Scope {
    recording: Option<Receipt>,
    stopping: bool,
    slots: [Option<Arc<View>>; 2],
    incident: Option<Arc<View>>,
    tab: usize,
    path: String,
    note: String,
    status: String,
    job: Option<Job>,
    slot: usize,
    unsaved: bool,
    incident_unsaved: bool,
}
impl Scope {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn needs_review(&self) -> bool {
        self.active() || self.unsaved || self.incident_unsaved
    }
    pub fn finish_recording(&mut self, owner: &Combined) {
        if self.active() {
            self.stopping = true;
            owner.stop_record()
        }
    }
    pub fn active(&self) -> bool {
        self.recording.is_some()
    }
    pub fn pending(&self) -> bool {
        self.stopping || self.busy()
    }
    pub fn service(&mut self, owner: &mut Combined) {
        self.finish_file();
        if self.active() {
            if let Some(receipt) = owner.try_record() {
                self.recording = None;
                self.stopping = false;
                let Some(r) = receipt.take() else {
                    self.status = "Aufnahmeabschluss fehlt".into();
                    return;
                };
                let cause = match r.reason {
                    End::Stop => "Aufnahme gestoppt",
                    End::Limit => "Aufnahmelimit erreicht",
                    End::EngineStopped => "Engine gestoppt",
                    End::SourceChanged => "Quelle gewechselt",
                    End::LeaseExpired => "Gaming-Bedarf abgelaufen",
                    End::Fault => "Recorder-Fehler",
                };
                if r.session.rows.is_empty() {
                    self.status = format!("{cause} · keine Messpunkte");
                    return;
                }
                self.incident = r.incident.map(|s| Arc::new(View::new(s)));
                self.incident_unsaved = self.incident.is_some();
                self.unsaved = true;
                self.slots[0] = Some(Arc::new(View::new(r.session)));
                self.status = format!("{cause} · A noch nicht gespeichert");
            }
        }
    }
    fn file(&mut self, slot: usize, save: Option<Arc<View>>) {
        let path = self.path.trim().to_owned();
        let bytes = path.as_bytes();
        if !matches!(bytes,[a,b':',b'\\'|b'/',..] if a.is_ascii_alphabetic())
            || path[2..].contains(':')
        {
            self.status = "Use a local absolute drive path".into();
            return;
        }
        self.slot = slot;
        let (tx, rx) = mpsc::channel();
        match thread::Builder::new().spawn(move || {
            let result = (|| {
                if let Some(view) = save {
                    view.s.save(Path::new(&path))?;
                    Ok(None)
                } else {
                    Session::load(Path::new(&path)).map(|s| Some(Arc::new(View::new(s))))
                }
            })();
            let _ = tx.send(result);
        }) {
            Ok(_) => {
                self.job = Some(rx);
                self.status = "File operation…".into()
            }
            Err(e) => self.status = e.to_string(),
        }
    }
    fn finish_file(&mut self) {
        if let Some(job) = &self.job {
            let result = job.try_recv();
            if matches!(result, Err(TryRecvError::Empty)) {
                return;
            }
            self.job = None;
            match result {
                Ok(Ok(Some(v))) => {
                    self.slots[self.slot] = Some(v);
                    if self.slot == 0 {
                        self.unsaved = false;
                        self.incident = None;
                    }
                    self.status = "Imported · provenance unverified".into()
                }
                Ok(Ok(None)) => {
                    if self.slot == 0 {
                        self.unsaved = false;
                    } else if self.slot == 2 {
                        self.incident_unsaved = false;
                    }
                    self.status = "Saved locally".into()
                }
                Ok(Err(e)) => self.status = e.to_string(),
                Err(_) => self.status = "File worker stopped".into(),
            }
        }
    }
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.ui_with(ui, None)
    }
    pub fn ui_with(&mut self, ui: &mut egui::Ui, mut owner: Option<&mut Combined>) {
        ui.heading("GAME SCOPE");
        if let Some(receipt) = &self.recording {
            let r = receipt.progress();
            ui.colored_label(
                CYAN,
                format!(
                    "LIVE · Gaming sensors only · {:.1} s · {} gaps",
                    r.point.map_or(0., |p| p.t),
                    r.gaps
                ),
            );
            if let Some(p) = r.point {
                ui.label(format!(
                    "GPU {} %   VRAM {} %   {} °C   {} W",
                    val(p.data[4]),
                    val(p.data[5]),
                    val(p.data[6]),
                    val(p.data[7])
                ));
            }
            let mut stop = false;
            ui.horizontal_wrapped(|ui| {
                if self.stopping {
                    ui.label("Abschluss läuft …");
                    return;
                }
                if !r.marked && r.point.is_some() {
                    if ui.button("Mark incident").clicked() {
                        if let Some(c) = owner.as_ref() {
                            c.mark();
                        }
                    }
                } else if r.marked {
                    ui.label("Marked · up to 30 s post-roll");
                }
                stop = ui.button("Stop → replace A").clicked();
            });
            if stop {
                if let Some(c) = owner.as_ref() {
                    self.finish_recording(c)
                }
            }
        } else if self.job.is_none() {
            ui.label("Optional note · scene, warm-up, resolution, cap, preset");
            ui.add(
                egui::TextEdit::singleline(&mut self.note)
                    .char_limit(160)
                    .hint_text("No paths or secrets"),
            );
            if ui
                .add_enabled(
                    !self.needs_review() && owner.is_some(),
                    egui::Button::new("Record Gaming sensors · RAM only · replaces A on stop"),
                )
                .clicked()
            {
                match owner.as_mut().unwrap().record(self.note.clone()) {
                    Ok(r) => {
                        self.recording = Some(r);
                        self.status.clear()
                    }
                    Err(e) => self.status = e.to_string(),
                }
            }
            if self.incident_unsaved {
                ui.label("Incident mit Marker separat als neue .fcs speichern.");
            }
            ui.label("Local file · import PM v1 CSV or FCS1 · save to new .fcs");
            ui.add(
                egui::TextEdit::singleline(&mut self.path)
                    .char_limit(512)
                    .desired_width(ui.available_width()),
            );
            ui.horizontal_wrapped(|ui| {
                for (i, label) in ["Load A", "Load B"].iter().enumerate() {
                    if ui
                        .add_enabled(i != 0 || !self.needs_review(), egui::Button::new(*label))
                        .clicked()
                    {
                        self.file(i, None)
                    }
                }
                if let Some(a) = self.slots[0].clone() {
                    if ui.button("Save A").clicked() {
                        self.file(0, Some(a))
                    }
                }
                if let Some(b) = self.incident.clone() {
                    if ui.button("Export incident").clicked() {
                        self.file(2, Some(b))
                    }
                }
            });
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(150));
        }
        ui.colored_label(ORANGE, &self.status);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (i, title) in [
                "Overview",
                "Frame Analysis",
                "Session Compare",
                "Energy Scope",
                "Blackbox",
            ]
            .iter()
            .enumerate()
            {
                ui.selectable_value(&mut self.tab, i, *title);
            }
        });
        let Some(a) = self.slots[0].as_ref() else {
            ui.label("Load session A or stop a recording. Pulse and fixture data are lab tests.");
            return;
        };
        let s = &a.s;
        ui.colored_label(
            BLUE,
            format!(
                "A · snapshot · {} · {} · {:.2} s · driver {} · {}",
                s.source, s.app, s.duration, s.driver, s.note
            ),
        );
        ui.label(format!(
            "{} samples · {} gaps · loss counters {:?} · unknown = None",
            s.rows.len(),
            s.gaps,
            s.lost
        ));
        if s.source == "Pulse" || s.app.eq_ignore_ascii_case("TestFixture.exe") {
            ui.colored_label(ORANGE, "LAB / TEST · application timing only");
        }
        match self.tab {
            0 | 1 => {
                if let Some(f) = &a.stats {
                    ui.colored_label(
                        CYAN,
                        format!(
                            "Application {:.2} FPS · 1% low {} · 0.1% low {}",
                            f.fps,
                            val(f.low1),
                            val(f.low01)
                        ),
                    );
                    ui.label(format!(
                        "{} intervals · {:.3} s · median {:.2} ms · P99 {:.2} ms",
                        f.count, f.seconds, f.median, f.p99
                    ));
                    if self.tab == 1 {
                        ui.label(format!("Peak per frame group · 0–{:.2} ms", f.max));
                        graph(ui, &a.chart, ORANGE);
                        ui.label(format!(
                            "min {:.2} · P95 {:.2} · P99.9 {} · σ {:.2} ms",
                            f.min,
                            f.p95,
                            val(f.p999),
                            f.stdev
                        ));
                        ui.label(format!(
                            "{} spikes > {:.2} ms · dropped {:?}",
                            f.spikes, f.threshold, f.dropped
                        ));
                        for (name, n) in ["≤8.33", "≤16.67", "≤25", "≤33.33", "≤50", ">50"]
                            .iter()
                            .zip(f.bins)
                        {
                            ui.add(
                                egui::ProgressBar::new(n as f32 / f.count as f32)
                                    .text(format!("{name} ms · {n}")),
                            );
                        }
                        ui.label("Up to 64 spikes · preceding observations only. Sensor cadence cannot prove cause. Background work or workload changes may coincide. Repeat the same route with one variable changed.");
                        for line in &a.obs {
                            ui.label(line);
                        }
                    }
                } else {
                    ui.label("No frames · live ETW unavailable here");
                }
                if self.tab == 0 {
                    ui.label(format!(
                        "Diagnostics · last P-state {:?} · sensor errors {:?} · energy breaks {}",
                        s.rows.last().and_then(|p| p.pstate),
                        s.rows.last().map(|p| p.errors),
                        a.energy.breaks
                    ));
                    ui.label("Sensor means by sample · repeated readings included");
                    for (name, x) in LABELS.iter().zip(a.means) {
                        ui.label(format!("{name}   {}", val(x)));
                    }
                }
            }
            2 => {
                let Some(b) = self.slots[1].as_ref() else {
                    ui.label("Load B for comparison");
                    return;
                };
                ui.colored_label(
                    PURPLE,
                    format!(
                        "B · {} · {} · {:.2} s · driver {} · {}",
                        b.s.source, b.s.app, b.s.duration, b.s.driver, b.s.note
                    ),
                );
                ui.colored_label(
                    ORANGE,
                    "Verify scene, settings, cap, warm-up and coverage manually.",
                );
                if s.app.is_empty()
                    || s.app != b.s.app
                    || s.source != b.s.source
                    || s.note.is_empty()
                    || s.note != b.s.note
                    || s.driver.is_empty()
                    || s.driver != b.s.driver
                    || (s.duration - b.s.duration).abs() > s.duration * 0.05
                    || s.gaps != 0
                    || b.s.gaps != 0
                    || s.lost != Some(0)
                    || b.s.lost != Some(0)
                {
                    ui.colored_label(ORANGE, "Conditions differ or are incomplete");
                }
                ui.label(format!("GPU coverage A {:.2} s (estimated {:.2} s) · B {:.2} s (estimated {:.2} s) · B gaps {} · loss counters {:?}",a.energy.seconds,a.energy.estimated_s,b.energy.seconds,b.energy.estimated_s,b.s.gaps,b.s.lost));
                for ((label, x), y) in [
                    "FPS", "1%", "0.1%", "P99 ms", "GPU °C", "GPU W", "GPU J", "VRAM %", "CPU %",
                    "Disk %", "Frames/J",
                ]
                .iter()
                .zip(a.metrics())
                .zip(b.metrics())
                {
                    let d = x.zip(y).map(|(x, y)| y - x);
                    ui.label(format!(
                        "{label}   {} → {}   Δ {}  ({}%)",
                        val(x),
                        val(y),
                        val(d),
                        val(d
                            .zip(x)
                            .filter(|(_, x)| *x != 0.)
                            .map(|(d, x)| 100. * d / x))
                    ));
                }
            }
            3 => {
                let e = &a.energy;
                ui.colored_label(
                    CYAN,
                    format!(
                        "GPU only · {} W mean · {} W peak",
                        val(e.mean()),
                        val(e.peak)
                    ),
                );
                if e.seconds > 0. {
                    ui.label(format!(
                        "{:.2} J · {:.4} Wh · {:.7} kWh",
                        e.joules,
                        e.joules / 3600.,
                        e.joules / 3600000.
                    ));
                    ui.label(format!(
                        "{:.2} s covered · {:.1}% · {:.2} s estimated from W · {} breaks",
                        e.seconds,
                        100. * e.seconds
                            / (s.duration - s.mark.map_or(0., |m| (m - 120.).max(0.)))
                                .max(0.000001),
                        e.estimated_s,
                        e.breaks
                    ));
                    ui.label(format!(
                        "{} frames/J = FPS/W · {} matched frames",
                        val(e.efficiency()),
                        e.covered_frames
                    ));
                    ui.label("GPU power · peaks by sample group");
                    graph(ui, &a.watts, CYAN);
                } else {
                    ui.label("No valid GPU intervals");
                }
            }
            _ => {
                if self.incident.is_none()
                    && s.mark.is_none()
                    && !s.frames.is_empty()
                    && self.recording.is_none()
                    && ui
                        .button("Mark longest interval · up to 30k frames")
                        .clicked()
                {
                    if let Some(window) = s.frame_incident() {
                        self.incident = Some(Arc::new(View::new(window)));
                    } else {
                        self.status = "Window exceeds 30k frames".into()
                    }
                }
                let b = &self.incident.as_deref().unwrap_or(a).s;
                if let Some(m) = b.mark {
                    ui.colored_label(
                        PURPLE,
                        format!("Manual marker at {m:.2} s · no crash inferred"),
                    );
                    ui.label(format!(
                        "{} frames · {} sensor rows · gaps {} · loss counters {:?}",
                        b.frames.len(),
                        b.rows.len(),
                        b.gaps,
                        b.lost
                    ));
                    if !b.frames.is_empty() {
                        ui.label("Intervals around marker · relative seconds");
                        let mid = b.frames.partition_point(|f| f.end < m);
                        for f in &b.frames[mid.saturating_sub(2)..(mid + 3).min(b.frames.len())] {
                            ui.label(format!("{:+.4} s   {:.3} ms", f.end - m, f.ms));
                        }
                    }
                    ui.label("Relative s · CPU % · RAM % · GPU W · state · cumulative errors");
                    egui::ScrollArea::vertical()
                        .id_salt("timeline")
                        .max_height(240.)
                        .show_rows(ui, 18., b.rows.len(), |ui, range| {
                            for p in &b.rows[range] {
                                ui.label(format!(
                                    "{:+.2}   {}   {}   {}   {}   {}",
                                    p.t - m,
                                    val(p.data[0]),
                                    val(p.data[2]),
                                    val(p.data[7]),
                                    p.state,
                                    p.errors
                                ));
                            }
                        });
                } else {
                    ui.label("Mark during recording · up to 120 s before and 30 s after. Stop before exporting.");
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rc1_record_export_and_save_without_frames() {
        use crate::{engine::Engine, j04::export::TARGET, rc1::Runtime};
        use std::{
            fs,
            time::{Duration, Instant},
        };
        fn until(mut done: impl FnMut() -> bool) {
            let t = Instant::now();
            while !done() {
                assert!(t.elapsed() < Duration::from_secs(12));
                thread::sleep(Duration::from_millis(30));
            }
        }
        let dir = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("rc1-test-{}", std::process::id()));
        assert!(!dir.exists());
        let (lease_name, lease) = crate::lease::acquire_isolated().unwrap();
        let engine = Engine::spawn_with_lease(|| {}, lease).unwrap();
        let mut r = Runtime::in_directory(engine, dir.clone()).unwrap();
        assert_eq!(
            crate::lease::acquire_named_for_test(&lease_name)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        until(|| r.snapshot().eco);
        assert!(!r.exporting && !dir.exists());
        r.enable().unwrap();
        until(|| r.update().is_some_and(|v| v.failure.is_some()));
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        r.set_visible(true);
        until(|| !r.snapshot().eco);
        thread::sleep(Duration::from_millis(6300));
        assert!(!r.snapshot().eco);
        r.enable().unwrap();
        assert!(r.enable().is_err());
        r.set_visible(false);
        until(|| {
            assert!(r.update().is_none(), "{}", r.message);
            dir.join(TARGET).exists()
        });
        assert!(!r.snapshot().eco);
        let mut ui = Scope::default();
        ui.recording = Some(r.owner.record(String::new()).unwrap());
        assert!(r.owner.record(String::new()).is_err());
        until(|| r.snapshot().gaming && ui.recording.as_ref().unwrap().progress().point.is_some());
        assert!(r.owner.mark());
        thread::sleep(Duration::from_millis(1300));
        r.disable();
        until(|| {
            r.update()
                .is_some_and(|v| v.failure.is_none() && v.writes > 0)
        });
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        thread::sleep(Duration::from_millis(1200));
        assert!(r.snapshot().gaming);
        ui.finish_recording(&r.owner);
        until(|| {
            ui.service(&mut r.owner);
            !ui.active()
        });
        assert!(ui.needs_review());
        let path = dir.join("session.fcs");
        ui.path = path.display().to_string();
        ui.file(0, ui.slots[0].clone());
        until(|| {
            ui.service(&mut r.owner);
            !ui.busy()
        });
        assert!(ui.needs_review() && !ui.unsaved, "{}", ui.status);
        let incident = dir.join("incident.fcs");
        ui.path = incident.display().to_string();
        ui.file(2, ui.incident.clone());
        until(|| {
            ui.service(&mut r.owner);
            !ui.busy()
        });
        assert!(!ui.needs_review(), "{}", ui.status);
        assert!(Session::load(&incident).unwrap().mark.is_some());
        fs::remove_file(incident).unwrap();
        let saved = Session::load(&path).unwrap();
        assert!(saved.mark.is_none() && saved.rows.len() >= 3);
        assert_eq!(saved.rows.len(), ui.slots[0].as_ref().unwrap().s.rows.len());
        until(|| r.snapshot().eco);
        r.shutdown();
        until(|| r.owner.shutdown_finished());
        drop(r);
        fs::remove_file(path).unwrap();
        fs::remove_file(dir.join(TARGET)).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn loaded_tabs_fit() {
        let s = Session::from_csv(&include_bytes!("../../tests/fixtures/presentmon-test.csv")[..])
            .unwrap();
        let a = Arc::new(View::new(s));
        assert_eq!(a.metrics()[3], Some(20.));
        assert_eq!(a.metrics()[10], None);
        let mut scope = Scope {
            slots: [Some(a.clone()), Some(a)],
            ..Default::default()
        };
        for tab in 0..5 {
            scope.tab = tab;
            for width in [380., 780.] {
                let ctx = egui::Context::default();
                apply(&ctx);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 1200.),
                    )),
                    ..Default::default()
                };
                let _ = test_frame(&ctx, input, |root| {
                    canvas().show(root, |ui| {
                        let w = ui.available_width();
                        scope.ui(ui);
                        assert!(ui.min_rect().width() <= w + 1., "tab {tab}");
                    });
                });
            }
        }
    }
}
