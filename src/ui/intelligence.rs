use super::dashboard::{details, memory, metric};
use super::{theme::*, widgets::history_named};
use crate::engine::{Sample, State, Stats};
use eframe::egui::{self, Ui};
fn amount(bytes: u64) -> String {
    format!("{:.2} GiB", bytes as f64 / 1073741824.)
}
fn age(stat: &Stats) -> String {
    metric(
        stat.stamp
            .map(|t| format!("{:.1}", t.start.elapsed().as_secs_f32())),
        "s",
    )
}
pub fn monitor(ui: &mut Ui, s: &Sample) {
    if !s.extended {
        return;
    }
    ui.separator();
    ui.heading("Extended providers");
    for (name, t) in [
        ("GPU diagnostics", &s.diagnostic),
        ("Storage", &s.disk_stats),
    ] {
        ui.colored_label(
            CYAN,
            format!(
                "{name}  ·  {} passes/min  ·  {} errors",
                t.minute(),
                t.errors
            ),
        );
        ui.label(format!(
            "Mean {}  ·  age {}",
            metric(t.mean_ms().map(|n| format!("{n:.3}")), "ms"),
            age(t)
        ));
    }
    let bytes = (s.history.capacity() + s.ram_history.capacity())
        * std::mem::size_of::<(std::time::Instant, Option<f32>)>();
    ui.label(format!("CPU + RAM history buffers  ·  {bytes} B"));
}
pub fn show(ui: &mut Ui, s: &Sample) {
    if !s.extended {
        return;
    }
    ui.separator();
    ui.heading("Hardware intelligence");
    let limit = if s.eco { 35 } else { 10 };
    egui::CollapsingHeader::new("Processor   /   topology & load")
        .default_open(true)
        .show(ui, |ui| {
            let Some(h) = &s.details else {
                ui.label("Waiting for CPU sets");
                return;
            };
            let t = &h.layout;
            ui.colored_label(CYAN, &t.model);
            if t.slots.is_empty() {
                ui.label("Topology N/A");
                return;
            }
            ui.label(format!(
                "{} physical  ·  {} logical  ·  age {}",
                t.cores,
                t.slots.len(),
                age(&s.system)
            ));
            ui.label("Package temperature & power  ·  N/A");
            if s.host_stale() {
                ui.colored_label(ORANGE, "Stale CPU readings");
                return;
            }
            for &c in &t.classes {
                let rows = t
                    .slots
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| slot.class == c)
                    .collect::<Vec<_>>();
                let values = rows
                    .iter()
                    .filter_map(|(i, _)| h.load.get(*i).copied().flatten())
                    .collect::<Vec<_>>();
                let mean = (!values.is_empty() && values.len() == rows.len())
                    .then(|| format!("{:.1}", values.iter().sum::<f32>() / values.len() as f32));
                ui.colored_label(
                    ORANGE,
                    format!(
                        "{}  ·  {} logical  ·  {}",
                        t.kind(c),
                        rows.len(),
                        metric(mean, "%")
                    ),
                );
                for (i, slot) in rows {
                    let load = h.load.get(i).copied().flatten();
                    let freq = h.mhz.get(i).copied().flatten();
                    let text = format!(
                        "G{}  C{:02}  L{:02}    {}    {}",
                        slot.group,
                        slot.core,
                        slot.index,
                        metric(load.map(|v| format!("{v:.1}")), "%"),
                        metric(freq, "MHz")
                    );
                    if let Some(v) = load {
                        ui.add(
                            egui::ProgressBar::new(v / 100.)
                                .fill(egui::Color32::from_rgb(25, 92, 90))
                                .text(text),
                        );
                    } else {
                        ui.label(text);
                    }
                }
            }
            ui.label("MHz = Windows CurrentMhz. Class load is the mean across logical processors.");
            history_named(ui, &s.history, "CPU HISTORY");
        });
    ui.collapsing("Memory   /   physical & commit", |ui| {
        if s.host_stale() {
            ui.label("Stale memory readings");
            return;
        }
        let Some(h) = &s.details else {
            ui.label("N/A");
            return;
        };
        ui.label(format!(
            "Physical used / total  ·  {}",
            memory(Some((s.host.ram_used_bytes, s.host.ram_total_bytes))).1
        ));
        ui.label(format!(
            "Available  ·  {}",
            h.available.map(amount).unwrap_or_else(|| "N/A".into())
        ));
        if let Some((n, l)) = h.commit {
            let ratio = n as f32 / l as f32;
            ui.label(format!("Commit / limit  ·  {} / {}", amount(n), amount(l)));
            ui.add(
                egui::ProgressBar::new(ratio.min(1.))
                    .text(format!("{:.1}% committed", ratio * 100.)),
            );
            ui.label(format!(
                "Commit headroom  ·  {}",
                amount(l.saturating_sub(n))
            ));
        } else {
            ui.label("Commit N/A");
        }
        history_named(ui, &s.ram_history, "RAM HISTORY");
    });
    ui.collapsing("NVIDIA   /   device diagnostics", |ui| {
        let Some(inv) = s.adapters.as_ref().filter(|x| {
            x.at.elapsed().as_secs() < limit
                && s.gpu_state() == State::Available
                && !x.rows.is_empty()
        }) else {
            ui.label("Diagnostics unavailable or stale");
            return;
        };
        let key = ui.scope_id().with(("device", s.session, s.generation));
        let mut choice = ui
            .data(|d| d.get_temp::<usize>(key))
            .unwrap_or(inv.rows[0].slot);
        ui.horizontal_wrapped(|ui| {
            for row in &inv.rows {
                ui.selectable_value(&mut choice, row.slot, format!("Adapter {}", row.slot + 1));
            }
        });
        ui.data_mut(|d| d.insert_temp(key, choice));
        let Some(a) = inv.rows.iter().find(|r| r.slot == choice) else {
            ui.label("Selected adapter unavailable");
            return;
        };
        ui.colored_label(CYAN, format!("{}  ·  {}", a.model, age(&s.diagnostic)));
        if let Some(err) = a.failure {
            ui.label(format!("{err:?}"));
            return;
        }
        ui.label(format!(
            "Driver {}  ·  {}",
            a.driver.as_deref().unwrap_or("N/A"),
            a.pstate.as_deref().unwrap_or("N/A")
        ));
        ui.label(format!(
            "GPU {}  ·  VRAM {}",
            metric(a.snapshot.usage, "%"),
            memory(a.snapshot.vram).1
        ));
        ui.push_id("secondary", |ui| details(ui, a.snapshot));
        ui.label("Power draw uses the NVML sampling window for this device.");
        for (i, (pct, rpm)) in a.fans.iter().enumerate() {
            ui.label(format!(
                "Fan {}  ·  {}  ·  {}",
                i + 1,
                metric(*pct, "%"),
                metric(*rpm, "RPM")
            ));
        }
        let link = |v: Option<(u32, u32)>| {
            v.map(|(g, w)| format!("Gen {g} ×{w}"))
                .unwrap_or_else(|| "N/A".into())
        };
        ui.label(format!(
            "PCIe active {}  ·  maximum {}",
            link(a.link),
            link(a.maximum)
        ));
        ui.label(format!(
            "Slowdown {}  ·  shutdown {}",
            metric(a.slowdown, "°C"),
            metric(a.shutdown, "°C")
        ));
        ui.label(format!(
            "Encode {}  ·  decode {}",
            metric(a.encoder, "%"),
            metric(a.decoder, "%")
        ));
        ui.label(format!(
            "Clock limits  ·  {}",
            a.reasons.as_deref().unwrap_or("N/A")
        ));
    });
    ui.collapsing("Storage   /   volumes & physical disks", |ui| {
        let Some(d) = s.storage.as_ref().filter(|_| {
            s.disk_stats
                .stamp
                .is_some_and(|t| t.start.elapsed().as_secs() < limit)
        }) else {
            ui.label("Storage unavailable or stale");
            return;
        };
        ui.colored_label(CYAN, "Local volumes  ·  free / capacity for this user");
        if d.volumes.is_empty() || d.checked.is_none_or(|t| t.elapsed().as_secs() > 65) {
            ui.label("N/A");
        } else {
            for (letter, v) in &d.volumes {
                ui.label(format!(
                    "{letter}:   {}",
                    v.map(|(f, t)| format!("{} / {}", amount(f), amount(t)))
                        .unwrap_or_else(|| "N/A".into())
                ));
            }
        }
        ui.colored_label(
            CYAN,
            format!("Physical disks  ·  age {}", age(&s.disk_stats)),
        );
        if d.initializing {
            ui.label("Collecting first rate interval…");
        } else if d.disks.is_empty() {
            ui.label("Performance counters N/A");
        }
        for (disk, v) in &d.disks {
            let field = |i: usize, scale: f64, unit: &str| {
                metric(v[i].map(|x| format!("{:.2}", x * scale)), unit)
            };
            ui.strong(format!("Disk {disk}  ·  {} busy", field(2, 1., "%")));
            ui.label(format!(
                "Read {}  ·  write {}",
                field(0, 1. / 1048576., "MiB/s"),
                field(1, 1. / 1048576., "MiB/s")
            ));
            ui.label(format!(
                "Mean latency R {}  ·  W {}",
                field(3, 1000., "ms"),
                field(4, 1000., "ms")
            ));
        }
        ui.label("Temperature & health  ·  N/A");
    });
}
