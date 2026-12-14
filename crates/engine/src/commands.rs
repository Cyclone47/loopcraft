//! The command registry. Each command takes a JSON object; indexes that are left out fall back to
//! the current selection, so `channel.set {"volume": 0.5}` edits the selected channel.

use loopcraft_audio::ticks_to_secs;
use loopcraft_project::{
    AutoPoint, AutomationClip, Channel, ChannelSettings, Clip, ClipSource, EffectSlot, Insert, MASTER_PITCH, MAX_TICK, Note, Pattern, Plugin, PluginKind,
    Project, ROOT_KEY, Rgb, STEP, TEMPO_RANGE, TRACK_HEIGHT, Target, Track,
};
use serde_json::{Value, json};

use crate::package::{EXPORT_PARAMS, Format, Split, export};
use crate::steps::{MANY, each};
use crate::{Error, PROJECT_EXTENSION, Result, Session, View, midiio, prefs, templates};

#[derive(Clone, Copy)]
pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    /// Menu path (`File/Save`); empty for commands without a menu item.
    pub menu: &'static str,
    pub shortcut: &'static str,
    /// Human-readable parameter list for `commands` listings.
    pub params: &'static str,
    /// Whether a project change made by this command is an undo step.
    pub history: bool,
    pub run: fn(&mut Session, &Value) -> Result<Value>,
}

pub(crate) const fn cmd(
    id: &'static str,
    label: &'static str,
    menu: &'static str,
    shortcut: &'static str,
    params: &'static str,
    run: fn(&mut Session, &Value) -> Result<Value>,
) -> Command {
    Command { id, label, menu, shortcut, params, history: true, run }
}

pub(crate) const fn no_history(mut c: Command) -> Command {
    c.history = false;
    c
}

