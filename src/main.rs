#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod tray;
use eframe::egui;
use ferrum_core::{
    engine::Engine,
    rc1::Runtime,
    ui::{
        dashboard::{dashboard, Page},
        theme::*,
    },
};
use std::sync::{Arc, Mutex};
fn main() -> eframe::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    // SAFETY: process-local search policy before any worker or dashboard starts.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        std::process::exit(20)
    }
    let mut args = std::env::args_os().skip(1);
    let background = match args.next() {
        None => false,
        Some(a) if a == "--tray" && args.next().is_none() => true,
        _ => return Ok(()),
    };
    let owner = match tray::Tray::create(background) {
        Ok(Some(t)) => Some(t),
        Ok(None) => return Ok(()),
        Err(_) if background => std::process::exit(21),
        Err(_) => None,
    };
    let shared = Arc::new(Mutex::new(None::<egui::Context>));
    let wake = shared.clone();
    let mut engine = Engine::spawn(move || {
        let ctx = wake.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(c) = ctx {
            c.request_repaint()
        }
    })
    .and_then(Runtime::attach);
    if background {
        let Ok(e) = &mut engine else {
            drop(owner);
            std::process::exit(22)
        };
        if !owner.as_ref().is_some_and(|t| t.wait()) {
            // A saved opt-in may already have launched the export worker.
            e.shutdown();
            // No GUI event loop remains. Drain the actual worker report.
            while !e.owner.shutdown_finished() {
                e.update();
                std::thread::park_timeout(std::time::Duration::from_millis(50));
            }
            return Ok(());
        }
    }
    let has_tray = owner.is_some();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(egui::IconData {
                rgba: include_bytes!(concat!(env!("OUT_DIR"), "/icon.rgba")).to_vec(),
                width: 64,
                height: 64,
            })
            .with_inner_size([780.0, 760.0])
            .with_min_inner_size([380.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Ferrum Core",
        options,
        Box::new(move |cc| {
            tray::attach(&cc.egui_ctx);
            *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(cc.egui_ctx.clone());
            apply(&cc.egui_ctx);
            Ok(Box::new(FerrumCoreApp {
                engine,
                settings: false,
                confirm: false,
                quitting: false,
                hidden: false,
                has_tray,
                page: Page::Core,
                scope: Default::default(),
                retry_error: None,
            }))
        }),
    )
}
fn start(ctx: &egui::Context) -> std::io::Result<Runtime> {
    let repaint = ctx.clone();
    Engine::spawn(move || repaint.request_repaint()).and_then(Runtime::attach)
}
struct FerrumCoreApp {
    engine: std::io::Result<Runtime>,
    settings: bool,
    confirm: bool,
    quitting: bool,
    hidden: bool,
    has_tray: bool,
    page: Page,
    scope: ferrum_core::ui::scope::Scope,
    retry_error: Option<String>,
}

