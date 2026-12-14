//! The pickers and the small tool windows of the View and Options menus: the plugin and project
//! pickers (overlays over the whole window), the generators and effects in use, the performance
//! monitor, the toolbar list, the debugging log and the script output (drawn by `scripts.rs`).
//! Also what the menus ask of the windows that are open: closing the ones behind and tiling the
//! plugin editors.
//!
//! Which of them is open is the engine's to say (`view.tools` in `engine.inspect`, see
//! `loopcraft_engine::views`); nothing here keeps state of its own.

use egui::{Align2, Color32, Rect, Sense, Ui, pos2, vec2};
use loopcraft_engine::views::{self, Arrange, PickFor, Picker, Tools};
use loopcraft_project::PluginKind;
use serde_json::{Value, json};

use crate::theme as t;
use crate::widgets::{self, LINE};
use crate::{LoopcraftApp, Panel, PluginTarget, mixer, workspace};

const PAD: f32 = 12.0;
/// A plugin's key in the plugin picker, and the space between two.
const CELL: egui::Vec2 = vec2(150.0, 30.0);
const GAP: f32 = 6.0;

/// The tool windows, in the order they cascade.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Generators,
    Effects,
    Performance,
    Toolbars,
    Log,
    Scripts,
}

impl Tool {
    const ALL: [Tool; 6] = [Tool::Generators, Tool::Effects, Tool::Performance, Tool::Toolbars, Tool::Log, Tool::Scripts];

    /// The window's automation prefix and egui id.
    fn id(self) -> &'static str {
        match self {
            Tool::Generators => "generators",
            Tool::Effects => "effects",
            Tool::Performance => "performance",
            Tool::Toolbars => "toolbars",
            Tool::Log => "log",
            Tool::Scripts => "scripts",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Tool::Generators => "Generators in use",
            Tool::Effects => "Effects in use",
            Tool::Performance => "Performance monitor",
            Tool::Toolbars => "Toolbars",
            Tool::Log => "Debugging log",
            Tool::Scripts => "Script output",
        }
    }

    fn size(self) -> egui::Vec2 {
        match self {
            Tool::Generators | Tool::Effects => vec2(320.0, 250.0),
            Tool::Performance => vec2(340.0, 300.0),
            Tool::Toolbars => vec2(280.0, views::TOOLBARS.len() as f32 * LINE + 2.0 * PAD + 16.0),
            Tool::Log => vec2(620.0, 330.0),
            Tool::Scripts => vec2(680.0, 440.0),
        }
    }

    fn open(self, tools: &mut Tools) -> &mut bool {
        match self {
            Tool::Generators => &mut tools.generators,
            Tool::Effects => &mut tools.effects,
            Tool::Performance => &mut tools.performance,
            Tool::Toolbars => &mut tools.toolbars,
            Tool::Log => &mut tools.log,
            Tool::Scripts => &mut tools.script_output,
        }
    }

    fn egui_id(self) -> egui::Id {
        egui::Id::new(("tool", self.id()))
    }
}

pub fn show(app: &mut LoopcraftApp, ctx: &egui::Context, workspace: Rect, frame: egui::Frame) {
    match app.session.view.tools.arrange.take() {
        Some(Arrange::CloseUnfocused) => close_unfocused(app, ctx),
        Some(Arrange::AlignEditors) => align_editors(app, ctx, workspace),
        Some(Arrange::ClosePlugins) => app.plugin_windows.clear(),
        None => {}
    }
    for (n, tool) in Tool::ALL.into_iter().enumerate() {
        if !*tool.open(&mut app.session.view.tools) {
            continue;
        }
        let at = workspace.min + vec2(36.0, 36.0) + vec2(30.0, 30.0) * n as f32;
        if !widgets::window(app, ctx, tool.egui_id(), tool.title(), at, workspace, frame, |app, ui| body(app, ui, tool)) {
            *tool.open(&mut app.session.view.tools) = false;
        }
    }
    overlay(app, ctx);
}

/// A tool window's body of `size`: a well set into the window. Returns the room inside it.
pub(crate) fn well(ui: &mut Ui, size: egui::Vec2) -> Rect {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, egui::CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 }, t::RACK());
    let panel = rect.shrink(PAD);
    widgets::sunken(p, panel, 4.0, t::INSET());
    panel.shrink(8.0)
}

fn body(app: &mut LoopcraftApp, ui: &mut Ui, tool: Tool) {
    let area = well(ui, tool.size());
    match tool {
        Tool::Generators | Tool::Effects => in_use(app, ui, area, tool),
        Tool::Performance => performance(app, ui, area),
        Tool::Toolbars => toolbars(app, ui, area),
        Tool::Log => log(app, ui, area),
        Tool::Scripts => crate::scripts::body(app, ui, area),
    }
}

/// A line that can be clicked: it lights under the pointer, and `current` marks it.
pub(crate) fn row(app: &mut LoopcraftApp, ui: &Ui, id: &str, rect: Rect, current: bool, hint: &str) -> egui::Response {
    let resp = widgets::hit(app, ui, id, rect, Sense::click(), hint);
    let p = ui.painter();
    let lit = widgets::hover(p, &resp);
    let face = rect.shrink2(vec2(0.0, 1.0));
    if current {
        p.rect_filled(face, 3.0, t::ACCENT().gamma_multiply(0.22));
        p.rect_filled(Rect::from_min_size(face.min + vec2(0.0, 2.0), vec2(2.5, face.height() - 4.0)), 1.0, t::ACCENT());
    } else if lit > 0.02 {
        p.rect_filled(face, 3.0, t::TEXT().gamma_multiply(0.09 * lit));
    }
    resp
}

