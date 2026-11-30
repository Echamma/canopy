//! Canopy Night's controls: pills, icon buttons, the one filled action per screen, quiet buttons and list rows.

use crate::paint::{Icon, icon, leaf};
use crate::theme::{Accent, Mood, color, font};
use egui::{Align2, Color32, CursorIcon, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, vec2};

fn galley_width(ui: &Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), font, color::INK).size().x
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), radius + 2, Stroke::new(2.0, color::LEAF), StrokeKind::Outside);
    }
}

/// Tells screen readers what a button says, and whether it's on when it can be.
fn name_button(ui: &Ui, response: &Response, label: &str, on: bool) {
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        if on { egui::WidgetInfo::selected(egui::Role::Button, enabled, true, label) } else { egui::WidgetInfo::labeled(egui::Role::Button, enabled, label) }
    });
}

/// A 30 px pill: veil fill, hairline edge, an optional leaf for an app or space, and a selected state.
pub fn pill(ui: &mut Ui, text: &str, accent: Option<Accent>, selected: bool) -> Response {
    let font = if selected { font::bold(14.0) } else { font::ui(14.0) };
    let width = galley_width(ui, text, font.clone()) + 20.0 + if accent.is_some() { 22.0 } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let fill = if selected { color::VEIL_STRONG } else if response.hovered() { color::VEIL_HOVER } else { color::VEIL };
    let painter = ui.painter();
    painter.rect_filled(rect, 8, fill);
    painter.rect_stroke(rect, 8, Stroke::new(1.0, color::HAIRLINE), StrokeKind::Inside);
    let mut x = rect.left() + 10.0;
    if let Some(accent) = accent {
        leaf(painter, Rect::from_center_size(egui::pos2(x + 7.0, rect.center().y), Vec2::splat(14.0)), accent.color());
        x += 22.0;
    }
    let ink = if selected || response.hovered() { color::INK } else { color::INK_SOFT };
    painter.text(egui::pos2(x, rect.center().y), Align2::LEFT_CENTER, text, font, ink);
    focus_ring(ui, &response, rect, 8);
    name_button(ui, &response, text, selected);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A 30 px square icon button. `pressed` shows a toggle that is on.
pub fn icon_button(ui: &mut Ui, which: Icon, label: &str, pressed: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    let painter = ui.painter();
    if pressed {
        painter.rect_filled(rect, 8, color::SELECT_FILL);
        painter.rect_stroke(rect, 8, Stroke::new(1.0, color::SELECT_LINE), StrokeKind::Inside);
    } else if response.hovered() {
        painter.rect_filled(rect, 8, color::VEIL_HOVER);
    }
    let ink = if pressed { color::SELECT_INK } else if response.hovered() { color::INK } else { color::INK_SOFT };
    icon(painter, Rect::from_center_size(rect.center(), Vec2::splat(16.0)), which, ink);
    focus_ring(ui, &response, rect, 8);
    name_button(ui, &response, label, pressed);
    let label = label.to_owned();
    response.on_hover_text(label).on_hover_cursor(CursorIcon::PointingHand)
}

/// The one filled button on a screen: amber in ember, green in tide.
pub fn primary_button(ui: &mut Ui, text: &str, mood: Mood) -> Response {
    let width = galley_width(ui, text, font::bold(15.0)) + 36.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
    let fill = match (mood, response.hovered()) {
        (Mood::Ember, false) => color::WARM_FILL,
        (Mood::Ember, true) => color::WARM_FILL_HOVER,
        (Mood::Tide, false) => color::CTA,
        (Mood::Tide, true) => color::CTA_HOVER,
    };
    ui.painter().rect_filled(rect, 10, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font::bold(15.0), color::INK);
    focus_ring(ui, &response, rect, 10);
    name_button(ui, &response, text, false);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A small outlined button for secondary actions ("Add files", "Try again").
pub fn quiet_button(ui: &mut Ui, text: &str, which: Option<Icon>) -> Response {
    let width = galley_width(ui, text, font::ui(14.0)) + 24.0 + if which.is_some() { 20.0 } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 8, color::VEIL_HOVER);
    }
    painter.rect_stroke(rect, 8, Stroke::new(1.0, color::HAIRLINE_STRONG), StrokeKind::Inside);
    let mut x = rect.left() + 12.0;
    if let Some(which) = which {
        icon(painter, Rect::from_center_size(egui::pos2(x + 7.0, rect.center().y), Vec2::splat(14.0)), which, color::INK);
        x += 20.0;
    }
    painter.text(egui::pos2(x, rect.center().y), Align2::LEFT_CENTER, text, font::ui(14.0), color::INK);
    focus_ring(ui, &response, rect, 8);
    name_button(ui, &response, text, false);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A caption-sized label over a group ("Projects", "Files").
pub fn section_label(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(font::ui(12.0)).color(color::INK_MUTED));
}

/// A two-line list row with a leading mark: the sidebar's projects and files.
pub struct Row<'a> {
    pub title: &'a str,
    pub detail: &'a str,
    pub mark: RowMark,
    pub highlighted: bool,
}

