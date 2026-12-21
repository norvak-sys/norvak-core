use eframe::egui;
use ferrum_core::{
    engine::Sample,
    ui::{
        dashboard::{dashboard, Page},
        theme,
    },
};
struct Render {
    fusion: bool,
    page: Page,
}
impl eframe::App for Render {
    fn ui(&mut self, root: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        theme::canvas().show(root, |ui| {
            if self.fusion {
                dashboard(ui, &mut self.page, &Sample::default(), None);
            } else {
                ui.label("Renderer baseline");
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}
fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([780., 760.]),
        ..Default::default()
    };
    eframe::run_native(
        "Ferrum renderer probe",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(Render {
                fusion: std::env::args().nth(1).as_deref() == Some("E"),
                page: Page::Core,
            }))
        }),
    )
}