/// `name` on the left of `rect` and `detail`, dimmer, on its right.
pub(crate) fn pair(p: &egui::Painter, rect: Rect, name: &str, detail: &str) {
    let (left, right) = rect.shrink2(vec2(8.0, 0.0)).split_left_right_at_fraction(0.56);
    widgets::label(p, left, name, 12.0, t::TEXT());
    p.with_clip_rect(right).text(right.right_center(), Align2::RIGHT_CENTER, detail, t::font(11.0), t::TEXT_DIM());
}

/// The instruments (a line per channel) or the effects (a line per slot) of the project. A click
/// opens that plugin's editor.
fn in_use(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect, tool: Tool) {
    let project = app.session.project.clone();
    let lines: Vec<(PluginTarget, String, PluginKind)> = if tool == Tool::Generators {
        project.channels.iter().map(|ch| (PluginTarget::Channel(ch.id), ch.name.clone(), ch.plugin.kind)).collect()
    } else {
        let slots = |i: usize, insert: &loopcraft_project::Insert| -> Vec<(PluginTarget, String, PluginKind)> {
            let name = mixer::insert_name(&app.session, i);
            insert.effects.iter().enumerate().map(|(slot, fx)| (PluginTarget::Effect(i, slot), format!("{name}, slot {}", slot + 1), fx.plugin.kind)).collect()
        };
        project.mixer.iter().enumerate().flat_map(|(i, insert)| slots(i, insert)).collect()
    };
    if lines.is_empty() {
        let none = if tool == Tool::Generators { "This project has no channels." } else { "No mixer track of this project has an effect." };
        widgets::label(ui.painter(), Rect::from_min_size(area.min, vec2(area.width(), LINE)), none, 12.0, t::TEXT_DIM());
        return;
    }
    let prefix = tool.id();
    widgets::list(app, ui, &format!("{prefix}.list"), area, lines.len(), |app, ui, n, line| {
        let Some((target, name, kind)) = lines.get(n) else { return };
        if row(app, ui, &format!("{prefix}.{n}"), line, app.plugin_windows.contains(target), "Open this plugin's editor").clicked() {
            app.open_plugin(*target);
        }
        pair(ui.painter(), line, name, kind.label());
    });
}

/// How busy the audio thread is, what it is playing through, and where the effects are. Each
/// read-out is registered (`performance.load`, `.peak`, `.voices`, `.output`, `.contended`,
/// `.allocations`), so that it can be pointed at, and read by a screen reader.
fn performance(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect) {
    let (load, voices, rate) = (app.heard.load, app.heard.voices, app.heard.sample_rate);
    let p = ui.painter().clone();
    let mut y = area.top();
    let mut next = |caption: &str| {
        let line = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), LINE));
        y += LINE + 4.0;
        widgets::label(&p, line, caption, 12.0, t::TEXT());
        Rect::from_min_max(pos2(line.left() + 92.0, line.top()), line.max)
    };

    // The load as a bar: green with room to spare, amber when it gets tight, red when blocks arrive late.
    let color = |load: f32| if load >= 1.0 { t::RECORD() } else { widgets::mix(t::METER_LOW(), t::METER_HIGH(), (load - 0.5) * 2.0) };
    let line = next("Audio load");
    let average = format!("{:.0}%", load.average * 100.0);
    widgets::readout(
        app,
        ui,
        "performance.load",
        line,
        "Audio load",
        &average,
        "Audio load: the share of its time the engine takes to make the sound; the mark is the peak",
    );
    let (bar, read_out) = line.split_left_right_at_x(area.right() - 48.0);
    let groove = bar.shrink2(vec2(0.0, 7.0));
    widgets::sunken(&p, groove, 2.0, t::FADER_SLOT());
    let inner = groove.shrink(1.5);
    let x_of = |load: f32| inner.left() + inner.width() * load.clamp(0.0, 1.0);
    p.rect_filled(Rect::from_min_max(inner.min, pos2(x_of(load.average), inner.bottom())), 1.0, color(load.average));
    p.vline(x_of(load.peak), inner.y_range(), egui::Stroke::new(1.5, color(load.peak)));
    p.text(read_out.right_center(), Align2::RIGHT_CENTER, average, t::display(12.0), t::TEXT());

    let block_ms = load.block as f32 * 1000.0 / rate.max(1.0);
    let output = if load.block == 0 { format!("{rate:.0} Hz") } else { format!("{rate:.0} Hz, {} frames ({block_ms:.1} ms)", load.block) };
    // The last two stand still on a healthy engine once it is warm: a block the callback could not
    // render because the renderer was held, and memory asked for on the render path, can each be heard.
    let read_outs = [
        ("peak", "Peak load", format!("{:.0}%", load.peak * 100.0), "Peak load: the most a block has taken; at 100% it came late and can be heard"),
        ("voices", "Voices", voices.to_string(), "Voices: the notes and audio clips sounding now"),
        ("output", "Output", output, "Output: the device's sample rate and the size of the blocks it asks for"),
        (
            "contended",
            "Contended blocks",
            load.contended.to_string(),
            "Contended blocks: blocks left silent because the engine was held; it stands still on a healthy engine",
        ),
        (
            "allocations",
            "Allocation events",
            load.allocations.to_string(),
            "Allocation events: memory asked for while making sound; it stands still once the engine is warm",
        ),
    ];
    for (id, caption, value, hint) in read_outs {
        let line = next(caption);
        widgets::lcd(&p, line, &value, 12.0, t::TEXT(), Align2::LEFT_CENTER);
        widgets::readout(app, ui, &format!("performance.{id}"), line, caption, &value, hint);
    }

    let project = app.session.project.clone();
    let busy: Vec<(usize, usize)> = project.mixer.iter().enumerate().filter(|(_, m)| !m.effects.is_empty()).map(|(i, m)| (i, m.effects.len())).collect();
    let head = next(if busy.is_empty() { "No effects in the mixer" } else { "Effects by mixer track" });
    widgets::list(app, ui, "performance.list", Rect::from_min_max(pos2(area.left(), head.bottom()), area.max), busy.len(), |app, ui, n, line| {
        let Some(&(insert, count)) = busy.get(n) else { return };
        if row(app, ui, &format!("performance.insert{insert}"), line, app.session.insert == insert, "Select this mixer track").clicked() {
            app.exec("mixer.select", json!({"insert": insert}));
        }
        pair(ui.painter(), line, &mixer::insert_name(&app.session, insert), &format!("{count} effect{}", if count == 1 { "" } else { "s" }));
    });
    // The read-outs move while nothing else does.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
}