pub enum RowMark {
    Leaf(Accent),
    Icon(Icon),
}

impl Row<'_> {
    pub fn show(self, ui: &mut Ui) -> Response {
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 46.0), Sense::click_and_drag());
        let painter = ui.painter();
        let fill = if self.highlighted { color::SELECT_FILL } else if response.hovered() { color::VEIL_HOVER } else { color::VEIL };
        painter.rect_filled(rect, 8, fill);
        if self.highlighted {
            painter.rect_stroke(rect, 8, Stroke::new(1.0, color::SELECT_LINE), StrokeKind::Inside);
        }
        let mark = Rect::from_center_size(egui::pos2(rect.left() + 18.0, rect.center().y), Vec2::splat(16.0));
        match self.mark {
            RowMark::Leaf(accent) => leaf(painter, mark, accent.color()),
            RowMark::Icon(which) => icon(painter, mark, which, color::INK_SOFT),
        }
        let text_left = rect.left() + 36.0;
        let clip = Rect::from_min_max(egui::pos2(text_left, rect.top()), egui::pos2(rect.right() - 8.0, rect.bottom()));
        let painter = painter.with_clip_rect(clip);
        painter.text(egui::pos2(text_left, rect.center().y - 1.0), Align2::LEFT_BOTTOM, self.title, font::ui(14.0), color::INK);
        painter.text(egui::pos2(text_left, rect.center().y + 2.0), Align2::LEFT_TOP, self.detail, font::ui(12.0), color::INK_MUTED);
        focus_ring(ui, &response, rect, 8);
        response
    }
}

/// Human-sized bytes: 820 KB, 45.8 MB.
pub fn format_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", b / 1024.0 / 1024.0 / 1024.0)
    }
}

/// Text in one of Canopy's colors, for labels that aren't controls.
pub fn muted(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into()).color(color::INK_MUTED)
}

pub const TRANSPARENT: Color32 = Color32::TRANSPARENT;

/// Makes a row that senses drags (like `Row`) the source of a drag carrying `payload`. egui's `dnd_drag_source` would
/// lay a drag-only widget over the row, and egui's hit test drops every click under a drag-only widget, so the row's
/// double-clicks, right-click menu and buttons would never fire. While dragged, `label` follows the pointer.
pub fn drag_source<P: std::any::Any + Send + Sync>(ui: &Ui, response: &Response, payload: impl FnOnce() -> P, label: &str) {
    if !response.dragged() {
        if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        return;
    }
    egui::DragAndDrop::set_payload(ui.ctx(), payload());
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    if let Some(at) = ui.ctx().pointer_interact_pos() {
        egui::Area::new(response.id.with("dragged")).order(egui::Order::Tooltip).fixed_pos(at + vec2(14.0, 10.0)).interactable(false).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(label));
        });
    }
}

/// The form for Canopy's shared settings (`canopy_core::settings`): the GIPHY, Pixabay and Freesound keys and the
/// sound, picture and video folders. Canopy's Settings dialog shows it, and StreamCuts' Codex settings when it runs
/// alone. Whether anything changed (the caller saves).
pub fn shared_settings_ui(ui: &mut Ui, settings: &mut canopy_core::settings::Settings) -> bool {
    let before = settings.clone();
    egui::Grid::new("canopy-shared-settings").num_columns(2).spacing(egui::vec2(10.0, 8.0)).show(ui, |ui| {
        for (label, key, hint) in [
            ("GIPHY key", &mut settings.giphy_key, "for GIFs and stickers"),
            ("Pixabay key", &mut settings.pixabay_key, "for pictures and stock video"),
            ("Freesound key", &mut settings.freesound_key, "for sound effects"),
        ] {
            ui.label(label);
            ui.add(egui::TextEdit::singleline(key).password(true).hint_text(hint).desired_width(260.0));
            ui.end_row();
        }
        for (label, folder, title) in [
            ("Sound folder", &mut settings.sounds, "Your sound effects folder"),
            ("Pictures folder", &mut settings.pictures, "Your pictures folder"),
            ("Videos folder", &mut settings.videos, "Your videos folder"),
        ] {
            ui.label(label);
            ui.horizontal(|ui| {
                let shown = folder.as_ref().map_or("None".to_string(), |p| p.display().to_string());
                ui.add(egui::Label::new(muted(shown)).truncate()).on_hover_text(folder.as_ref().map_or(String::new(), |p| p.display().to_string()));
                if ui.button("Choose…").clicked() {
                    let mut dialog = rfd::FileDialog::new().set_title(title);
                    if let Some(dir) = folder.as_ref().filter(|d| d.is_dir()) {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(dir) = dialog.pick_folder() {
                        *folder = Some(dir);
                    }
                }
                if folder.is_some() && ui.button("Clear").clicked() {
                    *folder = None;
                }
            });
            ui.end_row();
        }
    });
    ui.add_space(4.0);
    ui.label(muted("Codex in StreamCuts looks in your folders first and uses the keys only when nothing there fits. Keys stay on this computer, in Canopy's own settings, for every space."));
    *settings != before
}
