use crate::{
    engine::{self, Sample},
    hardware,
    ui::{theme::*, widgets::*},
};
use eframe::egui;
#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Core,
    Hardware,
    Engine,
    Game,
}
pub(super) fn metric<T: std::fmt::Display>(v: Option<T>, unit: &str) -> String {
    v.map(|v| format!("{v} {unit}"))
        .unwrap_or_else(|| "N/A".into())
}
pub(super) fn memory(pair: Option<(u64, u64)>) -> (Option<f32>, String) {
    match pair {
        Some((used, total)) if total > 0 && used <= total => {
            const GIB: f64 = 1073741824.;
            (
                Some(100. * used as f32 / total as f32),
                format!("{:.2} / {:.2} GiB", used as f64 / GIB, total as f64 / GIB),
            )
        }
        _ => (None, "Unavailable".into()),
    }
}
pub fn dashboard(ui: &mut egui::Ui, page: &mut Page, s: &Sample, frame_ms: Option<f64>) {
    use egui::RichText;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("FERRUM").size(26.).strong().color(ORANGE));
        ui.label(RichText::new("CORE").size(26.).strong());
        ui.colored_label(MUTED, "Maximum Insight. Minimal Impact.");
    });
    ui.horizontal_wrapped(|ui| {
        for (id, name) in [
            (Page::Core, "Core Overview"),
            (Page::Hardware, "Hardware"),
            (Page::Engine, "Self Monitor"),
            (Page::Game, "Game Scope"),
        ] {
            let response = ui.selectable_value(page, id, RichText::new(name).size(15.));
            if response.has_focus() {
                ui.painter().rect_stroke(
                    response.rect.expand(2.),
                    3.,
                    egui::Stroke::new(1.5_f32, ORANGE),
                    egui::StrokeKind::Outside,
                );
            }
        }
    });
    ui.separator();
    if *page == Page::Game {
        return;
    }
    let h = if s.host_stale() {
        ui.colored_label(ORANGE, "System readings stale");
        Default::default()
    } else {
        s.host
    };
    let state = s.gpu_state();
    let g = if state == engine::State::Available {
        s.gpu
    } else {
        Default::default()
    };
    if !matches!(
        state,
        engine::State::Available | engine::State::Initializing
    ) {
        let age = s
            .gpu_time
            .map(|t| format!("Last reading {:.1} s ago", t.elapsed().as_secs_f32()))
            .unwrap_or_else(|| "No valid reading".into());
        ui.colored_label(ORANGE, format!("GPU · {state:?} · {age}"));
    }
    for (field, issue) in hardware::gpu::FIELDS.iter().zip(g.issues) {
        if let Some(error) = issue {
            ui.colored_label(ORANGE, format!("{field} · {error:?}"));
        }
    }
    let ram = memory(Some((h.ram_used_bytes, h.ram_total_bytes)));
    let vram = memory(g.vram);
    let readings = [
        ("CPU", h.cpu_usage, "Processor load", ORANGE),
        ("GPU", g.usage.map(|x| x as f32), "Graphics load", CYAN),
        ("RAM", ram.0, ram.1.as_str(), PURPLE),
        ("VRAM", vram.0, vram.1.as_str(), BLUE),
    ];
    match page {
        Page::Game => {}
        Page::Core => {
            fusion(ui, &readings);
            ui.add_space(6.);
            history(ui, &s.history);
        }
        Page::Hardware => {
            super::intelligence::show(ui, s);
            let n = if ui.available_width() < 430. { 1 } else { 2 };
            for row in readings.chunks(n) {
                ui.columns(n, |cols| {
                    for (col, &(label, value, detail, color)) in cols.iter_mut().zip(row) {
                        gauge(col, label, value, detail, color);
                    }
                });
            }
        }
        Page::Engine => {
            self_monitor(ui, s, frame_ms);
            super::intelligence::monitor(ui, s);
        }
    }
    ui.separator();
    match &s.device {
        None => {
            if state == engine::State::Initializing {
                ui.colored_label(MUTED, "Starting telemetry…");
            }
        }
        Some(Err(e)) => {
            ui.colored_label(ORANGE, "NVML unavailable");
            ui.label(e.as_ref());
        }
        Some(Ok(name)) => {
            ui.label(RichText::new(name.as_ref()).size(18.).color(CYAN));
            if *page != Page::Engine {
                details(ui, g);
            }
        }
    }
}
fn self_monitor(ui: &mut egui::Ui, s: &Sample, frame_ms: Option<f64>) {
    let r = if s.host_stale() {
        Default::default()
    } else {
        s.resources
    };
    ui.heading("Ferrum process");
    let mib = |n: Option<usize>| metric(n.map(|x| format!("{:.2}", x as f64 / 1048576.)), "MiB");
    let decimal = |v: Option<f64>, unit: &str| metric(v.map(|n| format!("{n:.3}")), unit);
    egui::Grid::new("resources")
        .spacing([18., 6.])
        .show(ui, |ui| {
            for (label, value) in [
                ("CPU · normalized", decimal(r.cpu_percent, "%")),
                ("CPU time", decimal(r.cpu_seconds, "s")),
                ("Private bytes", mib(r.private)),
                ("Working set", mib(r.working)),
                ("Peak working set", mib(r.peak)),
                ("Frame CPU", decimal(frame_ms, "ms")),
                ("Worker repaint requests", s.repaints.to_string()),
                (
                    "History",
                    format!("{} / {} points", s.history.len(), engine::CAPACITY),
                ),
                ("Profile", if s.eco { "Eco" } else { "Normal" }.to_owned()),
            ] {
                ui.colored_label(MUTED, label);
                ui.monospace(value);
                ui.end_row();
            }
        });
    ui.separator();
    ui.heading("Sensor passes");
    egui::Grid::new("passes").spacing([12., 6.]).show(ui, |ui| {
        ui.label("");
        ui.colored_label(ORANGE, "CPU + RAM");
        ui.colored_label(CYAN, "NVML");
        ui.end_row();
        let rows = |stats: &engine::Stats| {
            [
                stats.count.to_string(),
                stats.minute().to_string(),
                stats.errors.to_string(),
                decimal(stats.mean_ms(), "ms"),
                decimal(stats.last.map(|_| stats.max.as_secs_f64() * 1000.), "ms"),
                decimal(stats.last.map(|v| v.elapsed().as_secs_f64()), "s"),
            ]
        };
        for ((label, a), b) in ["Total", "Last 60 s", "Errors", "Mean", "Max", "Last pass"]
            .into_iter()
            .zip(rows(&s.system))
            .zip(rows(&s.graphics))
        {
            ui.colored_label(MUTED, label);
            ui.monospace(a);
            ui.monospace(b);
            ui.end_row();
        }
    });
    ui.colored_label(MUTED, "Frame CPU includes rendering, excludes VSync wait. Thread count available in benchmark logs.");
}
pub(super) fn details(ui: &mut egui::Ui, g: hardware::gpu::GpuSnapshot) {
    egui::Grid::new("ferrum_gpu_details")
        .num_columns(2)
        .spacing([30.0, 8.0])
        .show(ui, |ui| {
            let metrics = [
                ("Temperature", metric(g.temperature, "\u{00b0}C")),
                ("Core clock", metric(g.core_clock, "MHz")),
                ("Memory clock", metric(g.memory_clock, "MHz")),
                ("Memory activity", metric(g.memory_activity, "%")),
                ("Fan 1", metric(g.fan_speed, "%")),
                (
                    "Power draw",
                    metric(g.power_w.map(|v| format!("{v:.2}")), "W"),
                ),
                (
                    "Power limit",
                    metric(g.power_limit_w.map(|v| format!("{v:.1}")), "W"),
                ),
            ];

            for (label, value) in metrics {
                ui.colored_label(MUTED, label);
                ui.label(value);
                ui.end_row();
            }
        });
}
#[test]
fn rejects_missing_or_inconsistent_memory() {
    for pair in [None, Some((0, 0)), Some((4, 3))] {
        assert_eq!(memory(pair).0, None);
    }
    assert_eq!(memory(Some((0, 10))).0, Some(0.));
}
#[test]
fn layouts_fit_at_multiple_scales() {
    for device in [
        Err("Device unavailable".into()),
        Ok("NVIDIA GeForce RTX 3080".into()),
    ] {
        for width in [380., 540., 780., 1250.] {
            for scale in [1., 1.5, 2.] {
                let ctx = egui::Context::default();
                apply(&ctx);

                for mut page in [Page::Core, Page::Hardware, Page::Engine, Page::Game] {
                    let mut input = egui::RawInput::default();
                    input
                        .viewports
                        .get_mut(&egui::ViewportId::ROOT)
                        .unwrap()
                        .native_pixels_per_point = Some(scale);
                    input.screen_rect = Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 760.),
                    ));
                    let sample = Sample {
                        device: Some(device.clone()),
                        ..Default::default()
                    };
                    let _ = crate::ui::theme::test_frame(&ctx, input, |root| {
                        canvas().show(root, |ui| {
                            assert_eq!(ctx.pixels_per_point(), scale);
                            let w = ui.available_width();
                            dashboard(ui, &mut page, &sample, Some(0.55));
                            if page == Page::Game {
                                super::scope::Scope::default().ui(ui)
                            }
                            assert!(
                                ui.min_rect().width() <= w + 1.,
                                "{} > {}",
                                ui.min_rect().width(),
                                w
                            );
                        });
                    });
                }
            }
        }
    }
}