pub const CORE: &[Command] = &[
    no_history(cmd("file.new", "New", "File/New", "Ctrl+N", "", file_new)),
    no_history(cmd(
        "file.newFromTemplate",
        "Empty project",
        "File/New from template/Empty",
        "",
        "template? (basic, empty, a starter or one of yours: see file.templates)",
        file_new_from_template,
    )),
    no_history(cmd("file.open", "Open…", "File/Open…", "Ctrl+O", "path", file_open)),
    cmd("file.save", "Save", "File/Save", "Ctrl+S", "path?", file_save),
    cmd("file.saveAs", "Save as…", "File/Save as…", "Ctrl+Shift+S", "path", file_save),
    cmd("file.export", "WAV file…", "File/Export/WAV file…", "Ctrl+R", EXPORT_PARAMS, |s, p| export(s, p, Format::Wav, Split::Single)),
    cmd("file.saveNewVersion", "Save new version", "File/Save new version", "Ctrl+Alt+S", "", file_save_new_version),
    no_history(cmd("file.revert", "Revert to saved", "File/Revert to saved", "", "", file_revert)),
    cmd("file.importMidi", "MIDI file…", "File/Import/MIDI file…", "", midiio::IMPORT_PARAMS, midiio::import_midi),
    cmd("file.exportMidi", "MIDI file…", "File/Export/MIDI file…", "", midiio::EXPORT_PARAMS, midiio::export_midi),
    cmd("file.exportStems", "All channels as WAV files…", "File/Export/All channels as WAV files…", "", EXPORT_PARAMS, |s, p| {
        export(s, p, Format::Wav, Split::Channels)
    }),
    no_history(cmd("file.exit", "Exit", "File/Exit", "Alt+F4", "", |s, _| {
        // Closing the window is the frontend's: it takes the request on its next frame.
        s.view.tools.exit = true;
        Ok(json!({"exit": true}))
    })),
    cmd("help.welcome", "Welcome", "Help/Welcome", "", "open? (toggles when omitted)", |s, p| toggle(s, p, |v| &mut v.welcome)),
    cmd("help.about", "About LoopCraft", "Help/About LoopCraft", "", "open?", |s, p| toggle(s, p, |v| &mut v.about)),
    cmd("file.importSample", "Audio file…", "File/Import/Audio file…", "", "path, name?", file_import_sample),
    no_history(cmd(
        "file.openDemo",
        "Open demo song",
        "File/Demo songs/First Light",
        "",
        "name? (First Light when omitted: see file.demos)",
        crate::songs::open,
    )),
    no_history(cmd("edit.undo", "Undo", "Edit/Undo", "Ctrl+Z", "", |s, _| Ok(json!({"changed": s.step_history(true)})))),
    no_history(cmd("edit.step", "Step through history", "", "", "steps (negative undoes, positive redoes)", |s, p| {
        let steps = need(p, "steps")? as i64;
        let done = (0..steps.unsigned_abs().min(1000)).take_while(|_| s.step_history(steps < 0)).count();
        Ok(json!({"moved": done}))
    })),
    no_history(cmd("edit.redo", "Redo", "Edit/Redo", "Ctrl+Shift+Z", "", |s, _| Ok(json!({"changed": s.step_history(false)})))),
    cmd("transport.play", "Play", "", "", "", |s, _| transport(s, Some(true))),
    cmd("transport.stop", "Stop", "", "", "", |s, _| transport(s, Some(false))),
    cmd("transport.toggle", "Play / stop", "", "Space", "", |s, _| transport(s, None)),
    cmd("transport.panic", "Stop sound", "Tools/Stop sound", "Ctrl+H", "", |s, _| {
        s.with_renderer(|r| r.seek(r.pos_ticks()));
        Ok(Value::Null)
    }),
    cmd("options.metronome", "Metronome", "Options/Metronome", "Ctrl+M", "on? (toggles when omitted)", |s, p| {
        s.metronome = flag(p, "on").unwrap_or(!s.metronome);
        Ok(json!({"on": s.metronome}))
    }),
    cmd("options.typingKeyboard", "Typing keyboard to piano", "Options/Typing keyboard to piano", "Ctrl+T", "on? (toggles when omitted)", |s, p| {
        s.typing_keyboard = flag(p, "on").unwrap_or(!s.typing_keyboard);
        Ok(json!({"on": s.typing_keyboard}))
    }),
    cmd("transport.swing", "Set swing", "", "", "amount (0–1)", |s, p| {
        s.edit().swing = (need(p, "amount")? as f32).clamp(0.0, 1.0);
        Ok(json!({"amount": s.project.swing}))
    }),
    cmd("transport.seek", "Set song position", "", "", "tick", transport_seek),
    cmd("transport.tempo", "Set tempo", "", "", "bpm (10–522)", transport_tempo),
    cmd("transport.masterPitch", "Set master pitch", "", "", "cents (-1200–1200; 0 plays every note as written)", |s, p| {
        s.edit().master_pitch = (need(p, "cents")? as f32).clamp(-MASTER_PITCH, MASTER_PITCH);
        Ok(json!({"cents": s.project.master_pitch}))
    }),
    cmd("transport.mode", "Pattern / song mode", "", "L", "mode? (song|pattern; toggles when omitted)", transport_mode),
    cmd("channel.add", "Add channel", "", "", "kind? (plugin id), name?, sample? (path), at? (the row it takes; the end when omitted)", channel_add),
    cmd("channel.replace", "Replace channel", "", "", "channel?, kind? (plugin id), name?, sample? (path)", channel_replace),
    cmd("channel.remove", "Delete channel", "", "", MANY, |s, p| each(s, p, true, channel_remove)),
    cmd("channel.clone", "Clone channel", "", "", MANY, |s, p| each(s, p, true, channel_clone)),
    cmd("channel.move", "Move channel", "", "", "channel?, to", channel_move),
    cmd(
        "channel.set",
        "Channel settings",
        "",
        "",
        "channel?, channels? (indexes; the rack's selection when neither is given), name?, volume? (0–1), pan? (-1–1), pitch? (semitones), muted?, solo?, insert?, color? (#rrggbb)",
        |s, p| each(s, p, false, channel_set),
    ),
    cmd("channel.param", "Set instrument parameter", "", "", "channel?, param (id or index), value", channel_param),
    cmd("channel.sample", "Load sample", "", "", "channel?, path (a Drum Pads kit takes it on its first free pad, as pads.load does)", channel_sample),
    cmd("channel.select", "Select channel", "", "", "channel", channel_select),
    cmd("channel.step", "Toggle step", "", "", "channel?, pattern?, step, on? (toggles when omitted)", channel_step),
    cmd("channel.noteOn", "Preview note on", "", "", "channel?, key? (60), vel? (0.8)", |s, p| preview(s, p, true)),
    cmd("channel.noteOff", "Preview note off", "", "", "channel?, key? (60)", |s, p| preview(s, p, false)),
    cmd("channel.bend", "Bend the pitch", "", "", "channel?, amount (-1–1: down or up the channel's bend range; 0 is the middle)", |s, p| {
        let (ch, amount) = (index(p, "channel", s.channel)?, num(p, "amount").unwrap_or(0.0) as f32);
        s.with_renderer(|r| r.bend(ch, amount));
        Ok(Value::Null)
    }),
    cmd("channel.pressure", "Key pressure", "", "", "channel?, key? (left out: every key held), amount (0–1)", |s, p| {
        let (ch, amount) = (index(p, "channel", s.channel)?, num(p, "amount").unwrap_or(0.0) as f32);
        let key = num(p, "key").map(|key| key.clamp(0.0, 127.0) as u8);
        s.with_renderer(|r| r.press(ch, key, amount));
        Ok(Value::Null)
    }),
    cmd("pattern.add", "New pattern", "Patterns/New pattern", "F4", "name?", pattern_add),
    cmd("pattern.firstEmpty", "Find first empty", "Patterns/Find first empty", "Shift+F4", "", pattern_first_empty),
    cmd("pattern.insert", "Insert one", "Patterns/Insert one", "", "pattern?", pattern_insert),
    cmd("pattern.moveUp", "Move up", "Patterns/Move up", "", "pattern?", |s, p| pattern_move(s, p, true)),
    cmd("pattern.moveDown", "Move down", "Patterns/Move down", "", "pattern?", |s, p| pattern_move(s, p, false)),
    cmd("pattern.transpose", "Transpose", "", "", "pattern?, semitones", pattern_transpose),
    cmd("pattern.randomColor", "Random color", "Patterns/Random color", "", "pattern?", pattern_random_color),
    cmd("pattern.splitByChannel", "Split by channel", "Patterns/Split by channel", "", "pattern?", pattern_split),
    cmd("pattern.clone", "Clone", "Patterns/Clone", "Ctrl+B", "pattern?", pattern_clone),
    cmd("pattern.remove", "Delete", "Patterns/Delete", "", "pattern?", pattern_remove),
    cmd("pattern.clear", "Clear", "Patterns/Clear", "", "pattern?", pattern_clear),
    cmd("pattern.set", "Rename and color", "", "F2", "pattern?, name?, color? (#rrggbb)", pattern_set),
    cmd("pattern.select", "Select pattern", "", "", "pattern | delta", pattern_select),
    cmd(
        "note.add",
        "Add note",
        "",
        "",
        "channel?, pattern?, start (ticks), key, len? (ticks), vel? (0–1), pan? (-1–1), cutoff? (-1–1), resonance? (-1–1)",
        note_add,
    ),
    cmd("note.set", "Change note", "", "", "channel?, pattern?, index, start?, key?, len?, vel?, pan?, cutoff?, resonance?", note_set),
    cmd("note.remove", "Delete note", "", "", "channel?, pattern?, index", note_remove),
    cmd(
        "note.edit",
        "Change notes",
        "",
        "",
        "channel?, pattern?, indexes? (all when omitted), dstart?, dkey?, dlen? (deltas), shortest? (ticks: no note ends up shorter), vel?, quantize? (grid in ticks)",
        note_edit,
    ),
    cmd("note.removeMany", "Delete notes", "", "", "channel?, pattern?, indexes? (all when omitted)", note_remove_many),
    cmd("note.duplicate", "Duplicate notes", "", "Ctrl+D", "channel?, pattern?, indexes?, offset? (ticks; the notes' own span when omitted)", note_duplicate),
    cmd("edit.copy", "Copy", "Edit/Copy", "Ctrl+C", "channel?, pattern?, indexes?", |s, p| copy_notes(s, p, false)),
    cmd("edit.cut", "Cut", "Edit/Cut", "Ctrl+X", "channel?, pattern?, indexes?", |s, p| copy_notes(s, p, true)),
    cmd("edit.paste", "Paste", "Edit/Paste", "Ctrl+V", "channel?, pattern?, start? (ticks; the copied position when omitted)", paste_notes),
    cmd(
        "note.pastePattern",
        "Paste pattern notes",
        "",
        "",
        "from (the pattern whose notes for the channel are pasted), channel?, pattern?, start? (ticks; where that pattern's start lands, default 0)",
        paste_pattern,
    ),
    cmd("note.clear", "Delete all notes", "", "", "channel?, pattern?", note_clear),
    cmd("playlist.addClip", "Add clip", "", "", "track? (0), start (ticks), pattern? | audio (channel index), len? (ticks)", playlist_add_clip),
    cmd("playlist.setClip", "Change clip", "", "", "clip, track?, start?, len?, offset?, muted?", playlist_set_clip),
    cmd("playlist.removeClip", "Delete clip", "", "", "clip", playlist_remove_clip),
    cmd(
        "playlist.track",
        "Track settings",
        "",
        "",
        "track, name?, muted?, color? (#rrggbb), locked? (to the content it holds), height? (points, 16–280, or small, normal, large)",
        playlist_track,
    ),
    cmd(
        "playlist.trackHeight",
        "Track height",
        "",
        "",
        "height (points, 16–280, or small, normal, large), track? (every track when omitted)",
        playlist_track_height,
    ),
    cmd("playlist.resetEmptyTracks", "Reset empty playlist tracks", "Tools/Reset empty playlist tracks", "", "", playlist_reset_empty),
    cmd(
        "automation.add",
        "New automation clip",
        "",
        "",
        "target ({type: channel-volume|channel-pan|channel-param|insert-volume|insert-pan|effect-mix|effect-param|tempo, channel (id) | insert, slot?, param? (index)}; tempo spans 10–522 BPM; a stretched audio clip under it follows the curve), name?, points? ([[tick, value 0–1], …]; else flat, a new target at its present value), place? (also put it on the first free playlist track)",
        automation_add,
    ),
    cmd("automation.points", "Set automation points", "", "", "automation, points ([[tick, value 0–1], …])", automation_points),
    cmd(
        "automation.point",
        "Add or move an automation point",
        "",
        "",
        "automation, tick, value (0–1), index? (moves that point, kept between its neighbours; adds one when omitted)",
        automation_point,
    ),
    cmd("automation.removePoint", "Delete automation point", "", "", "automation, index", automation_remove_point),
    cmd("automation.remove", "Delete automation clip", "", "", "automation", automation_remove),
    cmd("automation.favorite", "Star automation clip", "", "", "automation, on? (toggles when omitted)", automation_favorite),
    cmd("mixer.set", "Mixer track settings", "", "", "insert?, name?, volume? (0–2, 1 = 0 dB), pan?, muted?, solo?, color?", mixer_set),
    cmd("mixer.select", "Select mixer track", "", "", "insert", mixer_select),
    cmd("mixer.addEffect", "Add effect", "", "", "insert?, kind (plugin id)", mixer_add_effect),
    cmd("mixer.removeEffect", "Remove effect", "", "", "insert?, slot", mixer_remove_effect),
    cmd(
        "mixer.effect",
        "Effect settings",
        "",
        "",
        "insert?, slot, enabled?, mix? (0–1), smart_disable?, param? (id or index) + value?, sample? (the convolution reverb's impulse response file; empty for the synthesised space)",
        mixer_effect,
    ),
    cmd("view.browser", "Browser", "View/Browser", "Alt+F8", "open?", |s, p| toggle(s, p, |v| &mut v.browser)),
    cmd("view.channelRack", "Channel rack", "View/Channel rack", "F6", "open?", |s, p| toggle(s, p, |v| &mut v.channel_rack)),
    cmd("view.pianoRoll", "Piano roll", "View/Piano roll", "F7", "open?", |s, p| toggle(s, p, |v| &mut v.piano_roll)),
    cmd("view.playlist", "Playlist", "View/Playlist", "F5", "open?", |s, p| toggle(s, p, |v| &mut v.playlist)),
    cmd("view.mixer", "Mixer", "View/Mixer", "F9", "open?", |s, p| toggle(s, p, |v| &mut v.mixer)),
    cmd("view.closeAll", "Close all windows", "View/Close all windows", "F12", "", |s, _| {
        // Everything else is closed by default. The editors' switches and tools are not windows: they stay.
        let piano = crate::pianoroll::State { dialog: None, ..s.view.piano.clone() };
        let arrange = s.view.arrange.kept();
        let (theme, floating, snap, layout, frames) = (s.view.theme, s.view.floating, s.view.snap, s.view.layout, s.view.frames);
        s.view = View {
            browser: false,
            channel_rack: false,
            playlist: false,
            mixer: false,
            theme,
            piano,
            arrange,
            floating,
            snap,
            layout,
            frames,
            ..View::default()
        };
        Ok(Value::Null)
    }),
];

// ---- parameter helpers ----

pub(crate) fn num(p: &Value, key: &str) -> Option<f64> {
    p.get(key).and_then(Value::as_f64)
}

