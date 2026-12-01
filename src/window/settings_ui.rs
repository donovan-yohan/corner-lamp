use super::*;
use egui::{Button, Color32, Frame, RichText, Stroke, Ui};
use std::ops::RangeInclusive;

const SURFACE: Color32 = Color32::from_rgb(40, 30, 38);
const INK: Color32 = Color32::from_rgb(245, 234, 230);
const MUTED: Color32 = Color32::from_rgb(203, 184, 193);
const AMBER: Color32 = Color32::from_rgb(255, 188, 131);
const SELECTED: Color32 = Color32::from_rgb(83, 51, 40);
const LINE: Color32 = Color32::from_rgb(93, 72, 84);
const ROW: f32 = 28.0;

pub(super) fn frame() -> Frame {
    Frame::new()
        .fill(SURFACE)
        .inner_margin(12)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(8)
}

fn style(ui: &mut Ui) {
    let style = ui.style_mut();
    style.spacing.item_spacing = egui::vec2(7.0, 7.0);
    style.spacing.interact_size.y = ROW;
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
    style.visuals.panel_fill = SURFACE;
    style.visuals.window_fill = SURFACE;
    style.visuals.override_text_color = Some(INK);
    style.visuals.weak_text_color = Some(MUTED);
    style.visuals.extreme_bg_color = Color32::from_rgb(28, 21, 27);
    style.visuals.faint_bg_color = Color32::from_rgb(50, 38, 48);
    style.visuals.selection.bg_fill = SELECTED;
    style.visuals.selection.stroke = Stroke::new(1.0, AMBER);
    let widgets = &mut style.visuals.widgets;
    for (widget, fill) in [
        (&mut widgets.inactive, Color32::from_rgb(56, 43, 53)),
        (&mut widgets.hovered, Color32::from_rgb(73, 53, 65)),
        (&mut widgets.active, SELECTED),
        (&mut widgets.open, SELECTED),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, LINE);
        widget.fg_stroke = Stroke::new(1.0, INK);
        widget.corner_radius = 6.into();
    }
    widgets.active.bg_stroke = Stroke::new(1.0, AMBER);
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
}

fn section(ui: &mut Ui, name: &str) {
    ui.add_space(8.0);
    ui.separator();
    ui.label(RichText::new(name).size(14.0).strong());
}

fn segment(ui: &mut Ui, label: &str, active: bool, width: f32) -> bool {
    let text = RichText::new(label).color(if active { AMBER } else { INK });
    ui.add_sized([width, ROW], Button::selectable(active, text).truncate())
        .clicked()
}

fn color_grid(ui: &mut Ui, key: impl std::hash::Hash + std::fmt::Debug, colors: &mut [u32; 4]) {
    ui.push_id(key, |ui| {
        let columns = if ui.available_width() >= 190.0 { 2 } else { 1 };
        let width = (ui.available_width() - ui.spacing().item_spacing.x * (columns - 1) as f32)
            / columns as f32;
        let roles = ["Base wax", "Middle wax", "Crown wax", "Glass tint"];
        for (row, colors) in colors.chunks_mut(columns).enumerate() {
            ui.horizontal(|ui| {
                for (i, color) in colors.iter_mut().enumerate() {
                    let label = roles[row * columns + i];
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, ROW),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.push_id(label, |ui| {
                                let mut rgb = scene::rgb(*color);
                                if ui
                                    .color_edit_button_srgb(&mut rgb)
                                    .labelled_by(ui.label(label).id)
                                    .changed()
                                {
                                    *color = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
                                }
                            });
                        },
                    );
                }
            });
        }
    });
}

fn slider(ui: &mut Ui, name: &str, value: &mut f32, range: RangeInclusive<f32>, suffix: &str) {
    let control = |ui: &mut Ui, label: egui::Id| {
        ui.spacing_mut().slider_width = (ui.available_width() - 53.0).max(18.0);
        ui.add(
            egui::Slider::new(value, range)
                .step_by(0.01)
                .fixed_decimals(2)
                .suffix(suffix),
        )
        .labelled_by(label);
    };
    if name == "Relative brightness" && ui.available_width() < 223.0 {
        let label = ui.label(name).id;
        control(ui, label);
        return;
    }
    ui.horizontal(|ui| {
        let label_width = if name == "Relative brightness" {
            116.0
        } else {
            78.0
        };
        let label = ui.add_sized(
            [label_width, ROW],
            egui::Label::new(name).halign(egui::Align::Min),
        );
        control(ui, label.id);
    });
}

fn primary(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).color(SURFACE)).fill(AMBER)
}

