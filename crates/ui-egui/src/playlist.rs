//! The playlist: the tool strip, the pattern picker, track headers, the bar ruler and the
//! arrangement grid. The strip picks what the pointer does (draw, paint, delete, mute, slice,
//! select); with the draw tool, click an empty cell to place the selected pattern, drag a clip to
//! move it, drag either edge to resize it (Alt: off the grid). Right-click deletes a clip; its menu
//! button (or Alt+right-click) opens the clip menu. Selected clips move, duplicate, cut, copy and
//! paste together. Shift+drag on the ruler selects a stretch of time to cut, copy, paste or delete;
//! a track's header has its menu on right-click.
//!
//! An audio clip has more to take hold of: a handle at each top corner for its fades (Alt+drag
//! bends the fade), one on its gain line, Shift+drag on its end to stretch it and Ctrl+Alt+drag
//! inside it to slide what it plays under it. Two that are crossed over show an X where they overlap.

use egui::{Align2, Key, Modifiers, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use loopcraft_engine::{Held, prefs};
use loopcraft_project::{CLIP_GAIN_DB, Channel, ClipSource, FadeCurve, Project, Section, TRACK_H, TRACK_HEIGHTS, Track};
use serde_json::{Value, json};

use crate::theme::{self as t, font, line};
use crate::widgets::{self, Icon};
use crate::{LoopcraftApp, autocurve, focus, markerlane, overview, rack, snap, tempolane};

/// The pattern picker's width, and the least it gives way to in a narrow playlist.
const PICK_W: f32 = 160.0;
const PICK_MIN: f32 = 96.0;
const HEAD_W: f32 = 110.0;
const RULER_H: f32 = 17.0;
/// Height of a clip's title strip, which carries its name.
const CLIP_TITLE: f32 = 15.0;
/// The pitch of the pattern picker's rows.
const PICK_ROW: f32 = 31.0;
/// What a notch of Alt+wheel adds to a track's height; the least height that gives a track a
/// second line in its header (its menu key, padlock and arm light), and what its name gives up
/// for the mute light without it; and how long a pause ends a turn of the wheel (one undo step).
const HEIGHT_NOTCH: f32 = 6.0;
const TWO_LINES: f32 = 40.0;
const ONE_LINE_NAME: f32 = 26.0;
const WHEEL_GESTURE: f64 = 0.6;
/// The least and most points a tick of song is drawn across.
pub(crate) const ZOOM: (f32, f32) = (0.01, 3.0);
const EDGE: f32 = 6.0;
/// Thickness of the scroll bars.
const SCROLL: f32 = 9.0;
/// Side of the menu button on a clip's title bar.
const MENU: f32 = 10.0;
/// Side of the fade handles at the top corners of an audio clip, and the gains its menu offers (dB).
const HANDLE: f32 = 7.0;
const CLIP_GAINS: [f32; 6] = [-12.0, -6.0, -3.0, 0.0, 3.0, 6.0];
/// The decibels a pixel of drag on a clip's gain handle is worth, and the cut at which its gain
/// line has reached the foot of the clip.
const GAIN_PER_PX: f32 = 0.25;
const GAIN_FLOOR: f32 = -24.0;
/// How far up or down an Alt+drag on a fade handle goes before the fade bends.
const BEND: f32 = 6.0;
/// The straight pieces a bent fade is drawn in.
const FADE_STEPS: usize = 12;
/// The most clips the paint tool lays down in one frame, however far the pointer jumped.
const PAINT_BURST: usize = 64;

pub(crate) use crate::widgets::Tool;

/// Each tool with its automation name and hint.
const TOOLS: [(Tool, &str, &str); 6] = [
    (Tool::Draw, "draw", "Draw: click to place the selected pattern, drag a clip to move it or an edge to resize"),
    (Tool::Paint, "paint", "Paint: drag to lay copies of the selected pattern end to end along a track"),
    (Tool::Delete, "delete", "Delete: click or drag over clips to remove them"),
    (Tool::Mute, "mute", "Mute: click a clip to mute or unmute it"),
    (Tool::Slice, "slice", "Slice: click a clip to cut it in two at the grid"),
    (Tool::Select, "select", "Select: drag a box around clips, click one to pick it, drag the selection to move it"),
];

#[derive(Clone, Copy)]
enum Drag {
    /// Moving: the pointer's distance in ticks from the clip start.
    Move { clip: usize, grab: f32 },
    /// Resizing from the start (`left`: what the clip plays stays where it is) or from the end.
    Resize { clip: usize, left: bool },
    /// Stretching an audio clip by its end: what it plays stays, and takes longer or shorter.
    Stretch { clip: usize },
    /// Sliding what an audio clip plays under it: the tick the pointer took hold at, and where the
    /// clip started in its sample then.
    Slip { clip: usize, grab: f32, offset: u32 },
    /// Dragging a point of an automation clip, or the handle that bends the stretch after one.
    Curve { clip: usize, automation: usize, hit: autocurve::Hit },
    /// Rubber-band selection from this corner.
    Band { origin: Pos2 },
    /// Clips `step` ticks apart from the tick `origin`, laid wherever the pointer goes; `last` is
    /// the track and step it was on.
    Paint { origin: u32, step: u32, last: (usize, i64) },
}

pub(crate) struct View {
    pub px_per_tick: f32,
    /// Left edge of the grid in ticks, top edge in pixels.
    pub scroll: f32,
    pub scroll_y: f32,
    drag: Option<Drag>,
    /// The automation clip a click on the grid places, instead of the selected pattern.
    pub source: Option<usize>,
    /// Selected clip indexes, valid for the clips of the project `held` keeps.
    pub selected: Vec<usize>,
    /// The pointer was over the playlist last frame: its keys win over the app's shortcuts.
    pub hovered: bool,
    /// The frame the playlist was last shown in: `hovered` is stale after it.
    seen: u64,
    /// The project whose clips the selection names: kept by the commands that leave the clips in
    /// their places ([`LoopcraftApp::clip_command`]), so that anything else that changes the
    /// clips (a delete, an undo, a command from elsewhere) lets the selection go.
    held: Held,
    /// The tick a Ctrl+drag (the loop region) or a Shift+drag (the time selection) on the ruler
    /// began at, and the command that sets the range.
    ruler_from: Option<(u32, &'static str)>,
    /// The clip the open clip menu is for, and the song position it was opened at.
    menu: Option<(usize, u32)>,
    /// The gain a clip had as its gain handle was taken hold of: the drag counts from there.
    gain_grab: f32,
    /// The keyboard's cursor on the grid (a tick and a track), and where a selection made with
    /// Shift and the arrows began ([`keyboard`]).
    pub cursor: (u32, usize),
    anchor: Option<(u32, usize)>,
    /// The tempo and signature lane under the ruler, the marker lane and the overview.
    pub(crate) tempo: tempolane::State,
    pub(crate) markers: markerlane::State,
    pub(crate) overview: overview::State,
    /// When the wheel last turned a track's height, and the part of a notch it has turned since.
    wheel: (f64, f32),
}

impl Default for View {
    fn default() -> Self {
        View {
            px_per_tick: 0.165,
            scroll: 0.0,
            scroll_y: 0.0,
            drag: None,
            source: None,
            selected: Vec::new(),
            hovered: false,
            seen: 0,
            held: Held::default(),
            ruler_from: None,
            menu: None,
            gain_grab: 0.0,
            cursor: (0, 0),
            anchor: None,
            tempo: tempolane::State::default(),
            markers: markerlane::State::default(),
            overview: overview::State::default(),
            wheel: (f64::NEG_INFINITY, 0.0),
        }
    }
}

impl View {
    /// Whether the playlist, with the pointer over it, takes the key of the app command `id` for
    /// its clips: cut, copy and paste, and with clips selected the two that duplicate.
    pub fn claims(&self, ctx: &egui::Context, id: &str) -> bool {
        let over = self.hovered && ctx.cumulative_frame_nr() <= self.seen + 1;
        over && match id {
            "edit.cut" | "edit.copy" | "edit.paste" => true,
            // (Ctrl+F crosses the selected clips over, Ctrl+E cuts them at the playhead.)
            "note.duplicate" | "pattern.clone" | "tools.browserFind" | "options.stepEdit" => !self.selected.is_empty(),
            _ => false,
        }
    }
}

impl LoopcraftApp {
    /// Runs a command that leaves the clips in place or adds some, keeping the selection: on the
    /// clips the command reports having made, else where it was.
    pub(crate) fn clip_command(&mut self, command: &str, params: Value) -> Option<Value> {
        let result = self.exec(command, params)?;
        // New clips go to the end of the list, so the selected indexes still hold.
        self.playlist.held.keep(&self.session.project);
        if let Some(made) = result["clips"].as_array() {
            self.playlist.selected = made.iter().filter_map(Value::as_u64).map(|i| i as usize).collect();
        }
        Some(result)
    }

    /// Places the picker's choice (the selected pattern, or an automation clip) on a track.
    fn place_clip(&mut self, track: usize, start: u32, drag: Option<&str>) -> Option<usize> {
        let mut params = json!({"track": track, "start": start});
        if let Some(automation) = self.playlist.source {
            params["automation"] = json!(automation);
        }
        if let Some(key) = drag {
            params["drag"] = json!(key);
        }
        self.clip_command("playlist.addClip", params)?["clip"].as_u64().map(|i| i as usize)
    }

    /// Runs a command on the selected time. One that takes time out of the song renumbers the
    /// clips, so the clip selection goes; the others keep it, or hand over the clips they name.
    fn time_command(&mut self, command: &str) {
        if matches!(command, "playlist.cutTime" | "playlist.deleteTime") {
            self.playlist.selected.clear();
        }
        self.clip_command(command, json!({}));
    }
}

/// The keyboard on the grid ([`focus::Focus::canvas`]): a cursor a grid step (`step`) wide on one
/// track. The arrows move it (Left and Right with Ctrl a `bar`). With Shift they select the clips
/// between where it stood and where it goes; with Alt they take the selection, or the clips under
/// the cursor, along. Enter and Insert place what the picker has chosen there (on a clip, they
/// select it), Delete and Backspace take away the selection or what is under the cursor, + and −
/// make those clips a grid step longer or shorter.
fn keyboard(app: &mut LoopcraftApp, keys: &[(Modifiers, Key)], (step, bar): (u32, u32)) {
    for &(modifiers, key) in keys {
        // (As the key before left them.)
        let project = app.session.project.clone();
        let (tick, track) = app.playlist.cursor;
        let clips = || project.clips.iter().enumerate().filter(|(_, clip)| !clip.frozen_original());
        let under: Vec<usize> = clips().filter(|(_, clip)| clip.track == track && (clip.start..clip.end()).contains(&tick)).map(|(i, _)| i).collect();
        let under = loopcraft_engine::workspace::grouped(&project, under);
        let group = if app.playlist.selected.is_empty() { under.clone() } else { app.playlist.selected.clone() };
        let across = i64::from(if modifiers.command { bar } else { step });
        let (dtick, dtrack) = match key {
            Key::ArrowLeft => (-across, 0),
            Key::ArrowRight => (across, 0),
            Key::ArrowUp => (0, -1),
            Key::ArrowDown => (0, 1),
            Key::Enter | Key::Insert => {
                app.playlist.selected = under;
                if app.playlist.selected.is_empty() {
                    app.place_clip(track, tick, None);
                }
                continue;
            }
            Key::Delete | Key::Backspace => {
                app.playlist.selected.clear();
                if !group.is_empty() {
                    app.exec("playlist.removeClips", json!({"clips": group}));
                }
                continue;
            }
            _ => {
                // One press is one step to undo, however many clips it is for.
                app.gesture += 1;
                let (longer, drag) = (if key == Key::Minus { -i64::from(step) } else { i64::from(step) }, app.drag_key("clipLength"));
                for (clip, len) in group.iter().filter_map(|i| Some((*i, project.clips.get(*i)?.len))) {
                    let len = (i64::from(len) + longer).max(i64::from(step.min(len)));
                    app.clip_command("playlist.setClip", json!({"clip": clip, "len": len, "drag": drag}));
                }
                continue;
            }
        };
        let last_track = project.tracks.len().saturating_sub(1) as i64;
        let to = ((i64::from(tick) + dtick).clamp(0, i64::from(loopcraft_project::MAX_TICK)) as u32, (track as i64 + dtrack).clamp(0, last_track) as usize);
        if modifiers.alt {
            let by = json!({"clips": group, "dstart": i64::from(to.0) - i64::from(tick), "dtrack": to.1 as i64 - track as i64});
            // (Clips that cannot go there stay, and the cursor with them.)
            if !group.is_empty() && app.clip_command("playlist.moveClips", by).is_none() {
                continue;
            }
            app.playlist.selected = group;
        } else if modifiers.shift {
            let from = *app.playlist.anchor.get_or_insert((tick, track));
            let (first, last, tracks) = (from.0.min(to.0), from.0.max(to.0).saturating_add(step), from.1.min(to.1)..=from.1.max(to.1));
            let inside = clips().filter(|(_, clip)| tracks.contains(&clip.track) && clip.start < last && clip.end() > first).map(|(i, _)| i).collect();
            app.playlist.selected = loopcraft_engine::workspace::grouped(&project, inside);
        } else if app.playlist.anchor.take().is_some() {
            app.playlist.selected.clear();
        }
        app.playlist.cursor = to;
    }
}

/// The line a fade's level follows: from nothing at the clip's `corner` (at `floor`) to full
/// level `reach` pixels into the clip (at `top`), shaped as the fade is.
fn fade_line(corner: f32, reach: f32, top: f32, floor: f32, shape: FadeCurve) -> Vec<Pos2> {
    let steps = if shape == FadeCurve::Linear { 1 } else { FADE_STEPS };
    let at = |step: usize| step as f32 / steps as f32;
    (0..=steps).map(|step| pos2(corner + reach * at(step), floor + (top - floor) * shape.level(f64::from(at(step))) as f32)).collect()
}

/// What `playlist.crossfade` is asked to cross over: one clip with its neighbours, or several with each other.
fn crossing(clips: &[usize]) -> Value {
    if let [one] = clips { json!({"clip": one}) } else { json!({"clips": clips}) }
}

/// A row of the pattern picker: its colour as a tab at the left end; filled under the pointer;
/// chosen, outlined in the accent with a mark at the edge of the list.
fn picked(p: &egui::Painter, picker: Rect, row: Rect, selected: bool, hovered: bool, color: egui::Color32) {
    if selected || hovered {
        p.rect_filled(row, t::RADIUS_SMALL, t::WINDOW_TITLE());
    }
    p.rect_filled(Rect::from_min_size(row.min + vec2(5.0, 9.0), vec2(3.0, row.height() - 18.0)), 1.5, color);
    if selected {
        p.rect_stroke(row, t::RADIUS_SMALL, Stroke::new(1.0, t::ACCENT()), StrokeKind::Inside);
        let y = row.center().y;
        p.add(Shape::convex_polygon(
            vec![pos2(picker.left(), y), pos2(picker.left() + 6.0, y - 5.0), pos2(picker.left() + 6.0, y + 5.0)],
            t::ACCENT(),
            Stroke::NONE,
        ));
    }
}

/// What [`track_menu`] answers for Rename…: a command no command has.
const RENAME: &str = "";

/// Opens a pattern for editing and brings its editor forward: what a double-click on a pattern clip
/// or a picker row (or Enter on one) does. One with notes the channel rack cannot edit as steps
/// (melodic notes, or steps past the last button a row has) opens in the piano roll, on the first
/// channel that has such notes; one the rack can edit opens there, unless the user always wants the
/// piano roll (then on the first channel with notes). Without notes on any channel the selected one
/// stays. A rack whose group filter hides every channel with notes in the pattern shows them all.
fn open_pattern(app: &mut LoopcraftApp, project: &Project, index: usize) {
    app.playlist.source = None;
    app.exec("pattern.select", json!({"pattern": index}));
    let notes = project.patterns.get(index).map(|pat| &pat.notes);
    let of = |ch: &Channel| notes.and_then(|n| n.get(&ch.id)).filter(|n| !n.is_empty());
    // How many step buttons a rack row has: once for the pattern, not for every channel it plays.
    let steps = rack::steps_of(project, index);
    let melodic = project.channels.iter().position(|ch| of(ch).is_some_and(|n| !rack::fits(steps, n)));
    let played: Vec<usize> = project.channels.iter().enumerate().filter(|(_, ch)| of(ch).is_some()).map(|(i, _)| i).collect();
    if let Some(channel) = melodic.or_else(|| played.first().copied()) {
        app.exec("channel.select", json!({"channel": channel}));
    }
    if melodic.is_some() || prefs::always_piano_roll() {
        app.show_window(crate::Panel::PianoRoll);
        return;
    }
    if !played.is_empty() && !rack::shown(&app.session).iter().any(|i| played.contains(i)) {
        app.exec("channel.filter", json!({}));
    }
    app.show_window(crate::Panel::Rack);
}

/// The hints of a picker row and of its open key, `piano` when the user always wants the piano roll
/// (see [`open_pattern`]). The row's gesture to open comes first, so that a narrow hint bar still
/// shows it and what it does.
fn open_hints(piano: bool) -> (&'static str, &'static str) {
    if piano {
        ("Pattern: double-click (or Enter) to open it in the piano roll, click (or Space) to select it for placing", "Open for editing in the piano roll")
    } else {
        (
            "Pattern: double-click (or Enter) to open its editor, click (or Space) to select it for placing",
            "Open for editing: in the channel rack when it is only steps, else in the piano roll",
        )
    }
}

/// The menu of track `i` (`playlist.track<i>.menu.<item>`), from a right-click on its name or a
/// click on its menu key: the command chosen and its parameters ([`RENAME`] to rename it).
fn track_menu(app: &mut LoopcraftApp, ui: &mut Ui, project: &Project, i: usize, track: &Track) -> Option<(&'static str, Value)> {
    let menu = format!("playlist.track{i}.menu");
    let on = |key: &str, value: Value| json!({"track": i, key: value});
    let mut action = None;
    if widgets::menu_item(app, ui, &menu, "rename", "Rename…", true) {
        action = Some((RENAME, Value::Null));
    }
    if let Some(color) = widgets::color_menu(app, ui, &menu, track.color, "Track colour") {
        action = Some(("playlist.track", on("color", json!(color))));
    }
    let last = i + 1 == project.tracks.len();
    let armed = app.session.view.arrange.armed == Some(i);
    for (item, label, enabled, command, params) in [
        ("", "", true, "", Value::Null),
        ("mute", if track.muted { "Unmute" } else { "Mute" }, true, "playlist.track", on("muted", json!(!track.muted))),
        ("solo", "Solo", true, "playlist.soloTrack", json!({"track": i})),
        ("arm", "Arm for recording", !armed, "playlist.armTrack", json!({"track": i})),
        ("lock", if track.locked { "Unlock from content" } else { "Lock to content" }, true, "playlist.track", on("locked", json!(!track.locked))),
        // A frozen track plays one audio clip in place of its clips, which wait behind it.
        if project.clips.iter().any(|c| c.track == i && c.audio.frozen != 0) {
            ("unfreeze", "Unfreeze", true, "playlist.unfreezeTrack", json!({"track": i}))
        } else {
            ("freeze", "Freeze to audio", true, "playlist.freezeTrack", json!({"track": i, "background": true}))
        },
        ("", "", true, "", Value::Null),
        ("insert", "Insert track above", true, "playlist.insertTrack", json!({"track": i})),
        ("delete", "Delete track", project.tracks.len() > 1, "playlist.deleteTrack", json!({"track": i})),
        ("moveUp", "Move up", i > 0, "playlist.moveTrack", on("to", json!(i.saturating_sub(1)))),
        ("moveDown", "Move down", !last, "playlist.moveTrack", on("to", json!(i + 1))),
        ("", "", true, "", Value::Null),
    ] {
        if item.is_empty() {
            ui.separator();
        } else if widgets::menu_item(app, ui, &menu, item, label, enabled) {
            action = Some((command, params));
        }
    }
    // The heights by name; Alt+wheel over the track gives any other.
    let entry = widgets::sub_menu(ui, "Height", |ui| {
        for (name, points) in TRACK_HEIGHTS {
            let label = format!("{}{}", name.get(..1).unwrap_or_default().to_uppercase(), name.get(1..).unwrap_or_default());
            let row = widgets::MenuRow::new(label.as_str()).mark(widgets::Mark::Radio(track.height == points));
            if widgets::menu_entry(app, ui, &menu, name, &label, row, true) {
                action = Some(("playlist.trackHeight", json!({"track": i, "height": points})));
            }
        }
    });
    widgets::submenu(app, ui, &format!("{menu}.height"), "Height", &entry);
    action
}

/// The notches the wheel turned this frame with Alt held (a line of scrolling is one; up is more),
/// and whether Shift was held too.
fn alt_wheel(ui: &Ui) -> (f32, bool) {
    let line = ui.ctx().options(|o| o.input_options.line_scroll_speed).max(1.0);
    ui.input(|i| {
        i.events.iter().fold((0.0, false), |(sum, every), event| match event {
            egui::Event::MouseWheel { unit, delta, modifiers, .. } if modifiers.alt => {
                let turned = delta.x + delta.y;
                let notches = match unit {
                    egui::MouseWheelUnit::Line => turned,
                    egui::MouseWheelUnit::Point => turned / line,
                    egui::MouseWheelUnit::Page => turned * 3.0,
                };
                (sum + notches, every || modifiers.shift)
            }
            _ => (sum, every),
        })
    })
}

pub(crate) fn clip_name(project: &Project, source: &ClipSource) -> (String, [u8; 3]) {
    match source {
        ClipSource::Pattern { index } => project.patterns.get(*index).map_or(("?".into(), [90, 90, 90]), |p| (p.name.clone(), p.color)),
        ClipSource::Audio { channel } => project.channels.iter().find(|c| c.id == *channel).map_or(("?".into(), [90, 90, 90]), |c| (c.name.clone(), c.color)),
        ClipSource::Automation { index } => project.automation.get(*index).map_or(("?".into(), [90, 90, 90]), |a| (a.name.clone(), a.color)),
    }
}

/// The arrangement key of the title bar (`playlist.arrangement`). Its menu lists the arrangements
/// with the current one marked (`….<n>` shows another), then makes a new one, clones, renames,
/// moves or deletes the current one: each an `arrangement.*` command.
fn arrangements(app: &mut LoopcraftApp, ui: &Ui, p: &egui::Painter, key: Rect, project: &Project) {
    const MENU: &str = "playlist.arrangement";
    let hint = "Arrangements: show and play another version of the song, or make one";
    let resp = widgets::strip_button(app, ui, p, MENU, key, None, false, hint);
    p.text(key.center() - vec2(5.0, 0.0), Align2::CENTER_CENTER, "ARR", font(10.5), t::TEXT_DIM());
    widgets::caret(p, key.right_center() - vec2(8.0, 0.0), t::TEXT_DIM());
    let (current, count) = (project.arrangement, project.arrangements.len());
    egui::Popup::menu(&resp).show(|ui| {
        for (n, arrangement) in project.arrangements.iter().enumerate() {
            let row = widgets::MenuRow::new(arrangement.name.as_str()).mark(widgets::Mark::Radio(n == current));
            if widgets::menu_entry(app, ui, MENU, &n.to_string(), &arrangement.name, row, true) {
                app.exec("arrangement.select", json!({"arrangement": n}));
            }
        }
        ui.separator();
        let moves = [("left", "Move up", current.checked_sub(1)), ("right", "Move down", Some(current + 1).filter(|to| *to < count))];
        for (item, label, command, params, enabled) in [
            ("add", "New arrangement", "arrangement.add", json!({}), true),
            ("clone", "Clone", "arrangement.clone", json!({}), true),
            (moves[0].0, moves[0].1, "arrangement.move", json!({"to": moves[0].2}), moves[0].2.is_some()),
            (moves[1].0, moves[1].1, "arrangement.move", json!({"to": moves[1].2}), moves[1].2.is_some()),
            ("delete", "Delete", "arrangement.remove", json!({}), count > 1),
        ] {
            if widgets::menu_item(app, ui, MENU, item, label, enabled) {
                app.exec(command, params);
            }
        }
        if widgets::menu_item(app, ui, MENU, "rename", "Rename…", true) {
            let name = project.arrangements.get(current).map_or("", |a| a.name.as_str());
            app.ask("Rename arrangement", name, "arrangement.rename", json!({}));
        }
    });
}

pub fn show(app: &mut LoopcraftApp, ui: &mut Ui) {
    let project = app.session.project.clone();
    // The title bar is the top of the panel; the rest is the body.
    let whole = ui.max_rect();
    ui.allocate_rect(whole, Sense::hover());
    let full = whole.with_min_y(app.dock.bar.bottom());
    let p = ui.painter().with_clip_rect(whole);
    p.rect_filled(full, 0.0, t::WINDOW());
    // The selection names clips by index: it holds only while no clip left or changed place.
    let view = &mut app.playlist;
    if view.held.stale(&project, |then, now| then.clips == now.clips) {
        view.selected.clear();
        view.menu = None;
    }
    // Patterns ▸ Select in playlist: the engine names the clips, the selection is kept here.
    if let Some(clips) = app.session.view.composer.select.take() {
        app.playlist.selected = clips;
    }

    // The tools in the title bar (the one in hand is view state: `inspect` shows it), then the follow toggle.
    let strip = app.dock.bar;
    let rect = full;
    let key_at = |slot: f32| Rect::from_center_size(pos2(strip.left() + 11.0 + 22.0 * slot, strip.center().y), vec2(21.0, 21.0));
    for (slot, (tool, name, hint)) in TOOLS.into_iter().enumerate() {
        let active = app.session.view.arrange.tool == tool;
        if widgets::strip_button(app, ui, &p, &format!("playlist.tool.{name}"), key_at(slot as f32), Some(widgets::tool_icon(tool)), active, hint).clicked() {
            app.session.view.arrange.tool = tool;
        }
    }
    let follow = app.session.record.auto_scroll;
    let hint = "Follow the playhead: scroll along while the song plays";
    if widgets::strip_button(app, ui, &p, "playlist.follow", key_at(TOOLS.len() as f32 + 0.4), Some(Icon::Follow), follow, hint).clicked() {
        app.exec("options.autoScroll", json!({}));
    }
    // The zooms, then the switch of the tempo and signature lane: keys with a caption.
    let lane_on = app.session.view.arrange.tempo_lane;
    let captioned = [
        ("playlist.zoom.fit", "FIT", "Zoom to fit the song", "playlist.zoomFit", false),
        ("playlist.zoom.selection", "SEL", "Zoom to the selected clips or time", "playlist.zoomSelection", false),
        (
            "playlist.tempoLane",
            "BPM",
            "Tempo and time signature lane: the tempo along the song and its changes of signature, under the ruler",
            "playlist.tempoLane",
            lane_on,
        ),
    ];
    let keys = captioned.len() as f32;
    for (n, (id, caption, label, command, on)) in captioned.into_iter().enumerate() {
        let key = Rect::from_min_size(key_at(TOOLS.len() as f32 + 1.6).min + vec2(33.0 * n as f32, 0.0), vec2(31.0, 21.0));
        let resp = widgets::strip_button(app, ui, &p, id, key, None, on, &widgets::shortcut_hint(label, command));
        p.text(key.center(), Align2::CENTER_CENTER, caption, font(10.5), if on { t::TEXT_DARK() } else { t::TEXT_DIM() });
        if resp.clicked() {
            app.exec(command, json!({"clips": app.playlist.selected}));
        }
        app.dock.tools_end(key.right() + 4.0, strip.right());
    }
    let key = Rect::from_min_size(key_at(TOOLS.len() as f32 + 1.6).min + vec2(33.0 * keys + 6.0, 0.0), vec2(44.0, 21.0));
    // (Where the bar has room for it: the window keys come first.)
    if key.right() <= strip.right() {
        arrangements(app, ui, &p, key, &project);
        app.dock.tools_end(key.right() + 4.0, strip.right());
    }
    let tool = app.session.view.arrange.tool;
    let (ctrl, shift, alt) = ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.modifiers.alt));

    // Pattern picker. To the keyboard its rows are one Tab stop, walked by Up and Down, as are the
    // track headers (a column each for the name, the padlock, the arm light and the mute light).
    // (The grid keeps the room it needs: a narrow playlist has a narrower picker.)
    let picker = Rect::from_min_size(rect.min, vec2((rect.width() - HEAD_W - 400.0).clamp(PICK_MIN, PICK_W), rect.height()));
    let (listed, headed) = (egui::Id::new("playlist.picker"), egui::Id::new("playlist.heads"));
    let item = |row: usize| focus::Cell::at(listed, 0, row).stop(listed);
    p.rect_filled(picker, 0.0, t::INSET());
    let (row_hint, key_hint) = open_hints(prefs::always_piano_roll());
    for (i, pat) in project.patterns.iter().enumerate() {
        let row = Rect::from_min_size(picker.min + vec2(6.0, 6.0 + PICK_ROW * i as f32), vec2(picker.width() - 12.0, PICK_ROW - 3.0));
        if row.bottom() > picker.bottom() {
            break;
        }
        // From the keyboard Space selects the focused row, as a click does, and Enter opens it, as a
        // double-click does. (Which key pressed it is read before the press spends the key.)
        let enter = ui.input(|i| i.modifiers.is_none() && i.key_pressed(Key::Enter));
        let resp = widgets::hit(app, ui, &format!("playlist.pattern{i}"), row, Sense::click(), row_hint);
        app.focus.cell(ui, resp.id, item(i));
        let selected = app.session.pattern == i && app.playlist.source.is_none();
        // To a screen reader the row is the pattern by name, a button that is pressed while the
        // pattern is the one selected for placing (pressing it selects it).
        widgets::access(app, ui, resp.id, |node| {
            node.set_label(pat.name.as_str());
            node.set_toggled(selected.into());
        });
        picked(&p, picker, row, selected, resp.contains_pointer(), t::rgb_of(pat.color));
        // The key at its right end opens it, as a double-click does: a control of its own, so that
        // assistive technology, which presses a row, can open one as well as select it.
        let key = Rect::from_center_size(pos2(row.right() - PICK_ROW / 2.0, row.center().y), vec2(20.0, 20.0));
        let name = Rect::from_min_max(row.min + vec2(15.0, 0.0), pos2(key.left() - 2.0, row.bottom()));
        widgets::label(&p, name, &pat.name, 13.5, if selected { t::TEXT() } else { t::TEXT_DIM() });
        let lit = selected || resp.contains_pointer();
        let open =
            widgets::bare_button(app, ui, &format!("playlist.pattern{i}.open"), key, Icon::Draw, false, if lit { t::TEXT() } else { t::TEXT_DIM() }, key_hint);
        app.focus.cell(ui, open.id, focus::Cell::at(listed, 1, i).stop(listed));
        widgets::access(app, ui, open.id, |node| node.set_label(format!("Open {} for editing", pat.name)));
        let keyed = resp.clicked() && !resp.clicked_by(PointerButton::Primary);
        if resp.double_clicked() || keyed && enter || open.clicked() {
            open_pattern(app, &project, i);
        } else if resp.clicked() {
            app.playlist.source = None;
            app.exec("pattern.select", json!({"pattern": i}));
        }
    }
    // Automation clips follow the patterns in the picker.
    app.playlist.source = app.playlist.source.filter(|i| *i < project.automation.len());
    for (i, auto) in project.automation.iter().enumerate() {
        let row =
            Rect::from_min_size(picker.min + vec2(6.0, 14.0 + PICK_ROW * (project.patterns.len() + i) as f32), vec2(picker.width() - 12.0, PICK_ROW - 3.0));
        if row.bottom() > picker.bottom() {
            break;
        }
        let resp = widgets::hit(
            app,
            ui,
            &format!("playlist.automation{i}"),
            row,
            Sense::click(),
            "Automation clip: click to select it, then click the grid to place it; right-click to delete",
        );
        app.focus.cell(ui, resp.id, item(project.patterns.len() + i));
        let selected = app.playlist.source == Some(i);
        picked(&p, picker, row, selected, resp.hovered(), t::rgb_of(auto.color));
        let mark = Rect::from_min_size(row.min, vec2(4.0, row.height()));
        p.line_segment([mark.right_bottom() + vec2(6.0, -8.0), mark.right_top() + vec2(14.0, 8.0)], Stroke::new(1.3, t::rgb_of(auto.color)));
        widgets::label(&p, Rect::from_min_max(row.min + vec2(24.0, 0.0), row.max), &auto.name, 13.5, if selected { t::TEXT() } else { t::TEXT_DIM() });
        if resp.clicked() {
            app.playlist.source = Some(i);
        }
        if resp.secondary_clicked() {
            app.exec("automation.remove", json!({"automation": i}));
        }
    }

    // The overview over the ruler; under it the marker lane while there are markers to show, then
    // the tempo and signature lane while it is switched on. The scroll bar down runs at the right.
    let top = rect.top() + overview::HEIGHT;
    let ruler = Rect::from_min_max(pos2(picker.right() + HEAD_W, top), pos2(rect.right(), top + RULER_H));
    let marks = markerlane::shown(&project, lane_on);
    let marked = Rect::from_min_size(ruler.left_bottom(), vec2(ruler.width(), if marks.is_empty() { 0.0 } else { markerlane::HEIGHT }));
    let lane = Rect::from_min_size(marked.left_bottom(), vec2(ruler.width(), if lane_on { tempolane::HEIGHT } else { 0.0 }));
    let grid = Rect::from_min_max(lane.left_bottom(), pos2(rect.right() - SCROLL, rect.bottom()));
    let heads = Rect::from_min_max(pos2(picker.right(), grid.top()), grid.left_bottom());
    // The bars of the song, each as long as the signature in force there makes it; `bar` is one of
    // the project's own signature, for what only needs a rough measure.
    let (bars, bar) = (project.bars(), project.bar_ticks());
    // The top of each track, then the foot of the last.
    let tops: Vec<f32> = std::iter::once(0.0)
        .chain(project.tracks.iter().scan(0.0, |y, track| {
            *y += track.height;
            Some(*y)
        }))
        .collect();
    let rows_h = tops.last().copied().unwrap_or(0.0);
    let max_scroll_y = (rows_h - grid.height()).max(0.0);
    // The track header an arrow sends the keyboard to comes into sight before the headers are laid out.
    let heading = app.focus.heading(headed).and_then(|(_, track)| Some((*tops.get(track)?, *tops.get(track + 1)?)));
    {
        let view = &mut app.playlist;
        if let Some((top, foot)) = heading {
            view.scroll_y = view.scroll_y.max(foot - grid.height()).min(top);
        }
        view.scroll_y = view.scroll_y.clamp(0.0, max_scroll_y);
        // A zoom command names the stretch of song to show, with a little air after it.
        if let Some((from, to)) = app.session.view.arrange.show.take() {
            view.px_per_tick = (grid.width() / (to.saturating_sub(from).max(1) as f32 * 1.04)).clamp(ZOOM.0, ZOOM.1);
            view.scroll = from as f32;
        }
        if app.session.record.auto_scroll && app.session.song_mode && app.transport.playing {
            crate::follow(&mut view.scroll, app.transport.tick as f32, grid.width() / view.px_per_tick, bar);
        }
    }
    let (ppt, scroll, scroll_y) = (app.playlist.px_per_tick, app.playlist.scroll, app.playlist.scroll_y);
    let x_of = |tick: f32| grid.left() + (tick - scroll) * ppt;
    let tick_of = |x: f32| scroll + (x - grid.left()) / ppt;
    // A clip on a track the project does not have (a damaged file) draws below the last one.
    let y_of = |track: usize| grid.top() + tops.get(track).copied().unwrap_or(rows_h) - scroll_y;
    let h_of = |track: usize| tops.get(track).zip(tops.get(track + 1)).map_or(TRACK_H, |(top, foot)| foot - top);
    let track_of = |y: f32| tops.partition_point(|top| *top <= y - grid.top() + scroll_y).saturating_sub(1).min(project.tracks.len().saturating_sub(1));
    // Alt takes edits off the grid, whose bars and beats are those of the signature in force at the place.
    let mode = app.session.view.snap;
    let cell = |s: &Section| if alt { 1 } else { crate::snap_cell(mode, s.beat, s.beat, s.len) };
    let section = |tick: f32| bars.at(tick.max(0.0) as u32);
    // The least a clip is dragged to: a cell of the project's own signature.
    let snap_to = cell(&bars.base);
    // The grid line at or before a song position, and the one nearest a pointer position.
    let on_grid = |tick: f32| section(tick).tick + snap(tick - section(tick).tick as f32, cell(section(tick)));
    let nearest = |x: f32| on_grid(tick_of(x) + cell(section(tick_of(x))) as f32 / 2.0);

    // Grid.
    let g = p.with_clip_rect(grid);
    g.rect_filled(grid, 0.0, t::GRID());
    let r = p.with_clip_rect(ruler);
    r.rect_filled(ruler, 0.0, t::RULER());
    let (first_bar, last_tick) = (bars.locate(scroll.max(0.0) as u32).0, tick_of(grid.right()).max(0.0) as u32);
    for (b, from) in (first_bar..u32::MAX).map(|b| (b, bars.bar_tick(b))).take_while(|(_, from)| *from <= last_tick) {
        let s = bars.at(from);
        let (x, wide) = (x_of(from as f32), s.len as f32 * ppt);
        // Thin the bar numbers out when zoomed far out.
        let label_every = ((36.0 / wide).ceil() as u32).max(1);
        if b / 4 % 2 == 1 {
            g.rect_filled(Rect::from_min_max(pos2(x, grid.top()), pos2(x + wide, grid.bottom())), 0.0, t::GRID_ALT());
        }
        if wide > 28.0 {
            for beat in 1..s.beats {
                let bx = x + (beat * s.beat) as f32 * ppt;
                g.line_segment([pos2(bx, grid.top()), pos2(bx, grid.bottom())], line(t::GRID_LINE()));
            }
        }
        g.line_segment([pos2(x, grid.top()), pos2(x, grid.bottom())], Stroke::new(if wide > 40.0 { 2.0 } else { 1.0 }, t::GRID_BAR()));
        if b % label_every == 0 {
            let size = if b % 4 == 0 { 15.0 } else { 13.0 };
            r.text(pos2(x + 3.0, ruler.center().y), Align2::LEFT_CENTER, (b + 1).to_string(), font(size), if b % 4 == 0 { t::TEXT() } else { t::TEXT_DIM() });
        }
    }
    if lane_on {
        let head = Rect::from_min_max(pos2(picker.right(), lane.top()), lane.left_bottom());
        tempolane::show(app, ui, &project, &bars, &tempolane::Place { lane, head, scroll, ppt });
    }
    // The time selection and the loop region: each a band over the ruler and, fainter, down the grid.
    let time = app.session.view.arrange.time;
    for ((from, to), color) in [(time, t::TEXT()), (app.session.loop_range, t::ACCENT())].into_iter().filter_map(|(span, color)| Some((span?, color))) {
        let (x0, x1) = (x_of(from as f32), x_of(to as f32));
        r.rect_filled(Rect::from_min_max(pos2(x0, ruler.top()), pos2(x1, ruler.bottom())), 0.0, color.gamma_multiply(0.35));
        g.rect_filled(Rect::from_min_max(pos2(x0, grid.top()), pos2(x1, grid.bottom())), 0.0, color.gamma_multiply(0.07));
        for x in [x0, x1] {
            p.with_clip_rect(ruler.union(grid)).line_segment([pos2(x, ruler.top()), pos2(x, grid.bottom())], line(color.gamma_multiply(0.7)));
        }
    }

    // Track headers and row separators. The track whose header a drag out of the browser is over.
    let mut dropped_on_head = None;
    let h = p.with_clip_rect(heads);
    for (i, track) in project.tracks.iter().enumerate() {
        let (y, tall) = (y_of(i), h_of(i));
        if y > grid.bottom() {
            break;
        }
        if y + tall < grid.top() {
            continue;
        }
        // A header is a block of its own, with a gap to the next and to the grid.
        let head = Rect::from_min_size(pos2(heads.left() + 1.0, y + 1.5), vec2(HEAD_W - 12.0, tall - 3.0));
        let near = f32::from(u8::from(ui.rect_contains_pointer(head.intersect(heads))));
        h.rect_filled(head, t::RADIUS_SMALL, widgets::mix(t::TRACK_HEADER(), t::HAIRLINE(), 0.25 * near));
        h.rect_filled(Rect::from_min_size(head.min + vec2(3.0, 4.0), vec2(3.0, (tall - 11.0).max(4.0))), 1.5, t::rgb_of(track.color));
        // A track two lines tall has its name on the first and, on the second, its menu key, the
        // padlock, the arm light and the mute light. A shorter one keeps the name and the mute light.
        let two = tall >= TWO_LINES;
        let led_at = if two { head.right_bottom() - vec2(14.0, 12.0) } else { head.right_center() - vec2(14.0, 0.0) };
        let (arm_at, lock_at) = (led_at - vec2(18.0, 0.0), led_at - vec2(34.0, 0.0));
        let name_rect =
            Rect::from_min_max(head.min, pos2(head.right() - if two { 6.0 } else { ONE_LINE_NAME }, if two { head.top() + 22.0 } else { head.bottom() }));
        let name = if track.name.is_empty() { format!("Track {}", i + 1) } else { track.name.clone() };
        let lettering = if track.muted { t::TEXT_DIM().gamma_multiply(0.6) } else { t::TEXT_DIM() };
        widgets::label(&h, name_rect.with_min_x(head.left() + 9.0).with_min_y(head.top() + 1.0), &name, 14.0, lettering);
        let name_rect = name_rect.intersect(heads);
        // (Columns in the order laid out, without a gap where a track has no padlock.)
        let slot = |col: usize| focus::Cell::at(headed, col, i).stop(headed);
        let after_lock = usize::from(track.locked);
        let id = format!("playlist.track{i}");
        // The track's whole row of the header column (the gaps around the block and the strip up
        // to the grid too) takes a drag out of the browser. It only senses the pointer, so the name
        // and the keys over it, laid out after it, keep their clicks.
        let whole_head = Rect::from_min_size(pos2(heads.left(), y), vec2(heads.width(), tall)).intersect(heads);
        if whole_head.is_positive() {
            let hint = "Track header: drop a sound, a pattern or an automation clip from the browser here to place it on this track at the playhead";
            let resp = widgets::hit(app, ui, &format!("{id}.head"), whole_head, Sense::hover(), hint);
            if app.drag.is_some() && resp.contains_pointer() {
                dropped_on_head = Some(i);
            }
        }
        let mut chosen: Option<(&str, Value)> = None;
        if name_rect.is_positive() {
            let resp =
                widgets::hit(app, ui, &format!("{id}.name"), name_rect, Sense::click(), "Track: double-click (or Enter) to rename, right-click for its menu");
            if app.drag.is_some() && resp.contains_pointer() {
                dropped_on_head = Some(i);
            }
            app.focus.cell(ui, resp.id, slot(0));
            // (A press from the keyboard is no click of the mouse: Enter renames, as a double-click does.)
            if resp.double_clicked() || resp.clicked() && !resp.clicked_by(PointerButton::Primary) {
                chosen = Some((RENAME, Value::Null));
            }
            resp.context_menu(|ui| chosen = track_menu(app, ui, &project, i, track).or(chosen.take()));
        }
        // The menu key: the same menu from a click.
        let more = Rect::from_min_size(pos2(head.left() + 9.0, led_at.y - 7.0), vec2(20.0, 14.0));
        if two && heads.contains_rect(more) {
            let resp = widgets::hit(
                app,
                ui,
                &format!("{id}.more"),
                more,
                Sense::click(),
                "Track menu: rename, colour, mute, solo, lock, freeze, height, insert, delete, move",
            );
            app.focus.cell(ui, resp.id, slot(1));
            let ink = widgets::mix(t::TEXT_DIM(), t::TEXT(), widgets::hover(&h, &resp));
            for dot in [-4.0, 0.0, 4.0] {
                h.circle_filled(more.center() + vec2(dot, 0.0), 1.3, ink);
            }
            egui::Popup::menu(&resp).show(|ui| chosen = track_menu(app, ui, &project, i, track).or(chosen.take()));
        }
        match chosen {
            Some((RENAME, _)) => app.ask("Rename track", &name, "playlist.track", json!({"track": i})),
            Some((command, params)) => drop(app.exec(command, params)),
            None => {}
        }
        // A track locked to its content wears a padlock; a click takes it off.
        let lock = Rect::from_center_size(lock_at, vec2(11.0, 11.0));
        if two && track.locked && heads.contains(lock.center()) {
            let hint = "Locked to its content: it takes only clips of what it already holds. Click to unlock";
            let resp = widgets::hit(app, ui, &format!("playlist.track{i}.lock"), lock, Sense::click(), hint);
            app.focus.cell(ui, resp.id, slot(2));
            widgets::padlock(&h, lock, widgets::mix(t::ACCENT(), t::TEXT(), widgets::hover(&h, &resp)));
            if resp.clicked() {
                app.exec("playlist.track", json!({"track": i, "locked": false}));
            }
        }
        // The record-arm light: audio takes go to the one track that wears it lit.
        let arm = Rect::from_center_size(arm_at, vec2(11.0, 11.0));
        if two && heads.contains(arm.center()) {
            let hint = "Arm this track for recording: audio takes land on it, named after it. One track at a time";
            let resp = widgets::hit(app, ui, &format!("playlist.track{i}.arm"), arm, Sense::click(), hint);
            app.focus.cell(ui, resp.id, slot(2 + after_lock));
            widgets::light(&h, arm.center(), if resp.is_pointer_button_down_on() { 2.3 } else { 3.0 }, t::RECORD(), app.session.view.arrange.armed == Some(i));
            if resp.clicked() {
                app.exec("playlist.armTrack", json!({"track": i}));
            }
        }
        let led = Rect::from_center_size(led_at, egui::Vec2::splat(17.0));
        if heads.contains(led.center()) {
            let hint = "Mute / unmute this track; right-click to solo (again brings the others back)";
            let resp = widgets::led(app, ui, &format!("playlist.track{i}.mute"), led, !track.muted, hint);
            app.focus.cell(ui, resp.id, slot(3 + after_lock));
            if resp.clicked() {
                app.exec("playlist.track", json!({"track": i, "muted": !track.muted}));
            }
            if resp.secondary_clicked() {
                app.exec("playlist.soloTrack", json!({"track": i}));
            }
        }
        g.line_segment([pos2(grid.left(), y + tall), pos2(grid.right(), y + tall)], line(t::GRID_LINE()));
    }

    // Alt+wheel over a track's header or the grid makes the track taller or shorter, a notch at a
    // time; with Shift too, every track. One turn of the wheel is one undo step.
    let (notches, every) = alt_wheel(ui);
    let rows = heads.union(grid);
    if notches != 0.0
        && let Some(pos) = ui.input(|i| i.pointer.hover_pos()).filter(|pos| rows.contains(*pos) && ui.rect_contains_pointer(rows))
    {
        let (now, (last, carry)) = (ui.input(|i| i.time), app.playlist.wheel);
        let carry = if now - last > WHEEL_GESTURE {
            app.gesture += 1;
            notches
        } else {
            carry + notches
        };
        let whole = carry.trunc();
        app.playlist.wheel = (now, carry - whole);
        let track = track_of(pos.y);
        if let Some(from) = project.tracks.get(track).map(|track| track.height).filter(|_| whole != 0.0) {
            let mut params = json!({"height": from + HEIGHT_NOTCH * whole, "drag": app.drag_key("trackHeight")});
            if !every {
                params["track"] = json!(track);
            }
            app.exec("playlist.trackHeight", params);
        }
    }

    // Clips.
    let clip_rect = |c: &loopcraft_project::Clip| {
        let top = y_of(c.track);
        Rect::from_min_max(pos2(x_of(c.start as f32), top + 1.0), pos2(x_of(c.end() as f32) - 1.0, top + h_of(c.track) - 1.0))
    };
    // The edge of a clip a press at `x` takes hold of: its start (`true`), its end, or neither.
    let edge_at = |x: f32, cr: Rect| {
        if x > cr.right() - EDGE { Some(false) } else { (x < cr.left() + EDGE && cr.width() > 3.0 * EDGE).then_some(true) }
    };
    // Where the curve of an automation clip lies inside it: under the title bar, down to the foot.
    let curve_of = |c: &loopcraft_project::Clip, cr: Rect| autocurve::Frame {
        origin: x_of(c.start as f32 - c.offset as f32),
        ppt,
        floor: cr.bottom() - 3.0,
        ceiling: cr.top() + CLIP_TITLE + 3.0,
    };
    // The menu buttons on the clips' title bars; they take the pointer after the grid, so on top of it.
    let mut menu_buttons: Vec<(usize, Rect)> = Vec::new();
    // The fade handles of the audio clips, likewise: clip, whether it is the fade out, and where.
    let mut fade_handles: Vec<(usize, bool, Rect)> = Vec::new();
    // And their gain handles; and the clips in sight that fade out, which may cross into another.
    let (mut gain_handles, mut fading): (Vec<(usize, Rect)>, Vec<usize>) = Default::default();
    // The clips a frozen track's audio stands for stay out of sight, and out of the pointer's way.
    let shown = |clip: &loopcraft_project::Clip| !clip.frozen_original();
    for (i, clip) in project.clips.iter().enumerate().filter(|(_, clip)| shown(clip)) {
        let cr = clip_rect(clip);
        if !cr.intersects(grid) {
            continue;
        }
        app.register(&format!("playlist.clip{i}"), cr.intersect(grid));
        focus::item(app, ui, egui::Id::new(("playlist.clip", i)), cr.intersect(grid), || {
            // In the bars of the signature in force where the clip starts.
            let metre = bars.at(clip.start);
            let place = focus::place(metre.bar_of(clip.start).saturating_mul(metre.len).saturating_add(metre.offset(clip.start)), clip.len, metre.len);
            (format!("{}, track {}, {place}", clip_name(&project, &clip.source).0, clip.track + 1), app.playlist.selected.contains(&i))
        });
        let (mut name, rgb) = clip_name(&project, &clip.source);
        if clip.audio.gain != 0.0 {
            name = format!("{name}  {:+.1} dB", clip.audio.gain);
        }
        if clip.audio.frozen != 0 {
            name = format!("{name}  (frozen)");
        }
        let muted = clip.muted || project.tracks.get(clip.track).is_some_and(|tr| tr.muted);
        // A muted clip is a faint shape of itself: its colour goes most of the way to the grid's.
        let (color, ink) = if muted { (widgets::mix(t::rgb_of(rgb), t::GRID(), 0.65), 0.4) } else { (t::rgb_of(rgb), 1.0) };
        // A clip is square at the foot, and its body is its colour well into the dark.
        let corners = egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 };
        g.rect_filled(cr, corners, widgets::mix(color, egui::Color32::BLACK, 0.55));
        g.rect_filled(Rect::from_min_size(cr.min, vec2(cr.width(), CLIP_TITLE.min(cr.height()))), corners, color);
        g.line_segment([cr.left_top() + vec2(2.0, 1.5), cr.right_top() + vec2(-2.0, 1.5)], line(egui::Color32::from_white_alpha(if muted { 24 } else { 80 })));
        g.rect_stroke(cr, corners, line(t::BORDER()), StrokeKind::Inside);
        if app.playlist.selected.contains(&i) {
            // Two rings, the text colour inside its opposite: one of them stands out on any clip.
            g.rect_stroke(cr, 3.0, Stroke::new(3.0, t::WINDOW()), StrokeKind::Inside);
            g.rect_stroke(cr, 3.0, Stroke::new(2.0, t::TEXT()), StrokeKind::Inside);
        }
        if clip.group != 0 {
            // A bracket along the foot: this clip moves with its group.
            let (left, right) = (cr.left_bottom() + vec2(3.5, -3.5), cr.right_bottom() + vec2(-3.5, -3.5));
            let bracket = vec![left - vec2(0.0, 5.0), left, right, right - vec2(0.0, 5.0)];
            g.with_clip_rect(cr.intersect(grid)).add(Shape::line(bracket, Stroke::new(1.5, t::ACCENT())));
        }
        // The name stays in view when the clip's start is scrolled off.
        let name_at = pos2(cr.left().max(grid.left()) + 4.0, cr.top() + CLIP_TITLE / 2.0);
        g.with_clip_rect(cr.intersect(grid)).text(name_at, Align2::LEFT_CENTER, name, font(12.0), if muted { t::TEXT_DIM() } else { t::TEXT_DARK() });
        let button = Rect::from_min_size(pos2(cr.right() - EDGE - MENU, cr.top() + (CLIP_TITLE - MENU) / 2.0), egui::Vec2::splat(MENU));
        if cr.width() > 44.0 && grid.contains_rect(button) {
            let tip = button.center() + vec2(0.0, 2.5);
            g.add(Shape::convex_polygon(vec![tip - vec2(3.0, 4.0), tip + vec2(3.0, -4.0), tip], t::TEXT_DARK(), Stroke::NONE));
            menu_buttons.push((i, button));
        }
        if let ClipSource::Pattern { index } = clip.source
            && index < project.patterns.len()
        {
            let len = project.pattern_len(index);
            let inner = Rect::from_min_size(
                pos2(cr.left() - clip.offset as f32 * ppt, cr.top() + CLIP_TITLE + 2.0),
                vec2(len as f32 * ppt, cr.height() - CLIP_TITLE - 4.0),
            );
            rack::mini_notes(&g.with_clip_rect(cr.intersect(grid)), inner, &project, index, None, t::TEXT().gamma_multiply(0.85 * ink));
        }
        if let ClipSource::Audio { channel } = clip.source
            && let Some(buf) = project.channels.iter().find(|c| c.id == channel).and_then(|c| app.session.sample(&c.plugin.sample))
        {
            // The sample at the length the clip plays it in song time, shifted by the clip's trim.
            let ticks = buf.frames() as f32 / buf.sample_rate.max(1) as f32 * project.tempo * loopcraft_project::PPQ as f32 / 60.0 / clip.audio.speed() as f32;
            // Reversed, it plays what it shows forwards from the far end back: the mirrored sample
            // lies so that the end of that part is at the clip's start.
            let lead = if clip.audio.reversed { ticks - ((clip.offset + clip.len) as f32).min(ticks) } else { clip.offset as f32 };
            let inner =
                Rect::from_min_size(pos2(cr.left() - lead * ppt, cr.top() + CLIP_TITLE + 1.0), vec2((ticks * ppt).max(1.0), cr.height() - CLIP_TITLE - 3.0));
            let c = g.with_clip_rect(cr.intersect(grid));
            crate::plugin::waveform_from(&c, inner, buf, clip.audio.reversed);
            // The fades: what each takes away is shaded, under the ramp the level follows, with a
            // handle where the ramp reaches full level.
            let (top, audio) = (cr.top() + CLIP_TITLE + 1.0, clip.audio);
            for (out, corner, reach, shape) in
                [(false, cr.left(), audio.fade_in as f32 * ppt, audio.curve_in), (true, cr.right(), -(audio.fade_out as f32) * ppt, audio.curve_out)]
            {
                // (A part cut off inside a fade keeps a fade longer than itself: its handle stays on it.)
                let full = pos2(corner + reach.clamp(-cr.width(), cr.width()), top);
                if reach != 0.0 {
                    let ramp = fade_line(corner, reach, top, cr.bottom(), shape);
                    let shade = egui::Color32::from_black_alpha(96);
                    c.extend(ramp.windows(2).map(|w| Shape::convex_polygon(vec![pos2(w[0].x, top), pos2(w[1].x, top), w[1], w[0]], shade, Stroke::NONE)));
                    c.add(Shape::line(ramp, Stroke::new(1.2, t::TEXT())));
                }
                let handle = Rect::from_center_size(full + vec2(0.0, HANDLE / 2.0), egui::Vec2::splat(HANDLE))
                    .translate(vec2(if out { -HANDLE } else { HANDLE } / 2.0, 0.0));
                if cr.width() > 44.0 && grid.contains_rect(handle) {
                    c.rect_filled(handle, 1.0, t::BORDER());
                    c.rect_filled(handle.shrink(1.0), 1.0, t::TEXT());
                    fade_handles.push((i, out, handle));
                }
            }
            if audio.fade_out > 0 {
                fading.push(i);
            }
            // The clip's gain: a line across it, lower the quieter, with a handle to drag in its middle.
            let y = top + (cr.bottom() - top - HANDLE) * (audio.gain / GAIN_FLOOR).clamp(0.0, 1.0);
            if audio.gain != 0.0 {
                c.line_segment([pos2(cr.left(), y), pos2(cr.right(), y)], Stroke::new(1.0, t::ACCENT()));
            }
            let handle = Rect::from_center_size(pos2(cr.center().x, y + HANDLE / 2.0), egui::Vec2::splat(HANDLE));
            if cr.width() > 44.0 && grid.contains_rect(handle) {
                c.rect_filled(handle, 1.0, t::BORDER());
                c.rect_filled(handle.shrink(1.0), 1.0, t::ACCENT());
                gain_handles.push((i, handle));
            }
        }
        if let ClipSource::Automation { index } = clip.source
            && let Some(auto) = project.automation.get(index)
        {
            // The curve as the song hears it, held flat beyond its first and last points, with its handles.
            let seen = cr.intersect(grid);
            autocurve::paint(&g.with_clip_rect(seen), &curve_of(clip, cr), auto, seen.x_range(), project.tempo, &[], t::TEXT());
        }
    }

    // A crossfade shows as an X: where a clip fades out into the next one of its channel, both
    // fades are drawn again over the overlap, whichever of the two clips covers the other.
    for a in fading.iter().filter_map(|i| project.clips.get(*i)) {
        let follows = |b: &&loopcraft_project::Clip| {
            shown(b) && b.track == a.track && b.source == a.source && b.start > a.start && b.start < a.end() && b.end() > a.end()
        };
        let Some(b) = project.clips.iter().find(follows) else { continue };
        let (ar, br) = (clip_rect(a), clip_rect(b));
        let x = g.with_clip_rect(Rect::from_min_max(pos2(br.left(), ar.top() + CLIP_TITLE + 1.0), ar.right_bottom()).intersect(grid));
        let lines = [(ar.right(), -(a.audio.fade_out as f32), a.audio.curve_out), (br.left(), b.audio.fade_in as f32, b.audio.curve_in)];
        x.extend(lines.map(|(corner, ticks, shape)| {
            Shape::line(fade_line(corner, ticks * ppt, ar.top() + CLIP_TITLE + 1.0, ar.bottom(), shape), Stroke::new(1.2, t::TEXT()))
        }));
    }

    // Playhead (the playlist follows song mode only).
    if app.session.song_mode {
        let x = x_of(app.transport.tick as f32);
        if x >= grid.left() && x <= grid.right() {
            // A flag on the ruler: a right triangle off the line, with a hairline of shadow.
            let flag = |dx: f32, dy: f32| vec![pos2(x + dx, ruler.top() + dy), pos2(x + 9.0 + dx, ruler.top() + dy), pos2(x + dx, ruler.top() + 9.0 + dy)];
            p.add(Shape::convex_polygon(flag(1.0, 1.0), egui::Color32::from_black_alpha(120), Stroke::NONE));
            p.line_segment([pos2(x, ruler.top()), pos2(x, grid.bottom())], Stroke::new(1.5, t::PLAYHEAD()));
            p.add(Shape::convex_polygon(flag(0.0, 0.0), t::PLAYHEAD(), Stroke::NONE));
        }
    }

    // Ruler: click or drag to move the song position. It is no Tab stop: all it does, it does where
    // the pointer is (the keyboard moves the song position with the transport's keys).
    let resp = widgets::hit(
        app,
        ui,
        "playlist.ruler",
        ruler,
        Sense::CLICK | Sense::DRAG,
        "Song position: click or drag (Alt: off the grid). Ctrl+drag sets the loop region, Shift+drag selects time (right-click it to cut, copy, paste or delete it); Ctrl+click and Shift+click clear them. Right-click adds a time marker",
    );
    // The range a modifier drags out, as the commands that set and clear it.
    let span = if ctrl {
        Some(("transport.loop", "transport.clearLoop"))
    } else if shift {
        Some(("playlist.selectTime", "playlist.selectTime"))
    } else {
        None
    };
    if let (Some((set, _)), true) = (span, resp.drag_started_by(PointerButton::Primary)) {
        app.playlist.ruler_from = ui.input(|i| i.pointer.press_origin()).map(|origin| (nearest(origin.x), set));
    }
    if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged_by(PointerButton::Primary)) {
        match (app.playlist.ruler_from, span) {
            (Some((from, set)), _) => {
                let to = nearest(pos.x);
                if to != from {
                    app.exec(set, json!({"start": from.min(to), "end": from.max(to)}));
                }
            }
            (None, Some((_, clear))) => {
                if resp.clicked() {
                    app.exec(clear, json!({}));
                }
            }
            (None, None) => {
                app.exec("transport.seek", json!({"tick": on_grid(tick_of(pos.x))}));
            }
        }
    }
    if resp.drag_stopped() {
        app.playlist.ruler_from = None;
    }
    // A right-click on the selected time opens its menu; anywhere else it drops a marker.
    let clicked_at = resp.interact_pointer_pos().filter(|_| resp.secondary_clicked()).map(|pos| tick_of(pos.x));
    let on_time = clicked_at.is_some_and(|at| time.is_some_and(|(from, to)| at >= from as f32 && at < to as f32));
    if let Some(at) = clicked_at.filter(|_| !on_time) {
        app.exec("marker.add", json!({"tick": on_grid(at)}));
    }
    let open = if on_time {
        Some(egui::SetOpenCommand::Bool(true))
    } else if resp.clicked() || resp.secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    let mut action = None;
    egui::Popup::context_menu(&resp).open_memory(open).show(|ui| {
        for (label, command) in [
            ("Cut", "playlist.cutTime"),
            ("Copy", "playlist.copyTime"),
            ("Paste", "playlist.pasteTime"),
            ("Delete", "playlist.deleteTime"),
            ("", ""),
            ("Insert silence", "playlist.insertSilence"),
            ("Loop", "playlist.loopSelection"),
            ("Select clips", "playlist.selectClipsInTime"),
            ("Zoom", "playlist.zoomSelection"),
            ("", ""),
            ("Deselect", "playlist.selectTime"),
        ] {
            if label.is_empty() {
                ui.separator();
            } else if widgets::menu_item(app, ui, "playlist.ruler.menu", &widgets::menu_id(label), label, true) {
                action = Some(command);
            }
        }
    });
    if let Some(command) = action {
        app.time_command(command);
    }
    if !marks.is_empty() {
        let head = Rect::from_min_max(pos2(picker.right(), marked.top()), marked.left_bottom());
        markerlane::show(app, ui, &project, &tempolane::Place { lane: marked, head, scroll, ppt }, &marks, grid.bottom(), &nearest);
    }

    // Grid: what the pointer does depends on the tool; Ctrl+drag on empty space always selects.
    let hint = TOOLS.iter().find(|(t, ..)| *t == tool).map_or("", |(.., hint)| hint);
    let resp = widgets::hit(
        app,
        ui,
        "playlist.grid",
        grid,
        Sense::click_and_drag(),
        &format!(
            "{hint}. Alt: off the grid. Right-click deletes a clip, Alt+right-click opens its menu. Shift+click adds to the selection, Shift+drag copies, Ctrl+click slices, Ctrl+drag on empty space selects. On an audio clip Shift+drag on its end stretches it and Ctrl+Alt+drag slides what it plays. Ctrl+X, C, V cut, copy and paste; Ctrl+B duplicates, Ctrl+E splits at the playhead, Ctrl+F crossfades"
        ),
    );
    // The grid is a drawing: a screen reader is told what is on it, and of each clip in sight as an item of a list.
    widgets::access(app, ui, resp.id, |node| {
        node.set_label(format!("Playlist, {} clips on {} tracks, {} selected", project.clips.len(), project.tracks.len(), app.playlist.selected.len()));
    });
    // Something dragged out of the browser, over the grid (`playlist.grid`) or a track's header
    // (`playlist.track<n>.head`, or its name over it): the track and the grid line it would land
    // on. On a header it lands on that track at the playhead (the song's: in pattern mode it stands at the start).
    if app.drag.is_some()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        let over_grid = resp.contains_pointer() && grid.contains(pos);
        let place = match (over_grid, dropped_on_head) {
            (true, _) => Some((track_of(pos.y), on_grid(tick_of(pos.x)))),
            (false, Some(track)) => Some((track, on_grid(if app.session.song_mode { app.transport.tick as f32 } else { 0.0 }))),
            (false, None) => None,
        };
        if let Some((track, start)) = place
            && app.offer_drop(|payload| payload.on_playlist(track, start))
        {
            let landing = Rect::from_min_size(pos2(x_of(start as f32), y_of(track)), vec2((bar as f32 * ppt).max(24.0), h_of(track)));
            p.with_clip_rect(grid).rect_stroke(landing.shrink(1.0), 2.0, Stroke::new(1.5, t::ACCENT()), egui::StrokeKind::Inside);
        }
    }
    // The keyboard's cursor, while the grid has the keyboard: kept in sight, ringed in the focus
    // colour, and told to a screen reader as where it stands ("track 2, bar 2 beat 3").
    let keys = app.focus.canvas(ui, &resp);
    let cell = match app.snap_grid(project.beat_ticks(), bar) {
        1 => project.beat_ticks(),
        cell => cell,
    };
    if !keys.is_empty() {
        keyboard(app, &keys, (cell, bar));
        let ((tick, track), view) = (app.playlist.cursor, &mut app.playlist);
        let (tick, top) = (tick as f32, tops.get(track).copied().unwrap_or(0.0));
        view.scroll = view.scroll.min(tick).max(tick + cell as f32 - grid.width() / ppt).max(0.0);
        view.scroll_y = view.scroll_y.min(top).max(top + h_of(track) - grid.height()).clamp(0.0, max_scroll_y);
        ui.ctx().request_repaint();
    }
    if resp.has_focus() {
        let (tick, track) = app.playlist.cursor;
        let at = Rect::from_min_max(pos2(x_of(tick as f32), y_of(track)), pos2(x_of(tick.saturating_add(cell) as f32), y_of(track) + h_of(track)));
        g.rect_stroke(at, 2.0, Stroke::new(2.0, t::FOCUS()), StrokeKind::Inside);
        widgets::access(app, ui, resp.id, |node| node.set_value(format!("track {}, {}", track + 1, focus::beat_place(tick, project.beat_ticks(), bar))));
    }
    let clip_at = |pos: Pos2| project.clips.iter().enumerate().rev().find(|(_, c)| shown(c) && clip_rect(c).contains(pos)).map(|(i, c)| (i, clip_rect(c), c));
    // An automation clip is drawn in, not moved about: under the pencil the hint says how.
    if tool == Tool::Draw && resp.hover_pos().and_then(clip_at).is_some_and(|(.., clip)| matches!(clip.source, ClipSource::Automation { .. })) {
        app.hint = "Automation clip: click to add a point, drag a point, drag the middle of a stretch to bend it. Right-click a point for its menu; double-click opens the curve's editor".into();
    }
    // Picking a clip picks the group it is in.
    let with_group = |clips: Vec<usize>| loopcraft_engine::workspace::grouped(&project, clips);
    // What of an automation curve is under a position: (clip, automation clip, the point or handle).
    let point_at = |pos: Pos2| {
        let (i, cr, c) = clip_at(pos)?;
        let ClipSource::Automation { index } = c.source else { return None };
        Some((i, index, autocurve::hit(&curve_of(c, cr), project.automation.get(index)?, pos)?))
    };
    // A click that closes the menu does nothing else.
    let menu_open = resp.context_menu_opened();
    let key = app.drag_key("clip");
    let pressed_at = ui.input(|i| i.pointer.press_origin()).filter(|_| !menu_open && resp.drag_started_by(PointerButton::Primary));
    if let Some(origin) = pressed_at {
        let point = point_at(origin).filter(|_| tool == Tool::Draw && !ctrl);
        app.playlist.drag = match (tool, clip_at(origin)) {
            _ if point.is_some() => point.map(|(clip, automation, hit)| Drag::Curve { clip, automation, hit }),
            (Tool::Paint, _) if !ctrl => {
                // The whole run is one undo step.
                app.playlist.selected.clear();
                let (track, start) = (track_of(origin.y), on_grid(tick_of(origin.x)));
                let laid = app.place_clip(track, start, Some(&key));
                let step = laid.and_then(|clip| app.session.project.clips.get(clip)).map(|c| c.len.max(1));
                step.map(|step| Drag::Paint { origin: start, step, last: (track, 0) })
            }
            // The pencil on empty space places a clip and keeps hold of it.
            (Tool::Draw, None) if !ctrl => {
                app.playlist.selected.clear();
                let clip = app.place_clip(track_of(origin.y), on_grid(tick_of(origin.x)), Some(&key));
                clip.map(|clip| Drag::Move { clip, grab: tick_of(origin.x) - on_grid(tick_of(origin.x)) as f32 })
            }
            (Tool::Draw | Tool::Select, Some((i, cr, c))) => {
                let grab = tick_of(origin.x) - c.start as f32;
                if !shift && !app.playlist.selected.contains(&i) {
                    app.playlist.selected = with_group(vec![i]);
                }
                let audio = matches!(c.source, ClipSource::Audio { .. });
                Some(match edge_at(origin.x, cr) {
                    // Shift on the end of an audio clip stretches what it plays, where a plain drag uncovers more of it.
                    Some(false) if shift && audio => Drag::Stretch { clip: i },
                    Some(left) => Drag::Resize { clip: i, left },
                    // Ctrl+Alt slides what an audio clip plays under it.
                    None if ctrl && alt && audio => Drag::Slip { clip: i, grab: tick_of(origin.x), offset: c.offset },
                    None if shift => {
                        // Shift-drag leaves the clip where it is and carries off a copy.
                        let copy = app.clip_command("playlist.duplicateClip", json!({"clip": i})).and_then(|v| v["clip"].as_u64()).map_or(i, |n| n as usize);
                        app.clip_command("playlist.setClip", json!({"clip": copy, "start": c.start}));
                        app.playlist.selected = vec![copy];
                        Drag::Move { clip: copy, grab }
                    }
                    None => Drag::Move { clip: i, grab },
                })
            }
            (Tool::Select, None) => Some(Drag::Band { origin }),
            (_, None) if ctrl => Some(Drag::Band { origin }),
            _ => None,
        };
    }
    if let (Some(drag), Some(pos)) = (app.playlist.drag, resp.interact_pointer_pos().filter(|_| resp.dragged())) {
        match drag {
            Drag::Curve { clip, automation, hit } => {
                if let Some(c) = project.clips.get(clip) {
                    autocurve::drag(app, &curve_of(c, clip_rect(c)), automation, hit, pos, 1, &key);
                }
            }
            Drag::Move { clip, grab } => {
                let (start, track) = (nearest(pos.x - grab * ppt), track_of(pos.y));
                let group = &app.playlist.selected;
                match project.clips.get(clip) {
                    // A selected clip drags the whole selection by the same amount.
                    Some(c) if group.len() > 1 && group.contains(&clip) => {
                        let (dstart, dtrack) = (i64::from(start) - i64::from(c.start), track as i64 - c.track as i64);
                        if dstart != 0 || dtrack != 0 {
                            let params = json!({"clips": group, "dstart": dstart, "dtrack": dtrack, "drag": key});
                            app.clip_command("playlist.moveClips", params);
                        }
                    }
                    _ => {
                        app.clip_command("playlist.setClip", json!({"clip": clip, "start": start, "track": track, "drag": key}));
                    }
                }
            }
            Drag::Resize { clip, left } => {
                if let Some(c) = project.clips.get(clip) {
                    let (at, least) = (nearest(pos.x), snap_to.min(c.len));
                    // From the start, the clip gives up or takes back what it plays, which stays
                    // where it is: no earlier than the start of its source.
                    let start = if left { at.clamp(c.start.saturating_sub(c.offset), c.end().saturating_sub(least)) } else { c.start };
                    let len = if left { c.end().saturating_sub(start) } else { at.saturating_sub(start).max(snap_to) };
                    if (start, len) != (c.start, c.len) {
                        let offset = c.offset.saturating_add(start).saturating_sub(c.start);
                        app.clip_command("playlist.setClip", json!({"clip": clip, "start": start, "len": len, "offset": offset, "drag": key}));
                    }
                }
            }
            // shortcut: each step of the drag rounds the clip's offset and fades to a tick; stretch
            // from where the gesture began if a long drag is seen to creep.
            Drag::Stretch { clip } => {
                let stretched = project.clips.get(clip).map(|c| (c.len, nearest(pos.x).saturating_sub(c.start).max(snap_to)));
                if let Some((_, len)) = stretched.filter(|(was, len)| was != len) {
                    app.clip_command("playlist.clipProps", json!({"clip": clip, "len": len, "drag": key}));
                }
            }
            Drag::Slip { clip, grab, offset } => {
                if let Some(c) = project.clips.get(clip) {
                    // No further than the sample goes: it starts no later than the clip and ends no earlier.
                    let room = app.session.clip_audio(c).map_or(0.0, |audio| audio.ticks() as f32 - c.len as f32).max(0.0);
                    let to = (offset as f32 - (tick_of(pos.x) - grab)).clamp(0.0, room).round() as u32;
                    if to != c.offset {
                        app.clip_command("playlist.setClip", json!({"clip": clip, "offset": to, "drag": key}));
                    }
                }
            }
            Drag::Band { origin } => {
                let band = Rect::from_two_pos(origin, pos);
                g.rect_filled(band, 2.0, t::ACCENT().gamma_multiply(0.15));
                g.rect_stroke(band, 2.0, line(t::ACCENT()), StrokeKind::Inside);
                let inside = project.clips.iter().enumerate().filter(|(_, c)| shown(c) && clip_rect(c).intersects(band));
                app.playlist.selected = with_group(inside.map(|(i, _)| i).collect());
            }
            Drag::Paint { origin, step, last } => {
                // One clip per clip length on the pointer's track, for every step it crossed.
                let (track, reached) = (track_of(pos.y), ((tick_of(pos.x) - origin as f32) / step as f32).floor() as i64);
                let (mut at, mut moved) = (last.1, track != last.0);
                for _ in 0..PAINT_BURST {
                    if at != reached {
                        at += (reached - at).signum();
                    } else if !moved {
                        break;
                    }
                    moved = false;
                    // Back over what is already laid adds nothing.
                    if let Ok(start) = u32::try_from(i64::from(origin).saturating_add(at.saturating_mul(i64::from(step))))
                        && !app.session.project.clips.iter().any(|c| c.track == track && c.start == start)
                    {
                        app.place_clip(track, start, Some(&key));
                    }
                }
                app.playlist.drag = Some(Drag::Paint { origin, step, last: (track, at) });
            }
        }
    }
    if resp.drag_stopped() {
        app.playlist.drag = None;
    }
    // The delete tool takes every clip the pointer crosses.
    let swept =
        resp.interact_pointer_pos().filter(|_| tool == Tool::Delete && !ctrl && !menu_open && (resp.clicked() || resp.dragged_by(PointerButton::Primary)));
    if let Some((i, ..)) = swept.and_then(clip_at) {
        let mut params = json!({"clips": [i]});
        if !resp.clicked() {
            params["drag"] = json!(key);
        }
        app.exec("playlist.removeClips", params);
    }
    if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked() && !menu_open) {
        // A second click in quick succession (a third counts the click before the pair with it). Only
        // the click before it can have added the point it takes back.
        let twice = resp.double_clicked() || resp.triple_clicked();
        if !twice {
            app.curves.added = None;
        }
        match (tool, clip_at(pos)) {
            // Ctrl-click (or the slice tool) cuts the clip at the grid line nearest the pointer.
            (_, Some((i, ..))) if ctrl || tool == Tool::Slice => {
                app.clip_command("playlist.sliceClip", json!({"clip": i, "tick": nearest(pos.x)}));
            }
            (_, Some((i, ..))) if shift => {
                let selected = &mut app.playlist.selected;
                match selected.iter().position(|s| *s == i) {
                    Some(at) => drop(selected.remove(at)),
                    None => selected.push(i),
                }
            }
            (Tool::Mute, Some((i, ..))) => {
                app.clip_command("playlist.muteClips", json!({"clips": [i]}));
            }
            (Tool::Select, hit) => app.playlist.selected = with_group(hit.map(|(i, ..)| i).into_iter().collect()),
            (Tool::Draw | Tool::Paint, Some((i, cr, c))) => {
                if !app.playlist.selected.contains(&i) {
                    app.playlist.selected = with_group(vec![i]);
                }
                match c.source {
                    // A double-click opens the pattern in its editor.
                    ClipSource::Pattern { index } if twice => open_pattern(app, &project, index),
                    ClipSource::Pattern { index } => {
                        app.playlist.source = None;
                        app.exec("pattern.select", json!({"pattern": index}));
                    }
                    // An audio clip opens what it plays in the audio editor.
                    ClipSource::Audio { channel } if twice => {
                        if let Some(at) = project.channels.iter().position(|ch| ch.id == channel) {
                            app.exec("audio.edit", json!({"channel": at}));
                        }
                    }
                    // A double-click opens the curve in the automation editor; the point its first click added goes again.
                    ClipSource::Automation { index } if twice => {
                        if let Some((automation, point)) = app.curves.added.take() {
                            app.exec("automation.removePoint", json!({"automation": automation, "index": point}));
                        }
                        app.exec("automation.edit", json!({"automation": index}));
                    }
                    // A click on an automation clip adds a point there.
                    ClipSource::Automation { index } if point_at(pos).is_none() => {
                        let curve = curve_of(c, cr);
                        let added = app.exec("automation.point", json!({"automation": index, "tick": curve.tick(pos.x), "value": curve.level(pos.y)}));
                        app.curves.added = added.and_then(|out| Some((index, out["index"].as_u64()? as usize)));
                    }
                    _ => {}
                }
            }
            (Tool::Draw | Tool::Paint, None) if !ctrl => {
                app.playlist.selected.clear();
                app.place_clip(track_of(pos.y), on_grid(tick_of(pos.x)), None);
            }
            _ => {}
        }
    }
    // The clip menu opens from a clip's menu button or with Alt+right-click.
    let (mut opened, mut point_menu) = (None, None);
    if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.secondary_clicked()) {
        if alt {
            opened = clip_at(pos).map(|(i, ..)| (i, nearest(pos.x)));
        } else if let Some((_, automation, hit)) = point_at(pos) {
            // Right-click opens the menu of the point under the pointer, straightens the stretch whose
            // handle is there, and else deletes the clip.
            match hit {
                autocurve::Hit::Point(index) => point_menu = Some((automation, index)),
                autocurve::Hit::Handle(index) => drop(app.exec("automation.shape", json!({"automation": automation, "index": index, "tension": 0}))),
            }
        } else if let Some((i, ..)) = clip_at(pos) {
            // Right-clicking one of several selected clips deletes them all.
            let group = std::mem::take(&mut app.playlist.selected);
            app.exec("playlist.removeClips", json!({"clips": if group.contains(&i) { group } else { vec![i] }}));
        }
    }
    for (i, button) in menu_buttons {
        let id = format!("playlist.clip{i}.menu");
        if widgets::hit(app, ui, &id, button, Sense::click(), "Clip menu: mute, duplicate, slice, make unique, group, consolidate to audio, select alike; an audio clip's gain, fades, pitch and stretch, crossfade, chop and strip silence")
            .clicked()
        {
            opened = Some((i, app.transport.tick as u32));
        }
    }
    for (i, out, handle) in fade_handles {
        let (name, param) = if out { ("fadeOut", "fade_out") } else { ("fadeIn", "fade_in") };
        let hint = "Fade: drag along the clip to set how long it takes; Alt+drag up bends it to equal power, down to an S, back level to a straight line";
        let resp = widgets::hit(app, ui, &format!("playlist.clip{i}.{name}"), handle, Sense::drag(), hint);
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(if alt { egui::CursorIcon::ResizeVertical } else { egui::CursorIcon::ResizeHorizontal });
        }
        if let (Some(pos), Some(c)) = (resp.interact_pointer_pos().filter(|_| resp.dragged()), project.clips.get(i)) {
            let mut params = json!({"clip": i, "drag": app.drag_key(name)});
            if alt {
                // How far the pointer is above or below where it took hold picks the shape.
                let dy = ui.input(|i| i.pointer.press_origin()).map_or(0.0, |from| pos.y - from.y);
                let shape = [FadeCurve::EqualPower, FadeCurve::Linear, FadeCurve::SCurve][usize::from(dy >= -BEND) + usize::from(dy > BEND)];
                params[if out { "curve_out" } else { "curve_in" }] = json!(shape);
            } else {
                let at = tick_of(pos.x - if out { -HANDLE } else { HANDLE } / 2.0).clamp(c.start as f32, c.end() as f32);
                params[param] = json!(if out { c.end() as f32 - at } else { at - c.start as f32 });
            }
            app.clip_command("playlist.clipProps", params);
        }
    }
    for (i, handle) in gain_handles {
        let hint = "Clip gain: drag up or down; double-click for 0 dB";
        let resp = widgets::hit(app, ui, &format!("playlist.clip{i}.gain"), handle, Sense::click_and_drag(), hint);
        let Some(gain) = project.clips.get(i).map(|c| c.audio.gain).filter(|_| resp.hovered() || resp.dragged() || resp.double_clicked()) else { continue };
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        // The level it is at, over the handle.
        let said = g.layout_no_wrap(format!("{gain:+.1} dB"), font(9.5), t::TEXT());
        let plate = Align2::CENTER_BOTTOM.anchor_size(handle.center_top() - vec2(0.0, 4.0), said.size());
        g.rect_filled(plate.expand(2.0), 2.0, t::INSET());
        g.galley(plate.min, said, t::TEXT());
        if resp.drag_started() {
            app.playlist.gain_grab = gain;
        }
        let dragged = resp.interact_pointer_pos().filter(|_| resp.dragged()).zip(ui.input(|i| i.pointer.press_origin())).map(|(at, from)| at.y - from.y);
        let to = match dragged {
            _ if resp.double_clicked() => 0.0,
            Some(dy) => ((app.playlist.gain_grab - dy * GAIN_PER_PX) * 10.0).round() / 10.0,
            None => gain,
        };
        if to.clamp(CLIP_GAIN_DB.0, CLIP_GAIN_DB.1) != gain {
            app.clip_command("playlist.clipProps", json!({"clip": i, "gain": to, "drag": app.drag_key("gain")}));
        }
    }
    let open = if opened.is_some() || point_menu.is_some() {
        (app.playlist.menu, app.curves.menu) = (opened, point_menu);
        Some(egui::SetOpenCommand::Bool(true))
    } else if resp.clicked() || resp.secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    let point_menu = app.curves.menu;
    let menu = app.playlist.menu.and_then(|(i, tick)| Some((i, tick, project.clips.get(i)?)));
    // Mute and duplicate take the whole selection when the clip is part of it.
    let group = menu.map_or(Vec::new(), |(i, ..)| if app.playlist.selected.contains(&i) { app.playlist.selected.clone() } else { vec![i] });
    let playhead = app.transport.tick as u32;
    let mut action: Option<(&str, Value)> = None;
    // A tool that asks for numbers first: its dialog, and what it opens on.
    let mut dialog: Option<(&str, Value)> = None;
    let mut alike = None;
    egui::Popup::context_menu(&resp).open_memory(open).show(|ui| {
        if let Some((automation, index)) = point_menu {
            return autocurve::point_menu(app, ui, "playlist.point", automation, index);
        }
        let Some((i, tick, clip)) = menu else { return ui.close() };
        // The submenus' own entries, registered once the items have let go of the app.
        let mut subs: Vec<(&str, &str, egui::Response)> = Vec::new();
        let mut item = |ui: &mut Ui, id: &str, label: &str, enabled: bool| widgets::menu_item(app, ui, "playlist.menu", id, label, enabled);
        if item(ui, "mute", if clip.muted { "Unmute" } else { "Mute" }, true) {
            action = Some(("playlist.muteClips", json!({"clips": group, "muted": !clip.muted})));
        }
        if item(ui, "duplicate", "Duplicate", true) {
            action = Some(("playlist.duplicateClips", json!({"clips": group})));
        }
        // Where the menu was opened when that is inside the clip, else under the playhead.
        let cut = [tick, playhead].into_iter().find(|at| *at > clip.start && *at < clip.end());
        if item(ui, "slice", if cut == Some(tick) { "Slice here" } else { "Slice at the playhead" }, cut.is_some()) {
            action = Some(("playlist.sliceClip", json!({"clip": i, "tick": cut})));
        }
        if item(ui, "split", "Split selected at the playhead", true) {
            action = Some(("playlist.split", json!({"clips": group, "tick": playhead})));
        }
        if matches!(clip.source, ClipSource::Pattern { .. }) && item(ui, "unique", "Make unique", true) {
            action = Some(("playlist.makeUnique", json!({"clip": i})));
        }
        // The selection becomes one group; a grouped clip can leave with the rest of its group.
        if item(ui, "group", "Group", group.len() > 1) {
            action = Some(("playlist.group", json!({"clips": group})));
        }
        if item(ui, "ungroup", "Ungroup", clip.group != 0) {
            action = Some(("playlist.ungroup", json!({"clips": [i]})));
        }
        if !matches!(clip.source, ClipSource::Automation { .. }) && item(ui, "consolidate", "Consolidate selected clips to audio…", true) {
            dialog = Some(("consolidate", json!({"clips": group, "effects": true})));
        }
        if let ClipSource::Audio { channel } = clip.source {
            ui.separator();
            let audio = clip.audio;
            // The takes of one loop recording lie over each other in one group, all muted but one.
            let lies_over = |other: &loopcraft_project::Clip| {
                other.group == clip.group && other.track == clip.track && other.start < clip.end() && clip.start < other.end()
            };
            if clip.group != 0 && project.clips.iter().filter(|other| lies_over(other)).count() > 1 {
                for (id, label, enabled, step) in
                    [("useTake", "Use this take", clip.muted, 0), ("nextTake", "Use next take", true, 1), ("previousTake", "Use previous take", true, -1)]
                {
                    if item(ui, id, label, enabled) {
                        action = Some(("playlist.useTake", json!({"clip": i, "step": step})));
                    }
                }
                if item(ui, "deleteOtherTakes", "Delete other takes", true) {
                    action = Some(("playlist.deleteOtherTakes", json!({"clip": i})));
                }
                ui.separator();
            }
            if item(ui, "edit", "Edit sample…", true) {
                action = Some(("audio.edit", json!({"channel": project.channels.iter().position(|c| c.id == channel)})));
            }
            if item(ui, "reverse", if audio.reversed { "Play forwards" } else { "Reverse" }, true) {
                action = Some(("playlist.clipProps", json!({"clip": i, "reversed": !audio.reversed})));
            }
            let gain = widgets::sub_menu(ui, "Gain", |ui| {
                for db in CLIP_GAINS {
                    if item(ui, &format!("gain{db}"), &format!("{db:+} dB"), audio.gain != db) {
                        action = Some(("playlist.clipProps", json!({"clip": i, "gain": db})));
                    }
                }
            });
            if item(ui, "removeFades", "Remove fades", audio.fade_in > 0 || audio.fade_out > 0) {
                action = Some(("playlist.clipProps", json!({"clip": i, "fade_in": 0, "fade_out": 0})));
            }
            let curve = widgets::sub_menu(ui, "Fade curve", |ui| {
                for (shape, label) in FadeCurve::ALL.into_iter().zip(["Straight", "Equal power", "S-curve"]) {
                    if item(ui, &format!("curve{shape:?}"), label, (audio.curve_in, audio.curve_out) != (shape, shape)) {
                        action = Some(("playlist.clipProps", json!({"clip": i, "curve_in": shape, "curve_out": shape})));
                    }
                }
            });
            if item(ui, "crossfade", "Crossfade", true) {
                action = Some(("playlist.crossfade", crossing(&group)));
            }
            ui.separator();
            if item(ui, "pitch", "Pitch and stretch…", true) {
                dialog = Some(("clipPitch", json!({"clip": i, "transpose": audio.transpose, "fine": audio.fine, "stretch": audio.stretch})));
            }
            if item(ui, "fitBars", "Fit to bars…", true) {
                dialog = Some(("fitBars", json!({"clip": i, "bars": (clip.len as f32 / bars.at(clip.start).len as f32).round().max(1.0)})));
            }
            if item(ui, "resetStretch", "Reset stretch", audio.stretched()) {
                action = Some(("playlist.clipProps", json!({"clip": i, "stretch": 1})));
            }
            if item(ui, "chop", "Chop at transients…", !audio.reversed) {
                dialog = Some(("chopClip", json!({"clip": i})));
            }
            if item(ui, "stripSilence", "Strip silence…", !audio.reversed) {
                dialog = Some(("stripSilence", json!({"clip": i})));
            }
            subs = vec![("playlist.menu.gain", "Gain", gain), ("playlist.menu.fadeCurve", "Fade curve", curve)];
        }
        if let ClipSource::Automation { index } = clip.source {
            ui.separator();
            if item(ui, "editCurve", "Edit curve…", true) {
                action = Some(("automation.edit", json!({"automation": index})));
            }
            if item(ui, "properties", "Properties and LFO…", true) {
                action = Some(("automation.props", json!({"automation": index})));
            }
        }
        ui.separator();
        if item(ui, "selectSource", "Select all of this source", true) {
            alike = Some(&clip.source);
        }
        for (id, label, entry) in subs {
            widgets::submenu(app, ui, id, label, &entry);
        }
    });
    if let Some((command, params)) = action {
        app.clip_command(command, params);
    }
    if let Some((tool, given)) = dialog {
        crate::pianotools::open(app, tool, &given);
    }
    if let Some(source) = alike {
        app.playlist.selected = project.clips.iter().enumerate().filter(|(_, c)| c.source == *source).map(|(i, _)| i).collect();
    }

    app.playlist.hovered = ui.rect_contains_pointer(full);
    app.playlist.seen = ui.ctx().cumulative_frame_nr();
    if app.playlist.hovered && !ui.ctx().text_edit_focused() {
        let pressed = |modifiers: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::COMMAND, Key::A) {
            app.playlist.selected = (0..project.clips.len()).collect();
        }
        // Delete, cut and copy take the selected clips, else the selected time.
        let group = app.playlist.selected.clone();
        let edits = [(Key::Delete, "remove", "delete"), (Key::Backspace, "remove", "delete"), (Key::X, "cut", "cut"), (Key::C, "copy", "copy")];
        for (key, clips, of_time) in edits {
            if !pressed(if clips == "remove" { Modifiers::NONE } else { Modifiers::COMMAND }, key) {
                continue;
            }
            if !group.is_empty() {
                app.exec(&format!("playlist.{clips}Clips"), json!({"clips": group}));
            } else if time.is_some() {
                app.time_command(&format!("playlist.{of_time}Time"));
            }
        }
        // The copies follow the span the selection covers, and take the selection.
        if !group.is_empty() && (pressed(Modifiers::COMMAND, Key::D) || pressed(Modifiers::COMMAND, Key::B)) {
            app.clip_command("playlist.duplicateClips", json!({"clips": group}));
        }
        // Ctrl+F crosses the selected clips over, Ctrl+E cuts them at the playhead.
        if !group.is_empty() && pressed(Modifiers::COMMAND, Key::F) {
            app.clip_command("playlist.crossfade", crossing(&group));
        }
        if !group.is_empty() && pressed(Modifiers::COMMAND, Key::E) {
            app.clip_command("playlist.split", json!({"clips": group, "tick": playhead}));
        }
        // With Shift the song opens up for what is pasted; without, the clips land at the
        // playhead, on the first selected clip's track or the one under the pointer.
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::V) {
            app.time_command("playlist.pasteTime");
        }
        if pressed(Modifiers::COMMAND, Key::V) {
            let under = ui.input(|i| i.pointer.hover_pos()).filter(|pos| grid.contains(*pos)).map(|pos| track_of(pos.y));
            let track = group.first().and_then(|first| project.clips.get(*first)).map(|c| c.track).or(under);
            app.clip_command("playlist.pasteClips", json!({"at": app.transport.tick, "track": track}));
        }
    }
    // (Alt turns the wheel to the tracks' heights.)
    if resp.hovered() && !alt {
        let (delta, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
        let view = &mut app.playlist;
        if zoom != 1.0 {
            view.px_per_tick = (view.px_per_tick * zoom).clamp(ZOOM.0, ZOOM.1);
        }
        view.scroll = (view.scroll - delta.x / ppt).max(0.0);
        view.scroll_y = (view.scroll_y - delta.y).clamp(0.0, max_scroll_y);
    }
    // The overview of the song (and some bars after it) across the top, the scroll bar down the tracks.
    let page = grid.width() / ppt;
    let song = (project.song_len().saturating_add(bar.saturating_mul(8)) as f32).max(scroll + page);
    p.rect_filled(Rect::from_min_max(pos2(picker.right(), rect.top()), pos2(rect.right(), ruler.top())), 0.0, t::INSET());
    overview::show(app, ui, &project, Rect::from_min_max(pos2(grid.left(), rect.top()), pos2(grid.right(), ruler.top())), grid.width(), song);
    let down = Rect::from_min_max(grid.right_top(), pos2(rect.right(), grid.bottom()));
    if let Some(to) = widgets::scrollbar(app, ui, &p, "playlist.scroll.y", down, scroll_y, grid.height(), rows_h, "Scroll through the tracks") {
        app.playlist.scroll_y = to;
    }
    // The pointer shows what a press would do: take hold of a clip, or use the tool in hand.
    if let Some(pos) = resp.hover_pos() {
        match clip_at(pos).filter(|_| matches!(tool, Tool::Draw | Tool::Select)) {
            Some((_, cr, _)) => {
                ui.ctx().set_cursor_icon(if edge_at(pos.x, cr).is_some() { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::Grab })
            }
            None if tool == Tool::Select => ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair),
            None => widgets::tool_cursor(ui, pos, tool),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ControlRequest;
    use loopcraft_engine::Session;

    /// Only the playlist's own keys and drags: the preferences are one per process, and other tests rebind shortcuts.
    #[test]
    fn edges_resize_the_ruler_selects_time_and_the_clipboard_keys_work_on_clips() {
        let mut session = Session::default();
        session.view.browser = false;
        session.execute("playlist.addClip", &json!({"start": 384})).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut h = egui_kittest::Harness::builder().with_size(vec2(1400.0, 860.0)).build_eframe(|_| LoopcraftApp::new(session).with_control(rx));
        // A control request, then the frames its pointer events take to play back.
        let mut send = |method: &str, params: Value| {
            let (reply, replies) = std::sync::mpsc::channel();
            tx.send(ControlRequest::new(method, params, reply)).unwrap();
            for _ in 0..24 {
                for event in h.state_mut().take_synthetic_input() {
                    h.event(event);
                }
                h.step();
            }
            let reply = replies.try_recv().unwrap();
            assert_eq!(reply["ok"], true, "{method}: {reply}");
            let app = h.state();
            let rect = |id: &str| app.last_widgets.iter().rev().find(|(widget, _)| widget == id).map(|(_, rect)| *rect);
            let clips: Vec<_> = app.session.project.clips.iter().map(|c| (c.track, c.start, c.len, c.offset)).collect();
            (clips, app.session.view.arrange.time, app.playlist.selected.clone(), rect("playlist.clip0"), rect("playlist.ruler"))
        };
        let (.., clip, ruler) = send("ui.widgets", json!({}));
        let (clip, ruler, beat) = (clip.unwrap(), ruler.unwrap(), View::default().px_per_tick * 96.0);

        // The start moves a beat later and the offset with it: what the clip plays stays put.
        let edge = clip.left_center() + vec2(2.0, 0.0);
        let (clips, ..) = send("ui.drag", json!({"from": [edge.x, edge.y], "to": [edge.x + beat, edge.y]}));
        assert_eq!(clips, [(0, 480, 288, 96)]);
        // No earlier than the start of its source.
        let (clips, ..) = send("ui.drag", json!({"from": [edge.x + beat, edge.y], "to": [edge.x - 3.0 * beat, edge.y]}));
        assert_eq!(clips, [(0, 384, 384, 0)]);
        // With Alt the edge leaves the grid.
        let (clips, ..) = send("ui.drag", json!({"from": [edge.x, edge.y], "to": [edge.x + beat / 2.0, edge.y], "alt": true}));
        assert!(clips[0].1 > 384 && clips[0].1 % 96 != 0 && clips[0].1 + clips[0].2 == 768 && clips[0].3 == clips[0].1 - 384, "{clips:?}");
        send("engine.execute", json!({"command": "edit.undo"}));

        let from = ruler.left_center() + vec2(beat, 0.0);
        let (_, time, ..) = send("ui.drag", json!({"from": [from.x, from.y], "to": [from.x + 4.0 * beat, from.y], "shift": true}));
        assert_eq!(time, Some((96, 480)));
        let (_, time, ..) = send("ui.click", json!({"x": from.x, "y": from.y, "shift": true}));
        assert_eq!(time, None, "Shift+click clears it");

        // Over the playlist, copy and paste are the playlist's: the copy lands at the playhead and is selected.
        send("ui.click", json!({"id": "playlist.tool.select"}));
        send("ui.click", json!({"id": "playlist.clip0"}));
        send("ui.key", json!({"key": "C", "ctrl": true}));
        let (clips, _, selected, ..) = send("ui.key", json!({"key": "V", "ctrl": true}));
        assert_eq!((clips, selected), (vec![(0, 384, 384, 0), (0, 0, 384, 0)], vec![1]));
        let (clips, _, selected, ..) = send("ui.key", json!({"key": "B", "ctrl": true}));
        assert_eq!((clips.len(), clips[2], selected), (3, (0, 384, 384, 0), vec![2]), "Ctrl+B duplicates to the right");
        let (clips, ..) = send("ui.key", json!({"key": "X", "ctrl": true}));
        assert_eq!(clips.len(), 2);

        // The selection names clips by their place: it rides out a drag of its own clip and an
        // edit of something else.
        let (_, _, selected, clip, _) = send("ui.click", json!({"id": "playlist.clip0"}));
        let at = clip.unwrap().center();
        let (clips, _, dragged, ..) = send("ui.drag", json!({"from": [at.x, at.y], "to": [at.x + beat, at.y]}));
        let (_, _, kept, ..) = send("engine.execute", json!({"command": "mixer.set", "params": {"insert": 1, "volume": 0.5}}));
        assert_eq!((selected, dragged, kept, clips[0].1), (vec![0], vec![0], vec![0], 480));
        // When the clips change behind the playlist (here one goes and another comes, which
        // leaves as many as before) it lets go of them.
        let app = h.state_mut();
        app.exec("playlist.removeClip", json!({"clip": 0}));
        app.exec("playlist.addClip", json!({"start": 1536}));
        h.step();
        assert!(h.state().session.project.clips.len() == 2 && h.state().playlist.selected.is_empty());
    }

    /// An audio clip's own handles and drags, its keys, and the dialog its menu opens.
    #[test]
    fn an_audio_clip_is_stretched_slipped_faded_and_crossed_over_by_hand() {
        let mut session = Session::default();
        session.view.browser = false;
        // Ten seconds of a tone: 2080 ticks at 130 BPM.
        let tone = (0..80_000).map(|i| (i as f32 * 0.05).sin() * 0.4).collect();
        session.add_sample("take.wav", loopcraft_dsp::AudioBuffer { sample_rate: 8000, channels: vec![tone] });
        let channel = session.execute("channel.add", &json!({"kind": "sampler", "sample": "take.wav"})).unwrap()["channel"].clone();
        session.execute("playlist.addClip", &json!({"audio": channel, "start": 384, "len": 768})).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut h = egui_kittest::Harness::builder().with_size(vec2(1400.0, 860.0)).build_eframe(|_| LoopcraftApp::new(session).with_control(rx));
        // A control request and the frames its pointer events take; then the clips, and where a control is.
        let mut send = |method: &str, params: Value, id: &str| {
            let (reply, replies) = std::sync::mpsc::channel();
            tx.send(ControlRequest::new(method, params, reply)).unwrap();
            for _ in 0..24 {
                // (A frame's events together: the two clicks of a double-click stay close.)
                let events = h.state_mut().take_synthetic_input();
                h.input_mut().events.extend(events);
                h.step();
            }
            let reply = replies.try_recv().unwrap();
            assert_eq!(reply["ok"], true, "{method}: {reply}");
            let app = h.state();
            let rect = app.last_widgets.iter().rev().find(|(widget, _)| widget == id).map(|(_, rect)| *rect);
            (app.session.project.clips.clone(), rect.unwrap_or(Rect::NOTHING), app.session.view.piano.dialog.is_some())
        };
        let drag = |from: Pos2, by: egui::Vec2, keys: &str| {
            let mut params = json!({"from": [from.x, from.y], "to": [from.x + by.x, from.y + by.y]});
            for key in keys.split_whitespace() {
                params[key] = json!(true);
            }
            params
        };
        let run = |command: &str, params: Value| json!({"command": command, "params": params});
        let beat = View::default().px_per_tick * 96.0;
        let (_, clip, _) = send("ui.widgets", json!({}), "playlist.clip0");

        // Shift on the end stretches: the clip is two beats longer and plays what it played, slower.
        // (Below the handles, which sit in the upper half of the clip.)
        let (end, middle) = (clip.right_bottom() - vec2(2.0, 8.0), clip.center() + vec2(30.0, 8.0));
        let (clips, ..) = send("ui.drag", drag(end, vec2(2.0 * beat, 0.0), "shift"), "");
        assert_eq!((clips[0].start, clips[0].len, clips[0].offset, clips[0].audio.stretch), (384, 960, 0, 1.25));
        // Without Shift the end uncovers more of the sample, as it did.
        let (clips, ..) = send("ui.drag", drag(end + vec2(2.0 * beat, 0.0), vec2(-2.0 * beat, 0.0), ""), "");
        assert_eq!((clips[0].len, clips[0].audio.stretch), (768, 1.25));
        send("engine.execute", run("edit.undo", json!({})), "");
        send("engine.execute", run("edit.undo", json!({})), "");

        // Ctrl+Alt slides the sample under the clip: left to hear what comes later, and no further than there is.
        let (clips, ..) = send("ui.drag", drag(middle, vec2(-2.0 * beat, 0.0), "ctrl alt"), "");
        assert!((clips[0].start, clips[0].len) == (384, 768) && clips[0].offset.abs_diff(192) <= 1, "{:?}", clips[0]);
        let (clips, ..) = send("ui.drag", drag(middle, vec2(-400.0, 0.0), "ctrl alt"), "");
        assert_eq!(clips[0].offset, 2080 - 768, "the sample ends where the clip does");
        let (clips, _, _) = send("ui.drag", drag(middle, vec2(400.0, 0.0), "ctrl alt"), "playlist.clip0.gain");
        assert_eq!((clips[0].start, clips[0].offset), (384, 0));

        // The gain handle: down is quieter, a double-click is back at 0 dB.
        let (_, gain, _) = send("ui.widgets", json!({}), "playlist.clip0.gain");
        let (clips, lower, _) = send("ui.drag", drag(gain.center(), vec2(0.0, 20.0), ""), "playlist.clip0.gain");
        assert!(clips[0].audio.gain == -5.0 && lower.center().y > gain.center().y, "{}", clips[0].audio.gain);
        let at = lower.center();
        let (clips, _, _) = send("ui.click", json!({"x": at.x, "y": at.y, "double": true}), "playlist.clip0.fadeIn");
        assert_eq!(clips[0].audio.gain, 0.0);

        // A fade handle sets the fade's length; with Alt, up and down bend it.
        let (_, fade, _) = send("ui.widgets", json!({}), "playlist.clip0.fadeIn");
        let (clips, fade, _) = send("ui.drag", drag(fade.center(), vec2(2.0 * beat, 0.0), ""), "playlist.clip0.fadeIn");
        assert!(clips[0].audio.fade_in.abs_diff(192) <= 2 && clips[0].audio.curve_in == FadeCurve::Linear, "{:?}", clips[0].audio);
        let length = clips[0].audio.fade_in;
        for (dy, shape) in [(-12.0, FadeCurve::EqualPower), (12.0, FadeCurve::SCurve), (2.0, FadeCurve::Linear)] {
            let (clips, ..) = send("ui.drag", drag(fade.center(), vec2(0.0, dy), "alt"), "");
            assert_eq!((clips[0].audio.curve_in, clips[0].audio.fade_in), (shape, length), "Alt+drag by {dy}");
        }

        // Ctrl+F crosses the selected clip over into the one that overlaps it; Ctrl+E cuts it at the playhead.
        send("engine.execute", run("playlist.duplicateClip", json!({"clip": 0})), "");
        send("engine.execute", run("playlist.setClip", json!({"clip": 1, "start": 960})), "");
        send("ui.click", json!({"x": middle.x, "y": middle.y}), "");
        let (clips, ..) = send("ui.key", json!({"key": "F", "ctrl": true}), "");
        assert_eq!(
            (clips[0].audio.fade_out, clips[0].audio.curve_out, clips[1].audio.fade_in, clips[1].audio.curve_in),
            (192, FadeCurve::EqualPower, 192, FadeCurve::EqualPower)
        );
        send("engine.execute", run("transport.seek", json!({"tick": 600})), "");
        let (clips, ..) = send("ui.key", json!({"key": "E", "ctrl": true}), "");
        assert_eq!((clips.len(), clips[0].len, clips[2].start, clips[2].offset), (3, 216, 600, 216));

        // The menu's tools that take numbers open the dialog on what the clip has; Apply runs them.
        let (_, menu, _) = send("ui.widgets", json!({}), "playlist.clip1.menu");
        send("ui.click", json!({"x": menu.center().x, "y": menu.center().y}), "");
        let (_, _, open) = send("ui.click", json!({"id": "playlist.menu.pitch"}), "");
        assert!(open, "the pitch and stretch dialog");
        send("ui.click", json!({"id": "piano.dialog.transpose.more"}), "");
        send("ui.click", json!({"id": "piano.dialog.stretch.more"}), "");
        let (clips, _, open) = send("ui.click", json!({"id": "piano.dialog.go"}), "");
        assert!(!open && clips[1].audio.transpose == 1.0 && (clips[1].audio.stretch - 1.05).abs() < 1e-6 && clips[1].len == 806, "{:?}", clips[1]);
    }
}
