//! The piano roll for the selected channel in the selected pattern. The strip along the top picks
//! the tool (draw, paint, delete, mute, select, slice), the channel being edited, the scale to
//! highlight (and to snap to), whether the other channels' notes show through as ghosts (and can
//! be grabbed), the chord or scale run the draw tool stamps, the view and the note tools. With the
//! draw tool, click to add a note, drag to move, drag the right edge to resize; double-click or
//! Alt+click a note for its properties. Right-click deletes a note, or opens the note tools on empty space;
//! drag on the ruler selects a stretch of time for them. The lane at the bottom edits velocity,
//! pan or fine pitch. Muted notes are hollow, slide notes carry a ramp.
//!
//! What is switched on here beyond the tool in hand is `Session::view.piano` (so `inspect` shows
//! it); the tools that take numbers open the dialog in [`crate::pianotools`].

use egui::{Align2, Color32, Key, KeyboardShortcut, Modifiers, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};
use loopcraft_engine::pianoroll::{CHORDS, KEY_HEIGHTS, SCALES, STAMP_RUN, in_scale, nearest_in_scale, stamped};
use loopcraft_engine::{Held, gridkeys, prefs};
use loopcraft_project::{MAX_TICK, Note, Project, STEP};
use serde_json::{Value, json};

use crate::pianotools::{self, PROPS, PROPS_MANY};
use crate::theme::{self as t, font, line};
use crate::{LoopcraftApp, control, focus, snap, widgets};

const KEYS_W: f32 = 64.0;
const TOOLS_H: f32 = 26.0;
const RULER_H: f32 = 18.0;
const VEL_H: f32 = 64.0;
const EDGE: f32 = 5.0;
const WHITE_KEY: Color32 = Color32::from_rgb(214, 220, 224);
const BLACK_KEY: Color32 = Color32::from_rgb(40, 48, 54);
pub(crate) const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
/// The most notes the paint tool lays down in one frame, however far the pointer jumped.
const PAINT_BURST: usize = 64;
/// How far a press of the View menu's key-height entries goes.
const KEY_ZOOM: f32 = 1.25;

pub(crate) use crate::widgets::Tool;

/// Each tool with its automation name and hint.
const TOOLS: [(Tool, &str, &str); 6] = [
    (Tool::Draw, "draw", "Draw: click to add a note (or the stamp), drag to move it or its right edge to resize"),
    (Tool::Paint, "paint", "Paint: drag to lay down a run of notes on the snap grid"),
    (Tool::Delete, "delete", "Delete: click or drag over notes to remove them"),
    (Tool::Mute, "mute", "Mute: click a note to silence it or bring it back"),
    (Tool::Select, "select", "Select: drag a box around notes, click one to pick it"),
    (Tool::Slice, "slice", "Slice: click a note to cut it in two"),
];

/// Semitone moves of the selection: shortcut, automation name and menu label.
const TRANSPOSE: [(Modifiers, Key, i32, &str, &str); 4] = [
    (Modifiers::COMMAND, Key::ArrowUp, 12, "octaveUp", "Octave up (Ctrl+Up)"),
    (Modifiers::COMMAND, Key::ArrowDown, -12, "octaveDown", "Octave down (Ctrl+Down)"),
    (Modifiers::SHIFT, Key::ArrowUp, 1, "semitoneUp", "Semitone up (Shift+Up)"),
    (Modifiers::SHIFT, Key::ArrowDown, -1, "semitoneDown", "Semitone down (Shift+Down)"),
];

/// What the lane under the grid edits.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Lane {
    #[default]
    Velocity,
    Pan,
    Fine,
    Cutoff,
    Resonance,
}

impl Lane {
    const ALL: [Lane; 5] = [Lane::Velocity, Lane::Pan, Lane::Fine, Lane::Cutoff, Lane::Resonance];

    /// The label and the automation name, which is also the level's name in the note tools.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Lane::Velocity => ("Velocity", "velocity"),
            Lane::Pan => ("Pan", "pan"),
            Lane::Fine => ("Fine pitch", "fine"),
            Lane::Cutoff => ("Filter cutoff", "cutoff"),
            Lane::Resonance => ("Resonance", "resonance"),
        }
    }

    /// Pan, pitch and the filter rest in the middle of the lane.
    fn bipolar(self) -> bool {
        self != Lane::Velocity
    }

    /// The note's value as a height in the lane, 0..1.
    fn frac(self, n: &Note) -> f32 {
        match self {
            Lane::Velocity => n.vel,
            Lane::Pan => (n.pan + 1.0) / 2.0,
            Lane::Fine => (n.fine + 100.0) / 200.0,
            Lane::Cutoff => (n.cutoff + 1.0) / 2.0,
            Lane::Resonance => (n.resonance + 1.0) / 2.0,
        }
    }

    /// The command that gives note `index` the value at height `frac`.
    fn set(self, index: usize, frac: f32) -> (&'static str, Value) {
        match self {
            Lane::Velocity => ("note.set", json!({"index": index, "vel": frac})),
            Lane::Pan => ("note.set", json!({"index": index, "pan": frac * 2.0 - 1.0})),
            Lane::Fine => ("note.fine", json!({"indexes": [index], "cents": (frac * 200.0 - 100.0).round()})),
            Lane::Cutoff => ("note.set", json!({"index": index, "cutoff": frac * 2.0 - 1.0})),
            Lane::Resonance => ("note.set", json!({"index": index, "resonance": frac * 2.0 - 1.0})),
        }
    }
}

#[derive(Clone, Copy)]
enum Drag {
    Move {
        index: usize,
        grab: f32,
    },
    Resize {
        index: usize,
    },
    /// Rubber-band selection from this corner.
    Select {
        origin: Pos2,
    },
    /// A run of notes from the tick `origin`, laid so far over the steps `lo..=hi` from it.
    Paint {
        origin: u32,
        lo: i64,
        hi: i64,
    },
}