pub(super) fn show(
    lamp: &mut Lamp,
    ui: &mut Ui,
    window: Option<&Window>,
    full: bool,
    owner: SettingsSurface,
    height: f32,
) -> bool {
    ui.scope(|ui| {
        style(ui);
        let editor = &lamp.solar_editors[owner as usize];
        let editing = editor.editing;
        if editing {
            edit_looks(lamp, ui, owner, height)
        } else {
            ui.label(RichText::new("Settings").size(21.0).strong());
            ui.add_space(2.0);
            egui::ScrollArea::vertical()
                .id_salt("settings-list")
                .auto_shrink([false, false])
                .max_height((height - 86.0).max(45.0))
                .show(ui, |ui| main_settings(lamp, ui, window, full, owner));
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.button("Done").clicked()
            })
            .inner
        }
    })
    .inner
}

fn main_settings(
    lamp: &mut Lamp,
    ui: &mut Ui,
    window: Option<&Window>,
    full: bool,
    owner: SettingsSurface,
) {
    ui.label(RichText::new("Playback").size(14.0).strong());
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
        for mode in Mode::ALL {
            if segment(ui, mode.label(), lamp.playback == mode, width) {
                lamp.set_playback(mode);
            }
        }
    });

    section(ui, "Appearance");
    let previous = lamp.settings;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        for (follow, label) in [(false, "Manual"), (true, "Follow the sun")] {
            if segment(
                ui,
                label,
                lamp.effective_settings().follow_time == follow,
                width,
            ) {
                lamp.choose_palette_mode(follow);
            }
        }
    });
    if !lamp.effective_settings().follow_time {
        let current = PRESETS
            .iter()
            .find(|p| p.colors == lamp.settings.palette)
            .map_or("Custom palette", |p| p.title);
        egui::ComboBox::from_id_salt("manual-presets")
            .width(ui.available_width())
            .selected_text(current)
            .show_ui(ui, |ui| {
                for preset in PRESETS {
                    if ui
                        .selectable_label(preset.title == current, preset.title)
                        .clicked()
                    {
                        lamp.settings.palette = preset.colors;
                    }
                }
            });
        color_grid(ui, "manual", &mut lamp.settings.palette);
    } else if !lamp.solar_clock.configured() {
        ui.label(RichText::new("Fixed local hours").color(MUTED));
    }
    if let Some(err) = &lamp.solar_error {
        ui.colored_label(Color32::LIGHT_RED, err);
    }
    if ui.button("Edit daily looks").clicked() {
        let editor = &mut lamp.solar_editors[owner as usize];
        editor.phase.get_or_insert(SolarPhase::Sunrise);
        editor.editing = true;
        ui.ctx().request_repaint();
    }
    ui.add_space(5.0);
    for (label, value, range) in [
        ("Intensity", &mut lamp.settings.intensity, 0.2..=1.0),
        (
            "Saturation",
            &mut lamp.settings.saturation,
            scene::DEFAULT_SATURATION..=scene::MAX_SATURATION,
        ),
        ("Glow", &mut lamp.settings.glow, 0.0..=scene::MAX_GLOW),
        (
            "Glow spread",
            &mut lamp.settings.glow_spread,
            scene::MIN_GLOW_SPREAD..=scene::MAX_GLOW_SPREAD,
        ),
        ("Motion", &mut lamp.settings.motion, 0.0..=1.5),
    ] {
        slider(ui, label, value, range, "");
    }
    if lamp.settings != previous {
        lamp.appearance.edited(lamp.settings, Instant::now());
    }
    if let Some(err) = &lamp.appearance.error {
        ui.colored_label(Color32::LIGHT_RED, err);
    }
    if let Some(window) = window {
        section(ui, "Display & Startup");
        displays(lamp, ui, window, full);
        if let Some(err) = &lamp.startup_error {
            ui.colored_label(Color32::LIGHT_RED, err);
        }
        if let Some(err) = &lamp.display_error {
            ui.colored_label(Color32::LIGHT_RED, err);
        }
    }
    section(ui, "Desktop Ambient");
    let mut feed = lamp.feed_wanted;
    if ui.checkbox(&mut feed, "Publish lamp colors").changed()
        && lamp.save_startup(lamp.startup.fullscreen_on.clone(), feed)
    {
        lamp.set_feed_enabled(feed);
    }
    if let Some(err) = &lamp.feed_error {
        ui.colored_label(Color32::LIGHT_RED, err);
    }
}