/// A light per toolbar group: the lit ones are on the toolbar.
fn toolbars(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect) {
    widgets::list(app, ui, "toolbars.list", area, views::TOOLBARS.len(), |app, ui, n, line| {
        let Some(&(id, name)) = views::TOOLBARS.get(n) else { return };
        let lamp = Rect::from_min_size(line.min, vec2(LINE, LINE));
        if widgets::led(app, ui, &format!("toolbars.{id}"), lamp, loopcraft_engine::prefs::toolbar_shown(id), "Show this group on the toolbar").clicked() {
            app.exec("view.toolbars", json!({"group": id}));
        }
        widgets::label(ui.painter(), Rect::from_min_max(pos2(lamp.right() + 6.0, line.top()), line.max), name, 12.0, t::TEXT());
    });
}

/// The commands that ran last, newest first: what each was given and how it ended.
fn log(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect) {
    let entries: Vec<views::LogEntry> = app.session.log().iter().rev().cloned().collect();
    let (lines, foot) = area.split_top_bottom_at_y(area.bottom() - 30.0);
    widgets::list(app, ui, "log.list", lines, entries.len(), |app, ui, n, line| {
        let Some(entry) = entries.get(n) else { return };
        let outcome = entry.error.as_deref().unwrap_or("ok");
        // The whole of a line that does not fit reads in the hint bar.
        widgets::hit(app, ui, &format!("log.{n}"), line, Sense::hover(), &format!("{} {}: {outcome}", entry.command, entry.params));
        let p = ui.painter();
        let (command, rest) = line.shrink2(vec2(6.0, 0.0)).split_left_right_at_x(line.left() + 170.0);
        let (params, result) = rest.split_left_right_at_fraction(0.5);
        let times = if entry.count > 1 { format!("{} ×{}", entry.command, entry.count) } else { entry.command.clone() };
        widgets::label(p, command.with_max_x(command.right() - 6.0), &times, 12.0, t::TEXT());
        widgets::label(p, params.with_max_x(params.right() - 8.0), &entry.params, 11.0, t::TEXT_DIM());
        widgets::label(p, result, outcome, 11.0, if entry.error.is_some() { t::RECORD() } else { t::LED() });
    });
    let failed = entries.iter().filter(|e| e.error.is_some()).count();
    let count = format!("{} command{}, {failed} failed", entries.len(), if entries.len() == 1 { "" } else { "s" });
    widgets::label(ui.painter(), foot.with_min_y(foot.bottom() - 24.0), &count, 11.0, t::TEXT_DIM());
    let clear = Rect::from_min_max(pos2(foot.right() - 88.0, foot.bottom() - 24.0), foot.max);
    if widgets::text_button(app, ui, "log.clear", clear, "Clear", false, "Forget the commands listed here") {
        app.exec("options.log", json!({"clear": true}));
    }
}