/// What was picked from the note tools, by menu or by key.
enum Pick {
    /// A command to run on the notes the tools act on.
    Run(&'static str, Value),
    /// A tool of [`pianotools::TOOLS`] whose dialog to open.
    Dialog(&'static str),
    Props,
    SelectAll,
    Invert,
}

pub(crate) struct View {
    pub px_per_tick: f32,
    pub scroll: f32,
    /// The key in the top row.
    pub top_key: f32,
    /// Length given to new notes: the last length drawn or resized to.
    pub note_len: u32,
    drag: Option<Drag>,
    /// The note sounding while the pointer is held (channel, key).
    previewing: Option<(usize, u8)>,
    /// Whether the last press on the grid landed on a note.
    on_note: bool,
    /// Selected note indexes, valid for `selected_in` (channel, pattern).
    pub selected: Vec<usize>,
    selected_in: (usize, usize),
    /// The project the selection was made or kept in: see [`Held`].
    pub held: Held,
    pub lane: Lane,
    /// The note whose handle a drag in the lane edits, picked as it began.
    lane_note: Option<usize>,
    /// Rows the tool strip took last frame: it wraps when the window is too narrow for one.
    strip_rows: usize,
    /// The keyboard's cursor on the grid (a tick and a key), and where a selection made with
    /// Shift and the arrows began ([`keyboard`]).
    pub cursor: (u32, u8),
    anchor: Option<(u32, u8)>,
    /// A selection the cursor's next plain move lets go, as it stood when made: the note Insert
    /// wrote, or a Shift range once a grid command has acted on it (a new Shift range then starts
    /// where the cursor is, not where the old one began).
    passing: Option<Vec<usize>>,
    /// What the last grid command run from the keyboard did ("Note added"), told before the
    /// cursor's place until the cursor moves on, and only while the project, the pattern and the
    /// channel are as that command left them: an undo or another pattern lets it go for good
    /// ([`LoopcraftApp::forget_said`]).
    pub said: Option<(String, Said)>,
    /// The pattern and channel the cursor's Shift range (`anchor`) and `passing` belong to.
    keys_in: (usize, usize),
}

/// The project revision, pattern and channel a grid command's words were said in.
pub type Said = (u64, usize, usize);

impl LoopcraftApp {
    /// Where the piano roll stands now, to tell whether what was said still holds.
    fn said_of(&self) -> Said {
        (self.session.revision, self.session.pattern, self.session.channel)
    }

    /// Lets go of what the grid's last key said once the project, the pattern or the channel has
    /// changed since, and of the cursor's Shift range and passing selection once the pattern or
    /// the channel has: the next Shift range on the new notes starts where the cursor is. Run every
    /// frame, shown or not: going to another channel and back brings none of it back.
    pub(crate) fn forget_said(&mut self) {
        let now = self.said_of();
        if self.piano.said.as_ref().is_some_and(|(_, then)| *then != now) {
            self.piano.said = None;
        }
        let here = (now.1, now.2);
        if self.piano.keys_in != here {
            (self.piano.anchor, self.piano.passing, self.piano.keys_in) = (None, None, here);
        }
    }
}

impl Default for View {
    fn default() -> Self {
        View {
            px_per_tick: 1.0,
            scroll: 0.0,
            top_key: 84.0,
            note_len: STEP * 2,
            drag: None,
            previewing: None,
            on_note: false,
            selected: Vec::new(),
            selected_in: (0, 0),
            strip_rows: 1,
            held: Held::default(),
            lane: Lane::default(),
            lane_note: None,
            cursor: (0, loopcraft_project::ROOT_KEY),
            anchor: None,
            passing: None,
            said: None,
            keys_in: (0, 0),
        }
    }
}

impl View {
    /// The selection when note `i` is part of it, that note alone otherwise.
    fn group(&self, i: usize) -> Vec<usize> {
        if self.selected.contains(&i) { self.selected.clone() } else { vec![i] }
    }

    /// Selects `notes` of `project`, the project as a command run from outside the roll (a
    /// shortcut, a tool's dialog) left it and reported them in.
    pub(crate) fn select(&mut self, notes: Vec<usize>, project: &std::sync::Arc<Project>) {
        self.selected = notes;
        self.held.keep(project);
    }
}

/// The piano roll grid's commands and the keys that run them there, as
/// [`gridkeys::bindings`] has them (a move's with Ctrl marked `true`: a bar or an octave).
pub(crate) fn grid_keys() -> Vec<(KeyboardShortcut, &'static str, bool)> {
    // (A combination the keyboard's walking needs is never the grid's, even from a hand-edited preferences file.)
    let usable =
        |(keys, id, far): (String, &'static str, bool)| Some((control::parse_shortcut(&keys).filter(|_| gridkeys::reserved(&keys).is_none())?, id, far));
    gridkeys::bindings(prefs::shortcut_of).into_iter().filter_map(usable).collect()
}

/// The keyboard on the grid ([`focus::Focus::canvas_with`]): a cursor a grid step (`step`) wide on
/// one key. The arrows move it (with Ctrl a `bar`, an octave); with Shift they select the notes
/// between where it stood and where it goes. The rest are the grid's commands, run by the keys
/// [`grid_keys`] gives them (`bindings`) on the selection, or else on the notes under the cursor:
/// Insert writes a note there, Enter selects the note under it (or writes one), Alt and the arrows
/// move the notes (the cursor going along), + and − make them a grid step longer or shorter (with
/// none, the notes drawn next), Delete takes them away. What a command did is told with the
/// cursor's place ([`View::said`]).
fn keyboard(
    app: &mut LoopcraftApp,
    keys: &[(Modifiers, Key)],
    bindings: &[(KeyboardShortcut, &'static str, bool)],
    (channel, id, pattern): (usize, u32, usize),
    (step, bar): (u32, u32),
) {
    for &(modifiers, key) in keys {
        let (tick, pitch) = app.piano.cursor;
        if let Some(&(_, command, far)) = bindings.iter().find(|(keys, ..)| keys.logical_key == key && focus::same_held(keys.modifiers, modifiers)) {
            grid_command(app, command, far, (channel, pattern), (step, bar));
            continue;
        }
        // Only the arrows are left: the cursor's own. (With Alt they belong to a move bound elsewhere.)
        let (across, up) = if modifiers.command { (i64::from(bar), 12) } else { (i64::from(step), 1) };
        let (dtick, dkey) = match key {
            Key::ArrowLeft => (-across, 0),
            Key::ArrowRight => (across, 0),
            Key::ArrowUp => (0, up),
            Key::ArrowDown => (0, -up),
            _ => continue,
        };
        if modifiers.alt {
            continue;
        }
        let to = ((i64::from(tick) + dtick).clamp(0, i64::from(MAX_TICK)) as u32, (i64::from(pitch) + dkey).clamp(0, 127) as u8);
        if modifiers.shift {
            // (As the key before left them.)
            let project = app.session.project.clone();
            let notes = project.patterns.get(pattern).and_then(|pattern| pattern.notes.get(&id)).map_or(&[][..], Vec::as_slice);
            app.piano.passing = None;
            let from = *app.piano.anchor.get_or_insert((tick, pitch));
            let (first, last, keys) = (from.0.min(to.0), from.0.max(to.0).saturating_add(step), from.1.min(to.1)..=from.1.max(to.1));
            let inside = |n: &Note| keys.contains(&n.key) && n.start < last && n.start.saturating_add(n.len) > first;
            app.piano.selected = notes.iter().enumerate().filter(|(_, n)| inside(n)).map(|(i, _)| i).collect();
        } else {
            // (A selection made otherwise since, by the mouse or by Enter, stays.)
            let passing = app.piano.passing.take().is_some_and(|was| was == app.piano.selected);
            if app.piano.anchor.take().is_some() || passing {
                app.piano.selected.clear();
            }
        }
        (app.piano.cursor, app.piano.said) = (to, None);
    }
}

/// Runs the grid command `command` at the cursor (on the selection, when there is one), and brings
/// the selection, the cursor and what is told in line with what it did. `far`: a move by a bar or
/// an octave.
fn grid_command(app: &mut LoopcraftApp, command: &str, far: bool, (channel, pattern): (usize, usize), (step, bar): (u32, u32)) {
    let (tick, pitch) = app.piano.cursor;
    // A Shift range that a command acts on is done: the next Shift move starts one where the cursor is.
    if app.piano.anchor.take().is_some() {
        app.piano.passing = Some(app.piano.selected.clone());
    }
    let mut params = json!({"channel": channel, "pattern": pattern, "start": tick, "key": pitch});
    let writes = matches!(command, "pianoRoll.addNote" | "pianoRoll.selectNote");
    if !writes && !app.piano.selected.is_empty() {
        params["indexes"] = json!(app.piano.selected);
    }
    match command {
        _ if writes => params["len"] = json!(app.piano.note_len),
        "pianoRoll.moveUp" | "pianoRoll.moveDown" => params["semitones"] = json!(if far { 12 } else { 1 }),
        "pianoRoll.moveLeft" | "pianoRoll.moveRight" => params["grid"] = json!(if far { bar } else { step }),
        _ => params["grid"] = json!(step),
    }
    let Some(out) = app.exec(command, params) else { return };
    let picked = indexes_of(&out);
    let count = |n: usize| if n == 1 { "1 note".to_string() } else { format!("{n} notes") };
    let lengthen = command == "pianoRoll.lengthen";
    let said = match command {
        _ if writes => {
            // A note just written is the selection, so the keys after it act on it alone, even where it
            // overlaps another; a plain arrow lets it go. (What Enter selects stays.)
            let added = out["added"] == true;
            app.piano.selected = picked.clone();
            app.piano.passing = added.then(|| picked.clone());
            if added { "Note added".to_string() } else { format!("{} selected", count(picked.len())) }
        }
        "pianoRoll.deleteNotes" => {
            app.piano.selected.clear();
            match out["removed"].as_u64().unwrap_or(0) as usize {
                0 => "No note here".to_string(),
                n => format!("{} deleted", count(n)),
            }
        }
        // With no note to stretch, the notes drawn next are.
        "pianoRoll.lengthen" | "pianoRoll.shorten" if picked.is_empty() => {
            let longer = if lengthen { i64::from(step) } else { -i64::from(step) };
            app.piano.note_len = (i64::from(app.piano.note_len) + longer).clamp(i64::from(step), i64::from(MAX_TICK)) as u32;
            format!("New notes {} long", focus::length(app.piano.note_len, bar))
        }
        // Told by what changed: at the shortest, or at the end of the grid, nothing did.
        "pianoRoll.lengthen" | "pianoRoll.shorten" => match (out["changed"].as_u64().unwrap_or(0) as usize, out["lens"].as_array().map(Vec::as_slice)) {
            (0, _) => format!("Cannot {} further", if lengthen { "lengthen" } else { "shorten" }),
            (_, Some([len])) => format!("Note {} long", focus::length(len.as_u64().unwrap_or(0) as u32, bar)),
            (changed, _) => format!("{} {}", count(changed), if lengthen { "lengthened" } else { "shortened" }),
        },
        _ if picked.is_empty() => "No note here".to_string(),
        _ if out["moved"] != true => "Cannot move further".to_string(),
        _ => {
            // The cursor goes along with the notes it moved.
            let (dtick, dkey) = (out["dstart"].as_i64().unwrap_or(0), out["dkey"].as_i64().unwrap_or(0));
            app.piano.cursor = ((i64::from(tick) + dtick).clamp(0, i64::from(MAX_TICK)) as u32, (i64::from(pitch) + dkey).clamp(0, 127) as u8);
            format!("{} moved", count(picked.len()))
        }
    };
    app.piano.said = Some((said, app.said_of()));
}

/// What the grid's cursor is told as (its accessible value): what the last key did, where the
/// cursor stands, the note under it and how many are selected. "Note added. C5, bar 1 beat 1, on a
/// note 2 steps long".
fn cursor_value(app: &LoopcraftApp, (tick, pitch): (u32, u8), beat: u32, bar: u32) -> String {
    let session = &app.session;
    let id = session.project.channels.get(session.channel).map(|ch| ch.id);
    let notes = session.project.patterns.get(session.pattern).zip(id).and_then(|(pattern, id)| pattern.notes.get(&id)).map_or(&[][..], Vec::as_slice);
    let holds = app.piano.said.as_ref().filter(|(_, then)| *then == app.said_of());
    let mut value = holds.map_or(String::new(), |(said, _)| format!("{said}. "));
    value += &format!("{}, {}", key_name(pitch), focus::beat_place(tick, beat, bar));
    // (The note the keys act on there, where notes overlap.)
    if let Some(n) = gridkeys::top(notes, (tick, pitch)).and_then(|i| notes.get(i)) {
        value += &format!(", on a note {} long", focus::length(n.len, bar));
    }
    if !app.piano.selected.is_empty() {
        value += &format!(", {} selected", app.piano.selected.len());
    }
    value
}

fn is_black(key: i32) -> bool {
    matches!(key.rem_euclid(12), 1 | 3 | 6 | 8 | 10)
}

pub fn key_name(key: u8) -> String {
    format!("{}{}", NOTE_NAMES[usize::from(key % 12)], key / 12)
}

/// A command name as a label: `harmonic-minor` → `Harmonic minor`.
pub(crate) fn title(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars.map(|c| if c == '-' { ' ' } else { c })).collect()).unwrap_or_default()
}

/// The note indexes a command answered with.
pub(crate) fn indexes_of(result: &Value) -> Vec<usize> {
    result["indexes"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(|i| i as usize).collect()
}

/// The notes that start in `from..to`, by index.
fn in_range(notes: &[Note], (from, to): (u32, u32)) -> Vec<usize> {
    notes.iter().enumerate().filter(|(_, n)| (from..to).contains(&n.start)).map(|(i, _)| i).collect()
}

/// Where a click (forwards) or right-click (back) takes position `at` of `len` choices.
fn cycled(resp: &Response, at: usize, len: usize) -> Option<usize> {
    let step = if resp.clicked() {
        1
    } else if resp.secondary_clicked() {
        len.saturating_sub(1)
    } else {
        return None;
    };
    Some((at + step) % len.max(1))
}

/// A key of the tool strip with a caption, lit while `on`.
fn caption_key(app: &mut LoopcraftApp, ui: &Ui, p: &egui::Painter, id: &str, rect: Rect, caption: &str, on: bool, hint: &str) -> Response {
    let resp = widgets::strip_button(app, ui, p, id, rect, None, on, hint);
    p.text(rect.center(), Align2::CENTER_CENTER, caption, font(11.0), if on { t::TEXT_DARK() } else { t::TEXT() });
    resp
}

/// The menu entry that opens the dialog of the tool `id`; `keys` names its shortcut, if it has one.
fn dialog_item(item: &mut impl FnMut(&mut Ui, &str, &str) -> bool, ui: &mut Ui, id: &str, keys: &str) -> Option<Pick> {
    let tool = pianotools::tool(id)?;
    item(ui, &format!("dialog.{id}"), &format!("{}…{keys}", tool.label)).then_some(Pick::Dialog(tool.id))
}

/// The note tools: what a right-click on empty space and the strip's Tools key open. The quick
/// ones work on `grid`; `scale` is the highlighted scale, as its root and name.
fn tools_menu(app: &mut LoopcraftApp, ui: &mut Ui, grid: u32, scale: Option<(u8, &str)>) -> Option<Pick> {
    let mut pick = None;
    let mut item = |ui: &mut Ui, id: &str, label: &str| widgets::menu_item(app, ui, "piano.menu", id, label, true);
    // The submenus' own entries, registered once the items have let go of the app.
    let mut subs: Vec<(&str, &str, Response)> = Vec::new();
    let on_grid = json!({"grid": grid});
    for (id, label, command, params) in [
        ("quantize", "Quantize (Ctrl+Q)", "note.quantize", on_grid.clone()),
        ("legato", "Legato (Ctrl+L)", "note.legato", json!({})),
        ("chop", "Chop (Ctrl+U)", "note.chop", on_grid),
        ("glue", "Glue", "note.glue", json!({})),
    ] {
        if item(ui, id, label) {
            pick = Some(Pick::Run(command, params));
        }
    }
    let entry = widgets::sub_menu(ui, "Chord", |ui| {
        for (kind, _) in CHORDS {
            if item(ui, &format!("chord.{kind}"), &title(kind)) {
                pick = Some(Pick::Run("note.chord", json!({"kind": kind})));
            }
        }
    });
    subs.push(("piano.menu.chord", "Chord", entry));
    let entry = widgets::sub_menu(ui, "Flip", |ui| {
        for (axis, label) in [("time", "In time"), ("pitch", "In pitch")] {
            if item(ui, &format!("flip.{axis}"), label) {
                pick = Some(Pick::Run("note.flip", json!({"axis": axis})));
            }
        }
    });
    subs.push(("piano.menu.flip", "Flip", entry));
    match scale {
        Some((root, kind)) => {
            if item(ui, "scale", &format!("Limit to {} {}", NOTE_NAMES.get(usize::from(root)).copied().unwrap_or_default(), title(kind).to_lowercase())) {
                pick = Some(Pick::Run("note.limit", json!({"key": root, "scale": kind})));
            }
        }
        None => drop(ui.add_enabled_ui(false, |ui| widgets::menu_row(ui, widgets::MenuRow::new("Limit to scale (pick a scale above)"), Sense::hover()))),
    }
    ui.separator();
    for (id, keys) in [
        ("quantize", ""),
        ("staccato", ""),
        ("arpeggiate", ""),
        ("strum", ""),
        ("chop", ""),
        ("claw", " (Alt+W)"),
        ("flam", " (Alt+F)"),
        ("thin", ""),
        ("randomize", " (Alt+R)"),
        ("humanize", ""),
        ("scaleLevels", ""),
        ("lfo", ""),
    ] {
        pick = dialog_item(&mut item, ui, id, keys).or(pick);
    }
    ui.separator();
    for (id, label, command) in [("mute", "Mute or unmute", "note.mute"), ("slide", "Slide on or off", "note.slide")] {
        if item(ui, id, label) {
            pick = Some(Pick::Run(command, json!({})));
        }
    }
    let entry = widgets::sub_menu(ui, "Transpose", |ui| {
        for (.., semitones, id, label) in TRANSPOSE {
            if item(ui, &format!("transpose.{id}"), label) {
                pick = Some(Pick::Run("note.transpose", json!({"semitones": semitones})));
            }
        }
        pick = dialog_item(&mut item, ui, "transpose", "").or(pick.take());
    });
    subs.push(("piano.menu.transpose", "Transpose", entry));
    for id in ["length", "fine"] {
        pick = dialog_item(&mut item, ui, id, "").or(pick);
    }
    if item(ui, "props", "Properties… (Alt+click a note)") {
        pick = Some(Pick::Props);
    }
    ui.separator();
    for (id, label, picked) in [("selectAll", "Select all (Ctrl+A)", Pick::SelectAll), ("invertSelection", "Invert selection (Ctrl+I)", Pick::Invert)] {
        if item(ui, id, label) {
            pick = Some(picked);
        }
    }
    for (id, label, entry) in subs {
        widgets::submenu(app, ui, id, label, &entry);
    }
    pick
}

/// Opens the properties of the selection: one note's own values to set, or the amounts to change
/// several notes (every note, when none is selected) by.
fn open_props(app: &mut LoopcraftApp, notes: &[Note]) {
    let one = match *app.piano.selected {
        [i] => notes.get(i),
        _ => None,
    };
    match one {
        Some(n) => {
            let own = json!({"velocity": n.vel, "pan": n.pan, "fine": n.fine, "cutoff": n.cutoff, "resonance": n.resonance, "start": n.start, "len": n.len, "muted": n.muted, "slide": n.slide});
            pianotools::open(app, PROPS, &own);
        }
        None => pianotools::open(app, PROPS_MANY, &Value::Null),
    }
}

impl LoopcraftApp {
    /// Sounds `note` (channel, key) at `vel` (the channel's own when left out) until another, or none, is asked for.
    fn preview(&mut self, note: Option<(usize, u8)>, vel: Option<f32>) {
        if self.piano.previewing == note {
            return;
        }
        if let Some((channel, key)) = self.piano.previewing.take() {
            self.exec("channel.noteOff", json!({"channel": channel, "key": key}));
        }
        if let Some((channel, key)) = note {
            self.exec("channel.noteOn", json!({"channel": channel, "key": key, "vel": vel}));
            self.piano.previewing = note;
        }
    }

    /// What the note tools act on: the selection, else the notes that start in the time
    /// selection, else (`None`) every note.
    pub(crate) fn note_targets(&self) -> Option<Vec<usize>> {
        if !self.piano.selected.is_empty() {
            return Some(self.piano.selected.clone());
        }
        let (session, range) = (&self.session, self.session.view.piano.range?);
        let id = session.project.channels.get(session.channel)?.id;
        Some(in_range(session.project.patterns.get(session.pattern)?.notes.get(&id)?, range))
    }

    /// Runs a note command on [`Self::note_targets`] and keeps the selection on what it made.
    /// Returns whether the command went through.
    pub(crate) fn note_tool(&mut self, command: &str, mut params: Value) -> bool {
        let chosen = !self.piano.selected.is_empty();
        if let Some(targets) = self.note_targets() {
            params["indexes"] = json!(targets);
        }
        let Some(result) = self.exec(command, params) else { return false };
        // A command that removed notes renumbered the rest: only what it made is still known.
        if result["removed"].as_u64().unwrap_or(0) > 0 {
            self.piano.selected.clear();
        }
        if chosen {
            self.piano.selected.extend(indexes_of(&result));
        }
        // Run from the tools' dialog as well as from the roll: the selection is in line either way.
        self.piano.held.keep(&self.session.project);
        true
    }
}

pub fn show(app: &mut LoopcraftApp, ui: &mut Ui) {
    let project = app.session.project.clone();
    let (channel, pattern) = (app.session.channel, app.session.pattern);
    // The title bar is the top of the panel; the rest is the body.
    let whole = ui.max_rect();
    ui.allocate_rect(whole, Sense::hover());
    let rect = whole.with_min_y(app.dock.bar.bottom());
    let p = ui.painter().with_clip_rect(whole);
    p.rect_filled(rect, 0.0, t::WINDOW());
    let Some(ch) = project.channels.get(channel) else {
        p.text(rect.center(), Align2::CENTER_CENTER, "Add a channel to edit its notes", font(12.0), t::TEXT_DIM());
        return;
    };
    let no_notes = Vec::new();
    let pat = project.patterns.get(pattern);
    let notes: &Vec<Note> = pat.and_then(|pat| pat.notes.get(&ch.id)).unwrap_or(&no_notes);
    // The selection names notes by their place: it holds while the notes are as the roll left
    // them, and goes when something else (an undo, a command from elsewhere) has changed them.
    fn shown(project: &Project, pattern: usize, channel: u32) -> Option<&Vec<Note>> {
        project.patterns.get(pattern)?.notes.get(&channel)
    }
    if app.piano.held.stale(&project, |then, now| shown(then, pattern, ch.id) == shown(now, pattern, ch.id)) {
        app.piano.selected.clear();
    }
    let set = app.session.view.piano.clone();
    let key_h = set.key_height.clamp(*KEY_HEIGHTS.start(), *KEY_HEIGHTS.end());

    // The tool strip starts in the title bar and goes on, as far as it needs, in rows under it.
    let (bar, title_min) = (app.dock.bar, app.dock.title_min);
    let strip = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + TOOLS_H * app.piano.strip_rows.saturating_sub(1) as f32));
    let ruler = Rect::from_min_max(pos2(rect.left() + KEYS_W, strip.bottom()), pos2(rect.right(), strip.bottom() + RULER_H));
    let lane = Rect::from_min_max(pos2(ruler.left(), rect.bottom() - VEL_H), rect.max);
    let grid = Rect::from_min_max(ruler.left_bottom(), lane.right_top());
    let keys = Rect::from_min_max(pos2(rect.left(), grid.top()), grid.left_bottom());
    if app.session.record.auto_scroll && !app.session.song_mode && app.transport.playing {
        crate::follow(&mut app.piano.scroll, app.transport.tick as f32, grid.width() / app.piano.px_per_tick, project.bar_ticks());
    }
    let (ppt, scroll, top_key) = (app.piano.px_per_tick, app.piano.scroll, app.piano.top_key);
    // The grid the note tools work on: the snap grid, or steps when snap is off.
    let tool_grid = match app.snap_grid(STEP, project.bar_ticks()) {
        1 => STEP,
        grid => grid,
    };
    let (ctrl, shift, alt) = ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.modifiers.alt));
    // Alt places freely.
    let snap_to = if alt { 1 } else { app.snap_grid(STEP, project.bar_ticks()) };
    let x_of = |tick: f32| grid.left() + (tick - scroll) * ppt;
    let tick_of = |x: f32| scroll + (x - grid.left()) / ppt;
    // The grid line nearest to `x`.
    let nearest = |x: f32| snap(tick_of(x) + snap_to as f32 / 2.0, snap_to);
    let y_of = |key: f32| grid.top() + (top_key - key) * key_h;
    // A row starts at y_of(key). Keep the fractional scroll offset until we have the pitch.
    let key_of = |y: f32| (top_key - (y - grid.top()) / key_h).ceil().clamp(0.0, 127.0) as u8;
    // The top row the keyboard can be scrolled to, with rows of this height.
    let top_row = |top: f32| top.clamp((grid.height() / key_h).min(127.0), 127.0);
    let note_rect = |n: &Note| {
        let (top, end) = (y_of(f32::from(n.key)), n.start.saturating_add(n.len));
        Rect::from_min_max(pos2(x_of(n.start as f32), top + 1.0), pos2(x_of(end as f32) - 1.0, top + key_h))
    };