pub(crate) fn need(p: &Value, key: &str) -> Result<f64> {
    num(p, key).ok_or_else(|| Error::BadParam(format!("'{key}' (number) is required")))
}

pub(crate) fn text<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str)
}

pub(crate) fn flag(p: &Value, key: &str) -> Option<bool> {
    p.get(key).and_then(Value::as_bool)
}

/// A JSON value as an index or a count: a whole number of zero or more that fits one here (on
/// the web a `usize` is 32 bits: a larger number is no index, not another one's alias).
pub(crate) fn whole(v: &Value) -> Option<usize> {
    v.as_u64().and_then(|n| usize::try_from(n).ok())
}

/// An index parameter; the selection when omitted.
pub(crate) fn index(p: &Value, key: &str, default: usize) -> Result<usize> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => whole(v).ok_or_else(|| Error::BadParam(format!("'{key}' must be a non-negative integer"))),
    }
}

/// A signed change (in ticks, keys, tracks or steps); nothing when omitted. Held to what a tick
/// can be either way, so that adding it to any position, length or index cannot overflow.
pub(crate) fn delta(p: &Value, key: &str) -> i64 {
    num(p, key).unwrap_or(0.0).clamp(-f64::from(u32::MAX), f64::from(u32::MAX)) as i64
}

pub(crate) fn tick(p: &Value, key: &str) -> Option<u32> {
    num(p, key).map(|v| v.clamp(0.0, f64::from(MAX_TICK)) as u32)
}

pub(crate) fn color(p: &Value) -> Result<Option<Rgb>> {
    let Some(hex) = text(p, "color") else { return Ok(None) };
    let h = hex.trim_start_matches('#');
    let byte = |i: usize| h.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok());
    match (h.len(), byte(0), byte(2), byte(4)) {
        (6, Some(r), Some(g), Some(b)) => Ok(Some([r, g, b])),
        _ => Err(Error::BadParam(format!("color '{hex}' is not #rrggbb"))),
    }
}

pub(crate) fn missing(what: &str, i: usize) -> Error {
    Error::NotFound(format!("{what} {i}"))
}

pub(crate) fn set_f32(p: &Value, key: &str, target: &mut f32, min: f32, max: f32) {
    if let Some(v) = num(p, key) {
        *target = (v as f32).clamp(min, max);
    }
}

pub(crate) fn set_common(p: &Value, name: &mut String, rgb: &mut Rgb, muted: &mut bool) -> Result<()> {
    if let Some(n) = text(p, "name") {
        *name = n.chars().take(64).collect();
    }
    if let Some(c) = color(p)? {
        *rgb = c;
    }
    if let Some(m) = flag(p, "muted") {
        *muted = m;
    }
    Ok(())
}

pub(crate) fn plugin_kind(p: &Value, generator: bool) -> Result<PluginKind> {
    let id = text(p, "kind").unwrap_or("sampler");
    PluginKind::from_id(id).filter(|k| k.is_generator() == generator).ok_or_else(|| {
        let known: Vec<_> = PluginKind::ALL.iter().filter(|k| k.is_generator() == generator).map(|k| k.id()).collect();
        Error::BadParam(format!("kind '{id}' is not one of {}", known.join(", ")))
    })
}

/// The parameter of a `kind` plugin that `param` (its id or its index) names.
pub(crate) fn param_index(kind: PluginKind, p: &Value) -> Option<usize> {
    match p.get("param")? {
        Value::String(id) => kind.param_index(id),
        v => whole(v),
    }
}

pub(crate) fn set_plugin_param(plugin: &mut Plugin, p: &Value) -> Result<()> {
    let value = need(p, "value")? as f32;
    match param_index(plugin.kind, p) {
        Some(i) if plugin.set(i, value) => Ok(()),
        _ => Err(Error::BadParam(format!("'param' must be one of: {}", plugin.kind.params().iter().map(|d| d.id).collect::<Vec<_>>().join(", ")))),
    }
}

pub(crate) fn channel_mut<'a>(s: &'a mut Session, p: &Value) -> Result<&'a mut Channel> {
    let i = index(p, "channel", s.channel)?;
    s.edit().channels.get_mut(i).ok_or_else(|| missing("channel", i))
}

pub(crate) fn pattern_mut<'a>(s: &'a mut Session, p: &Value) -> Result<&'a mut Pattern> {
    let i = index(p, "pattern", s.pattern)?;
    s.edit().patterns.get_mut(i).ok_or_else(|| missing("pattern", i))
}

/// The addressed channel's notes in the addressed pattern.
pub(crate) fn notes_mut<'a>(s: &'a mut Session, p: &Value) -> Result<&'a mut Vec<Note>> {
    let ch = index(p, "channel", s.channel)?;
    let id = s.project.channels.get(ch).ok_or_else(|| missing("channel", ch))?.id;
    Ok(pattern_mut(s, p)?.notes.entry(id).or_default())
}

pub(crate) fn insert_mut<'a>(s: &'a mut Session, p: &Value) -> Result<&'a mut Insert> {
    let i = index(p, "insert", s.insert)?;
    s.edit().mixer.get_mut(i).ok_or_else(|| missing("mixer track", i))
}

// ---- file ----

fn file_new(s: &mut Session, _: &Value) -> Result<Value> {
    s.replace_project(prefs::new_project(), None);
    Ok(Value::Null)
}

pub(crate) fn path_of(p: &Value) -> Result<&str> {
    text(p, "path").filter(|p| !p.is_empty()).ok_or_else(|| Error::BadParam("'path' is required".into()))
}

fn file_open(s: &mut Session, p: &Value) -> Result<Value> {
    let path = path_of(p)?;
    let bytes = crate::read_file(path).map_err(|e| Error::Io(format!("{path}: {e}")))?;
    let project: Project = serde_json::from_slice(&bytes).map_err(|e| Error::Io(format!("{path} is not a LoopCraft project: {e}")))?;
    let warnings = s.replace_project(project, Some(path.to_string()));
    prefs::remember(s, path);
    Ok(json!({"warnings": warnings}))
}

fn file_save(s: &mut Session, p: &Value) -> Result<Value> {
    let mut path = text(p, "path")
        .map(str::to_string)
        .or_else(|| s.path.clone())
        .ok_or_else(|| Error::BadParam("'path' is required for a project that was never saved".into()))?;
    if std::path::Path::new(&path).extension().is_none() {
        path = format!("{path}.{PROJECT_EXTENSION}");
    }
    crate::hosting::store_states(s);
    let json = serde_json::to_vec_pretty(&*s.project).map_err(|e| Error::Io(e.to_string()))?;
    // The file this save replaces is kept as a backup first.
    let mut out = crate::workspace::back_up(&path);
    // Atomic: a failed save never truncates the previous file.
    craft_atomic::atomic_write(std::path::Path::new(&path), &json).map_err(|e| Error::Io(format!("{path}: {e}")))?;
    s.path = Some(path.clone());
    s.dirty = false;
    s.clear_autosave();
    prefs::remember(s, &path);
    out["path"] = json!(path);
    Ok(out)
}

fn file_import_sample(s: &mut Session, p: &Value) -> Result<Value> {
    let path = path_of(p)?;
    let name = text(p, "name").map(str::to_string).or_else(|| std::path::Path::new(path).file_stem().and_then(|n| n.to_str()).map(str::to_string));
    channel_add(s, &json!({"kind": "sampler", "sample": path, "name": name}))
}

// ---- transport ----

fn transport(s: &mut Session, play: Option<bool>) -> Result<Value> {
    let mode = s.play_mode();
    let playing = s.with_renderer(|r| {
        if play.unwrap_or(!r.playing) {
            r.mode = mode;
            r.play();
        } else {
            r.stop();
        }
        r.playing
    });
    Ok(json!({"playing": playing}))
}

fn transport_seek(s: &mut Session, p: &Value) -> Result<Value> {
    let tick = need(p, "tick")?.clamp(0.0, f64::from(MAX_TICK));
    s.with_renderer(|r| r.jump(tick));
    Ok(Value::Null)
}

fn transport_tempo(s: &mut Session, p: &Value) -> Result<Value> {
    s.edit().tempo = (need(p, "bpm")? as f32).clamp(TEMPO_RANGE.0, TEMPO_RANGE.1);
    Ok(json!({"bpm": s.project.tempo}))
}

fn transport_mode(s: &mut Session, p: &Value) -> Result<Value> {
    s.song_mode = match text(p, "mode") {
        Some("song") => true,
        Some("pattern") => false,
        None => !s.song_mode,
        Some(m) => return Err(Error::BadParam(format!("mode '{m}' is not song or pattern"))),
    };
    // The playhead means something else in the other mode.
    s.with_renderer(|r| r.seek(0.0));
    Ok(json!({"mode": if s.song_mode { "song" } else { "pattern" }}))
}