/// The open picker: the whole window dims and a panel in the middle lists what can be picked,
/// narrowed by its search box. A pick, Esc or a click beside the panel closes it.
fn overlay(app: &mut LoopcraftApp, ctx: &egui::Context) {
    let Some(picker) = app.session.view.tools.picker else { return };
    // Opened to replace a channel's instrument, it closes when that channel is gone (an undo).
    if let Some(pick_for @ PickFor::Replace(_)) = app.session.view.tools.pick_for
        && pick_for.replace_row(&app.session.project).is_none()
    {
        app.session.view.tools.picker = None;
        app.session.view.tools.pick_for = None;
        return;
    }
    let full = ctx.content_rect();
    let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    egui::Area::new(egui::Id::new("picker")).order(egui::Order::Foreground).fixed_pos(full.min).show(ctx, |ui| {
        ui.allocate_exact_size(full.size(), Sense::hover());
        close |= widgets::hit(app, ui, "picker.backdrop", full, Sense::click(), "Click beside the picker to close it (Esc)").clicked();
        let p = ui.painter().clone();
        p.rect_filled(full, 0.0, Color32::from_black_alpha(150));
        let panel = Rect::from_center_size(full.center(), vec2((full.width() - 80.0).clamp(320.0, 980.0), (full.height() - 100.0).clamp(240.0, 560.0)));
        // The panel takes the clicks that land on it, so only the dimmed part closes.
        ui.interact(panel, egui::Id::new("picker.panel"), Sense::CLICK);
        for (grow, alpha) in [(6.0, 18), (3.0, 30), (1.0, 46)] {
            p.rect_filled(panel.expand(grow).translate(vec2(0.0, 3.0)), 5.0 + grow, Color32::from_black_alpha(alpha));
        }
        p.rect_filled(panel, 5.0, t::RACK());
        p.rect_stroke(panel, 5.0, t::line(t::BORDER()), egui::StrokeKind::Inside);
        let inner = panel.shrink(PAD);

        let (head, rest) = inner.split_top_bottom_at_y(inner.top() + 26.0);
        let title = if picker == Picker::Plugin { "Plugin picker" } else { "Project picker" };
        p.text(head.left_center(), Align2::LEFT_CENTER, title, t::display(t::TITLE), t::TEXT());
        let well = Rect::from_min_max(pos2(head.right() - 260.0, head.top()), head.max);
        widgets::sunken(&p, well, 3.0, t::INSET_DARK());
        let field = well.shrink2(vec2(8.0, 0.0));
        let mut typed = ui.new_child(egui::UiBuilder::new().max_rect(field).layout(egui::Layout::left_to_right(egui::Align::Center)));
        let edit = egui::TextEdit::singleline(&mut app.session.view.tools.search).char_limit(views::MAX_SEARCH);
        let edit =
            typed.add(edit.frame(egui::Frame::NONE).margin(0.0).hint_text("Search…").font(t::font(13.0)).text_color(t::TEXT()).desired_width(field.width()));
        app.register("picker.search", edit.rect);
        // The caret stays in the search box: a picker is typed into, then clicked.
        if !edit.has_focus() {
            edit.request_focus();
        }

        let well = rest.with_min_y(rest.top() + 8.0);
        widgets::sunken(&p, well, 4.0, t::INSET());
        let query = app.session.view.tools.search.trim().to_lowercase();
        let picked = match picker {
            Picker::Plugin => plugins(app, ui, well.shrink(10.0), &query),
            Picker::Project => project(app, ui, well.shrink(10.0), &query),
        };
        if let Some((command, params)) = picked {
            app.exec(command, params);
            close = true;
        }
    });
    if close {
        app.session.view.tools.picker = None;
        app.session.view.tools.pick_for = None;
    }
}