#[test]
fn stale_gpu_is_labelled_and_old_value_is_hidden() {
    use crate::engine::State;
    use std::time::{Duration, Instant};
    let ctx = egui::Context::default();
    apply(&ctx);
    let mut s = Sample {
        state: State::Available,
        device: Some(Ok("Test GPU".into())),
        gpu_time: Some(Instant::now()),
        ..Default::default()
    };
    s.gpu.usage = Some(83);
    let render = |sample: &Sample| {
        let output = crate::ui::theme::test_frame(&ctx, Default::default(), |root| {
            canvas().show(root, |ui| dashboard(ui, &mut Page::Core, sample, None));
        });
        output
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(render(&s).contains("83%"));
    s.gpu_time = Some(Instant::now() - Duration::from_secs(8));
    let text = render(&s);
    assert!(text.contains("Stale") && text.contains("N/A") && !text.contains("83%"));
}
#[test]
fn tab_and_enter_open_hardware() {
    let ctx = egui::Context::default();
    apply(&ctx);
    let mut page = Page::Core;
    for key in [
        None,
        Some(egui::Key::Tab),
        None,
        Some(egui::Key::Tab),
        None,
        Some(egui::Key::Enter),
    ] {
        let mut raw = egui::RawInput::default();
        if let Some(key) = key {
            for pressed in [true, false] {
                raw.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                });
            }
        }
        let _ = crate::ui::theme::test_frame(&ctx, raw, |root| {
            canvas().show(root, |ui| {
                dashboard(ui, &mut page, &Sample::default(), None)
            });
        });
    }
    assert!(page == Page::Hardware);
}