// ---- channels ----

/// Refuses `count` channels more, before anything is edited, when the rack has no room for all
/// of them ([`loopcraft_project::Project::has_room_for_channels`]). Every command that adds
/// channels asks it.
pub(crate) fn room_in_rack(s: &Session, count: usize) -> Result<()> {
    if s.project.has_room_for_channels(count) { Ok(()) } else { Err(rack_full()) }
}

/// What a channel the rack has no room for is refused with
/// ([`loopcraft_project::Project::add_channel`] adds none).
pub(crate) fn rack_full() -> Error {
    Error::BadParam(format!("the channel rack holds {} channels at most", loopcraft_project::MAX_CHANNELS))
}

/// The group a new channel is filed under: the one the rack shows, so it does not vanish as it is made.
pub(crate) fn shown_group(s: &Session) -> String {
    s.view.rack.filter.clone().filter(|group| crate::steps::groups(&s.project).contains(&group.as_str())).unwrap_or_default()
}

fn channel_add(s: &mut Session, p: &Value) -> Result<Value> {
    room_in_rack(s, 1)?;
    let kind = plugin_kind(p, true)?;
    let mut plugin = Plugin::new(kind);
    if let Some(sample) = text(p, "sample") {
        plugin.sample = sample.to_string();
    }
    let name = text(p, "name").unwrap_or(kind.label()).chars().take(64).collect();
    let i = insert_channel(s, p, Channel { name, plugin, ..Channel::default() })?;
    let warnings = s.load_samples();
    Ok(json!({"channel": i, "id": s.project.channels.get(i).map(|c| c.id), "warnings": warnings}))
}

/// Adds `channel` to the rack (selected) at the row `at` asks for, the end when omitted. Filed
/// under the group the rack shows ([`shown_group`]).
pub(crate) fn insert_channel(s: &mut Session, p: &Value, channel: Channel) -> Result<usize> {
    let group = shown_group(s);
    let was = channel_ids(s);
    let end = s.edit().add_channel(Channel { group, ..channel }).ok_or_else(rack_full)?;
    // `at` gives it a row among the others: they move down to make room.
    let i = index(p, "at", end)?.min(end);
    if let Some(below) = s.edit().channels.get_mut(i..) {
        below.rotate_right(1);
    }
    s.edit().follow_channels(&was);
    s.channel = i;
    Ok(i)
}

fn channel_replace(s: &mut Session, p: &Value) -> Result<Value> {
    let i = index(p, "channel", s.channel)?;
    let kind = plugin_kind(p, true)?;
    let mut plugin = Plugin::new(kind);
    if let Some(sample) = text(p, "sample") {
        plugin.sample = sample.to_string();
    }
    let name = text(p, "name").unwrap_or(kind.label()).chars().take(64).collect();
    let id = replace_instrument(s, i, plugin, name)?;
    let warnings = s.load_samples();
    Ok(json!({"channel": i, "id": id, "warnings": warnings}))
}

/// Gives channel `i` the instrument `plugin` (selected), and returns its id. The channel stays
/// itself: its notes, routing and group. What drove a parameter of the instrument that was there
/// goes, as `channel.loadState` does; links to the channel's own controls (volume, pan) stay. A
/// channel whose sample plays audio clips in the playlist is refused: they would lose their audio.
pub(crate) fn replace_instrument(s: &mut Session, i: usize, plugin: Plugin, name: String) -> Result<u32> {
    let ch = s.project.channels.get(i).ok_or_else(|| missing("channel", i))?;
    let id = ch.id;
    if s.project.all_clips().any(|c| c.source == ClipSource::Audio { channel: id }) {
        return Err(Error::BadParam(format!("{} plays audio clips in the playlist: its instrument cannot be replaced", ch.name)));
    }
    // The same built-in instrument has the same parameters; a hosted one is another plugin.
    let same = ch.plugin.kind == plugin.kind && plugin.kind != PluginKind::HostedInstrument;
    let ch = s.edit().channels.get_mut(i).ok_or_else(|| missing("channel", i))?;
    ch.plugin = plugin;
    ch.name = name;
    if !same {
        crate::routing::retarget(s, |target| !matches!(target, Target::ChannelParam { channel, .. } if *channel == id));
    }
    s.channel = i;
    Ok(id)
}

fn channel_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let i = index(p, "channel", s.channel)?;
    let id = s.project.channels.get(i).ok_or_else(|| missing("channel", i))?.id;
    remove_channels(s, &[id]);
    Ok(Value::Null)
}

/// Takes the channels with the ids `gone` out of the project, and with them all that is theirs:
/// their notes, their places in layers, their audio clips, and what drove them (automation clips
/// and controller links).
pub(crate) fn remove_channels(s: &mut Session, gone: &[u32]) {
    let was = channel_ids(s);
    let project = s.edit();
    project.channels.retain(|c| !gone.contains(&c.id));
    project.follow_channels(&was);
    for pat in &mut project.patterns {
        pat.notes.retain(|id, _| !gone.contains(id));
    }
    for ch in &mut project.channels {
        ch.settings.layer.retain(|child| !gone.contains(child));
    }
    for clips in project.clip_lists() {
        clips.retain(|c| !matches!(c.source, ClipSource::Audio { channel } if gone.contains(&channel)));
    }
    let named = |target: &Target| match target {
        Target::ChannelVolume { channel }
        | Target::ChannelPan { channel }
        | Target::ChannelParam { channel, .. }
        | Target::ChannelPitch { channel }
        | Target::ChannelSetting { channel, .. } => Some(*channel),
        _ => None,
    };
    crate::routing::retarget(s, |target| named(target).is_none_or(|id| !gone.contains(&id)));
}

/// The ids of the channels in rack order, for [`loopcraft_project::Project::follow_channels`]
/// after an edit of the rack.
pub(crate) fn channel_ids(s: &Session) -> Vec<u32> {
    s.project.channels.iter().map(|c| c.id).collect()
}

fn channel_clone(s: &mut Session, p: &Value) -> Result<Value> {
    room_in_rack(s, 1)?;
    let i = index(p, "channel", s.channel)?;
    let was = channel_ids(s);
    let project = s.edit();
    let src = project.channels.get(i).ok_or_else(|| missing("channel", i))?.clone();
    let src_id = src.id;
    let new = project.add_channel(src).ok_or_else(rack_full)?;
    let new_id = project.channels.get(new).map_or(0, |c| c.id);
    for pat in &mut project.patterns {
        if let Some(notes) = pat.notes.get(&src_id).cloned() {
            pat.notes.insert(new_id, notes);
        }
    }
    // Next to its source, like the incumbent.
    let ch = project.channels.remove(new);
    project.channels.insert(i + 1, ch);
    project.follow_channels(&was);
    s.channel = i + 1;
    Ok(json!({"channel": i + 1}))
}

fn channel_move(s: &mut Session, p: &Value) -> Result<Value> {
    let from = index(p, "channel", s.channel)?;
    let to = need(p, "to")? as usize;
    let was = channel_ids(s);
    let project = s.edit();
    let channels = &mut project.channels;
    if from >= channels.len() {
        return Err(missing("channel", from));
    }
    let ch = channels.remove(from);
    let to = to.min(channels.len());
    channels.insert(to, ch);
    project.follow_channels(&was);
    s.channel = to;
    Ok(json!({"channel": to}))
}

fn channel_set(s: &mut Session, p: &Value) -> Result<Value> {
    let inserts = s.project.mixer.len();
    let ch = channel_mut(s, p)?;
    set_common(p, &mut ch.name, &mut ch.color, &mut ch.muted)?;
    set_f32(p, "volume", &mut ch.volume, 0.0, 1.0);
    set_f32(p, "pan", &mut ch.pan, -1.0, 1.0);
    set_f32(p, "pitch", &mut ch.pitch, -48.0, 48.0);
    if let Some(solo) = flag(p, "solo") {
        ch.solo = solo;
    }
    if p.get("insert").is_some() {
        let i = index(p, "insert", 0)?;
        if i >= inserts {
            return Err(missing("mixer track", i));
        }
        ch.insert = i;
    }
    Ok(Value::Null)
}

fn channel_param(s: &mut Session, p: &Value) -> Result<Value> {
    set_plugin_param(&mut channel_mut(s, p)?.plugin, p)?;
    Ok(Value::Null)
}

fn channel_sample(s: &mut Session, p: &Value) -> Result<Value> {
    let path = path_of(p)?.to_string();
    let ch = channel_mut(s, p)?;
    if ch.plugin.kind == PluginKind::DrumPads {
        return crate::pads::load(s, p);
    }
    if !ch.plugin.kind.takes_sample() {
        return Err(Error::BadParam(format!("channel '{}' does not play a sample", ch.name)));
    }
    ch.plugin.sample = path;
    Ok(json!({"warnings": s.load_samples()}))
}

