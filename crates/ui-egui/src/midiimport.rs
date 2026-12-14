//! The MIDI import dialog: what File ▸ Import ▸ MIDI file…, a MIDI file opened from the browser
//! and one dropped on the window open instead of importing blindly. It edits the options in
//! `Session::view.midi_import` (so `inspect` shows them, and `view.midiImport` sets them), and
//! Import runs `file.importMidi` with them.

use egui::{Rect, Sense, Ui, pos2, vec2};
use loopcraft_engine::midiio::{Dialog, Mode, Patterns, Split};
use serde_json::json;

use crate::LoopcraftApp;
use crate::export::Rows;
use crate::theme as t;
use crate::widgets;

const SIZE: egui::Vec2 = vec2(500.0, 284.0);
const PAD: f32 = 12.0;

/// Opens the dialog on the MIDI file at `path`: set to make a project of it when the open one is
/// untouched, to add it otherwise. A file that cannot be read says why in the hint bar.
pub fn open(app: &mut LoopcraftApp, path: &str) {
    let project = &app.session.project;
    let untouched = project.clips.is_empty() && project.patterns.iter().all(|pattern| pattern.notes.is_empty());
    app.exec("view.midiImport", json!({"path": path, "mode": if untouched { Mode::NewProject } else { Mode::AppendChannels }}));
}

fn window_id() -> egui::Id {
    egui::Id::new("midiImport")
}

pub fn show(app: &mut LoopcraftApp, ctx: &egui::Context, workspace: Rect, frame: egui::Frame) {
    let Some(mut dialog) = app.session.view.midi_import.take() else { return };
    let split = dialog.options.split;
    let mut done = false;
    let at = workspace.center() - SIZE / 2.0;
    let open = widgets::window(app, ctx, window_id(), "Import MIDI file", at, workspace, frame, |app, ui| done = body(app, ui, &mut dialog));
    if !open || done {
        return;
    }
    let resplit = (dialog.options.split != split).then(|| json!({"split": dialog.options.split}));
    app.session.view.midi_import = Some(dialog);
    // The split decides what the parts of the file are: it is read again for their names.
    if let Some(split) = resplit {
        app.exec("view.midiImport", split);
    }
}

/// Runs the import. Returns whether the dialog is done with: an import that is refused (its
/// reason is in the hint bar) keeps it open.
fn import(app: &mut LoopcraftApp, dialog: &Dialog) -> bool {
    let mut params = json!(dialog.options);
    params["path"] = json!(dialog.path);
    app.status.clear();
    // (A new project asks about unsaved work first, as File ▸ Open does.)
    app.invoke_with("file.importMidi", params);
    app.status.is_empty()
}

