//! Native GL smoke test. Reads only this viewport; no images are stored.
use eframe::egui;
use ferrum_core::{
    engine::Engine,
    ui::{
        dashboard::{dashboard, Page},
        theme,
    },
};
use std::time::{Duration, Instant};
struct Check {
    engine: Engine,
    started: Instant,
    step: usize,
    waiting: bool,
    capture: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<egui::ColorImage>>>>,
    settle: u8,
}
impl eframe::App for Check {
    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        assert!(
            self.started.elapsed() < Duration::from_secs(30),
            "native smoke timeout"
        );
        let sample = self.engine.snapshot();
        if self.waiting {
            let capture = self.capture.lock().unwrap().take();
            if let Some(image) = capture {
                let background = image
                    .pixels()
                    .iter()
                    .filter(|&&p| p == theme::BACKGROUND)
                    .count();
                let ink = image
                    .pixels()
                    .iter()
                    .filter(|p| p.r() > 110 && p.g() > 110 && p.b() > 110)
                    .count();
                assert!(background > image.pixels().len() / 10 && ink > 500);
                println!(
                    "pass {} scale {} size {:?} bright pixels {} GPU {:?}",
                    self.step + 1,
                    ctx.pixels_per_point(),
                    image.resolution(),
                    ink,
                    sample.gpu_state()
                );
                self.step += 1;
                self.waiting = false;
                self.settle = 0;
                if self.step == 12 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            }
        }
        if self.step >= 12 {
            return;
        }
        let mut page = [Page::Core, Page::Hardware, Page::Engine, Page::Game][self.step % 4];
        let zoom = [1., 1.25, 1.5][self.step / 4];
        if self.settle == 0 {
            ctx.set_zoom_factor(zoom);
        }
        theme::canvas().show(root, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                dashboard(
                    ui,
                    &mut page,
                    &sample,
                    frame.info().cpu_usage.map(|v| v as f64 * 1000.),
                );
                if page == Page::Game {
                    ferrum_core::ui::scope::Scope::default().ui(ui)
                }
            });
        });
        self.settle = self.settle.saturating_add(1);
        if self.settle >= 3 && !self.waiting && sample.host.cpu_usage.is_some() {
            assert!((ctx.zoom_factor() - zoom).abs() < 0.01);
            self.waiting = true;
            let out = self.capture.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |img| *out.lock().unwrap() = Some(img)),
            ));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}
fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([780., 760.]),
        ..Default::default()
    };
    eframe::run_native(
        "Ferrum native smoke",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(Check {
                engine: Engine::spawn({
                    let ctx = cc.egui_ctx.clone();
                    move || ctx.request_repaint()
                })?,
                started: Instant::now(),
                step: 0,
                waiting: false,
                capture: Default::default(),
                settle: 0,
            }))
        }),
    )
}