fn channel_select(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "channel")? as usize;
    let id = s.project.channels.get(i).ok_or_else(|| missing("channel", i))?.id;
    s.channel = i;
    // Focusing a channel outside the rack's selection lets the selection go.
    if !s.view.rack.selected.contains(&id) {
        s.view.rack.selected.clear();
    }
    Ok(Value::Null)
}

fn channel_step(s: &mut Session, p: &Value) -> Result<Value> {
    let step = need(p, "step")?.clamp(0.0, 4096.0) as u32;
    let want = flag(p, "on");
    let notes = notes_mut(s, p)?;
    // The step is whatever note starts inside its cell, however late or at whatever pitch.
    let was_on = notes.iter().any(|n| n.start / STEP == step);
    let on = want.unwrap_or(!was_on);
    if on && !was_on {
        notes.push(Note { start: step * STEP, key: ROOT_KEY, ..Note::default() });
    } else if !on {
        notes.retain(|n| n.start / STEP != step);
    }
    Ok(json!({"on": on}))
}

fn preview(s: &mut Session, p: &Value, on: bool) -> Result<Value> {
    let ch = index(p, "channel", s.channel)?;
    let key = num(p, "key").unwrap_or(f64::from(ROOT_KEY)).clamp(0.0, 127.0) as u8;
    let vel = num(p, "vel").unwrap_or(0.8) as f32;
    s.with_renderer(|r| if on { r.note_on(ch, key, vel) } else { r.note_off(ch, key) });
    Ok(Value::Null)
}

// ---- patterns ----

fn pattern_add(s: &mut Session, p: &Value) -> Result<Value> {
    let project = s.edit();
    let i = project.patterns.len();
    let name = text(p, "name").map(str::to_string).unwrap_or_else(|| format!("Pattern {}", i + 1));
    project.patterns.push(Pattern { name, ..Pattern::default() });
    s.pattern = i;
    Ok(json!({"pattern": i}))
}

fn pattern_clone(s: &mut Session, p: &Value) -> Result<Value> {
    let mut pat = pattern_mut(s, p)?.clone();
    let project = s.edit();
    let i = project.patterns.len();
    pat.name = format!("Pattern {}", i + 1);
    project.patterns.push(pat);
    s.pattern = i;
    Ok(json!({"pattern": i}))
}

fn pattern_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let i = index(p, "pattern", s.pattern)?;
    let count = s.project.patterns.len();
    if i >= count {
        return Err(missing("pattern", i));
    }
    // Its clips go with it, and a project always has a pattern: deleting the last one empties it.
    crate::patterns::relist(s, &(0..count).filter(|kept| *kept != i).collect::<Vec<_>>());
    Ok(Value::Null)
}

fn pattern_clear(s: &mut Session, p: &Value) -> Result<Value> {
    pattern_mut(s, p)?.notes.clear();
    Ok(Value::Null)
}

fn pattern_set(s: &mut Session, p: &Value) -> Result<Value> {
    let pat = pattern_mut(s, p)?;
    set_common(p, &mut pat.name, &mut pat.color, &mut false)?;
    Ok(Value::Null)
}

fn pattern_select(s: &mut Session, p: &Value) -> Result<Value> {
    let last = s.project.patterns.len().saturating_sub(1);
    let i = match num(p, "delta") {
        Some(d) => (s.pattern as f64 + d).clamp(0.0, last as f64) as usize,
        None => need(p, "pattern")? as usize,
    };
    if i > last {
        return Err(missing("pattern", i));
    }
    s.pattern = i;
    Ok(json!({"pattern": i}))
}

// ---- notes ----

pub(crate) fn apply_note(p: &Value, n: &mut Note) {
    if let Some(v) = tick(p, "start") {
        n.start = v;
    }
    if let Some(v) = tick(p, "len") {
        n.len = v.max(1);
    }
    if let Some(v) = num(p, "key") {
        n.key = v.clamp(0.0, 127.0) as u8;
    }
    set_f32(p, "vel", &mut n.vel, 0.0, 1.0);
    set_f32(p, "pan", &mut n.pan, -1.0, 1.0);
    set_f32(p, "cutoff", &mut n.cutoff, -1.0, 1.0);
    set_f32(p, "resonance", &mut n.resonance, -1.0, 1.0);
}

fn note_add(s: &mut Session, p: &Value) -> Result<Value> {
    need(p, "start")?;
    need(p, "key")?;
    let mut n = Note::default();
    apply_note(p, &mut n);
    let notes = notes_mut(s, p)?;
    notes.push(n);
    Ok(json!({"index": notes.len() - 1}))
}

fn note_at<'a>(s: &'a mut Session, p: &Value) -> Result<(&'a mut Vec<Note>, usize)> {
    let i = need(p, "index")? as usize;
    let notes = notes_mut(s, p)?;
    if i < notes.len() { Ok((notes, i)) } else { Err(missing("note", i)) }
}

fn note_set(s: &mut Session, p: &Value) -> Result<Value> {
    let (notes, i) = note_at(s, p)?;
    if let Some(n) = notes.get_mut(i) {
        apply_note(p, n);
    }
    Ok(Value::Null)
}

fn note_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let (notes, i) = note_at(s, p)?;
    notes.remove(i);
    Ok(Value::Null)
}

fn note_clear(s: &mut Session, p: &Value) -> Result<Value> {
    notes_mut(s, p)?.clear();
    Ok(Value::Null)
}

// ---- playlist ----

/// Whether `track` takes a clip of `source`: a locked track takes only what it already holds.
pub(crate) fn fits_track(project: &Project, track: usize, source: &ClipSource) -> Result<()> {
    let locked = project.tracks.get(track).is_some_and(|t| t.locked);
    if locked && !project.clips.iter().any(|c| c.track == track && c.source == *source) {
        return Err(Error::BadParam(format!(
            "track {track} is locked to its content: unlock it (playlist.track, playlist.unlockTracks) to put something else on it"
        )));
    }
    Ok(())
}

/// The track a clip that names none goes on: the first that is not locked and holds nothing, else
/// the first that is not locked (with every track locked the first, and [`fits_track`] says no).
pub(crate) fn free_track(project: &Project) -> usize {
    let open = || (0..project.tracks.len()).filter(|t| !project.tracks.get(*t).is_some_and(|track| track.locked));
    open().find(|t| !project.clips.iter().any(|c| c.track == *t)).or_else(|| open().next()).unwrap_or(0)
}

fn playlist_add_clip(s: &mut Session, p: &Value) -> Result<Value> {
    let track = index(p, "track", 0)?;
    if track >= s.project.tracks.len() {
        return Err(missing("track", track));
    }
    let start = tick(p, "start").ok_or_else(|| Error::BadParam("'start' (ticks) is required".into()))?;
    // A clip with no length of its own is a bar of the signature where it lands.
    let bar = s.project.bars().at(start).len;
    let (source, natural) = if p.get("automation").is_some() {
        let i = index(p, "automation", 0)?;
        let auto = s.project.automation.get(i).ok_or_else(|| missing("automation clip", i))?;
        (ClipSource::Automation { index: i }, auto.end().max(bar))
    } else if p.get("audio").is_some() {
        let i = index(p, "audio", 0)?;
        let ch = s.project.channels.get(i).filter(|c| c.plugin.kind == PluginKind::Sampler).ok_or_else(|| Error::NotFound(format!("sampler channel {i}")))?;
        let secs = s.sample(&ch.plugin.sample).map_or(0.0, |b| b.frames() as f64 / f64::from(b.sample_rate.max(1)));
        let ticks = (secs / ticks_to_secs(&s.project, 1)).ceil() as u32;
        (ClipSource::Audio { channel: ch.id }, if ticks == 0 { bar } else { ticks })
    } else {
        let i = index(p, "pattern", s.pattern)?;
        if i >= s.project.patterns.len() {
            return Err(missing("pattern", i));
        }
        (ClipSource::Pattern { index: i }, s.project.pattern_len(i))
    };
    fits_track(&s.project, track, &source)?;
    let clips = &mut s.edit().clips;
    clips.push(Clip {
        track,
        start,
        len: tick(p, "len").unwrap_or(natural).clamp(1, MAX_TICK),
        offset: 0,
        source,
        muted: false,
        group: 0,
        audio: Default::default(),
    });
    Ok(json!({"clip": clips.len() - 1}))
}