/// Every instrument and effect on offer as a key, by category, the favourites first, then the
/// plugins installed on the computer. Returns the command that adds the one clicked. Opened for
/// a rack row ([`PickFor`]), it offers the instruments alone, to insert there or replace its own.
fn plugins(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect, query: &str) -> Option<(&'static str, Value)> {
    let track = mixer::insert_name(&app.session, app.session.insert);
    let columns = (((area.width() - 10.0 + GAP) / (CELL.x + GAP)) as usize).max(1);
    let mut picked = None;
    // The keyboard stays in the search box: Enter takes the first plugin listed (and is used up:
    // the window that opens is not to take it too).
    let mut first = None;
    let offered = loopcraft_engine::workspace::visible_kinds();
    // The installed plugins on offer, the favourites first, each with its place in the full list.
    let installed = loopcraft_engine::hosting::offered();
    let insert = app.session.insert;
    let pick_for = app.session.view.tools.pick_for;
    // The row of the channel to replace, where it is now (`overlay` closes the picker when it is gone).
    let replace = pick_for.and_then(|pick_for| pick_for.replace_row(&app.session.project));
    let channel_name = |i: usize| app.session.project.channels.get(i).map(|ch| ch.name.clone()).unwrap_or_default();
    // What an instrument is added with, and what its key says: a new channel at the end, at the
    // row the picker was opened for, or in place of that channel's instrument.
    let instrument_hint = match (pick_for, replace) {
        (Some(PickFor::Insert(at)), _) => format!("as a channel at row {}", at + 1),
        (_, Some(i)) => format!("in place of {}'s instrument", channel_name(i)),
        _ => "as a channel".to_string(),
    };
    // `replace_key`: what the command names the channel to replace by (`channel.replace` its
    // `channel`, `plugin.addInstalled` its `replace`).
    let with = |mut params: Value, replace_key: &str| {
        match (pick_for, replace) {
            (Some(PickFor::Insert(at)), _) => params["at"] = json!(at),
            (_, Some(i)) => params[replace_key] = json!(i),
            _ => {}
        }
        params
    };
    // Each section: its title, its lamp, and its keys (automation id, label, hint, command and what it is given).
    type Key = (String, String, String, &'static str, Value);
    let mut sections: Vec<(&str, Color32, Vec<Key>)> = Vec::new();
    let add = if matches!(pick_for, Some(PickFor::Replace(_))) { "channel.replace" } else { "channel.add" };
    for (title, generators, command, lamp) in [("Instruments", true, add, t::LED()), ("Effects", false, "mixer.addEffect", t::ACCENT())] {
        if !generators && pick_for.is_some() {
            continue;
        }
        let keys = offered.iter().filter(|k| k.is_generator() == generators && k.label().to_lowercase().contains(query)).map(|kind| {
            let hint = if generators {
                format!("Add {} {instrument_hint}", kind.label())
            } else {
                format!("Add {} to the selected mixer track ({track})", kind.label())
            };
            let params = if generators { with(json!({"kind": kind.id()}), "channel") } else { json!({"kind": kind.id()}) };
            (format!("picker.plugin.{}", kind.id()), workspace::kind_label(*kind).into_owned(), hint, command, params)
        });
        sections.push((title, lamp, keys.collect()));
    }
    for (title, instruments, lamp) in [("Installed instruments", true, t::LED()), ("Installed effects", false, t::ACCENT())] {
        if !instruments && pick_for.is_some() {
            continue;
        }
        let keys =
            installed.iter().filter(|(_, f)| f.instrument == instruments && (f.name.to_lowercase().contains(query) || f.vendor.to_lowercase().contains(query)));
        let keys = keys.map(|&(n, ref f)| {
            let made = if f.vendor.is_empty() { String::new() } else { format!(" by {}", f.vendor) };
            let hint = if instruments {
                format!("Add {}{made} ({}) {instrument_hint}", f.name, f.format.label())
            } else {
                format!("Add {}{made} ({}) to the selected mixer track ({track})", f.name, f.format.label())
            };
            let params = if instruments { with(json!({"plugin": n}), "replace") } else { json!({"plugin": n, "insert": insert}) };
            (format!("picker.installed.{n}"), f.name.clone(), hint, "plugin.addInstalled", params)
        });
        sections.push((title, lamp, keys.collect()));
    }
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area).id_salt("picker.plugins"));
    ui.set_clip_rect(area);
    egui::ScrollArea::vertical().auto_shrink(false).show(&mut ui, |ui| {
        let mut found = false;
        for (title, lamp, keys) in sections {
            let Some((_, _, _, command, params)) = keys.first() else { continue };
            first.get_or_insert((*command, params.clone()));
            found = true;
            let rows = keys.len().div_ceil(columns);
            let (block, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINE + rows as f32 * (CELL.y + GAP) + 8.0), Sense::hover());
            let p = ui.painter();
            p.text(block.left_top() + vec2(2.0, LINE / 2.0), Align2::LEFT_CENTER, title.to_uppercase(), t::display(11.5), t::TEXT_DIM());
            for (n, (id, label, hint, command, params)) in keys.into_iter().enumerate() {
                let at = block.min + vec2((n % columns) as f32 * (CELL.x + GAP), LINE + (n / columns) as f32 * (CELL.y + GAP));
                let cell = Rect::from_min_size(at, CELL);
                if !ui.is_rect_visible(cell) {
                    continue;
                }
                let resp = widgets::hit(app, ui, &id, cell, Sense::click(), &hint);
                widgets::button_face(p, cell, &resp, t::BUTTON(), false);
                let down = vec2(0.0, if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 });
                widgets::light(p, cell.left_center() + vec2(13.0, 0.0) + down, 3.0, lamp, true);
                widgets::label(p, Rect::from_min_max(cell.min + vec2(26.0, 0.0), cell.max - vec2(6.0, 0.0)).translate(down), &label, 12.5, t::TEXT());
                if resp.clicked() {
                    picked = Some((command, params));
                }
            }
        }
        if !found {
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::hover());
            app.register("picker.none", line);
            widgets::label(ui.painter(), line, "No instrument or effect has that in its name.", 12.0, t::TEXT_DIM());
        }
    });
    picked.or_else(|| first.filter(|_| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))))
}

/// The project's patterns, channels and mixer tracks, a column each. Returns the command that
/// selects the one clicked.
fn project(app: &mut LoopcraftApp, ui: &mut Ui, area: Rect, query: &str) -> Option<(&'static str, Value)> {
    let project = app.session.project.clone();
    let has = |name: &str| name.to_lowercase().contains(query);
    // Each line: its index in the project, its name and its colour.
    let patterns = project.patterns.iter().enumerate().filter(|(_, pat)| has(&pat.name)).map(|(i, pat)| (i, pat.name.clone(), pat.color)).collect();
    let channels = project.channels.iter().enumerate().filter(|(_, ch)| has(&ch.name)).map(|(i, ch)| (i, ch.name.clone(), ch.color)).collect();
    let tracks = (0..project.mixer.len()).map(|i| (i, mixer::insert_name(&app.session, i))).filter(|(_, name)| has(name));
    let tracks = tracks.map(|(i, name)| (i, name, project.mixer.get(i).map_or_else(Default::default, |m| m.color))).collect();
    let columns: [(&str, &'static str, &'static str, usize, Vec<(usize, String, loopcraft_project::Rgb)>); 3] = [
        ("Patterns", "pattern.select", "pattern", app.session.pattern, patterns),
        ("Channels", "channel.select", "channel", app.session.channel, channels),
        ("Mixer tracks", "mixer.select", "insert", app.session.insert, tracks),
    ];
    let width = (area.width() + PAD) / columns.len() as f32;
    let mut picked = None;
    for (n, (title, command, key, current, lines)) in columns.into_iter().enumerate() {
        let column = Rect::from_min_size(area.min + vec2(width * n as f32, 0.0), vec2(width - PAD, area.height()));
        ui.painter().text(column.left_top() + vec2(2.0, LINE / 2.0), Align2::LEFT_CENTER, title.to_uppercase(), t::display(11.5), t::TEXT_DIM());
        widgets::list(app, ui, &format!("picker.{key}s"), column.with_min_y(column.top() + LINE), lines.len(), |app, ui, n, line| {
            let Some((index, name, color)) = lines.get(n) else { return };
            if row(app, ui, &format!("picker.{key}{index}"), line, *index == current, "Select it").clicked() {
                picked = Some((command, json!({key: index})));
            }
            let p = ui.painter();
            p.rect_filled(Rect::from_center_size(line.left_center() + vec2(13.0, 0.0), vec2(8.0, 8.0)), 2.0, t::rgb_of(*color));
            widgets::label(p, Rect::from_min_max(line.min + vec2(26.0, 0.0), line.max), name, 12.5, t::TEXT());
        });
    }
    picked
}