    // Tool strip: the tools, the channel, the scale, the ghost notes, the stamp, the view and the note tools.
    if strip.height() > 0.0 {
        p.line_segment([strip.left_bottom(), strip.right_bottom()], line(t::BORDER()));
    }
    let (mut x, mut row, mut first_end) = (bar.left(), 0, bar.left());
    let mut cell = |w: f32| {
        // A control that would be cut off starts the next row (a gap between groups never does).
        // In the title bar it leaves the title room for its name.
        let (left, right) = if row == 0 { (bar.left(), bar.right() - title_min) } else { (strip.left() + 6.0, strip.right() - 2.0) };
        if w > 8.0 && x + w > right && x > left {
            (x, row) = (strip.left() + 6.0, row + 1);
        }
        let top = if row == 0 { bar.center().y - (TOOLS_H - 6.0) / 2.0 } else { strip.top() + 3.0 + TOOLS_H * (row - 1) as f32 };
        let r = Rect::from_min_size(pos2(x, top), vec2(w, TOOLS_H - 6.0));
        x += w + 2.0;
        if row == 0 {
            first_end = x;
        }
        r
    };
    for (tool, name, hint) in TOOLS {
        let (r, active) = (cell(24.0), set.tool == tool);
        if widgets::strip_button(app, ui, &p, &format!("piano.tool.{name}"), r, Some(widgets::tool_icon(tool)), active, hint).clicked() {
            app.session.view.piano.tool = tool;
        }
    }
    cell(8.0);
    let names: Vec<&str> = project.channels.iter().map(|c| c.name.as_str()).collect();
    let hint = "The channel being edited: pick another to edit its notes without leaving the piano roll";
    if let Some(other) = widgets::dropdown(app, ui, "piano.channel", cell(112.0), &ch.name, &names, Some(channel), hint) {
        app.exec("channel.select", json!({"channel": other}));
    }
    cell(8.0);
    let (root, highlighted) = (set.root, set.highlighted());
    let captions = [
        (
            "piano.scale.root",
            30.0,
            NOTE_NAMES.get(usize::from(root)).copied().unwrap_or_default().to_string(),
            "Scale root: click for the next, right-click for the one before",
        ),
        (
            "piano.scale.kind",
            112.0,
            highlighted.map_or("Scale: Off".to_string(), |(name, _)| title(name)),
            "Scale highlight: click for the next scale, right-click for the one before. Its notes light up on the keys and rows",
        ),
    ];
    let scale_keys = captions.map(|(id, w, caption, hint)| {
        let r = cell(w);
        let resp = widgets::strip_button(app, ui, &p, id, r, None, false, hint);
        p.with_clip_rect(r).text(r.center(), Align2::CENTER_CENTER, caption, font(11.0), if highlighted.is_some() { t::ACCENT() } else { t::TEXT() });
        resp
    });
    if let Some(next) = cycled(&scale_keys[0], usize::from(root), NOTE_NAMES.len()) {
        app.session.view.piano.root = next as u8;
    }
    // Off comes first, then the scales in their order.
    let at = SCALES.iter().position(|scale| scale.0 == set.scale).map_or(0, |at| at + 1);
    if let Some(next) = cycled(&scale_keys[1], at, SCALES.len() + 1) {
        app.session.view.piano.scale = next.checked_sub(1).and_then(|at| SCALES.get(at)).map_or_else(String::new, |scale| scale.0.to_string());
    }
    let hint = "Scale snap: notes drawn and moved land on the highlighted scale";
    if caption_key(app, ui, &p, "piano.scale.snap", cell(38.0), "Snap", set.snap_to_scale, hint).clicked() {
        app.session.view.piano.snap_to_scale = !set.snap_to_scale;
    }
    cell(8.0);
    let ghosts_on = set.ghosts;
    if caption_key(app, ui, &p, "piano.ghosts", cell(54.0), "Ghosts", ghosts_on, "Ghost notes: show the pattern's other channels faintly behind the grid")
        .clicked()
    {
        app.session.view.piano.ghosts = !ghosts_on;
    }
    let r = cell(22.0);
    let hint = "Ghost lock: ghost notes cannot be grabbed. Unlocked, a click on one edits its channel";
    if widgets::strip_button(app, ui, &p, "piano.ghosts.lock", r, None, set.ghost_lock, hint).clicked() {
        app.session.view.piano.ghost_lock = !set.ghost_lock;
    }
    widgets::padlock(&p, Rect::from_center_size(r.center(), vec2(10.0, 10.0)), if set.ghost_lock { t::TEXT_DARK() } else { t::TEXT() });
    cell(8.0);
    let stamps: Vec<&str> = [""].into_iter().chain(CHORDS.iter().map(|c| c.0)).chain([STAMP_RUN]).collect();
    let stamp_name = |kind: &str| match kind {
        "" => "Off".to_string(),
        STAMP_RUN => "Scale run".to_string(),
        chord => title(chord),
    };
    let labels: Vec<String> = stamps.iter().map(|kind| stamp_name(kind)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let shown = format!("Stamp: {}", stamp_name(&set.stamp));
    let hint = "Stamp: the draw tool lays down this chord, or a run up the highlighted scale, from the key you click";
    let stamp = widgets::dropdown(app, ui, "piano.stamp", cell(124.0), &shown, &labels, stamps.iter().position(|kind| *kind == set.stamp), hint);
    if let Some(kind) = stamp.and_then(|n| stamps.get(n)) {
        app.session.view.piano.stamp = kind.to_string();
    }
    cell(8.0);
    // The view: what the pattern, or the notes the tools act on, take up; the key rows; the shading.
    let resp = caption_key(app, ui, &p, "piano.view", cell(42.0), "View", false, "View: zoom to the pattern or the selection, key height, velocity shading");
    let (mut zoom, mut taller, mut shade, mut whole) = (None, None, false, false);
    egui::Popup::menu(&resp).show(|ui| {
        let mut item = |ui: &mut Ui, id: &str, label: &str| widgets::menu_item(app, ui, "piano.view", id, label, true);
        for (id, label, fit) in [("fit", "Zoom to pattern", true), ("selection", "Zoom to selection", false)] {
            if item(ui, id, label) {
                zoom = Some(fit);
            }
        }
        for (id, label, by) in [("taller", "Taller keys (Ctrl+Alt+scroll)", KEY_ZOOM), ("shorter", "Shorter keys", 1.0 / KEY_ZOOM)] {
            if item(ui, id, label) {
                taller = Some(by);
            }
        }
        shade = item(ui, "shade", if set.velocity_shade { "Velocity shading: on" } else { "Velocity shading: off" });
        whole = set.range.is_some() && item(ui, "clearRange", "Clear the time selection");
    });
    if let Some(fit) = zoom {
        // The selection is the notes the tools act on: its span in time, and in keys.
        let picked: Vec<&Note> = app.note_targets().map_or_else(|| notes.iter().collect(), |targets| targets.iter().filter_map(|i| notes.get(*i)).collect());
        let ticks = |of: fn(&Note) -> u32| picked.iter().map(move |n| of(n));
        let (from, to) = match (fit, set.range.filter(|_| app.piano.selected.is_empty())) {
            (true, _) => (0, project.pattern_len(pattern)),
            (false, Some(range)) => range,
            (false, None) => {
                (ticks(|n| n.start).min().unwrap_or(0), ticks(|n| n.start.saturating_add(n.len)).max().unwrap_or_else(|| project.pattern_len(pattern)))
            }
        };
        let view = &mut app.piano;
        view.px_per_tick = ((grid.width() - 24.0) / to.saturating_sub(from).max(STEP) as f32).clamp(0.05, 8.0);
        view.scroll = (from as f32 - 12.0 / view.px_per_tick).max(0.0);
        let pitches = picked.iter().map(|n| f32::from(n.key));
        if let (false, Some(low), Some(high)) = (fit, pitches.clone().reduce(f32::min), pitches.reduce(f32::max)) {
            view.top_key = top_row(((low + high + grid.height() / key_h) / 2.0).round());
        }
    }
    let piano = &mut app.session.view.piano;
    if let Some(by) = taller {
        piano.key_height = (key_h * by).clamp(*KEY_HEIGHTS.start(), *KEY_HEIGHTS.end());
    }
    piano.velocity_shade ^= shade;
    if whole {
        piano.range = None;
    }
    let resp =
        caption_key(app, ui, &p, "piano.tools", cell(46.0), "Tools", false, "Note tools: they act on the selection, else the time selection, else every note");
    // The editors under the strip make room for its rows from the next frame on.
    if std::mem::replace(&mut app.piano.strip_rows, row + 1) != row + 1 {
        ui.ctx().request_repaint();
    }
    app.dock.tools_end(first_end + 2.0, bar.right());
    let scale = highlighted.map(|(kind, _)| (root, kind));
    let mut pick = None;
    egui::Popup::menu(&resp).show(|ui| pick = tools_menu(app, ui, tool_grid, scale));
    let tool = set.tool;
    // A key drawn or dragged to: on the highlighted scale, when notes snap to it.
    let in_key = |key: u8| match highlighted.filter(|_| set.snap_to_scale) {
        Some((_, tones)) => nearest_in_scale(key, root, tones),
        None => key,
    };

    // Rows and keyboard.
    let g = p.with_clip_rect(grid);
    let k = p.with_clip_rect(keys);
    g.rect_filled(grid, 0.0, t::GRID());
    let first_key = i32::from(key_of(grid.top()));
    let rows = (grid.height() / key_h).ceil() as i32 + 1;
    for row in 0..rows {
        let key = first_key - row;
        if !(0..=127).contains(&key) {
            continue;
        }
        let y = y_of(key as f32);
        if is_black(key) {
            g.rect_filled(Rect::from_min_max(pos2(grid.left(), y), pos2(grid.right(), y + key_h)), 0.0, t::GRID_BLACK_KEY());
        }
        // The highlighted scale tints its rows, the root's most.
        let in_key = highlighted.is_some_and(|(_, tones)| in_scale(key as u8, root, tones));
        if in_key {
            let strength = if key % 12 == i32::from(root) { 0.24 } else { 0.12 };
            g.rect_filled(Rect::from_min_max(pos2(grid.left(), y), pos2(grid.right(), y + key_h)), 0.0, t::ACCENT().gamma_multiply(strength));
        }
        let key_color = |sounding: bool, plain: Color32| {
            if sounding {
                t::ACCENT()
            } else if in_key {
                widgets::mix(plain, t::ACCENT(), 0.3)
            } else {
                plain
            }
        };
        if key % 12 == 0 {
            g.line_segment([pos2(grid.left(), y + key_h), pos2(grid.right(), y + key_h)], line(t::GRID_BAR()));
        }
        let key_rect = Rect::from_min_size(pos2(keys.left(), y), vec2(KEYS_W, key_h));
        let sounding = app.piano.previewing == Some((channel, key as u8));
        // White rows span the keyboard; black keys are shorter and sit on top, like the real thing.
        let white = key_rect.shrink2(vec2(0.0, 0.5));
        k.rect_filled(white, 0.0, key_color(sounding && !is_black(key), WHITE_KEY));
        k.rect_filled(Rect::from_min_max(pos2(white.right() - 3.0, white.top()), white.max), 0.0, egui::Color32::from_black_alpha(40));
        // A key of a kit is a pad, whatever its colour on a piano: it shows the pad's name, whole.
        let pad = crate::pads::key_pad(&ch.plugin, key as u8).filter(|_| key_h >= 10.0);
        if is_black(key) && pad.is_none() {
            let black = Rect::from_min_size(white.min, vec2(KEYS_W * 0.62, white.height()));
            widgets::raised(&k, black, 1.0, key_color(sounding, BLACK_KEY), false);
        } else if is_black(key) {
            k.rect_filled(white, 0.0, key_color(sounding, WHITE_KEY));
        }
        // Every octave is named; with rows tall enough to read, every white key is.
        if pad.is_some() || key % 12 == 0 || (key_h >= 16.0 && !is_black(key)) {
            let name = pad.unwrap_or_else(|| key_name(key as u8));
            k.text(key_rect.right_center() - vec2(4.0, 0.0), Align2::RIGHT_CENTER, name, font((key_h - 4.0).clamp(8.0, 11.0)), t::TEXT_DARK());
        }
    }

    // Time lines and ruler.
    let r = p.with_clip_rect(ruler);
    r.rect_filled(ruler, 0.0, t::RULER());
    let bar = project.bar_ticks();
    let first = (scroll / STEP as f32).floor().max(0.0) as u32;
    for step in first..first + (grid.width() / (STEP as f32 * ppt)).ceil() as u32 + 1 {
        let tick = step * STEP;
        let x = x_of(tick as f32);
        let color = if tick.is_multiple_of(bar) {
            t::GRID_BAR()
        } else if (tick % bar).is_multiple_of(project.beat_ticks()) {
            t::GRID_LINE().gamma_multiply(0.8)
        } else if STEP as f32 * ppt > 7.0 {
            t::GRID_LINE()
        } else {
            continue;
        };
        g.line_segment([pos2(x, grid.top()), pos2(x, grid.bottom())], line(color));
        if tick.is_multiple_of(bar) {
            r.text(pos2(x + 3.0, ruler.center().y), Align2::LEFT_CENTER, (tick / bar + 1).to_string(), font(10.0), t::TEXT());
        }
    }
    // The time selection, over the ruler and the rows.
    if let Some((from, to)) = set.range {
        let band = Rect::from_min_max(pos2(x_of(from as f32), ruler.top()), pos2(x_of(to as f32), grid.bottom())).intersect(ruler.union(grid));
        if band.is_positive() {
            p.rect_filled(band, 0.0, t::ACCENT().gamma_multiply(0.1));
            r.rect_filled(band, 0.0, t::ACCENT().gamma_multiply(0.3));
        }
    }
    // Where the pattern ends: its notes, rounded up to whole bars.
    let end = x_of(project.pattern_len(pattern) as f32);
    g.line_segment([pos2(end, grid.top()), pos2(end, grid.bottom())], Stroke::new(1.5, t::TEXT_DIM()));
    r.add(Shape::convex_polygon(
        vec![pos2(end, ruler.top() + 2.0), pos2(end - 8.0, ruler.top() + 6.5), pos2(end, ruler.top() + 11.0)],
        t::TEXT_DIM(),
        Stroke::NONE,
    ));
    r.line_segment([pos2(end, ruler.top() + 2.0), pos2(end, ruler.bottom())], Stroke::new(1.5, t::TEXT_DIM()));

    // Ghost notes (each with the channel it belongs to), then this channel's notes.
    let ghosts: Vec<(usize, &Note)> = pat
        .filter(|_| set.ghosts)
        .into_iter()
        .flat_map(|pat| {
            project
                .channels
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != channel)
                .flat_map(|(i, c)| pat.notes.get(&c.id).into_iter().flatten().map(move |n| (i, n)))
        })
        .collect();
    // Notes scrolled out of the grid (by more than the shadow they cast) are neither painted nor
    // registered; their stems in the lane stay for as long as their starts are in sight.
    let in_sight = |n: &Note| note_rect(n).expand(2.0).intersects(grid);
    for (_, n) in ghosts.iter().filter(|(_, n)| in_sight(n)) {
        g.rect_filled(note_rect(n), 2.0, t::TEXT_DIM().gamma_multiply(0.22));
    }
    if app.piano.selected_in != (channel, pattern) {
        app.piano.selected.clear();
        app.piano.selected_in = (channel, pattern);
    }
    app.piano.selected.retain(|i| *i < notes.len());
    let color = t::rgb_of(ch.color).gamma_multiply(1.35);
    let v = p.with_clip_rect(lane);
    v.rect_filled(lane, 0.0, t::INSET());
    v.line_segment([lane.left_top(), lane.right_top()], line(t::BORDER()));
    // The lane shows one value per note as a stem: from the bottom, or from the centre line.
    let kind = app.piano.lane;
    let lane_y = |frac: f32| lane.bottom() - (lane.height() - 6.0) * frac;
    let rest = lane_y(if kind.bipolar() { 0.5 } else { 0.0 });
    if kind.bipolar() {
        v.line_segment([pos2(lane.left(), rest), pos2(lane.right(), rest)], line(t::GRID_LINE()));
    }
    for (i, n) in notes.iter().enumerate().filter(|(_, n)| in_sight(n)) {
        let nr = note_rect(n);
        app.register(&format!("piano.note{i}"), nr.intersect(grid));
        // A note of a kit goes by its pad's name, to the eye and to a screen reader.
        let name = || crate::pads::key_pad(&ch.plugin, n.key).unwrap_or_else(|| key_name(n.key));
        focus::item(app, ui, egui::Id::new(("piano.note", i)), nr.intersect(grid), || {
            (format!("{}, {}", name(), focus::place(n.start, n.len, project.bar_ticks())), app.piano.selected.contains(&i))
        });
        // Shaded, a note is as bright as it is loud.
        let fill = color.gamma_multiply(if set.velocity_shade { 0.4 + 0.6 * n.vel.clamp(0.0, 1.0) } else { 1.0 });
        // A muted note is hollow and dim, in the grid and in the lane.
        let ink = if n.muted { fill } else { t::TEXT_DARK() };
        if n.muted {
            g.rect_filled(nr, 3.0, fill.gamma_multiply(0.12));
            g.rect_stroke(nr, 3.0, line(fill.gamma_multiply(0.7)), egui::StrokeKind::Inside);
        } else {
            widgets::raised(&g, nr, 3.0, fill, false);
        }
        if app.piano.selected.contains(&i) {
            g.rect_stroke(nr, 3.0, Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Inside);
        }
        let inside = g.with_clip_rect(nr.intersect(grid));
        // Named where there is room for the name.
        if nr.width() > 26.0 && key_h >= 10.0 {
            inside.text(nr.left_center() + vec2(3.0, 0.0), Align2::LEFT_CENTER, name(), font((key_h - 4.0).clamp(8.0, 11.0)), ink);
        }
        if n.slide {
            // A ramp at the note's end: this one bends the notes it meets.
            let (right, mid, s) = (nr.right() - 3.0, nr.center().y, 3.5);
            inside.add(Shape::convex_polygon(vec![pos2(right - 2.0 * s, mid + s), pos2(right, mid - s), pos2(right, mid + s)], ink, Stroke::NONE));
        }
    }
    let reach = lane.x_range().expand(4.0);
    v.extend(notes.iter().map(|n| (n, x_of(n.start as f32))).filter(|(_, x)| reach.contains(*x)).flat_map(|(n, x)| {
        let (top, stem) = (lane_y(kind.frac(n).clamp(0.0, 1.0)), color.gamma_multiply(if n.muted { 0.4 } else { 1.0 }));
        [Shape::line_segment([pos2(x, rest), pos2(x, top)], Stroke::new(2.0, stem)), Shape::circle_filled(pos2(x, top), 3.0, stem)]
    }));