fn playlist_set_clip(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "clip")? as usize;
    let tracks = s.project.tracks.len();
    let to = p.get("track").map(|_| index(p, "track", 0)).transpose()?;
    if let (Some(t), Some(clip)) = (to, s.project.clips.get(i)) {
        if t >= tracks {
            return Err(missing("track", t));
        }
        if t != clip.track {
            fits_track(&s.project, t, &clip.source)?;
        }
    }
    let clip = s.edit().clips.get_mut(i).ok_or_else(|| missing("clip", i))?;
    if let Some(t) = to {
        clip.track = t;
    }
    if let Some(v) = tick(p, "start") {
        clip.start = v;
    }
    if let Some(v) = tick(p, "len") {
        clip.len = v.max(1);
    }
    if let Some(v) = tick(p, "offset") {
        clip.offset = v;
    }
    if let Some(m) = flag(p, "muted") {
        clip.muted = m;
    }
    Ok(Value::Null)
}

fn playlist_remove_clip(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "clip")? as usize;
    let clips = &mut s.edit().clips;
    if i >= clips.len() {
        return Err(missing("clip", i));
    }
    clips.remove(i);
    Ok(Value::Null)
}

fn playlist_track(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "track")? as usize;
    let Track { name, color, muted, locked, height } = s.edit().tracks.get_mut(i).ok_or_else(|| missing("track", i))?;
    set_common(p, name, color, muted)?;
    if let Some(lock) = flag(p, "locked") {
        *locked = lock;
    }
    if let Some(tall) = track_height(p)? {
        *height = tall;
    }
    Ok(Value::Null)
}

/// The `height` a command is given for a track, in points and held to [`TRACK_HEIGHT`].
fn track_height(p: &Value) -> Result<Option<f32>> {
    let Some(tall) = p.get("height") else { return Ok(None) };
    let points = serde_json::from_value::<loopcraft_project::Height>(tall.clone()).ok().and_then(|h| h.points()).filter(|h| h.is_finite());
    let bad = || Error::BadParam(format!("height {tall} is neither points nor small, normal or large"));
    points.map(|h| Some(h.clamp(TRACK_HEIGHT.0, TRACK_HEIGHT.1))).ok_or_else(bad)
}

fn playlist_track_height(s: &mut Session, p: &Value) -> Result<Value> {
    let tall = track_height(p)?.ok_or_else(|| Error::BadParam("'height' is required".into()))?;
    let tracks = &mut s.edit().tracks;
    if p.get("track").is_some() {
        let i = need(p, "track")? as usize;
        tracks.get_mut(i).ok_or_else(|| missing("track", i))?.height = tall;
    } else {
        tracks.iter_mut().for_each(|track| track.height = tall);
    }
    Ok(json!({"height": tall}))
}

// ---- mixer ----

fn mixer_set(s: &mut Session, p: &Value) -> Result<Value> {
    let ins = insert_mut(s, p)?;
    set_common(p, &mut ins.name, &mut ins.color, &mut ins.muted)?;
    set_f32(p, "volume", &mut ins.volume, 0.0, 2.0);
    set_f32(p, "pan", &mut ins.pan, -1.0, 1.0);
    if let Some(solo) = flag(p, "solo") {
        ins.solo = solo;
    }
    Ok(Value::Null)
}

fn mixer_select(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "insert")? as usize;
    if i >= s.project.mixer.len() {
        return Err(missing("mixer track", i));
    }
    s.insert = i;
    Ok(Value::Null)
}

pub use loopcraft_project::MAX_EFFECTS;

fn mixer_add_effect(s: &mut Session, p: &Value) -> Result<Value> {
    let kind = plugin_kind(p, false)?;
    let effects = &mut insert_mut(s, p)?.effects;
    if effects.len() >= MAX_EFFECTS {
        return Err(Error::BadParam(format!("a mixer track holds at most {MAX_EFFECTS} effects")));
    }
    effects.push(EffectSlot { plugin: Plugin::new(kind), ..EffectSlot::default() });
    Ok(json!({"slot": effects.len() - 1}))
}

fn slot_index(p: &Value, len: usize) -> Result<usize> {
    let i = need(p, "slot")? as usize;
    if i < len { Ok(i) } else { Err(missing("effect slot", i)) }
}

fn mixer_remove_effect(s: &mut Session, p: &Value) -> Result<Value> {
    let effects = &mut insert_mut(s, p)?.effects;
    let gone = slot_index(p, effects.len())?;
    effects.remove(gone);
    // What named the effect goes with it; what named a later one follows that one up.
    crate::routing::reslot(s, index(p, "insert", s.insert)?, |slot| match slot.cmp(&gone) {
        std::cmp::Ordering::Less => Some(slot),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(slot - 1),
    });
    Ok(Value::Null)
}

fn mixer_effect(s: &mut Session, p: &Value) -> Result<Value> {
    let effects = &mut insert_mut(s, p)?.effects;
    let i = slot_index(p, effects.len())?;
    let Some(slot) = effects.get_mut(i) else { return Err(missing("effect slot", i)) };
    let sample = match p.get("sample") {
        None => None,
        Some(_) if !slot.plugin.kind.takes_file() => return Err(Error::BadParam(format!("the {} plays no file", slot.plugin.kind.label()))),
        Some(path) => Some(
            path.as_str()
                .filter(|path| path.len() <= loopcraft_project::MAX_PATH)
                .ok_or_else(|| Error::BadParam("'sample' must be a file path (empty for none)".into()))?,
        ),
    };
    if let Some(e) = flag(p, "enabled") {
        slot.enabled = e;
    }
    set_f32(p, "mix", &mut slot.mix, 0.0, 1.0);
    if let Some(smart) = flag(p, "smart_disable") {
        slot.smart_disable = smart;
    }
    if p.get("param").is_some() {
        set_plugin_param(&mut slot.plugin, p)?;
    }
    let Some(path) = sample else { return Ok(Value::Null) };
    slot.plugin.sample = path.to_string();
    let given = [slot.plugin.clone()];
    Ok(json!({"warnings": s.load_impulses(&given)}))
}

// ---- view ----

pub(crate) fn toggle(s: &mut Session, p: &Value, pick: fn(&mut View) -> &mut bool) -> Result<Value> {
    let open = pick(&mut s.view);
    *open = flag(p, "open").unwrap_or(!*open);
    Ok(json!({"open": *open}))
}

// ---- more file commands ----

fn file_new_from_template(s: &mut Session, p: &Value) -> Result<Value> {
    let project = match text(p, "template").unwrap_or("empty") {
        "basic" => prefs::new_project(),
        "empty" => Project { channels: Vec::new(), ..prefs::new_project() },
        // One of the user's own wins over a starter of the same name.
        other => match (crate::bounce::template(other), templates::find(other)) {
            (Some(own), _) => own,
            (None, Some(starter)) => {
                templates::start(s, starter);
                return Ok(Value::Null);
            }
            (None, None) => return Err(Error::NotFound(format!("template '{other}' (there are: {})", templates::names().join(", ")))),
        },
    };
    s.replace_project(project, None);
    Ok(Value::Null)
}

/// `song.loopproj` → `song_2.loopproj` → `song_3.loopproj`.
fn file_save_new_version(s: &mut Session, _: &Value) -> Result<Value> {
    let path = s.path.clone().ok_or_else(|| Error::BadParam("save the project once before saving a new version".into()))?;
    let (stem, ext) = path.rsplit_once('.').unwrap_or((&path, crate::PROJECT_EXTENSION));
    let (base, version) = match stem.rsplit_once('_') {
        Some((base, n)) if n.parse::<u32>().is_ok() => (base, n.parse::<u32>().unwrap_or(1)),
        _ => (stem, 1),
    };
    file_save(s, &json!({"path": format!("{base}_{}.{ext}", version.saturating_add(1))}))
}

fn file_revert(s: &mut Session, _: &Value) -> Result<Value> {
    let path = s.path.clone().ok_or_else(|| Error::BadParam("the project was never saved".into()))?;
    file_open(s, &json!({"path": path}))
}

// ---- more pattern commands ----

/// Rewrites the pattern clips of every arrangement after patterns moved: `map(old index) -> new index`.
fn remap_clips(project: &mut Project, map: impl Fn(usize) -> usize) {
    for clip in project.clip_lists().flatten() {
        if let ClipSource::Pattern { index } = &mut clip.source {
            *index = map(*index);
        }
    }
}

fn pattern_first_empty(s: &mut Session, p: &Value) -> Result<Value> {
    match s.project.patterns.iter().position(|pat| pat.notes.values().all(Vec::is_empty)) {
        Some(i) => {
            s.pattern = i;
            Ok(json!({"pattern": i}))
        }
        None => pattern_add(s, p),
    }
}

fn pattern_insert(s: &mut Session, p: &Value) -> Result<Value> {
    let i = index(p, "pattern", s.pattern)?;
    let project = s.edit();
    if i > project.patterns.len() {
        return Err(missing("pattern", i));
    }
    project.patterns.insert(i, Pattern { name: format!("Pattern {}", project.patterns.len() + 1), ..Pattern::default() });
    let shift = |old: usize| if old >= i { old + 1 } else { old };
    remap_clips(project, shift);
    crate::midiio::follow_patterns(s, |old| Some(shift(old)));
    s.pattern = i;
    Ok(json!({"pattern": i}))
}