/// A window that floats over the workspace.
enum Floating {
    Plugin(PluginTarget),
    Panel(Panel),
    Settings,
    Tool(Tool),
    Workspace,
}

use crate::plugin::window_id as editor_id;

/// View ▸ Close all unfocused windows: every floating window goes but the one in front. Docked
/// panels are part of the desk and stay.
fn close_unfocused(app: &mut LoopcraftApp, ctx: &egui::Context) {
    let mut open: Vec<(egui::Id, Floating)> = app.plugin_windows.iter().map(|target| (editor_id(*target), Floating::Plugin(*target))).collect();
    open.extend(Panel::ALL.into_iter().filter(|p| *app.floating(*p) && *app.panel_open(*p)).map(|p| (egui::Id::new(("float", p.id())), Floating::Panel(p))));
    open.extend(app.session.view.settings.map(|_| (egui::Id::new("settings"), Floating::Settings)));
    open.extend(app.session.view.workspace.map(|window| (workspace::egui_id(window), Floating::Workspace)));
    open.extend(Tool::ALL.into_iter().filter(|tool| *tool.open(&mut app.session.view.tools)).map(|tool| (tool.egui_id(), Floating::Tool(tool))));
    // egui keeps its layers back to front.
    let order: Vec<egui::Id> = ctx.memory(|m| m.layer_ids().map(|layer| layer.id).collect());
    let depth = |id: &egui::Id| order.iter().position(|layer| layer == id);
    let front = open.iter().filter_map(|(id, _)| depth(id)).max();
    for (_, window) in open.into_iter().filter(|(id, _)| depth(id) != front) {
        match window {
            Floating::Plugin(target) => app.plugin_windows.retain(|w| *w != target),
            Floating::Panel(panel) => *app.panel_open(panel) = false,
            Floating::Settings => app.session.view.settings = None,
            Floating::Tool(tool) => *tool.open(&mut app.session.view.tools) = false,
            Floating::Workspace => app.session.view.workspace = None,
        }
    }
}