    // Playhead (pattern mode: the pattern is what plays).
    if !app.session.song_mode && app.transport.playing {
        let x = x_of(app.transport.tick as f32);
        if x >= grid.left() {
            p.line_segment([pos2(x, ruler.top()), pos2(x, lane.bottom())], Stroke::new(1.0, t::PLAYHEAD()));
        }
    }

    // The ruler: a click places the step cursor (where step edit writes the next played note), a
    // drag selects a stretch of time.
    let hint =
        "Ruler: click to place the step-edit cursor, drag to select a stretch of time for the note tools and Select all. The flag marks the pattern's end";
    let ruler_resp = widgets::hit(app, ui, "piano.ruler", ruler, Sense::click_and_drag(), hint);
    let origin = ui.input(|i| i.pointer.press_origin());
    if let Some(pos) = ruler_resp.interact_pointer_pos() {
        if ruler_resp.clicked() {
            app.exec("options.stepEdit", json!({"at": nearest(pos.x)}));
            app.session.view.piano.range = None;
        } else if let Some(from) = origin.filter(|_| ruler_resp.dragged()) {
            let (a, b) = (nearest(from.x), nearest(pos.x));
            app.session.view.piano.range = (a != b).then_some((a.min(b), a.max(b)));
        }
    }
    let step_x = x_of(app.session.live.step as f32);
    if app.session.record.step_edit && step_x >= grid.left() {
        p.line_segment([pos2(step_x, ruler.top()), pos2(step_x, grid.bottom())], Stroke::new(2.0, t::RECORD()));
    }

