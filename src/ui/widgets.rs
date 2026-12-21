use super::theme::*;
use eframe::egui;

pub fn gauge(
    ui: &mut egui::Ui,
    label: &str,
    value: Option<f32>,
    detail: &str,
    color: egui::Color32,
) {
    let width = ui.available_width();

    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 175.0), egui::Sense::hover());

    let painter = ui.painter();

    painter.rect_filled(rect, 8.0, PANEL);

    painter.text(
        rect.center_top() + egui::vec2(0.0, 18.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(13.0),
        MUTED,
    );

    let center = rect.center() + egui::vec2(0.0, 2.0);

    let ratio = value.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0;

    const SEGMENTS: usize = 32;

    for i in 0..SEGMENTS {
        let angle = (135.0 + i as f32 * 270.0 / (SEGMENTS - 1) as f32).to_radians();

        let direction = egui::vec2(angle.cos(), angle.sin());

        let active = value.is_some() && (i + 1) as f32 / SEGMENTS as f32 <= ratio;

        let stroke_color = if active {
            color
        } else {
            egui::Color32::from_rgb(48, 57, 68)
        };

        painter.line_segment(
            [center + direction * 43.0, center + direction * 54.0],
            egui::Stroke::new(4.0_f32, stroke_color),
        );
    }

    let text = value
        .map(|v| format!("{v:.0}%"))
        .unwrap_or_else(|| "N/A".to_string());

    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label} {text} {detail}"))
    });
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(30.0),
        color,
    );

    painter.text(
        rect.center_bottom() - egui::vec2(0.0, 17.0),
        egui::Align2::CENTER_CENTER,
        detail,
        egui::FontId::proportional(12.0),
        MUTED,
    );
}
type Reading<'a> = (&'a str, Option<f32>, &'a str, egui::Color32);
pub fn fusion(ui: &mut egui::Ui, readings: &[Reading<'_>; 4]) {
    let wide = ui.available_width() >= 540.;
    egui::Frame::NONE
        .fill(PANEL)
        .corner_radius(10.)
        .inner_margin(14.)
        .show(ui, |ui| {
            let ring = |ui: &mut egui::Ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(244., 244.), egui::Sense::hover());
                let center = rect.center();
                let p = ui.painter();
                for (i, &(_, value, _, color)) in readings.iter().enumerate() {
                    let radius = 109. - i as f32 * 15.;
                    for j in 0..80 {
                        let a = (120. + 300. * j as f32 / 79.).to_radians();
                        let v = egui::vec2(a.cos(), a.sin());
                        let active = value.is_some_and(|x| x * 0.8 > j as f32);
                        let ink = if active {
                            color
                        } else {
                            egui::Color32::from_rgb(50, 60, 74)
                        };
                        p.line_segment(
                            [center + v * (radius - 8.), center + v * radius],
                            egui::Stroke::new(3_f32, ink),
                        );
                    }
                }
                p.text(
                    center,
                    egui::Align2::CENTER_CENTER,
                    "Fe",
                    egui::FontId::proportional(44.),
                    ORANGE,
                );
                p.text(
                    center + egui::vec2(0., 78.),
                    egui::Align2::CENTER_CENTER,
                    "FUSION",
                    egui::FontId::monospace(13.),
                    MUTED,
                );
            };
            let legend = |ui: &mut egui::Ui| {
                ui.set_width(ui.available_width());
                for (i, &(label, value, detail, color)) in readings.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("0{}  {label}", i + 1))
                                .monospace()
                                .size(16.)
                                .color(color),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(
                                    value.map_or_else(|| "N/A".into(), |x| format!("{x:.0}%")),
                                )
                                .size(21.)
                                .strong(),
                            );
                        });
                    });
                    ui.colored_label(MUTED, detail);
                }
            };
            if wide {
                ui.horizontal(|ui| {
                    ring(ui);
                    ui.vertical(legend);
                });
            } else {
                ui.vertical_centered(ring);
                legend(ui);
            }
        });
}
pub fn history(
    ui: &mut egui::Ui,
    points: &std::collections::VecDeque<(std::time::Instant, Option<f32>)>,
) {
    history_named(ui, points, "CPU HISTORY");
}
pub fn history_named(
    ui: &mut egui::Ui,
    points: &std::collections::VecDeque<(std::time::Instant, Option<f32>)>,
    title: &str,
) {
    let span = points
        .front()
        .zip(points.back())
        .map_or(0., |(a, b)| b.0.duration_since(a.0).as_secs_f32());
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(ORANGE, title);
        ui.colored_label(MUTED, format!("{span:.0} s   /   0–100%"));
    });
    let (r, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 74.), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, 5., PANEL);
    p.hline(
        r.x_range(),
        r.center().y,
        egui::Stroke::new(1_f32, egui::Color32::from_gray(55)),
    );
    if let Some((end, _)) = points.back() {
        let mut last = None;
        for &(t, v) in points {
            let point = v.map(|y| {
                egui::pos2(
                    r.right() - r.width() * end.duration_since(t).as_secs_f32() / span.max(1.),
                    r.bottom() - r.height() * y.clamp(0., 100.) / 100.,
                )
            });
            if let (Some(a), Some(b)) = (last, point) {
                p.line_segment([a, b], egui::Stroke::new(2_f32, ORANGE));
            }
            last = point;
        }
    }
}
