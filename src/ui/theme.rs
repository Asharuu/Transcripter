//! Phosphor Terminal Emerald dark theme and embedded application icon loader.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

pub const BG_CANVAS: Color32 = Color32::from_rgb(11, 14, 12); // #0b0e0c
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(14, 19, 16); // #0e1310
pub const BG_SURFACE: Color32 = Color32::from_rgb(16, 22, 18); // #101612
pub const BG_SELECTED: Color32 = Color32::from_rgb(15, 44, 28); // #0f2c1c

pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(28, 38, 31); // #1c261f
pub const BORDER_CONTROL: Color32 = Color32::from_rgb(40, 55, 46); // #28372e

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(224, 242, 229); // #e0f2e5
pub const TEXT_BRIGHT: Color32 = Color32::from_rgb(241, 245, 249); // #f1f5f9
pub const TEXT_MUTED: Color32 = Color32::from_rgb(143, 173, 150); // #8fad96
pub const TEXT_DIM: Color32 = Color32::from_rgb(95, 126, 104); // #5f7e68

pub const EMERALD_DARK: Color32 = Color32::from_rgb(5, 150, 105); // #059669
pub const EMERALD: Color32 = Color32::from_rgb(16, 185, 129); // #10b981
pub const EMERALD_BRIGHT: Color32 = Color32::from_rgb(52, 211, 153); // #34d399

pub const AMBER_DARK: Color32 = Color32::from_rgb(217, 119, 6); // #d97706
pub const AMBER_BRIGHT: Color32 = Color32::from_rgb(251, 191, 36); // #fbbf24

pub const CRIMSON_BG: Color32 = Color32::from_rgb(41, 13, 13); // #290d0d
pub const CRIMSON: Color32 = Color32::from_rgb(220, 38, 38); // #dc2626
pub const CRIMSON_BRIGHT: Color32 = Color32::from_rgb(252, 165, 165); // #fca5a5

pub const SPEAKER_SWATCHES: &[(&str, [u8; 3])] = &[
    ("Emerald", [52, 211, 153]),
    ("Amber", [251, 191, 36]),
    ("Sky", [56, 189, 248]),
    ("Violet", [167, 139, 250]),
    ("Rose", [251, 113, 133]),
    ("Teal", [45, 212, 191]),
];

pub const EMBEDDED_ICON_PNG: &[u8] = include_bytes!("../../assets/icon.png");

/// Decode embedded PNG into RGBA bytes + dimensions for both `egui::IconData` and `tray_icon::Icon`.
pub fn load_embedded_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(EMBEDDED_ICON_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

pub fn load_egui_icon() -> Option<egui::IconData> {
    let (rgba, width, height) = load_embedded_icon_rgba()?;
    Some(egui::IconData {
        rgba,
        width,
        height,
    })
}

pub fn apply_phosphor_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.window_fill = BG_CANVAS;
    visuals.panel_fill = BG_CANVAS;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.extreme_bg_color = Color32::from_rgb(9, 12, 10);
    visuals.code_bg_color = BG_SURFACE;

    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_CONTROL);
    visuals.window_corner_radius = CornerRadius::same(6);
    visuals.menu_corner_radius = CornerRadius::same(6);

    visuals.selection.bg_fill = BG_SELECTED;
    visuals.selection.stroke = Stroke::new(1.0_f32, EMERALD);
    visuals.hyperlink_color = EMERALD_BRIGHT;

    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(20, 28, 22);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(20, 28, 22);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_CONTROL);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(31, 44, 36);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(31, 44, 36);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, EMERALD_BRIGHT);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, EMERALD);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);

    visuals.widgets.active.bg_fill = BG_SELECTED;
    visuals.widgets.active.weak_bg_fill = BG_SELECTED;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, EMERALD_BRIGHT);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);

    visuals.widgets.open.bg_fill = Color32::from_rgb(24, 35, 26);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, EMERALD_BRIGHT);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, EMERALD);
    visuals.widgets.open.corner_radius = CornerRadius::same(4);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.scroll.bar_width = 7.0;
    ctx.set_style(style);
}