fn displays(lamp: &mut Lamp, ui: &mut Ui, window: &Window, full: bool) {
    let monitors: Vec<_> = window.available_monitors().collect();
    let label = |index: usize, monitor: &MonitorHandle| {
        let size = monitor.size();
        format!(
            "{} · {} · {}×{}",
            index + 1,
            monitor.name().as_deref().unwrap_or("Display"),
            size.width,
            size.height
        )
    };
    let selected = lamp
        .monitor
        .as_ref()
        .and_then(|m| monitors.iter().position(|a| a == m).map(|i| label(i, m)));
    ui.add_enabled_ui(!full, |ui| {
        egui::ComboBox::from_id_salt("display")
            .width(ui.available_width())
            .truncate()
            .selected_text(selected.as_deref().unwrap_or("Current display"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut lamp.monitor, None, "Current display");
                for (i, monitor) in monitors.iter().enumerate() {
                    let name = label(i, monitor);
                    ui.selectable_value(&mut lamp.monitor, Some(monitor.clone()), name.as_str())
                        .on_hover_text(name);
                }
            })
            .response
            .on_hover_text(selected.as_deref().unwrap_or("Current display"));
    });
    if ui
        .button(if full {
            "Exit full screen"
        } else {
            "Full screen"
        })
        .clicked()
    {
        lamp.set_fullscreen(window, !full);
    }
    lamp.startup_controls(ui, &monitors, label);
}

fn edit_looks(lamp: &mut Lamp, ui: &mut Ui, owner: SettingsSurface, height: f32) -> bool {
    let index = owner as usize;
    let mut back = false;
    let done = ui
        .horizontal(|ui| {
            back = ui.button("Back").clicked();
            ui.label(RichText::new("Daily looks").size(18.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.button("Done").clicked()
            })
            .inner
        })
        .inner;
    if back {
        lamp.solar_editors[index].editing = false;
        if lamp.preview_owner == Some(owner) {
            lamp.preview_owner = None;
        }
        ui.ctx().request_repaint();
    }
    let mut phase = lamp.solar_editors[index]
        .phase
        .unwrap_or(SolarPhase::Sunrise);
    let previewing = lamp.preview_owner == Some(owner);
    let can_preview = lamp.playback == Mode::Running;
    let mut dirty = lamp.solar_editors[index].drafts.iter().any(Option::is_some);
    egui::ScrollArea::vertical()
        .id_salt("look-fields")
        .auto_shrink([false, owner == SettingsSurface::Inline])
        .max_height((height - 114.0).max(46.0))
        .show(ui, |ui| {
            let count = if ui.available_width() >= 290.0 { 4 } else { 2 };
            let width = (ui.available_width() - ui.spacing().item_spacing.x * (count - 1) as f32)
                / count as f32;
            for row in SolarPhase::ALL.chunks(count) {
                ui.horizontal(|ui| {
                    for &choice in row {
                        if segment(ui, choice.label(), choice == phase, width) {
                            phase = choice;
                        }
                    }
                });
            }
            let editor = &mut lamp.solar_editors[index];
            editor.phase = Some(phase);
            ui.add_space(5.0);
            let saved = lamp.settings.solar_looks[phase];
            let default = scene::SolarLooks::default()[phase];
            let mut look = editor.look(phase, lamp.settings);
            color_grid(ui, phase as usize, &mut look.colors);
            slider(
                ui,
                "Relative brightness",
                &mut look.brightness,
                SolarLook::MIN_BRIGHTNESS..=SolarLook::MAX_BRIGHTNESS,
                "×",
            );
            if ui
                .add_enabled(look != default, Button::new("Reset this look"))
                .clicked()
            {
                look = default;
            }
            editor.edit(phase, saved, look);
            dirty = editor.drafts.iter().any(Option::is_some);
            if let Some(err) = &lamp.appearance.error {
                ui.colored_label(Color32::LIGHT_RED, err);
            }
        });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if previewing {
            ui.label(RichText::new(format!("Previewing {}", phase.label())).color(AMBER));
        } else if !can_preview {
            ui.label(RichText::new("Run lamp to preview").color(MUTED));
        }
        if dirty {
            ui.label(RichText::new("Unsaved changes").color(MUTED));
        }
    });
    ui.horizontal(|ui| {
        let preview = if previewing {
            "Stop preview"
        } else {
            "Preview on lamp"
        };
        if ui.add_enabled(can_preview, Button::new(preview)).clicked() {
            lamp.preview_owner = (!previewing).then_some(owner);
            ui.ctx().request_repaint();
        }
        if ui.add_enabled(dirty, primary("Save looks")).clicked() {
            lamp.save_daily_looks(owner);
        }
    });
    done
}