    // Keyboard: press to audition.
    let key_resp = widgets::hit(app, ui, "piano.keys", keys, Sense::drag(), "Keyboard: press to hear a note");
    let held_key = key_resp.interact_pointer_pos().filter(|_| key_resp.is_pointer_button_down_on()).map(|pos| ((channel, key_of(pos.y)), None));

    // Grid: what the pointer does depends on the tool; Ctrl+drag always selects.
    let hint = TOOLS.iter().find(|(t, ..)| *t == tool).map_or("", |(.., hint)| hint);
    let resp = widgets::hit(
        app,
        ui,
        "piano.grid",
        grid,
        Sense::click_and_drag(),
        &format!(
            "{hint}. Double-click or Alt+click a note for its properties, right-click it to delete it, right-click empty space for the note tools. Ctrl+drag selects, \
             Shift+click adds to the selection, Alt ignores snap. Ctrl+Up/Down moves the selection an octave, Shift+Up/Down a semitone, Shift+Left/Right a grid \
             step, Ctrl+Left/Right a bar"
        ),
    );
    // A MIDI file or a pattern dragged out of the browser lands in the pattern shown, for this
    // channel, its start on the grid line at or before the pointer.
    if app.drag.is_some()
        && ui.rect_contains_pointer(grid)
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        let at = snap(tick_of(pos.x), snap_to);
        if app.offer_drop(|payload| payload.on_piano(&project, channel, pattern, at)) {
            p.rect_stroke(grid.shrink(1.0), 2.0, Stroke::new(1.5, t::ACCENT()), egui::StrokeKind::Inside);
            p.with_clip_rect(grid).line_segment([pos2(x_of(at as f32), grid.top()), pos2(x_of(at as f32), grid.bottom())], Stroke::new(2.0, t::ACCENT()));
        }
    }
    // The grid is a drawing: a screen reader is told what is on it, and of each note in sight as an item of a list.
    widgets::access(app, ui, resp.id, |node| {
        let pattern = pat.map_or("no pattern", |pat| pat.name.as_str());
        node.set_label(format!("Piano roll, {} notes of {} in {pattern}, {} selected", notes.len(), ch.name, app.piano.selected.len()));
    });
    // The keyboard's cursor, while the grid has the keyboard: kept in sight, ringed in the focus
    // colour, and told to a screen reader as where it stands ("C5, bar 2 beat 3"), after what the
    // last key did ("Note added. C5, bar 2 beat 3, on a note 2 steps long").
    let bindings = if resp.has_focus() { grid_keys() } else { Vec::new() };
    let keys = app.focus.canvas_with(ui, &resp, bindings.iter().map(|(keys, ..)| *keys).collect());
    if !keys.is_empty() {
        keyboard(app, &keys, &bindings, (channel, ch.id, pattern), (tool_grid, bar));
        let (tick, pitch, view) = (app.piano.cursor.0 as f32, f32::from(app.piano.cursor.1), &mut app.piano);
        view.scroll = view.scroll.min(tick).max(tick + tool_grid as f32 - grid.width() / ppt).max(0.0);
        view.top_key = top_row(view.top_key.max(pitch).min(pitch + (grid.height() / key_h).floor() - 1.0));
        ui.ctx().request_repaint();
    }
    if resp.has_focus() {
        let (tick, pitch) = app.piano.cursor;
        let top = y_of(f32::from(pitch));
        let at = Rect::from_min_max(pos2(x_of(tick as f32), top), pos2(x_of(tick.saturating_add(tool_grid) as f32), top + key_h));
        g.rect_stroke(at, 2.0, Stroke::new(2.0, t::FOCUS()), egui::StrokeKind::Inside);
        // (Worked out only when a screen reader or an agent asks.)
        let beat = project.beat_ticks();
        widgets::access(app, ui, resp.id, |node| node.set_value(cursor_value(app, (tick, pitch), beat, bar)));
    }
    let note_at = |pos: Pos2| notes.iter().enumerate().rev().find(|(_, n)| note_rect(n).contains(pos));
    // A ghost note that can be grabbed: unlocked, and with none of this channel's notes over it.
    let ghost_at = |pos: Pos2| ghosts.iter().rev().find(|(_, n)| !set.ghost_lock && note_at(pos).is_none() && note_rect(n).contains(pos)).map(|(i, _)| *i);
    let stamping = tool == Tool::Draw && !set.stamp.is_empty();
    let run_scale = highlighted.map_or("major", |(name, _)| name);
    // The pointer is the tool in hand.
    if let Some(pos) = resp.hover_pos() {
        if ghost_at(pos).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        } else if tool == Tool::Select {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        } else {
            widgets::tool_cursor(ui, pos, tool);
        }
        // What the stamp would lay down here, as ghosts under the pointer.
        if stamping && !ctrl && app.piano.drag.is_none() && note_at(pos).is_none() && ghost_at(pos).is_none() {
            let root = Note { start: snap(tick_of(pos.x), snap_to), len: app.piano.note_len, key: in_key(key_of(pos.y)), ..Note::default() };
            for n in stamped(&set.stamp, run_scale, &root).unwrap_or_default() {
                g.rect_filled(note_rect(&n), 3.0, color.gamma_multiply(0.25));
                g.rect_stroke(note_rect(&n), 3.0, line(color.gamma_multiply(0.8)), egui::StrokeKind::Inside);
            }
        }
    }
    // A click that closes the menu does nothing else.
    let menu_open = resp.context_menu_opened();
    let primary_press = !menu_open && (resp.drag_started_by(PointerButton::Primary) || resp.clicked());
    let pressed_at = origin.or(resp.interact_pointer_pos()).filter(|_| primary_press);
    let key = app.drag_key("note");
    if let Some(origin) = pressed_at {
        let on_note = note_at(origin);
        // Alt+click, or the second click of a double-click, on a note opens its properties. The first
        // click of a double-click on empty space drew the note the second lands on: that one is not
        // asked about.
        let twice = std::mem::replace(&mut app.piano.on_note, on_note.is_some()) && resp.double_clicked();
        let asked = !ctrl && !shift && (twice || alt && resp.clicked());
        match (tool, on_note) {
            _ if ctrl => {
                if resp.drag_started() {
                    app.piano.drag = Some(Drag::Select { origin });
                }
            }
            (Tool::Draw | Tool::Paint | Tool::Select, Some((i, _))) if asked => {
                app.piano.selected = app.piano.group(i);
                pick = Some(Pick::Props);
            }
            _ if ghost_at(origin).is_some() => drop(app.exec("channel.select", json!({"channel": ghost_at(origin)}))),
            (Tool::Select, None) => {
                if resp.drag_started() {
                    app.piano.drag = Some(Drag::Select { origin });
                } else {
                    app.piano.selected.clear();
                }
            }
            // Handled with the drag below: every note the pointer crosses goes.
            (Tool::Delete, _) | (Tool::Slice | Tool::Mute, None) => {}
            // A selected note takes the selection with it.
            (Tool::Mute, Some((i, _))) => {
                app.exec("note.mute", json!({"channel": channel, "indexes": app.piano.group(i)}));
            }
            (Tool::Slice, Some((i, n))) => {
                // On the grid when that falls inside the note, where the pointer is otherwise.
                let (exact, snapped) = (tick_of(origin.x) as u32, nearest(origin.x));
                let tick = if snapped > n.start && snapped < n.start.saturating_add(n.len) { snapped } else { exact };
                app.exec("note.slice", json!({"channel": channel, "indexes": [i], "tick": tick}));
            }
            (_, Some((i, n))) => {
                let selected = &mut app.piano.selected;
                match (shift, selected.iter().position(|s| *s == i)) {
                    (true, Some(at)) => drop(selected.remove(at)),
                    (true, None) => selected.push(i),
                    (false, Some(_)) => {}
                    (false, None) => *selected = vec![i],
                }
                if resp.drag_started() {
                    let resize = origin.x > note_rect(n).right() - EDGE;
                    app.piano.drag = Some(if resize { Drag::Resize { index: i } } else { Drag::Move { index: i, grab: tick_of(origin.x) - n.start as f32 } });
                }
            }
            (_, None) => {
                let (start, pitch) = (snap(tick_of(origin.x), snap_to), in_key(key_of(origin.y)));
                let painting = tool == Tool::Paint && resp.drag_started();
                let mut params = json!({"channel": channel, "start": start, "key": pitch, "len": app.piano.note_len});
                if painting {
                    // The whole run is one undo step.
                    params["drag"] = json!(key);
                }
                // A stamp is one undo step too, and stays selected so a drag moves all of it.
                let added = if stamping {
                    (params["kind"], params["scale"]) = (json!(set.stamp), json!(run_scale));
                    app.piano.selected = app.exec("note.stamp", params).map(|made| indexes_of(&made)).unwrap_or_default();
                    app.piano.selected.first().copied()
                } else {
                    app.piano.selected.clear();
                    app.exec("note.add", params).and_then(|v| v["index"].as_u64()).map(|i| i as usize)
                };
                if resp.drag_started() {
                    app.piano.drag = if painting {
                        Some(Drag::Paint { origin: start, lo: 0, hi: 0 })
                    } else {
                        added.map(|index| Drag::Move { index, grab: tick_of(origin.x) - start as f32 })
                    };
                }
            }
        }
    }
    let dragged_to = resp.interact_pointer_pos().filter(|_| resp.dragged_by(PointerButton::Primary));
    if tool == Tool::Delete
        && !ctrl
        && let Some((i, _)) = pressed_at.or(dragged_to.filter(|_| !menu_open)).and_then(note_at)
    {
        app.piano.selected.clear();
        let mut params = json!({"channel": channel, "index": i});
        if !resp.clicked() {
            params["drag"] = json!(key);
        }
        app.exec("note.remove", params);
    }
    // The note that sounds while the pointer is held, and how hard: a note's own velocity.
    let mut held_note = None;
    if let (Some(drag), Some(pos)) = (app.piano.drag, resp.interact_pointer_pos().filter(|_| resp.dragged())) {
        match drag {
            Drag::Move { index, grab } => {
                let (start, pitch) = (snap(tick_of(pos.x) - grab + snap_to as f32 / 2.0, snap_to), in_key(key_of(pos.y)));
                held_note = Some(((channel, pitch), notes.get(index).map(|n| n.vel)));
                let group = app.piano.selected.clone();
                match notes.get(index) {
                    // A selected note drags the whole selection by the same amount.
                    Some(n) if group.len() > 1 && group.contains(&index) => {
                        let (dstart, dkey) = (i64::from(start) - i64::from(n.start), i64::from(pitch) - i64::from(n.key));
                        if dstart != 0 || dkey != 0 {
                            app.exec("note.edit", json!({"channel": channel, "indexes": group, "dstart": dstart, "dkey": dkey, "drag": key}));
                        }
                    }
                    _ => {
                        app.exec("note.set", json!({"channel": channel, "index": index, "start": start, "key": pitch, "drag": key}));
                    }
                }
            }
            Drag::Resize { index } => {
                let start = notes.get(index).map_or(0, |n| n.start);
                let len = nearest(pos.x).saturating_sub(start).max(snap_to);
                app.piano.note_len = len;
                app.exec("note.set", json!({"channel": channel, "index": index, "len": len, "drag": key}));
            }
            Drag::Select { origin } => {
                let band = Rect::from_two_pos(origin, pos);
                g.rect_filled(band, 2.0, t::ACCENT().gamma_multiply(0.15));
                g.rect_stroke(band, 2.0, line(t::ACCENT()), egui::StrokeKind::Inside);
                app.piano.selected = notes.iter().enumerate().filter(|(_, n)| note_rect(n).intersects(band)).map(|(i, _)| i).collect();
            }
            Drag::Paint { origin, mut lo, mut hi } => {
                // One note per note length (or grid step, when that is longer), at the pointer's pitch.
                let (len, pitch) = (app.piano.note_len, in_key(key_of(pos.y)));
                let step = i64::from(len.max(snap_to).max(1));
                let reached = ((tick_of(pos.x) - origin as f32) / step as f32).floor() as i64;
                held_note = Some(((channel, pitch), None));
                for _ in 0..PAINT_BURST {
                    let at = if reached > hi {
                        hi += 1;
                        hi
                    } else if reached < lo {
                        lo -= 1;
                        lo
                    } else {
                        break;
                    };
                    let start = i64::from(origin).saturating_add(at.saturating_mul(step));
                    if start >= 0 {
                        app.exec("note.add", json!({"channel": channel, "start": start, "key": pitch, "len": len, "drag": key}));
                    }
                }
                app.piano.drag = Some(Drag::Paint { origin, lo, hi });
            }
        }
    } else if !ctrl
        && matches!(tool, Tool::Draw | Tool::Paint | Tool::Select)
        && resp.is_pointer_button_down_on()
        && let Some(pos) = resp.interact_pointer_pos()
        && ui.input(|i| i.pointer.primary_down())
    {
        // A note under the pointer sounds as it is; the tools that draw sound the key they are on.
        held_note = match note_at(pos) {
            Some((_, n)) => Some(((channel, n.key), Some(n.vel))),
            None => (tool != Tool::Select).then(|| ((channel, in_key(key_of(pos.y))), None)),
        };
    }
    if resp.drag_stopped() {
        app.piano.drag = None;
    }
    let on_note = resp.interact_pointer_pos().filter(|_| resp.secondary_clicked()).and_then(note_at).map(|(i, _)| i);
    if let Some(i) = on_note {
        // Right-clicking one of several selected notes deletes them all.
        let group = app.piano.group(i);
        app.piano.selected.clear();
        app.exec("note.removeMany", json!({"channel": channel, "indexes": group}));
    }

    // Note tools: a right-click on empty space opens them too.
    let open = if resp.secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(on_note.is_none()))
    } else if resp.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    egui::Popup::context_menu(&resp).open_memory(open).show(|ui| pick = tools_menu(app, ui, tool_grid, scale).or(pick.take()));

    if ui.rect_contains_pointer(rect) && !ui.ctx().text_edit_focused() {
        let pressed = |modifiers: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(modifiers, key));
        // (While the grid has the keyboard, deleting is its command's, by whatever key that is bound to.)
        if !resp.has_focus() && (pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace)) {
            let group = std::mem::take(&mut app.piano.selected);
            if !group.is_empty() {
                app.exec("note.removeMany", json!({"channel": channel, "indexes": group}));
            }
        }
        let on_grid = || json!({"grid": tool_grid});
        // Ctrl moves by an octave or a bar, Shift by a semitone or a grid step.
        let nudges = [(Modifiers::SHIFT, i64::from(snap_to)), (Modifiers::COMMAND, i64::from(bar))];
        let moves = nudges
            .into_iter()
            .flat_map(|(modifiers, by)| [(modifiers, Key::ArrowLeft, json!({"dstart": -by})), (modifiers, Key::ArrowRight, json!({"dstart": by}))]);
        let keyed = TRANSPOSE
            .into_iter()
            .map(|(modifiers, key, semitones, ..)| (modifiers, key, Pick::Run("note.transpose", json!({"semitones": semitones}))))
            .chain(moves.map(|(modifiers, key, by)| (modifiers, key, Pick::Run("note.edit", by))))
            .chain([
                (Modifiers::COMMAND, Key::A, Pick::SelectAll),
                (Modifiers::COMMAND, Key::I, Pick::Invert),
                (Modifiers::COMMAND, Key::Q, Pick::Run("note.quantize", on_grid())),
                (Modifiers::COMMAND, Key::L, Pick::Run("note.legato", json!({}))),
                (Modifiers::COMMAND, Key::U, Pick::Run("note.chop", on_grid())),
                (Modifiers::ALT, Key::R, Pick::Dialog("randomize")),
                (Modifiers::ALT, Key::W, Pick::Dialog("claw")),
                (Modifiers::ALT, Key::F, Pick::Dialog("flam")),
            ]);
        for (modifiers, key, picked) in keyed {
            if pressed(modifiers, key) {
                pick = Some(picked);
            }
        }
    }
    let (note, vel) = held_key.or(held_note).unzip();
    app.preview(note, vel.flatten());

    // Lane: its corner key picks what it edits and opens the level tools; drag near a note's stem to set that.
    let (label, name) = kind.names();
    let corner = Rect::from_min_size(pos2(rect.left() + 4.0, lane.top() + 4.0), vec2(KEYS_W - 8.0, 18.0));
    let resp =
        widgets::strip_button(app, ui, &p, "piano.lane.kind", corner, None, false, "What the lane's stems edit, and the tools that shape it: an LFO, scaling");
    p.text(corner.center(), Align2::CENTER_CENTER, label, font(10.5), t::TEXT());
    let mut shown = None;
    egui::Popup::menu(&resp).show(|ui| {
        let mut item = |ui: &mut Ui, id: &str, label: &str| widgets::menu_item(app, ui, "piano.menu", id, label, true);
        for l in Lane::ALL {
            let (label, name) = l.names();
            if item(ui, &format!("lane.{name}"), label) {
                shown = Some(l);
            }
        }
        ui.separator();
        for id in ["lfo", "scaleLevels"] {
            pick = dialog_item(&mut item, ui, id, "").or(pick.take());
        }
    });
    app.piano.lane = shown.unwrap_or(kind);
    let resp = widgets::hit(app, ui, "piano.lane", lane, Sense::click_and_drag(), &format!("{label}: drag a note's handle up or down"));
    // The note a press edits is picked as it lands and kept for the drag. The notes of a chord
    // share a start: of those, the selected one, else the one whose handle is nearest the pointer.
    // It is picked where the pointer went down, however far it has moved by the time the drag is
    // known; where the pointer is now sets the value.
    let pressed = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged());
    let origin = ui.input(|i| i.pointer.press_origin());
    if let Some(pos) = pressed.filter(|_| resp.clicked() || resp.drag_started() || app.piano.lane_note.is_none()).map(|now| origin.unwrap_or(now)) {
        let near = |n: &Note| (x_of(n.start as f32) - pos.x).abs();
        let closest = notes.iter().map(near).filter(|d| *d < 10.0).min_by(f32::total_cmp);
        let selected = &app.piano.selected;
        app.piano.lane_note = closest.and_then(|closest| {
            let rank = |i: usize, n: &Note| (!selected.contains(&i), (lane_y(kind.frac(n).clamp(0.0, 1.0)) - pos.y).abs());
            notes
                .iter()
                .enumerate()
                .filter(|(_, n)| near(n) <= closest + 0.5)
                .map(|(i, n)| (i, rank(i, n)))
                .min_by(|a, b| a.1.0.cmp(&b.1.0).then(a.1.1.total_cmp(&b.1.1)))
                .map(|(i, _)| i)
        });
    }
    if let Some(pos) = pressed
        && let Some(i) = app.piano.lane_note.filter(|i| *i < notes.len())
    {
        let frac = ((lane.bottom() - pos.y) / (lane.height() - 6.0)).clamp(0.0, 1.0);
        // Near the centre line, pan and pitch settle on it.
        let (command, mut params) = kind.set(i, if kind.bipolar() && (frac - 0.5).abs() < 0.05 { 0.5 } else { frac });
        params["channel"] = json!(channel);
        // One undo step per drag.
        params["drag"] = json!(app.drag_key(name));
        app.exec(command, params);
    }
    if !resp.dragged() {
        app.piano.lane_note = None;
    }

    match pick {
        Some(Pick::Run(command, params)) => drop(app.note_tool(command, params)),
        // A dialog opens on the grid in use and on the level the lane shows, where its tool has those.
        Some(Pick::Dialog(id)) => pianotools::open(app, id, &json!({"grid": tool_grid, "len": tool_grid, "field": name})),
        Some(Pick::Props) => open_props(app, notes),
        // With a time selection, all is all of it.
        Some(Pick::SelectAll) => app.piano.selected = set.range.map_or_else(|| (0..notes.len()).collect(), |range| in_range(notes, range)),
        Some(Pick::Invert) => app.piano.selected = (0..notes.len()).filter(|i| !app.piano.selected.contains(i)).collect(),
        None => {}
    }

    if rect.contains(ui.input(|i| i.pointer.hover_pos()).unwrap_or(Pos2::ZERO)) && ui.rect_contains_pointer(rect) {
        let (delta, zoom) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
        // Ctrl+scroll zooms in time; with Alt as well, the height of the key rows.
        if zoom != 1.0 && alt {
            app.session.view.piano.key_height = (key_h * zoom).clamp(*KEY_HEIGHTS.start(), *KEY_HEIGHTS.end());
        } else if zoom != 1.0 {
            app.piano.px_per_tick = (app.piano.px_per_tick * zoom).clamp(0.05, 8.0);
        }
        let view = &mut app.piano;
        view.scroll = (view.scroll - delta.x / ppt).max(0.0);
        view.top_key = top_row(view.top_key + delta.y / key_h);
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use loopcraft_engine::{Session, View};

    use super::*;

    /// The piano roll alone on the desk, on the first channel of a new project. Alone, so that all
    /// of it stays on screen when another test makes the interface larger (the preferences are
    /// process-wide).
    fn harness() -> Harness<'static, LoopcraftApp> {
        let mut session = Session::default();
        session.view = View { browser: false, channel_rack: false, mixer: false, playlist: false, piano_roll: true, ..View::default() };
        let mut h = Harness::builder().with_size(vec2(1400.0, 900.0)).build_eframe(|_| LoopcraftApp::new(session));
        h.run_steps(3);
        h
    }

    fn rect_of(h: &Harness<'_, LoopcraftApp>, id: &str) -> Rect {
        h.state().widgets.iter().rev().find(|w| w.0 == id).unwrap_or_else(|| panic!("no control '{id}' on screen")).1
    }

    /// Presses and releases at `at`, whole within one frame (the composer's tests say why).
    fn click_at(h: &mut Harness<'_, LoopcraftApp>, at: Pos2, modifiers: Modifiers) {
        h.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            h.event_modifiers(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers }, modifiers);
        }
        h.run_steps(3);
    }

    fn click(h: &mut Harness<'_, LoopcraftApp>, id: &str) {
        click_at(h, rect_of(h, id).center(), Modifiers::NONE);
    }

    /// Where `key` at `tick` is on the grid as the view starts out: a point a tick, key 84 in the top row.
    fn cell(h: &Harness<'_, LoopcraftApp>, tick: f32, key: u8) -> Pos2 {
        let (grid, row) = (rect_of(h, "piano.grid"), h.state().session.view.piano.key_height);
        pos2(grid.left() + tick, grid.top() + (84.5 - f32::from(key)) * row)
    }

    fn click_cell(h: &mut Harness<'_, LoopcraftApp>, tick: f32, key: u8, modifiers: Modifiers) {
        click_at(h, cell(h, tick, key), modifiers);
    }

    /// A key pressed with the pointer over the grid: high on it, where the grid is at any interface scale.
    fn press(h: &mut Harness<'_, LoopcraftApp>, modifiers: Modifiers, key: Key) {
        h.event(egui::Event::PointerMoved(cell(h, 600.0, 70)));
        h.key_press_modifiers(modifiers, key);
        h.run_steps(3);
    }

    /// (start, len, key) of the selected channel's notes, in stored order.
    fn notes(h: &Harness<'_, LoopcraftApp>) -> Vec<(u32, u32, u8)> {
        let session = &h.state().session;
        let id = session.project.channels[session.channel].id;
        session.project.patterns[0].notes.get(&id).into_iter().flatten().map(|n| (n.start, n.len, n.key)).collect()
    }

    /// Presses at `from`, moves to `to` over a few frames and lets go there.
    fn drag(h: &mut Harness<'_, LoopcraftApp>, from: Pos2, to: Pos2) {
        drag_in(h, from, to, 4);
    }

    /// [`drag`] in `steps` moves: in one, the drag is first seen where it already ends.
    fn drag_in(h: &mut Harness<'_, LoopcraftApp>, from: Pos2, to: Pos2, steps: usize) {
        h.event(egui::Event::PointerMoved(from));
        h.event(egui::Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.run_steps(2);
        for step in 1..=steps {
            h.event(egui::Event::PointerMoved(from + (to - from) * (step as f32 / steps as f32)));
            h.run_steps(1);
        }
        h.event(egui::Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.run_steps(3);
    }

    #[test]
    fn the_lane_edits_the_chord_note_whose_handle_is_dragged_or_the_selected_one() {
        let mut h = harness();
        for (key, vel) in [(60, 0.9), (64, 0.3)] {
            h.state_mut().exec("note.add", json!({"start": 96, "key": key, "len": 48, "vel": vel}));
        }
        h.run_steps(2);
        let vels = |h: &Harness<'_, LoopcraftApp>| {
            let session = &h.state().session;
            let id = session.project.channels[session.channel].id;
            session.project.patterns[0].notes.get(&id).into_iter().flatten().map(|n| n.vel).collect::<Vec<f32>>()
        };
        assert_eq!(vels(&h), [0.9, 0.3]);
        let (grid, lane) = (rect_of(&h, "piano.grid"), rect_of(&h, "piano.lane"));
        let at = |frac: f32| pos2(grid.left() + 96.0, lane.bottom() - (lane.height() - 6.0) * frac);
        // The low handle, dragged up through the high one: the soft note alone moves, all the way.
        h.state_mut().piano.selected.clear();
        drag(&mut h, at(0.3), at(0.95));
        let after = vels(&h);
        assert!(after[0] == 0.9 && after[1] > 0.9, "{after:?}");
        // With a note of the chord selected, the lane edits that one wherever on the stem it is pressed.
        h.state_mut().piano.selected = vec![0];
        drag(&mut h, at(after[1]), at(0.2));
        let last = vels(&h);
        assert!(last[0] < 0.3 && last[1] == after[1], "{last:?}");
        // Handles close together, the first move straight past the other one: the note pressed
        // on is the one that moves.
        for (i, vel) in [(0, 0.5), (1, 0.56)] {
            h.state_mut().exec("note.props", json!({"indexes": [i], "velocity": vel}));
        }
        h.state_mut().piano.selected.clear();
        h.run_steps(2);
        drag_in(&mut h, at(0.5), at(0.9), 1);
        let close = vels(&h);
        assert!(close[0] > 0.8 && close[1] == 0.56, "{close:?}");
    }

    #[test]
    fn the_stamp_draws_a_chord_as_one_step_and_drawn_notes_snap_to_the_scale() {
        let mut h = harness();
        click(&mut h, "piano.stamp");
        click(&mut h, "piano.stamp.8");
        assert_eq!(h.state().session.view.piano.stamp, "min7");
        click_cell(&mut h, 100.0, 60, Modifiers::NONE);
        assert_eq!(notes(&h), [(96, 48, 60), (96, 48, 63), (96, 48, 67), (96, 48, 70)]);
        assert_eq!((h.state().session.history().0, h.state().piano.selected.clone()), (vec!["Stamp notes"], vec![0, 1, 2, 3]));

        // The run goes up the highlighted scale; with Snap on, from the nearest key of it.
        click(&mut h, "piano.stamp");
        click(&mut h, "piano.stamp.12");
        click(&mut h, "piano.scale.kind");
        click(&mut h, "piano.scale.snap");
        assert!(h.state().session.view.piano.snap_to_scale && h.state().session.view.piano.scale == "major");
        click_cell(&mut h, 400.0, 49, Modifiers::NONE);
        let run: Vec<(u32, u8)> = notes(&h)[4..].iter().map(|n| (n.0, n.2)).collect();
        assert_eq!(run, [(384, 48), (432, 50), (480, 52), (528, 53), (576, 55), (624, 57), (672, 59), (720, 60)]);
        click(&mut h, "piano.stamp");
        click(&mut h, "piano.stamp.0");
        click_cell(&mut h, 800.0, 66, Modifiers::NONE);
        assert_eq!(notes(&h).last(), Some(&(792, 48, 65)), "F# is not in C major: the note lands on F");
    }

    #[test]
    fn a_note_opens_its_properties_and_the_tools_keep_to_the_time_selection() {
        let mut h = harness();
        for start in [0, 96, 192, 288] {
            h.state_mut().exec("note.add", json!({"start": start, "key": 60, "len": 48}));
        }
        h.run_steps(2);
        // Alt+click: the note's own values, to set.
        click_cell(&mut h, 100.0, 60, Modifiers::ALT);
        let dialog = h.state().session.view.piano.dialog.clone().expect("the properties are open");
        assert_eq!((dialog.tool.as_str(), &dialog.params["start"], &dialog.params["muted"]), (PROPS, &json!(96), &json!(false)));
        click(&mut h, "piano.dialog.velocity.less");
        click(&mut h, "piano.dialog.len.more");
        click(&mut h, "piano.dialog.slide.1");
        click(&mut h, "piano.dialog.go");
        let session = &h.state().session;
        let note = &session.project.patterns[0].notes[&session.project.channels[0].id][1];
        assert_eq!((note.vel, note.len, note.slide), (0.73, 54, true));
        assert_eq!((session.view.piano.dialog.is_none(), session.history().0.last()), (true, Some(&"Note properties")));

        // With a stretch of time selected (and no notes), the tools and Select all keep to it.
        h.state_mut().piano.selected.clear();
        h.state_mut().session.view.piano.range = Some((90, 200));
        assert_eq!(h.state().note_targets(), Some(vec![1, 2]));
        press(&mut h, Modifiers::SHIFT, Key::ArrowRight);
        assert_eq!(notes(&h).iter().map(|n| n.0).collect::<Vec<_>>(), [0, 120, 216, 288], "a grid step to the right");
        press(&mut h, Modifiers::COMMAND, Key::A);
        assert_eq!(h.state().piano.selected, [1], "216 has left the selected time");
        // Several notes: amounts to change them by, from the menu.
        h.state_mut().piano.selected = vec![0, 3];
        click(&mut h, "piano.tools");
        click(&mut h, "piano.menu.props");
        let opened = h.state().session.view.piano.dialog.as_ref().map(|d| (d.tool.clone(), d.params["relative"].clone()));
        assert_eq!(opened, Some((PROPS_MANY.to_string(), json!(true))));
        click(&mut h, "piano.dialog.start.more");
        click(&mut h, "piano.dialog.muted.1");
        press(&mut h, Modifiers::NONE, Key::Enter);
        let session = &h.state().session;
        let stored = &session.project.patterns[0].notes[&session.project.channels[0].id];
        assert_eq!(stored.iter().map(|n| (n.start, n.muted)).collect::<Vec<_>>(), [(6, true), (120, false), (216, false), (294, true)]);
        // The quick tools and a tool's dialog, by key and from the menu.
        press(&mut h, Modifiers::COMMAND, Key::U);
        assert_eq!(notes(&h).len(), 6, "the two selected notes are chopped in two");
        press(&mut h, Modifiers::ALT, Key::R);
        assert_eq!(h.state().session.view.piano.dialog.as_ref().map(|d| d.tool.as_str()), Some("randomize"));
        press(&mut h, Modifiers::NONE, Key::Escape);
        h.state_mut().piano.selected.clear();
        h.state_mut().session.view.piano.range = None;
        click(&mut h, "piano.tools");
        click(&mut h, "piano.menu.dialog.thin");
        click(&mut h, "piano.dialog.go");
        assert_eq!((notes(&h).len(), h.state().session.view.piano.dialog.is_none()), (3, true));

        // The selection names notes by their place. When the notes change behind the roll (here
        // one goes and another comes, which leaves as many as before) it lets go of them.
        h.state_mut().piano.selected = vec![0, 1];
        h.run_steps(1);
        assert_eq!(h.state().piano.selected, [0, 1]);
        h.state_mut().exec("note.remove", json!({"index": 0}));
        h.state_mut().exec("note.add", json!({"start": 960, "key": 72}));
        h.run_steps(1);
        assert!(notes(&h).len() == 3 && h.state().piano.selected.is_empty());
    }

    #[test]
    fn ghost_notes_are_grabbed_only_when_unlocked_and_the_strip_switches_channel() {
        let mut h = harness();
        h.state_mut().exec("note.add", json!({"channel": 2, "start": 96, "key": 64, "len": 96}));
        h.run_steps(2);
        // Locked, a click on a ghost draws through it.
        click_cell(&mut h, 120.0, 64, Modifiers::NONE);
        assert_eq!((h.state().session.channel, notes(&h)), (0, vec![(120, 48, 64)]));
        click(&mut h, "piano.ghosts.lock");
        assert!(!h.state().session.view.piano.ghost_lock);
        click_cell(&mut h, 180.0, 64, Modifiers::NONE);
        assert_eq!((h.state().session.channel, notes(&h)), (2, vec![(96, 96, 64)]), "unlocked, it edits the ghost's channel");
        click(&mut h, "piano.channel");
        click(&mut h, "piano.channel.1");
        assert_eq!(h.state().session.channel, 1);
        // The view: key rows grow within their limits, and the pattern is zoomed to fit.
        for _ in 0..8 {
            click(&mut h, "piano.view");
            click(&mut h, "piano.view.taller");
        }
        assert_eq!(h.state().session.view.piano.key_height, *KEY_HEIGHTS.end());
        click(&mut h, "piano.view");
        click(&mut h, "piano.view.fit");
        assert!(h.state().piano.px_per_tick > 2.0, "the one bar fills the grid");
    }
}
