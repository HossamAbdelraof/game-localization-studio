//! Look shared by the lab and the installer.
use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily};

pub const OK: Color32 = Color32::from_rgb(94, 201, 140);
pub const WARN: Color32 = Color32::from_rgb(240, 190, 90);
pub const MUTED: Color32 = Color32::from_rgb(145, 160, 186);

/// Install the Arabic font and the dark theme. Call once at startup.
pub fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "amiri_arabic".to_owned(),
        FontData::from_static(include_bytes!("../../../fonts/Amiri-Regular.ttf")).into(),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.entry(family).or_default().insert(0, "amiri_arabic".to_owned());
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(12.0, 10.0);
        style.spacing.button_padding = egui::vec2(14.0, 9.0);
        let visuals = &mut style.visuals;
        visuals.window_fill = Color32::from_rgb(15, 23, 38);
        visuals.panel_fill = Color32::from_rgb(15, 23, 38);
        visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(23, 34, 53);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(27, 43, 67);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(27, 43, 67);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(42, 64, 96);
        visuals.widgets.active.bg_fill = Color32::from_rgb(55, 91, 143);
        visuals.selection.bg_fill = Color32::from_rgb(74, 132, 220);
        visuals.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(226, 234, 247);
        visuals.widgets.inactive.fg_stroke.color = Color32::from_rgb(195, 207, 226);
    });
}