/// What the hint bar says after an import (`file.importMidi`'s answer `out`) when something of
/// the file was left out or warned about: each count of what was dropped, then the warnings.
/// None for an import that brought in everything.
pub(crate) fn report(out: &serde_json::Value) -> Option<String> {
    let dropped: Vec<String> =
        out["dropped"].as_object().into_iter().flatten().map(|(what, count)| format!("{} {what}", count.as_u64().unwrap_or(0))).collect();
    let warnings: Vec<&str> = out["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).collect();
    let mut said = Vec::new();
    if !dropped.is_empty() {
        said.push(format!("left out {}", dropped.join(", ")));
    }
    said.extend(warnings.iter().map(|w| w.to_string()));
    (!said.is_empty()).then(|| format!("MIDI import: {}", said.join("; ")))
}

/// Paints the dialog and applies what is clicked to its options. Returns whether the dialog is
/// done with (imported or cancelled).
fn body(app: &mut LoopcraftApp, ui: &mut Ui, dialog: &mut Dialog) -> bool {
    let (rect, _) = ui.allocate_exact_size(SIZE, Sense::hover());
    let p = ui.painter().clone();
    p.rect_filled(rect, egui::CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 }, t::RACK());
    let inner = rect.shrink(PAD);
    let line = Rect::from_min_max(inner.min + vec2(2.0, 0.0), pos2(inner.right(), inner.top() + 20.0));
    widgets::label(&p, line, &dialog.summary, 12.0, t::TEXT_DIM());
    let panel = Rect::from_min_max(pos2(inner.left(), line.bottom() + 4.0), inner.max - vec2(0.0, 36.0));
    widgets::sunken(&p, panel, 4.0, t::INSET());
    let mut rows = Rows { area: panel.shrink(10.0), y: panel.top() + 10.0, prefix: "midiImport" };

    // What does not apply to the choices made stays in place, faded and out of reach.
    let mut off = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    off.disable();
    let ui = &*ui;
    let when = |applies: bool| if applies { ui } else { &off };
    let (o, parts) = (&mut dialog.options, &dialog.parts);

    let modes = [(Mode::NewProject, "new", "New project"), (Mode::AppendChannels, "append", "Add to project"), (Mode::IntoPattern, "pattern", "Into pattern")];
    let hint = "A project of its own, channels and clips added to this one, or notes for the selected channel in the selected pattern";
    rows.pick(app, ui, "mode", "Import as", &mut o.mode, &modes, hint);
    let arranged = o.mode != Mode::IntoPattern;

    let splits = [
        (None, "auto", "Auto"),
        (Some(Split::ByTrack), "track", "By track"),
        (Some(Split::ByChannel), "channel", "By channel"),
        (Some(Split::Single), "single", "Merged"),
    ];
    let hint = "What becomes a channel: each track of the file, each MIDI channel, or all of it. Auto goes by track, and by channel for a file of one track";
    rows.pick(app, ui, "split", "Channels", &mut o.split, &splits, hint);

    // (A count of bars that is none of these, set by a command, lights none of them.)
    let mut cut = (o.patterns, if o.patterns == Patterns::PerBars { o.bars } else { 0 });
    let cuts = [
        ((Patterns::One, 0), "one", "One"),
        ((Patterns::PerBars, 4), "4", "4 bars"),
        ((Patterns::PerBars, 8), "8", "8 bars"),
        ((Patterns::PerBars, 16), "16", "16 bars"),
        ((Patterns::ByMarkers, 0), "markers", "Markers"),
    ];
    let hint = "One pattern for the whole file, one every so many bars (stretches that repeat share a pattern), or one from each marker to the next";
    rows.pick(app, when(arranged), "patterns", "Patterns", &mut cut, &cuts, hint);
    (o.patterns, o.bars) = (cut.0, if cut.1 == 0 { o.bars } else { cut.1 });

    let mut tempo = arranged && o.tempo.unwrap_or(true);
    rows.toggle(app, when(arranged), "tempo", "Tempo", &mut tempo, "Take the file's tempo, and its tempo changes as a tempo automation clip");
    if arranged {
        o.tempo = Some(tempo);
    }

    let grids = [(0, "off", "Off"), (6, "64", "1/64"), (12, "32", "1/32"), (24, "16", "1/16"), (48, "8", "1/8")];
    rows.pick(app, ui, "quantize", "Quantize", &mut o.quantize, &grids, "Moves the start of every note to the nearest line of this grid");

    // Into a pattern: the whole file, or one part of it. One button that goes round them.
    let choosing = !arranged && parts.len() > 1;
    let at = rows.next(when(choosing), "Take");
    let caption = match o.part.filter(|_| choosing).and_then(|part| Some((part, parts.get(part)?))) {
        Some((part, name)) => format!("{name} ({} of {})", part + 1, parts.len()),
        None if parts.len() == 1 => parts.first().cloned().unwrap_or_default(),
        None => format!("All {} parts", parts.len()),
    };
    if widgets::text_button(
        app,
        when(choosing),
        "midiImport.part",
        at,
        &caption,
        false,
        "Click for the next: every part of the file merged, or one track or channel of it",
    ) {
        o.part = match o.part {
            None => Some(0),
            Some(part) => Some(part + 1).filter(|next| *next < parts.len()),
        };
    }

    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 24.0), inner.max);
    let (cancel, go) = Rect::from_min_max(pos2(foot.right() - 196.0, foot.top()), foot.max).split_left_right_at_fraction(0.5);
    let cancelled = widgets::text_button(app, ui, "midiImport.cancel", cancel.shrink2(vec2(2.0, 0.0)), "Cancel", false, "Close without importing");
    let clicked = widgets::text_button(app, ui, "midiImport.go", go.shrink2(vec2(2.0, 0.0)), "Import", true, "Import the file as set above");
    // Enter is the Import button.
    let go = clicked || app.entered(ui.ctx(), window_id());
    cancelled || (go && import(app, dialog))
}

