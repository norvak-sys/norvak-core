use eframe::egui;

pub const BACKGROUND: egui::Color32 = egui::Color32::from_rgb(12, 16, 22);

pub const PANEL: egui::Color32 = egui::Color32::from_rgb(21, 27, 35);

pub const ORANGE: egui::Color32 = egui::Color32::from_rgb(249, 115, 22);

pub const CYAN: egui::Color32 = egui::Color32::from_rgb(45, 212, 191);

pub const PURPLE: egui::Color32 = egui::Color32::from_rgb(167, 139, 250);

pub const BLUE: egui::Color32 = egui::Color32::from_rgb(96, 165, 250);

pub const MUTED: egui::Color32 = egui::Color32::from_rgb(145, 155, 170);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = PANEL;
    visuals.selection.bg_fill = egui::Color32::from_rgb(99, 49, 18);
    visuals.override_text_color = Some(egui::Color32::from_rgb(232, 237, 245));
    visuals.extreme_bg_color = BACKGROUND;

    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(12.0, 10.0);
    ctx.set_global_style(style);
}

pub fn canvas() -> egui::CentralPanel {
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BACKGROUND).inner_margin(18.0))
}

#[test]
fn dark_after_system_theme_changes() {
    let ctx = egui::Context::default();
    apply(&ctx);
    for theme in [egui::Theme::Light, egui::Theme::Dark, egui::Theme::Light] {
        let input = egui::RawInput {
            system_theme: Some(theme),
            ..Default::default()
        };
        let output = crate::ui::theme::test_frame(&ctx, input, |root| {
            assert_eq!(ctx.theme(), egui::Theme::Dark);
            assert_eq!(ctx.global_style().visuals.panel_fill, BACKGROUND);
            canvas().show(root, |_| {});
        });
        assert!(output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,egui::Shape::Rect(r) if r.fill==BACKGROUND)));
    }
}

#[test]
fn label_contrast_on_graphite() {
    fn luminance(c: egui::Color32) -> f32 {
        let linear = |x: u8| {
            let s = f32::from(x) / 255.;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    }
    for bg in [BACKGROUND, PANEL] {
        for ink in [MUTED, ORANGE, CYAN, PURPLE, BLUE] {
            assert!((luminance(ink) + 0.05) / (luminance(bg) + 0.05) >= 4.5);
        }
    }
}

#[cfg(test)]
pub fn test_frame(
    ctx: &egui::Context,
    input: egui::RawInput,
    render: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut frame = ctx.run_ui(input, render);
    // Headless layout tests have no texture uploader.
    frame.textures_delta.clear();
    frame
}