fn pattern_move(s: &mut Session, p: &Value, up: bool) -> Result<Value> {
    let i = index(p, "pattern", s.pattern)?;
    let project = s.edit();
    let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|j| *j < project.patterns.len()) };
    let Some(j) = j.filter(|_| i < project.patterns.len()) else { return Err(Error::BadParam("the pattern is already at that end of the list".into())) };
    project.patterns.swap(i, j);
    let swap = |old: usize| {
        if old == i {
            j
        } else if old == j {
            i
        } else {
            old
        }
    };
    remap_clips(project, swap);
    crate::midiio::follow_patterns(s, |old| Some(swap(old)));
    s.pattern = j;
    Ok(json!({"pattern": j}))
}

fn pattern_transpose(s: &mut Session, p: &Value) -> Result<Value> {
    let semitones = need(p, "semitones")?.clamp(-127.0, 127.0) as i32;
    for n in pattern_mut(s, p)?.notes.values_mut().flatten() {
        n.key = (i32::from(n.key) + semitones).clamp(0, 127) as u8;
    }
    Ok(Value::Null)
}

fn pattern_random_color(s: &mut Session, p: &Value) -> Result<Value> {
    const PALETTE: [Rgb; 10] = [
        [88, 150, 118],
        [84, 132, 178],
        [142, 108, 170],
        [190, 128, 78],
        [176, 92, 104],
        [72, 148, 156],
        [170, 160, 84],
        [120, 120, 190],
        [186, 110, 150],
        [110, 160, 90],
    ];
    // No random source needed: the revision counter differs on every call.
    let pick = (s.revision.wrapping_mul(2_654_435_761) >> 7) as usize % PALETTE.len();
    let pat = pattern_mut(s, p)?;
    pat.color = PALETTE.iter().copied().cycle().skip(pick).find(|c| *c != pat.color).unwrap_or(pat.color);
    Ok(Value::Null)
}

/// One new pattern per channel that has notes; playlist clips of the original are left alone.
fn pattern_split(s: &mut Session, p: &Value) -> Result<Value> {
    let source = pattern_mut(s, p)?.clone();
    let project = s.edit();
    let mut made = Vec::new();
    for (id, notes) in source.notes.iter().filter(|(_, notes)| !notes.is_empty()) {
        let name = project.channels.iter().find(|c| c.id == *id).map_or_else(|| source.name.clone(), |c| format!("{} - {}", source.name, c.name));
        project.patterns.push(Pattern { name, color: source.color, notes: [(*id, notes.clone())].into_iter().collect(), bars: source.bars });
        made.push(project.patterns.len() - 1);
    }
    Ok(json!({"patterns": made}))
}

fn playlist_reset_empty(s: &mut Session, _: &Value) -> Result<Value> {
    let used: Vec<usize> = s.project.clips.iter().map(|c| c.track).collect();
    for (i, track) in s.edit().tracks.iter_mut().enumerate() {
        if !used.contains(&i) {
            *track = Track::default();
        }
    }
    Ok(Value::Null)
}

// ---- editing several notes ----

/// `indexes` as sorted, distinct note indexes below `len`; every note when omitted.
pub(crate) fn note_indexes(p: &Value, len: usize) -> Result<Vec<usize>> {
    let Some(list) = p.get("indexes").filter(|v| !v.is_null()) else { return Ok((0..len).collect()) };
    let mut out = list
        .as_array()
        .ok_or_else(|| Error::BadParam("'indexes' must be a list of note indexes".into()))?
        .iter()
        .map(|v| whole(v).filter(|i| *i < len).ok_or_else(|| Error::NotFound(format!("note {v}"))))
        .collect::<Result<Vec<_>>>()?;
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

fn note_edit(s: &mut Session, p: &Value) -> Result<Value> {
    let (dstart, dkey, dlen) = (delta(p, "dstart"), delta(p, "dkey"), delta(p, "dlen"));
    let grid = num(p, "quantize").map(|g| g.clamp(1.0, 96.0 * 64.0) as i64);
    // A resize by a grid keeps every note at least a grid cell long.
    let shortest = num(p, "shortest").map_or(1, |t| t.clamp(1.0, f64::from(MAX_TICK)) as i64);
    let notes = notes_mut(s, p)?;
    for i in note_indexes(p, notes.len())? {
        let Some(n) = notes.get_mut(i) else { continue };
        let mut start = (i64::from(n.start) + dstart).clamp(0, i64::from(MAX_TICK));
        if let Some(grid) = grid {
            start = (start + grid / 2) / grid * grid;
        }
        n.start = start as u32;
        n.key = (i64::from(n.key) + dkey).clamp(0, 127) as u8;
        n.len = (i64::from(n.len) + dlen).clamp(shortest, i64::from(MAX_TICK)) as u32;
        set_f32(p, "vel", &mut n.vel, 0.0, 1.0);
    }
    Ok(Value::Null)
}

fn note_remove_many(s: &mut Session, p: &Value) -> Result<Value> {
    let notes = notes_mut(s, p)?;
    let doomed = note_indexes(p, notes.len())?;
    let mut i = 0;
    notes.retain(|_| {
        i += 1;
        doomed.binary_search(&(i - 1)).is_err()
    });
    Ok(json!({"removed": doomed.len()}))
}

fn note_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let notes = notes_mut(s, p)?;
    let picked: Vec<Note> = note_indexes(p, notes.len())?.into_iter().filter_map(|i| notes.get(i).cloned()).collect();
    let (first, last) = picked.iter().fold((u32::MAX, 0), |(a, b), n| (a.min(n.start), b.max(n.start.saturating_add(n.len))));
    // By default the copy follows the original, on the step grid.
    let offset = tick(p, "offset").unwrap_or_else(|| last.saturating_sub(first).div_ceil(STEP).max(1) * STEP);
    let from = notes.len();
    notes.extend(picked.into_iter().map(|n| Note { start: n.start.saturating_add(offset).min(MAX_TICK), ..n }));
    Ok(json!({"indexes": (from..notes.len()).collect::<Vec<_>>()}))
}

fn copy_notes(s: &mut Session, p: &Value, cut: bool) -> Result<Value> {
    let notes = notes_mut(s, p)?;
    let picked: Vec<Note> = note_indexes(p, notes.len())?.into_iter().filter_map(|i| notes.get(i).cloned()).collect();
    let count = picked.len();
    if cut {
        note_remove_many(s, p)?;
    }
    s.clipboard = picked;
    Ok(json!({"copied": count}))
}

fn paste_notes(s: &mut Session, p: &Value) -> Result<Value> {
    let clip = s.clipboard.clone();
    let first = clip.iter().map(|n| n.start).min().unwrap_or(0);
    let at = tick(p, "start").unwrap_or(first);
    let notes = notes_mut(s, p)?;
    let from = notes.len();
    notes.extend(clip.into_iter().map(|n| Note { start: (n.start - first).saturating_add(at).min(MAX_TICK), ..n }));
    Ok(json!({"indexes": (from..notes.len()).collect::<Vec<_>>()}))
}

/// Pastes the notes pattern `from` holds for the channel into the pattern given (the selected
/// one), its start at `start`: what a pattern dropped on the piano roll does.
fn paste_pattern(s: &mut Session, p: &Value) -> Result<Value> {
    let from = p.get("from").and_then(whole).ok_or_else(|| Error::BadParam("'from' (a pattern index) is required".into()))?;
    let ch = index(p, "channel", s.channel)?;
    let id = s.project.channels.get(ch).ok_or_else(|| missing("channel", ch))?.id;
    let source = s.project.patterns.get(from).ok_or_else(|| missing("pattern", from))?;
    let picked = source.notes.get(&id).cloned().unwrap_or_default();
    if picked.is_empty() {
        return Err(Error::NotFound(format!("notes for channel {ch} in pattern {from}")));
    }
    let at = tick(p, "start").unwrap_or(0);
    let notes = notes_mut(s, p)?;
    let first = notes.len();
    notes.extend(picked.into_iter().map(|n| Note { start: n.start.saturating_add(at).min(MAX_TICK), ..n }));
    Ok(json!({"indexes": (first..notes.len()).collect::<Vec<_>>()}))
}

// ---- automation ----

pub(crate) fn points_of(p: &Value) -> Result<Vec<AutoPoint>> {
    let bad = || Error::BadParam("'points' must be a list of [tick, value] pairs".into());
    let mut points = p
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(bad)?
        .iter()
        .map(|pair| match (pair.get(0).and_then(Value::as_f64), pair.get(1).and_then(Value::as_f64)) {
            (Some(tick), Some(value)) => Ok(AutoPoint::at(tick.clamp(0.0, f64::from(MAX_TICK)) as u32, (value as f32).clamp(0.0, 1.0))),
            _ => Err(bad()),
        })
        .collect::<Result<Vec<_>>>()?;
    points.sort_by_key(|pt| pt.tick);
    Ok(points)
}