impl FerrumCoreApp {
    fn begin_shutdown(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.confirm = false;
        if let Ok(engine) = &mut self.engine {
            engine.shutdown()
        }
        ctx.request_repaint();
    }
}
impl eframe::App for FerrumCoreApp {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        use tray::Action::*;
        let closing = ctx.input(|i| i.viewport().close_requested());
        if let Ok(engine) = &mut self.engine {
            self.scope.service(&mut engine.owner);
            engine.update();
            if engine.stopping || self.scope.pending() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        if self.quitting {
            let finished = self
                .engine
                .as_ref()
                .map_or(true, |e| e.owner.shutdown_finished());
            if finished && !self.scope.active() && !self.scope.busy() {
                if !closing {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            } else {
                if closing {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            return;
        }
        let mut action = tray::next();
        if closing && !self.quitting {
            if self.has_tray && tray::keep() && action != Some(Quit) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                action = Some(Hide);
            } else {
                action = Some(Quit);
            }
        }
        if action == Some(Quit) {
            if self.scope.busy() || self.scope.needs_review() {
                if closing {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                self.confirm = true;
                self.page = Page::Game;
                action = Some(Show);
            } else {
                if closing {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                self.begin_shutdown(ctx);
                return;
            }
        }
        match action {
            Some(cmd @ (Show | System | Telemetry | Login | Settings)) => {
                self.settings = matches!(cmd, Settings | Login);
                match cmd {
                    System => self.page = Page::Core,
                    Telemetry => self.page = Page::Engine,
                    _ => {}
                }
                self.hidden = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            Some(Hide) => {
                self.hidden = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            _ => {}
        }
        if let Ok(engine) = &mut self.engine {
            engine.set_visible(
                !self.hidden && !ctx.input(|i| i.viewport().minimized.unwrap_or(false)),
            );
        }
    }
    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.quitting {
            canvas().show(root, |ui| {
                ui.label("Ferrum beendet Aufnahme und Export …");
            });
            return;
        }
        if self.settings && !self.confirm {
            egui::Window::new("Ferrum · Einstellungen")
                .open(&mut self.settings)
                .default_width(430.)
                .show(ctx, |ui| {
                    let mut keep = tray::keep();
                    if ui.checkbox(&mut keep,"Beim Schließen im Hintergrund weiterlaufen").changed() {
                        tray::set_keep(keep);
                    }
                    ui.label("Wird für den nächsten Start gespeichert. Eine laufende Aufzeichnung behält das Gaming-Profil.");
                    ui.heading("Mit Windows starten");
                    ui.label("J04 · Freigabe ausstehend. Die Benutzerverknüpfung wird separat über das geprüfte Einrichtungsskript verwaltet. Hier erfolgt keine Aktivierung.");
                    ui.heading("Lokaler Export · J04SIG2");
                    ui.label("Explizite Aktivierung gilt auch beim nächsten Start.");
                    if let Ok(e) = &mut self.engine {
                        if !e.paired(){ui.label("J04 nicht eingerichtet · Export gesperrt");}
                        ui.label(
                            e.directory
                                .as_ref()
                                .map(|d| d.display().to_string())
                                .unwrap_or_else(|| "Kein Zielverzeichnis ausgewählt".into()),
                        );
                        if e.exporting {
                            if ui.add_enabled(!e.stopping, egui::Button::new("Export stoppen")).clicked() {
                                e.disable();
                            }
                        } else if ui.add_enabled(e.paired(), egui::Button::new("Export dauerhaft aktivieren")).clicked() {
                            if let Err(err) = e.enable() {
                                e.message = format!("Export nicht gestartet · {err}");
                            }
                        }
                        ui.label(&e.message);
                    }
                });
        }
        if self.confirm {
            egui::Window::new("Game Scope · Beenden")
                .collapsible(false)
                .show(ctx, |ui| {
                    if self.scope.busy() {
                        ui.label("Dateivorgang läuft. Bitte Abschluss abwarten.");
                        self.page = Page::Game;
                    } else {
                        if self.scope.active() {
                            ui.label("Aufzeichnung läuft.");
                        }
                        if ui.button("Zurück zu Game Scope und speichern").clicked() {
                            if let Ok(engine) = &self.engine {
                                self.scope.finish_recording(&engine.owner);
                            }
                            self.page = Page::Game;
                            self.confirm = false;
                        }
                        if ui
                            .button(if self.scope.needs_review() {
                                "Ungespeicherte Aufnahme verwerfen und beenden"
                            } else {
                                "Beenden"
                            })
                            .clicked()
                        {
                            self.begin_shutdown(ctx);
                        }
                    }
                    if ui.button("Abbrechen").clicked() {
                        self.confirm = false;
                    }
                });
        }
        if self.quitting || self.confirm {
            return;
        }
        let engine = match &mut self.engine {
            Ok(engine) => engine,
            Err(error) => {
                let retry = canvas().show(root, |ui| {
                    ui.heading("Ferrum Core");
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        ui.colored_label(ORANGE, "Telemetry already active in this Windows session.");
                        ui.label("Close the other dashboard or stop Ferrum Headless with Ctrl+C before retrying.");
                    } else {
                        ui.colored_label(ORANGE, format!("Engine startup failed · {error}"));
                    }
                    ui.button("Retry startup").clicked()
                }).inner;
                if retry {
                    self.engine = start(ctx);
                    ctx.request_repaint();
                }
                return;
            }
        };
        let sample = engine.snapshot();
        if minimized {
            return;
        }
        let frame_ms = frame.info().cpu_usage.map(|v| v as f64 * 1000.);
        ctx.request_repaint_after(std::time::Duration::from_secs(3));
        canvas().show(root, |ui| {
            if self.has_tray && ui.small_button("Hide to tray").clicked() {
                tray::signal(tray::Action::Hide);
            }
            if ui.small_button("Einstellungen · Export").clicked() {
                self.settings = true;
            }
            if let Some(err) = tray::keep_error() {
                engine.persistence_error =
                    Some(format!("Tray-Einstellung nicht gespeichert · {err}"));
            }
            if let Some(msg) = &engine.persistence_error {
                ui.colored_label(ORANGE, msg);
            }
            if engine.exporting {
                ui.label(if engine.stopping {
                    "Export endet …"
                } else {
                    "J04SIG2 · Export eingeschaltet"
                });
            } else if !engine.message.is_empty() {
                ui.label(&engine.message);
            }
            if engine.stopped() {
                ui.colored_label(ORANGE, "Telemetry stopped. Restart Ferrum Core.");
            }
            if engine.gpu_finished() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(ORANGE, "GPU worker stopped");
                    if ui.button("Reconnect GPU").clicked() {
                        self.retry_error = engine.reconnect().err().map(|e| e.to_string());
                        ctx.request_repaint();
                    }
                    if let Some(error) = &self.retry_error {
                        ui.label(error);
                    }
                });
            } else if sample.gpu_state() == ferrum_core::engine::State::Stale {
                ui.colored_label(
                    ORANGE,
                    "GPU worker active · delayed or blocked · waiting for driver",
                );
            } else if sample.graphics.count > 0
                && sample.state == ferrum_core::engine::State::Initializing
            {
                ui.label("Reconnecting GPU…");
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                dashboard(ui, &mut self.page, &sample, frame_ms);
                if self.page == Page::Game {
                    self.scope.ui_with(ui, Some(&mut engine.owner))
                }
            });
        });
    }
}