#[cfg(test)]
mod tests {
    use loopcraft_engine::Session;

    use super::*;
    use crate::rig::{Rig, sandbox};

    /// A kick and a lead over two bars, with a marker at the second bar: a song written to a file.
    fn file(dir: &std::path::Path) -> String {
        let path = dir.join("tune.mid").to_str().unwrap().to_string();
        let mut s = Session::default();
        let mut run = |id: &str, params: serde_json::Value| s.execute(id, &params).unwrap();
        run("channel.add", json!({"kind": "triple-osc", "name": "Lead"}));
        for (channel, start, key) in [(0, 0, 60), (0, 96, 60), (4, 0, 60), (4, 384, 64)] {
            run("note.add", json!({"channel": channel, "start": start, "key": key, "len": 96}));
        }
        run("playlist.addClip", json!({"start": 0, "len": 768}));
        run("marker.add", json!({"tick": 384, "name": "Verse"}));
        run("file.exportMidi", json!({"path": path}));
        path
    }

    #[test]
    fn a_file_dropped_on_a_pattern_stays_with_that_pattern_while_its_parts_are_chosen() {
        let dir = sandbox("midipin");
        std::fs::create_dir_all(&dir).unwrap();
        let path = file(&dir);
        // Two patterns of the same name, told apart by a mark: a note on the third channel, C5 in
        // the first and C6 in the second.
        let mut session = Session::default();
        session.execute("pattern.set", &json!({"pattern": 0, "name": "Twin"})).unwrap();
        session.execute("note.add", &json!({"pattern": 0, "channel": 2, "start": 0, "key": 60})).unwrap();
        session.execute("pattern.add", &json!({})).unwrap();
        session.execute("pattern.set", &json!({"name": "Twin"})).unwrap();
        session.execute("note.add", &json!({"pattern": 1, "channel": 2, "start": 0, "key": 72})).unwrap();
        session.execute("pattern.select", &json!({"pattern": 0})).unwrap();
        let (target, marker) = (session.project.channels[1].id, session.project.channels[2].id);
        let mut rig = Rig::with(session, 0.05);
        // Dropped on the piano roll showing the first Twin for the second channel: a file of two
        // tracks asks which, naming that pattern and that channel as where they go.
        let drop = |rig: &mut Rig| {
            let app = rig.app();
            let channel = app.session.project.channels.iter().position(|c| c.id == target).unwrap();
            let (command, params) = crate::DragPayload::File(path.clone(), "midi".into()).on_piano(&app.session.project, channel, 0, 96).unwrap();
            rig.run(command, params);
            rig.frames(2);
            assert!(rig.has("midiImport.go"), "the dialog is open");
        };
        let open = |rig: &Rig| rig.app().session.view.midi_import.as_ref().map(|dialog| (dialog.options.pattern, dialog.options.channel_id));
        // The notes of the target channel in the pattern marked `mark`, and in all the others.
        let notes = |rig: &Rig, mark: u8| {
            let project = &rig.app().session.project;
            let marked = |pattern: &loopcraft_project::Pattern| pattern.notes.get(&marker).is_some_and(|n| n.iter().any(|n| n.key == mark));
            let count = |pattern: &loopcraft_project::Pattern| pattern.notes.get(&target).map_or(0, Vec::len);
            let (inside, outside): (Vec<_>, Vec<_>) = project.patterns.iter().partition(|pattern| marked(pattern));
            (inside.into_iter().map(count).sum::<usize>(), outside.into_iter().map(count).sum::<usize>())
        };
        drop(&mut rig);
        assert_eq!(open(&rig), Some((Some(0), Some(target))));

        // The pattern moves down and the channel to the end of the rack while the dialog is open:
        // Import still puts the four notes in the first Twin, for that channel.
        rig.run("pattern.moveDown", json!({"pattern": 0}));
        rig.run("channel.move", json!({"channel": 1, "to": 3}));
        assert_eq!(open(&rig), Some((Some(1), Some(target))));
        rig.click("midiImport.go");
        assert_eq!(notes(&rig, 60), (4, 0), "{}", rig.app().status);
        let before = rig.app().session.project.clone();

        // An undo may put another pattern of the same name where the dialog's was: it closes, with nothing imported.
        drop(&mut rig);
        rig.run("pattern.moveDown", json!({"pattern": 0}));
        assert_eq!(open(&rig).map(|(pattern, _)| pattern), Some(Some(1)));
        rig.run("edit.undo", json!({}));
        assert_eq!(open(&rig), None);
        assert!(*rig.app().session.project == *before);
        // It follows its pattern over one inserted before it, and closes when it is deleted.
        drop(&mut rig);
        rig.run("pattern.insert", json!({"pattern": 0}));
        assert_eq!(open(&rig).map(|(pattern, _)| pattern), Some(Some(1)));
        rig.run("pattern.remove", json!({"pattern": 1}));
        rig.frames(2);
        assert!(open(&rig).is_none() && !rig.has("midiImport.go"));
        // The channel deleted closes it too.
        rig.run("pattern.remove", json!({"pattern": 0}));
        drop(&mut rig);
        let at = rig.app().session.project.channels.iter().position(|c| c.id == target).unwrap();
        rig.run("channel.remove", json!({"channel": at}));
        assert_eq!(open(&rig), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_menu_item_opens_the_dialog_and_import_does_what_it_is_set_to() {
        let dir = sandbox("midiimport");
        std::fs::create_dir_all(&dir).unwrap();
        let path = file(&dir);
        let picked = path.clone();
        let mut rig = Rig::hosted(Session::default(), 0.05, move |app| app.with_file_picker(Box::new(move |_| Some(picked.clone()))));
        // Nothing is imported until Import: the item asks for the file and opens the dialog on it.
        rig.h.state_mut().invoke("file.importMidi");
        rig.frames(3);
        let shown = rig.app().session.view.midi_import.clone().unwrap();
        assert_eq!(
            (shown.path.as_str(), shown.options.mode, &shown.parts[..]),
            (path.as_str(), Mode::NewProject, &["Kick".to_string(), "Lead".to_string()][..])
        );
        assert!(shown.summary.contains("2 tracks") && rig.app().session.project.channels.len() == 4 && rig.has("midiImport.go"));

        // The options are buttons; what does not apply to them is out of reach.
        for (id, set) in [
            ("midiImport.patterns.markers", "byMarkers"),
            ("midiImport.quantize.16", "24"),
            ("midiImport.tempo", "false"),
            ("midiImport.mode.append", "appendChannels"),
        ] {
            rig.click(id);
            assert!(serde_json::to_string(&rig.app().session.view.midi_import.as_ref().unwrap().options).unwrap().contains(set), "{id}");
        }
        // Merged, the file is one part: the dialog reads it again for that.
        rig.click("midiImport.split.single");
        assert_eq!(rig.app().session.view.midi_import.as_ref().unwrap().parts, ["tune"]);
        rig.click("midiImport.split.track");
        rig.click("midiImport.mode.pattern");
        rig.click("midiImport.patterns.one");
        assert_eq!(rig.app().session.view.midi_import.as_ref().unwrap().options.patterns, Patterns::ByMarkers, "patterns do not apply to notes for a pattern");
        rig.click("midiImport.part");
        rig.click("midiImport.part");
        assert_eq!(rig.app().session.view.midi_import.as_ref().unwrap().options.part, Some(1));

        // Import: the second part's notes land in the selected channel, and the dialog is gone.
        rig.click("midiImport.go");
        let session = &rig.app().session;
        let notes = &session.project.patterns[0].notes[&session.project.channels[session.channel].id];
        assert_eq!((notes.iter().map(|n| (n.start, n.key)).collect::<Vec<_>>(), session.view.midi_import.is_none()), (vec![(0, 60), (384, 64)], true));
        // The part's volume and pan have no place in a pattern: the hint bar says they were left out.
        rig.frames(1);
        assert_eq!(rig.app().notice, "MIDI import: left out 2 controller changes a pattern has no place for");

        // Added to the project by markers: two channels, a pattern and a clip from each marker on.
        rig.h.state_mut().open_file(&path, "midi");
        rig.frames(3);
        assert_eq!(rig.app().session.view.midi_import.as_ref().unwrap().options.mode, Mode::AppendChannels, "the project has notes now");
        rig.click("midiImport.patterns.markers");
        rig.key("Enter");
        let session = &rig.app().session;
        assert_eq!(
            (session.project.channels.len(), session.project.patterns.len(), session.project.clips.len(), session.view.midi_import.is_none()),
            (6, 3, 2, true)
        );
        assert_eq!(session.project.markers.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Verse"]);

        // As a new project it replaces unsaved work only after asking; Cancel closes without a trace.
        rig.h.state_mut().open_file(&path, "midi");
        rig.frames(3);
        rig.click("midiImport.mode.new");
        rig.click("midiImport.go");
        assert!(rig.app().confirm.is_some() && rig.app().session.project.channels.len() == 6);
        rig.click("confirm.dontsave");
        let session = &rig.app().session;
        assert_eq!((session.project.channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), session.song_mode), (vec!["Kick", "Lead"], true));
        // (Everything of the file came in: there is nothing to say.)
        assert!(rig.app().notice.is_empty(), "{}", rig.app().notice);
        rig.h.state_mut().open_file(&path, "midi");
        rig.frames(3);
        rig.click("midiImport.cancel");
        assert!(rig.app().session.view.midi_import.is_none() && !rig.has("midiImport.go") && rig.app().session.project.channels.len() == 2);

        // A file that is no MIDI file opens nothing and says why.
        std::fs::write(dir.join("not.mid"), b"nothing of the kind").unwrap();
        rig.h.state_mut().open_file(dir.join("not.mid").to_str().unwrap(), "midi");
        assert!(rig.app().session.view.midi_import.is_none() && rig.app().status.contains("not a Standard MIDI File"), "{}", rig.app().status);

        // In the browser, a click on the file says in the hint bar what it holds.
        let folder = dir.to_string_lossy().into_owned();
        rig.run("browser.addFolder", json!({"path": folder}));
        rig.h.state_mut().browser_tab = 3;
        rig.frames(3);
        let row =
            |rig: &Rig, tail: &str| rig.app().last_widgets.iter().find(|(id, _)| id.ends_with(tail)).unwrap_or_else(|| panic!("no row '…{tail}'")).0.clone();
        rig.click(&row(&rig, &format!("browser.dir.{folder}")));
        rig.click(&row(&rig, "tune.mid"));
        assert_eq!(rig.app().hint_shown, "tune.mid · 2 tracks · 4 notes · 0:02 · 130 BPM · 4/4");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_report_says_what_was_left_out_and_the_warnings() {
        assert_eq!(report(&json!({"notes": 4, "dropped": {}, "warnings": []})), None);
        assert_eq!(
            report(&json!({"dropped": {"modulation (CC 1)": 2, "pitch bend": 1}, "warnings": ["the file is in 3/4: the project stays in 4/4"]})).as_deref(),
            Some("MIDI import: left out 2 modulation (CC 1), 1 pitch bend; the file is in 3/4: the project stays in 4/4")
        );
    }

    #[test]
    fn a_midi_file_dragged_out_of_the_browser_lands_where_it_is_let_go() {
        let dir = sandbox("mididrop");
        std::fs::create_dir_all(&dir).unwrap();
        let path = file(&dir);
        let mut app = LoopcraftApp::new(Session::default());
        app.exec("transport.tempo", json!({"bpm": 99}));
        let dragged = crate::DragPayload::File(path.clone(), "midi".into());
        let drop = |app: &mut LoopcraftApp, offer: Option<(&'static str, serde_json::Value)>| offer.and_then(|(command, params)| app.exec(command, params));

        // On the rack: a channel for each track, after the ones that are there; the project keeps its tempo.
        drop(&mut app, dragged.on_rack(None, 1)).unwrap();
        let project = app.session.project.clone();
        assert_eq!((project.channels.iter().skip(4).map(|c| c.name.as_str()).collect::<Vec<_>>(), project.tempo), (vec!["Kick", "Lead"], 99.0));
        assert_eq!(project.clips.iter().map(|c| (c.track, c.start)).collect::<Vec<_>>(), [(0, 0)]);
        // On the playlist: the same, with the clip on the track and the tick under the pointer.
        drop(&mut app, dragged.on_playlist(7, 768)).unwrap();
        let project = app.session.project.clone();
        assert_eq!((project.channels.len(), project.clips.iter().map(|c| (c.track, c.start)).collect::<Vec<_>>()), (8, vec![(0, 0), (7, 768)]));
        assert_eq!(project.markers.iter().map(|m| m.tick).collect::<Vec<_>>(), [384, 1152]);

        // On the piano roll: a file of several tracks asks which, set to this channel's pattern and the tick dropped on…
        let on_piano = |app: &LoopcraftApp, payload: &crate::DragPayload, tick| payload.on_piano(&app.session.project, 2, app.session.pattern, tick);
        let offer = on_piano(&app, &dragged, 192);
        drop(&mut app, offer).unwrap();
        let shown = app.session.view.midi_import.take().unwrap();
        assert_eq!((shown.options.mode, shown.options.channel, shown.parts.len(), app.session.project.channels.len()), (Mode::IntoPattern, Some(2), 2, 8));
        assert_eq!((shown.options.tick, shown.options.pattern), (192, Some(app.session.pattern)));
        // …and one of a single track goes straight in, from there.
        let alone = dir.join("alone.mid").to_str().unwrap().to_string();
        let mut one = Session::default();
        for start in [0, 96] {
            one.execute("note.add", &json!({"channel": 0, "start": start, "key": 60})).unwrap();
        }
        one.execute("file.exportMidi", &json!({"path": alone, "what": "pattern"})).unwrap();
        let offer = on_piano(&app, &crate::DragPayload::File(alone, "midi".into()), 384);
        drop(&mut app, offer).unwrap();
        let (project, pattern) = (&app.session.project, app.session.pattern);
        let starts: Vec<u32> = project.patterns[pattern].notes[&project.channels[2].id].iter().map(|n| n.start).collect();
        assert_eq!((starts, app.session.view.midi_import.is_none()), (vec![384, 480], true));
        // Its volume and pan have no place in a pattern: the hint bar says they were left out.
        assert_eq!(app.notice, "MIDI import: left out 2 controller changes a pattern has no place for");

        // Anything else is nothing to the piano roll, and as it was to the rack and the playlist.
        let audio = crate::DragPayload::File("a.wav".into(), "audio".into());
        assert!(on_piano(&app, &audio, 0).is_none() && on_piano(&app, &crate::DragPayload::Plugin(loopcraft_project::PluginKind::Reverb), 0).is_none());
        assert_eq!((audio.on_rack(None, 0).map(|offer| offer.0), audio.on_playlist(0, 0).map(|offer| offer.0)), (Some("channel.add"), Some("record.import")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