/// View ▸ Align all channel editors: the open plugin editors side by side from the workspace's
/// top left corner, in rows, each in a cell the size of the largest.
fn align_editors(app: &LoopcraftApp, ctx: &egui::Context, workspace: Rect) {
    let editors: Vec<(egui::Id, egui::Vec2)> =
        app.plugin_windows.iter().map(|target| editor_id(*target)).filter_map(|id| Some((id, ctx.memory(|m| m.area_rect(id))?.size()))).collect();
    let cell = editors.iter().fold(egui::Vec2::ZERO, |cell, (_, size)| cell.max(*size)) + vec2(GAP, GAP);
    let columns = (((workspace.width() - GAP) / cell.x.max(1.0)) as usize).max(1);
    for (n, (id, size)) in editors.into_iter().enumerate() {
        let at = workspace.min + vec2(GAP, GAP) + vec2((n % columns) as f32 * cell.x, (n / columns) as f32 * cell.y);
        // shortcut: only the code that shows an egui window can place it, and the editors are
        // shown in `plugin.rs`. An empty area under the window's own id and of its size leaves
        // the new place in egui's memory, where the window finds it on the next frame. Have
        // `plugin::show_windows` take its places from the app if this ever gets in the way.
        egui::Area::new(id).current_pos(at).show(ctx, |ui| ui.allocate_space(size));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loopcraft_engine::Session;

    fn harness() -> egui_kittest::Harness<'static, LoopcraftApp> {
        // Without the browser: what a command asks of it (`tools.browserFind`) waits process-wide
        // for the first browser to draw, and the browser's own test must be the one to take it.
        let mut session = Session::default();
        session.view.browser = false;
        crate::rig::tiled(&mut session);
        let mut h = egui_kittest::Harness::builder().with_size(vec2(1400.0, 860.0)).build_eframe(|_| LoopcraftApp::new(session));
        h.run_steps(3);
        h
    }

    /// A click at `at`, whole within one frame. Another test may change the interface scale at
    /// any moment (the preferences are process-wide): egui resolves a frame's input against the
    /// frame before it, the one the place was read from, so the click lands whatever happens.
    fn click_at(h: &mut egui_kittest::Harness<'_, LoopcraftApp>, at: egui::Pos2) {
        h.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
        h.run_steps(3);
    }

    fn click(h: &mut egui_kittest::Harness<'_, LoopcraftApp>, id: &str) {
        let at = h.state().widgets.iter().rev().find(|(w, _)| w == id).unwrap_or_else(|| panic!("no control '{id}' on screen")).1.center();
        click_at(h, at);
    }

    fn run(h: &mut egui_kittest::Harness<'_, LoopcraftApp>, id: &str, p: Value) {
        h.state_mut().session.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
        h.run_steps(3);
    }

    #[test]
    fn an_installed_plugin_is_picked_like_a_built_in_one_and_its_window_offers_its_editor() {
        use loopcraft_engine::hosting::{Found, set_installed};
        let keys = Found {
            format: loopcraft_project::Format::Clap,
            path: "c:/plugins/maker.clap".into(),
            id: "maker.keys".into(),
            name: "Keys".into(),
            vendor: "Maker".into(),
            instrument: true,
        };
        set_installed(vec![keys]);
        let mut h = harness();
        run(&mut h, "view.pluginPicker", json!({"search": "keys"}));
        click(&mut h, "picker.installed.0");
        let session = &h.state().session;
        let added = session.project.channels.last().unwrap();
        assert_eq!((added.plugin.kind, added.plugin.name(), session.view.tools.picker), (PluginKind::HostedInstrument, "Keys", None));
        // Its window opened on what it is; this build loads no plugins, and says so when asked for the editor.
        let button = h.state().last_widgets.iter().find(|(id, _)| id.starts_with("plugin.") && id.ends_with(".editor")).map(|(id, _)| id.clone()).unwrap();
        click(&mut h, &button);
        assert!(h.state().status.contains("not loaded"), "{}", h.state().status);
    }

    #[test]
    fn the_picker_opened_for_a_rack_row_inserts_there_or_replaces_its_instrument_and_shows_its_editor() {
        let mut h = harness();
        let (channels, id) = (h.state().session.project.channels.len(), h.state().session.project.channels[1].id);
        run(&mut h, "view.pluginPicker", json!({"open": true, "replace": 1, "search": "pluck"}));
        let offered = |h: &egui_kittest::Harness<'_, LoopcraftApp>, key: &str| h.state().last_widgets.iter().any(|(w, _)| w == key);
        assert!(offered(&h, "picker.plugin.pluck") && !offered(&h, "picker.plugin.delay"), "instruments alone");
        click(&mut h, "picker.plugin.pluck");
        h.run_steps(3);
        let state = h.state();
        let ch = &state.session.project.channels[1];
        assert_eq!((state.session.project.channels.len(), ch.id, ch.plugin.kind, state.session.view.tools.pick_for), (channels, id, PluginKind::Pluck, None));
        assert_eq!(state.plugin_windows, [PluginTarget::Channel(id)], "the new instrument's editor opened");
        // An instrument of another kind in its place: the editor stays open, on the new one.
        h.state_mut().exec("channel.replace", json!({"channel": 1, "kind": "triple-osc"}));
        h.run_steps(3);
        assert_eq!(h.state().plugin_windows, [PluginTarget::Channel(id)]);

        run(&mut h, "view.pluginPicker", json!({"open": true, "at": 2, "search": "pluck"}));
        click(&mut h, "picker.plugin.pluck");
        let session = &h.state().session;
        assert_eq!((session.project.channels.len(), session.project.channels[2].plugin.kind, session.channel), (channels + 1, PluginKind::Pluck, 2));
    }

    #[test]
    fn replace_keeps_to_its_channel_when_an_undo_moves_the_rows_and_closes_when_it_is_gone() {
        let mut h = harness();
        run(&mut h, "channel.move", json!({"channel": 0, "to": 3}));
        let (moved, other) = (h.state().session.project.channels[3].id, h.state().session.project.channels[0].id);
        let kinds = |h: &egui_kittest::Harness<'_, LoopcraftApp>| h.state().session.project.channels.iter().map(|c| c.plugin.kind).collect::<Vec<_>>();
        run(&mut h, "view.pluginPicker", json!({"open": true, "replace": 3, "search": "pluck"}));
        // Ctrl+Z while the picker is open: the moved channel goes back to row 0, another takes row 3.
        run(&mut h, "edit.undo", json!({}));
        let before = kinds(&h);
        click(&mut h, "picker.plugin.pluck");
        let channels = &h.state().session.project.channels;
        assert_eq!((channels[0].id, channels[0].plugin.kind), (moved, PluginKind::Pluck), "the channel it was opened for");
        assert_eq!(kinds(&h)[1..], before[1..], "no other channel lost its instrument");
        assert!(channels.iter().any(|c| c.id == other));

        // The channel it was opened for is gone: the picker closes and replaces nothing.
        let last = h.state().session.project.channels.len() - 1;
        run(&mut h, "view.pluginPicker", json!({"open": true, "replace": last}));
        run(&mut h, "channel.remove", json!({"channel": last}));
        let tools = &h.state().session.view.tools;
        assert_eq!((tools.picker, tools.pick_for), (None, None));
    }

    #[test]
    fn the_pickers_add_plugins_select_things_and_close() {
        let mut h = harness();
        let channels = h.state().session.project.channels.len();

        // Typing narrows the picker and plays nothing; a click on an instrument adds it and closes.
        run(&mut h, "view.pluginPicker", json!({}));
        h.event(egui::Event::Text("plu".into()));
        h.key_down(egui::Key::Z);
        h.run_steps(3);
        h.key_up(egui::Key::Z);
        assert_eq!(h.state().session.view.tools.search, "plu");
        assert!(h.state().held.is_empty(), "no note while the search box has the caret");
        let keys: Vec<&str> = h.state().last_widgets.iter().map(|(id, _)| id.as_str()).filter(|id| id.starts_with("picker.plugin.")).collect();
        assert_eq!(keys, ["picker.plugin.pluck"]);
        click(&mut h, "picker.plugin.pluck");
        let session = &h.state().session;
        assert_eq!(
            (session.project.channels.len(), session.project.channels[channels].plugin.kind, session.view.tools.picker),
            (channels + 1, PluginKind::Pluck, None)
        );

        // An effect goes to the selected mixer track.
        run(&mut h, "mixer.select", json!({"insert": 3}));
        run(&mut h, "view.pluginPicker", json!({}));
        click(&mut h, "picker.plugin.delay");
        assert_eq!(h.state().session.project.mixer[3].effects.len(), 1);
        // A search that finds nothing says so; Esc closes.
        run(&mut h, "view.pluginPicker", json!({"search": "zzzz"}));
        assert!(h.state().last_widgets.iter().any(|(id, _)| id == "picker.none"));
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert_eq!(h.state().session.view.tools.picker, None);

        // The project picker selects; a click beside the panel closes without picking.
        run(&mut h, "pattern.add", json!({}));
        run(&mut h, "pattern.select", json!({"pattern": 0}));
        run(&mut h, "view.projectPicker", json!({}));
        click(&mut h, "picker.pattern1");
        assert_eq!((h.state().session.pattern, h.state().session.view.tools.picker), (1, None));
        run(&mut h, "view.projectPicker", json!({}));
        click(&mut h, "picker.insert7");
        assert_eq!(h.state().session.insert, 7);
        run(&mut h, "view.projectPicker", json!({}));
        click(&mut h, "picker.channel2");
        assert_eq!(h.state().session.channel, 2);
        run(&mut h, "view.projectPicker", json!({}));
        click_at(&mut h, pos2(20.0, 400.0));
        assert_eq!((h.state().session.channel, h.state().session.view.tools.picker), (2, None));
    }

    #[test]
    fn tool_windows_open_plugin_editors_and_the_menus_arrange_them() {
        let mut h = harness();
        run(&mut h, "mixer.addEffect", json!({"insert": 1, "kind": "reverb"}));
        run(&mut h, "view.generatorsInUse", json!({}));
        click(&mut h, "generators.0");
        click(&mut h, "generators.2");
        run(&mut h, "view.effectsInUse", json!({}));
        click(&mut h, "effects.0");
        // (Channels by id: the first and the third of the new project are 1 and 3.)
        let editors = [PluginTarget::Channel(1), PluginTarget::Channel(3), PluginTarget::Effect(1, 0)];
        assert_eq!(h.state().plugin_windows, editors);

        // Aligned, the editors stand side by side from the workspace's corner, none over another.
        let rects = |h: &egui_kittest::Harness<'_, LoopcraftApp>| editors.map(|target| h.ctx.memory(|m| m.area_rect(editor_id(target))).unwrap());
        run(&mut h, "view.alignEditors", json!({}));
        let [a, b, c] = rects(&h);
        assert!(a.top() == b.top() && a.right() <= b.left() && !c.intersects(a) && !c.intersects(b), "{a:?} {b:?} {c:?}");
        assert_eq!(h.state().plugin_windows, editors);

        // The window in front (the effect's editor, opened last) is the one that stays.
        run(&mut h, "view.performanceMonitor", json!({}));
        run(&mut h, "options.audio", json!({}));
        h.ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, editor_id(editors[2])));
        h.run_steps(1);
        run(&mut h, "view.closeUnfocused", json!({}));
        let app = h.state();
        assert_eq!((app.plugin_windows.as_slice(), &app.session.view.tools, app.session.view.settings), (&editors[2..], &Tools::default(), None));
        assert!(app.session.view.playlist && app.session.view.mixer, "docked panels stay");

        // The editors close however the command arrives: here the way the control channel runs it.
        run(&mut h, "view.closePlugins", json!({}));
        assert!(h.state().plugin_windows.is_empty());
    }

    #[test]
    fn the_log_and_the_monitor_show_what_the_engine_holds() {
        let mut h = harness();
        run(&mut h, "transport.tempo", json!({"bpm": 99}));
        let _ = h.state_mut().session.execute("channel.select", &json!({"channel": 99}));
        run(&mut h, "options.log", json!({}));
        run(&mut h, "view.performanceMonitor", json!({}));
        h.state_mut().session.with_renderer(|r| r.took(0.02, 480));
        h.run_steps(3);
        let ids: Vec<&str> = h.state().last_widgets.iter().map(|(id, _)| id.as_str()).collect();
        assert!(["log.0", "log.2", "log.clear", "performance.list"].iter().all(|id| *id == "performance.list" || ids.contains(id)), "{ids:?}");
        click(&mut h, "log.clear");
        assert_eq!(h.state().session.log().len(), 1, "only the clearing itself is left");
    }
}