fn automation_mut<'a>(s: &'a mut Session, p: &Value) -> Result<&'a mut AutomationClip> {
    let i = need(p, "automation")? as usize;
    s.edit().automation.get_mut(i).ok_or_else(|| missing("automation clip", i))
}

/// What `target` is called, and where it stands on its curve scale (0–1) for the targets a new
/// clip starts at the standing of (the levels and pans of channels and mixer tracks and the effect
/// settings start at 0.8 instead, as they always did); an error when the project has no such thing.
pub(crate) fn describe_target(project: &Project, target: &Target) -> Result<(String, Option<f32>)> {
    let channel = |id: u32| project.channels.iter().find(|c| c.id == id).ok_or_else(|| Error::NotFound(format!("channel id {id}")));
    let param_of = |kind: PluginKind, param: usize| kind.params().get(param).ok_or_else(|| missing("parameter", param));
    let insert_name = |i: usize| {
        project
            .mixer
            .get(i)
            .map(|m| if m.name.is_empty() { if i == 0 { "Master".to_string() } else { format!("Insert {i}") } } else { m.name.clone() })
            .ok_or_else(|| missing("mixer track", i))
    };
    let slot = |i: usize, sl: usize| project.mixer.get(i).and_then(|m| m.effects.get(sl)).ok_or_else(|| missing("effect slot", sl));
    let standing = project.automation_level(target);
    Ok(match target {
        Target::ChannelVolume { channel: id } => (format!("{} volume", channel(*id)?.name), standing),
        Target::ChannelPan { channel: id } => (format!("{} pan", channel(*id)?.name), standing),
        Target::InsertVolume { insert } => (format!("{} volume", insert_name(*insert)?), standing),
        Target::InsertPan { insert } => (format!("{} pan", insert_name(*insert)?), standing),
        Target::EffectMix { insert, slot: sl } => (format!("{} mix", slot(*insert, *sl)?.plugin.kind.label()), standing),
        Target::EffectParam { insert, slot: sl, param } => {
            let kind = slot(*insert, *sl)?.plugin.kind;
            (format!("{} {}", kind.label(), param_of(kind, *param)?.name), standing)
        }
        Target::ChannelParam { channel: id, param } => {
            let ch = channel(*id)?;
            (format!("{} {}", ch.name, param_of(ch.plugin.kind, *param)?.name), standing)
        }
        Target::Tempo => ("Tempo".to_string(), standing),
        Target::SendLevel { insert, to } => {
            let from = insert_name(*insert)?;
            let send =
                project.mixer.get(*insert).and_then(|m| m.sends.iter().find(|send| send.to == *to)).ok_or_else(|| missing("send to mixer track", *to))?;
            (format!("{from} {} to {}", if send.sidechain { "sidechain" } else { "send" }, insert_name(*to)?), standing)
        }
        Target::EffectEnabled { insert, slot: sl } => (format!("{} on/off", slot(*insert, *sl)?.plugin.kind.label()), standing),
        Target::ChannelPitch { channel: id } => (format!("{} pitch", channel(*id)?.name), standing),
        Target::ChannelSetting { channel: id, setting } => {
            let field = ChannelSettings::FIELDS.get(*setting).ok_or_else(|| missing("channel setting", *setting))?;
            if field.whole {
                return Err(Error::BadParam(format!("'{}' is a count or a choice: only the settings that are an amount can be driven", field.desc.id)));
            }
            (format!("{} {}", channel(*id)?.name, field.desc.name), standing)
        }
    })
}

/// The target a command names in `target`. A channel setting may go by its id (`porta`).
pub(crate) fn parse_target(p: &Value) -> Result<Target> {
    let mut target = p.get("target").cloned().unwrap_or(Value::Null);
    if let Some(id) = target.get("setting").and_then(Value::as_str)
        && let Some(index) = ChannelSettings::FIELDS.iter().position(|f| f.desc.id == id)
    {
        target["setting"] = json!(index);
    }
    // (A file from before sends were named by where they go is read by `Project::sanitise`; a command is told.)
    if target.get("send").is_some() && target.get("to").is_none() {
        return Err(Error::BadParam("'target': a send is named by the mixer track it goes to ('to'), not by its place ('send')".into()));
    }
    serde_json::from_value(target).map_err(|e| Error::BadParam(format!("'target': {e}")))
}

pub(crate) fn automation_add(s: &mut Session, p: &Value) -> Result<Value> {
    let target = parse_target(p)?;
    let project = &s.project;
    // The clip's name, and the level a new one lies at: where the control stands now, so that
    // making the clip changes nothing yet.
    let (described, level) = describe_target(project, &target)?;
    let level = level.unwrap_or(0.8);
    // The song in whole bars, four at least.
    let bars = project.bars();
    let bars = bars.ceil(project.song_len()).max(bars.bar_tick(4)).min(MAX_TICK);
    let points = if p.get("points").is_some() { points_of(p)? } else { [0, bars].map(|tick| AutoPoint::at(tick, level.clamp(0.0, 1.0))).to_vec() };
    let name = text(p, "name").map_or(described, |n| n.chars().take(64).collect());
    let project = s.edit();
    project.automation.push(AutomationClip { name, target, points, ..AutomationClip::default() });
    let i = project.automation.len() - 1;
    let mut out = json!({"automation": i});
    if flag(p, "place") == Some(true) {
        let track = free_track(project);
        out["clip"] = playlist_add_clip(s, &json!({"automation": i, "track": track, "start": 0}))?["clip"].clone();
    }
    Ok(out)
}

fn automation_points(s: &mut Session, p: &Value) -> Result<Value> {
    let points = points_of(p)?;
    automation_mut(s, p)?.points = points;
    Ok(Value::Null)
}

pub(crate) fn automation_point(s: &mut Session, p: &Value) -> Result<Value> {
    let (tick, value) = (need(p, "tick")?.clamp(0.0, f64::from(MAX_TICK)) as u32, (need(p, "value")? as f32).clamp(0.0, 1.0));
    let points = &mut automation_mut(s, p)?.points;
    let i = match p.get("index").filter(|v| !v.is_null()) {
        Some(v) => {
            let i = whole(v).filter(|i| *i < points.len()).ok_or_else(|| Error::NotFound(format!("point {v}")))?;
            // A moved point stays between its neighbours, so indexes stay put during a drag.
            let lo = i.checked_sub(1).and_then(|j| points.get(j)).map_or(0, |n| n.tick);
            let hi = points.get(i + 1).map_or(MAX_TICK, |n| n.tick);
            // It keeps the shape of the stretch after it.
            if let Some(pt) = points.get_mut(i) {
                (pt.tick, pt.value) = (tick.clamp(lo, hi), value);
            }
            i
        }
        None => {
            let at = points.iter().position(|n| n.tick > tick).unwrap_or(points.len());
            points.insert(at, AutoPoint::at(tick, value));
            at
        }
    };
    Ok(json!({"index": i}))
}

fn automation_remove_point(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "index")? as usize;
    let points = &mut automation_mut(s, p)?.points;
    if i >= points.len() {
        return Err(missing("point", i));
    }
    points.remove(i);
    Ok(Value::Null)
}

fn automation_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "automation")? as usize;
    let project = s.edit();
    if i >= project.automation.len() {
        return Err(missing("automation clip", i));
    }
    project.automation.remove(i);
    for clips in project.clip_lists() {
        clips.retain(|c| c.source != ClipSource::Automation { index: i });
    }
    for clip in project.clip_lists().flatten() {
        if let ClipSource::Automation { index } = &mut clip.source
            && *index > i
        {
            *index -= 1;
        }
    }
    Ok(Value::Null)
}

/// Stars an automation clip for the browser's Favourites, or takes its star off. The star is the
/// clip's own, so it moves with it when an earlier clip is deleted.
fn automation_favorite(s: &mut Session, p: &Value) -> Result<Value> {
    let i = p.get("automation").and_then(whole).ok_or_else(|| Error::BadParam("'automation' (a non-negative integer) is required".into()))?;
    let starred = s.project.automation.get(i).ok_or_else(|| missing("automation clip", i))?.favorite;
    let on = match p.get("on") {
        None => !starred,
        Some(on) => on.as_bool().ok_or_else(|| Error::BadParam("'on' must be true or false".into()))?,
    };
    if let Some(clip) = s.edit().automation.get_mut(i) {
        clip.favorite = on;
    }
    Ok(json!({"automation": i, "on": on}))
}
