use super::*;
use loopcraft_project::{ClipSource, STEP};

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

#[test]
fn command_ids_are_unique_and_documented() {
    let mut ids: Vec<_> = COMMANDS.iter().map(|c| c.id).collect();
    ids.sort_unstable();
    let n = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), n);
    assert!(COMMANDS.iter().all(|c| !c.label.is_empty() && c.id.contains('.')));
}

#[test]
fn steps_toggle_and_undo_redo() {
    let mut s = Session::default();
    assert_eq!(run(&mut s, "channel.step", json!({"step": 4}))["on"], true);
    assert!(s.project.patterns[0].step_on(1, 4) && s.dirty && s.can_undo());
    assert_eq!(run(&mut s, "channel.step", json!({"step": 4}))["on"], false);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.project.patterns[0].step_on(1, 4));
    run(&mut s, "edit.undo", json!({}));
    assert!(!s.project.patterns[0].step_on(1, 4) && !s.can_undo());
    assert_eq!(run(&mut s, "edit.undo", json!({}))["changed"], false);
    run(&mut s, "edit.redo", json!({}));
    assert!(s.project.patterns[0].step_on(1, 4));
}

#[test]
fn failed_commands_change_nothing_and_never_panic() {
    let mut s = Session::default();
    let before = s.project.clone();
    for (id, p) in [
        ("nope.nope", json!({})),
        ("channel.set", json!({"channel": 99, "volume": 0.1})),
        ("channel.set", json!({"channel": -1})),
        ("channel.set", json!({"color": "red"})),
        ("channel.set", json!({"insert": 999})),
        ("channel.param", json!({"param": "bogus", "value": 1})),
        ("channel.param", json!({"param": 0})),
        ("channel.add", json!({"kind": "reverb"})),
        ("mixer.addEffect", json!({"kind": "sampler"})),
        ("mixer.effect", json!({"slot": 0})),
        ("note.add", json!({"key": 60})),
        ("note.remove", json!({"index": 0})),
        ("playlist.addClip", json!({"start": 0, "pattern": 7})),
        ("playlist.addClip", json!({"start": 0, "audio": 0})),
        ("playlist.setClip", json!({"clip": 0})),
        ("pattern.select", json!({"pattern": 5})),
        ("file.open", json!({"path": "/definitely/not/here.loopproj"})),
        ("file.save", json!({})),
        ("file.export", json!({"path": "x.wav", "bits": 12})),
        ("transport.tempo", json!({})),
        ("channel.step", json!("not an object")),
    ] {
        assert!(s.execute(id, &p).is_err(), "{id} {p} should fail");
    }
    assert!(Arc::ptr_eq(&before, &s.project) && !s.can_undo() && !s.dirty);
}

#[test]
fn values_are_clamped() {
    let mut s = Session::default();
    run(&mut s, "transport.tempo", json!({"bpm": 9999}));
    run(&mut s, "channel.set", json!({"volume": 7, "pan": -9, "name": "x".repeat(500)}));
    run(&mut s, "note.add", json!({"start": 1e30, "key": 900, "vel": 3, "len": 0}));
    let ch = &s.project.channels[0];
    assert_eq!((s.project.tempo, ch.volume, ch.pan, ch.name.len()), (522.0, 1.0, -1.0, 64));
    let n = &s.project.patterns[0].notes[&1][0];
    assert_eq!((n.key, n.vel, n.len), (127, 1.0, 1));
    assert_eq!(run(&mut s, "transport.masterPitch", json!({"cents": -5000}))["cents"], -1200.0);
}

#[test]
fn drags_merge_into_one_undo_step() {
    let mut s = Session::default();
    for v in [0.1, 0.2, 0.3] {
        run(&mut s, "channel.set", json!({"volume": v, "drag": "vol0"}));
    }
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.project.channels[0].volume, 0.78);
    assert!(!s.can_undo());
    // The master pitch knob's drag too, and its reset is a step of its own.
    for cents in [10, 20, 35] {
        run(&mut s, "transport.masterPitch", json!({"cents": cents, "drag": "pitch"}));
    }
    run(&mut s, "transport.masterPitch", json!({"cents": 0}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.project.master_pitch, 35.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.project.master_pitch, s.can_undo()), (0.0, false));
}

#[test]
fn a_command_that_changes_nothing_is_no_undo_step() {
    let mut s = Session::default();
    run(&mut s, "channel.step", json!({"step": 4}));
    s.dirty = false;
    let (revision, level) = (s.revision, s.project.mixer[1].volume);
    // A fader let go where it was, a note set to what it is, tools with nothing to do.
    for (id, p) in [
        ("mixer.set", json!({"insert": 1, "volume": level})),
        ("note.set", json!({"index": 0, "start": 4 * STEP, "key": 60})),
        ("note.edit", json!({"dstart": 0})),
        ("pattern.transpose", json!({"semitones": 0})),
        ("playlist.resetEmptyTracks", json!({})),
    ] {
        run(&mut s, id, p.clone());
        assert!(s.history().0 == ["Toggle step"] && !s.dirty && s.revision == revision, "{id} {p}");
    }
    // A drag that ends where it began leaves no step either; one that ends elsewhere leaves one.
    for volume in [0.1, 0.4, 0.78] {
        run(&mut s, "channel.set", json!({"volume": volume, "drag": "fader"}));
    }
    assert_eq!(s.history().0, ["Toggle step"]);
    for volume in [0.1, 0.78, 0.3] {
        run(&mut s, "channel.set", json!({"volume": volume, "drag": "fader"}));
    }
    assert_eq!(s.history().0, ["Toggle step", "Channel settings"]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.project.channels[0].volume, 0.78);
    // The same commands with something to do are steps as ever.
    run(&mut s, "mixer.set", json!({"insert": 1, "volume": 0.5}));
    assert!(s.dirty && s.history().0 == ["Toggle step", "Mixer track settings"]);
}

#[test]
fn undo_and_redo_keep_the_rack_selection_on_its_channels() {
    let mut s = Session::default();
    let added = run(&mut s, "channel.add", json!({"kind": "pluck"}));
    let (index, id) = (added["channel"].as_u64().unwrap() as usize, added["id"].as_u64().unwrap() as u32);
    run(&mut s, "channel.selectMany", json!({"channels": [1, index]}));
    assert_eq!(s.view.rack.selected, [2, id]);
    // The new channel goes: its id is no longer selected, so the next channel to be given it is not.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.view.rack.selected, [2]);
    run(&mut s, "channel.add", json!({"kind": "pluck"}));
    assert_eq!((s.project.channels[index].id, &s.view.rack.selected), (id, &vec![2]));
    // The focus follows its channel through a step that moves it.
    run(&mut s, "channel.select", json!({"channel": 3}));
    run(&mut s, "channel.move", json!({"channel": 0, "to": 3}));
    run(&mut s, "channel.select", json!({"channel": 2}));
    let focused = s.project.channels[2].id;
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.channel, s.project.channels[3].id), (3, focused));
}

#[test]
fn removing_channels_and_patterns_keeps_references_valid() {
    let mut s = Session::default();
    run(&mut s, "channel.step", json!({"channel": 1, "step": 0}));
    run(&mut s, "pattern.add", json!({}));
    run(&mut s, "playlist.addClip", json!({"start": 0, "pattern": 0}));
    run(&mut s, "playlist.addClip", json!({"start": 384, "pattern": 1, "track": 1}));
    assert_eq!(run(&mut s, "channel.clone", json!({"channel": 1}))["channel"], 2);
    let clone_id = s.project.channels[2].id;
    assert!(s.project.patterns[0].step_on(clone_id, 0));
    run(&mut s, "channel.remove", json!({"channel": 1}));
    assert!(!s.project.patterns[0].notes.contains_key(&2));
    run(&mut s, "pattern.remove", json!({"pattern": 0}));
    assert_eq!(s.project.clips.len(), 1);
    assert_eq!(s.project.clips[0].source, ClipSource::Pattern { index: 0 });
    run(&mut s, "pattern.remove", json!({}));
    assert_eq!(s.project.patterns.len(), 1);
    assert!(s.project.clips.is_empty() && s.pattern == 0);
}

#[test]
fn mixer_effects_and_plugin_params() {
    let mut s = Session::default();
    assert_eq!(run(&mut s, "mixer.addEffect", json!({"insert": 1, "kind": "delay"}))["slot"], 0);
    run(&mut s, "mixer.effect", json!({"insert": 1, "slot": 0, "param": "feedback", "value": 0.9, "mix": 0.5, "enabled": false}));
    let slot = &s.project.mixer[1].effects[0];
    assert_eq!((slot.plugin.get(1), slot.mix, slot.enabled), (0.9, 0.5, false));
    run(&mut s, "channel.param", json!({"param": "kind", "value": 4.4}));
    assert_eq!(s.project.channels[0].plugin.get(0), 4.0);
    run(&mut s, "mixer.removeEffect", json!({"insert": 1, "slot": 0}));
    assert!(s.project.mixer[1].effects.is_empty());
    for _ in 0..commands::MAX_EFFECTS {
        run(&mut s, "mixer.addEffect", json!({"kind": "reverb"}));
    }
    assert!(s.execute("mixer.addEffect", &json!({"kind": "reverb"})).is_err());
}

#[test]
fn save_open_export_round_trip() {
    let dir = std::env::temp_dir().join(format!("loopcraft-engine-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    run(&mut s, "file.openDemo", json!({}));
    let demo = s.project.clone();
    let saved = run(&mut s, "file.save", json!({"path": dir.join("demo").to_str().unwrap()}));
    let path = saved["path"].as_str().unwrap().to_string();
    assert!(path.ends_with(".loopproj") && !s.dirty);
    run(&mut s, "file.new", json!({}));
    assert_ne!(*s.project, *demo);
    run(&mut s, "file.open", json!({"path": path}));
    assert_eq!(*s.project, *demo);

    std::fs::write(dir.join("bad.loopproj"), b"{ not json").unwrap();
    assert!(s.execute("file.open", &json!({"path": dir.join("bad.loopproj").to_str().unwrap()})).is_err());
    assert_eq!(*s.project, *demo, "a failed open keeps the open project");

    let wav = dir.join("pattern.wav");
    let out = run(&mut s, "file.export", json!({"path": wav.to_str().unwrap(), "mode": "pattern", "bits": 16, "sample_rate": 22050, "tail": 0.5}));
    assert!(out["peak"].as_f64().unwrap() > 0.05);
    let audio = loopcraft_audiofile::decode(std::fs::read(&wav).unwrap(), Some("wav")).unwrap();
    assert_eq!(audio.frames() as u64, out["frames"].as_u64().unwrap());

    // The exported file is a sample the sampler can load back and place as an audio clip.
    let added = run(&mut s, "file.importSample", json!({"path": wav.to_str().unwrap()}));
    assert_eq!(added["warnings"].as_array().unwrap().len(), 0);
    let ch = added["channel"].as_u64().unwrap();
    assert_eq!(s.project.channels[ch as usize].name, "pattern");
    let clip = run(&mut s, "playlist.addClip", json!({"start": 0, "audio": ch, "track": 9}))["clip"].as_u64().unwrap() as usize;
    assert!(s.project.clips[clip].len >= 4 * 4 * STEP, "audio clip spans its sample: {}", s.project.clips[clip].len);
    assert!(run(&mut s, "channel.sample", json!({"path": "/missing.wav"}))["warnings"].as_array().unwrap().len() == 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn demo_song_renders_music() {
    let mut s = Session::default();
    run(&mut s, "file.openDemo", json!({}));
    assert_eq!(s.project.song_len(), 16 * 384);
    let audio = loopcraft_audio::render_offline(s.project.clone(), s.bank(), 22050, PlayMode::Song, 1.0);
    let secs = audio.frames() as f32 / 22050.0;
    assert!((30.0..33.0).contains(&secs), "{secs}");
    assert!(audio.peak() > 0.3 && audio.peak() <= 1.0);
}

#[test]
fn transport_and_inspect() {
    let mut s = Session::default();
    assert_eq!(run(&mut s, "transport.toggle", json!({}))["playing"], true);
    let mut block = [0.0f32; 4096];
    s.with_renderer(|r| r.render(&mut block));
    let state = s.inspect();
    assert_eq!(state["transport"]["playing"], true);
    assert!(state["transport"]["tick"].as_f64().unwrap() > 0.0);
    assert_eq!(state["project"]["channels"].as_array().unwrap().len(), 4);
    assert_eq!(run(&mut s, "transport.mode", json!({}))["mode"], "song");
    assert_eq!(run(&mut s, "transport.toggle", json!({}))["playing"], false);
    assert_eq!(run(&mut s, "view.pianoRoll", json!({}))["open"], true);
    assert_eq!(run(&mut s, "view.mixer", json!({"open": false}))["open"], false);
    run(&mut s, "channel.noteOn", json!({"key": 64}));
    run(&mut s, "channel.noteOff", json!({"key": 64}));
}

#[test]
fn pattern_reordering_keeps_clips_on_their_patterns() {
    let mut s = Session::default();
    run(&mut s, "file.openDemo", json!({}));
    let named = |s: &Session| {
        s.project
            .clips
            .iter()
            .map(|c| if let ClipSource::Pattern { index } = c.source { s.project.patterns[index].name.clone() } else { String::new() })
            .collect::<Vec<_>>()
    };
    let before = named(&s);
    assert_eq!(run(&mut s, "pattern.moveDown", json!({"pattern": 0}))["pattern"], 1);
    assert_eq!(s.project.patterns[1].name, "Drums");
    run(&mut s, "pattern.insert", json!({"pattern": 0}));
    assert_eq!(run(&mut s, "pattern.moveUp", json!({"pattern": 3}))["pattern"], 2);
    assert_eq!(named(&s), before);
    assert!(s.execute("pattern.moveUp", &json!({"pattern": 0})).is_err());
    assert!(s.execute("pattern.moveDown", &json!({"pattern": 99})).is_err());
    assert_eq!(run(&mut s, "pattern.firstEmpty", json!({}))["pattern"], 0);

    let lead = s.project.patterns.iter().position(|p| p.name == "Lead").unwrap();
    let key = s.project.patterns[lead].notes.values().next().unwrap()[0].key;
    run(&mut s, "pattern.transpose", json!({"pattern": lead, "semitones": 12}));
    run(&mut s, "pattern.transpose", json!({"pattern": lead, "semitones": 500}));
    assert_eq!(s.project.patterns[lead].notes.values().next().unwrap()[0].key, 127);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.project.patterns[lead].notes.values().next().unwrap()[0].key, key + 12);

    let color = s.project.patterns[lead].color;
    run(&mut s, "pattern.randomColor", json!({"pattern": lead}));
    assert_ne!(s.project.patterns[lead].color, color);
    let drums = s.project.patterns.iter().position(|p| p.name == "Drums").unwrap();
    let count = s.project.patterns.len();
    assert_eq!(run(&mut s, "pattern.splitByChannel", json!({"pattern": drums}))["patterns"].as_array().unwrap().len(), 4);
    assert_eq!(s.project.patterns.len(), count + 4);
    assert_eq!(s.project.patterns[count].name, "Drums - Kick");
}

#[test]
fn midi_export_and_import_round_trip() {
    let dir = std::env::temp_dir().join(format!("loopcraft-midi-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mid = dir.join("song.mid");
    let mut s = Session::default();
    run(&mut s, "file.openDemo", json!({}));
    let out = run(&mut s, "file.exportMidi", json!({"path": mid.to_str().unwrap()}));
    assert_eq!(out["tracks"], 9, "every channel with notes in the arrangement");
    let smf = loopcraft_midi::read(&std::fs::read(&mid).unwrap()).unwrap();
    assert_eq!(smf.tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Kick", "Clap", "Hat", "Open Hat", "Snare", "Bass", "Chords", "Lead", "Arp"]);
    let kick = &smf.tracks[0].notes;
    assert_eq!(kick[0].start, 4 * 384, "drums enter at bar 5");
    assert_eq!(kick.len() as u64, 12 * 4 + 3, "twelve bars of four, plus the extra kick in each of three fills");

    let mut fresh = Session::default();
    run(&mut fresh, "file.newFromTemplate", json!({}));
    assert!(fresh.project.channels.is_empty());
    let imported = run(&mut fresh, "file.importMidi", json!({"path": mid.to_str().unwrap()}));
    assert_eq!(imported["bpm"], 126.0);
    assert_eq!(fresh.project.channels.len(), smf.tracks.len());
    let total: usize = fresh.project.patterns[fresh.pattern].notes.values().map(Vec::len).sum();
    assert_eq!(total as u64, out["notes"].as_u64().unwrap());
    std::fs::write(&mid, b"MThd junk").unwrap();
    assert!(fresh.execute("file.importMidi", &json!({"path": mid.to_str().unwrap()})).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn versions_revert_metronome_and_view() {
    let dir = std::env::temp_dir().join(format!("loopcraft-version-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    assert!(s.execute("file.saveNewVersion", &json!({})).is_err() && s.execute("file.revert", &json!({})).is_err());
    run(&mut s, "file.save", json!({"path": dir.join("beat").to_str().unwrap()}));
    assert!(run(&mut s, "file.saveNewVersion", json!({}))["path"].as_str().unwrap().ends_with("beat_2.loopproj"));
    assert!(run(&mut s, "file.saveNewVersion", json!({}))["path"].as_str().unwrap().ends_with("beat_3.loopproj"));
    run(&mut s, "transport.tempo", json!({"bpm": 77}));
    run(&mut s, "file.revert", json!({}));
    assert_eq!(s.project.tempo, 130.0);
    assert_eq!(run(&mut s, "options.metronome", json!({}))["on"], true);
    assert!(s.with_renderer(|r| r.metronome) && s.inspect()["transport"]["metronome"] == true);
    run(&mut s, "playlist.track", json!({"track": 3, "name": "Unused"}));
    run(&mut s, "playlist.resetEmptyTracks", json!({}));
    assert_eq!(s.project.tracks[3].name, "");
    run(&mut s, "view.closeAll", json!({}));
    assert!(!s.view.playlist && !s.view.mixer);
    assert_eq!(run(&mut s, "transport.swing", json!({"amount": 7}))["amount"], 1.0);
    assert_eq!(run(&mut s, "options.typingKeyboard", json!({}))["on"], false);
    run(&mut s, "transport.panic", json!({}));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn editing_several_notes_at_once() {
    let mut s = Session::default();
    for (start, key) in [(0, 60), (30, 62), (50, 64), (96, 65)] {
        run(&mut s, "note.add", json!({"start": start, "key": key, "len": 20}));
    }
    let notes = |s: &Session| s.project.patterns[0].notes[&1].iter().map(|n| (n.start, n.key, n.len)).collect::<Vec<_>>();
    run(&mut s, "note.edit", json!({"indexes": [1, 2], "quantize": 24, "dkey": 12, "dlen": 4}));
    assert_eq!(notes(&s), [(0, 60, 20), (24, 74, 24), (48, 76, 24), (96, 65, 20)]);
    run(&mut s, "note.edit", json!({"dkey": -500, "dstart": -500}));
    assert!(notes(&s).iter().all(|n| n.0 == 0 && n.1 == 0));
    run(&mut s, "edit.undo", json!({}));
    // Shortened together, no note goes below the shortest length asked for, and the rest keep the delta.
    run(&mut s, "note.edit", json!({"indexes": [0, 3], "dlen": -4, "shortest": 12}));
    assert!(notes(&s)[0].2 == notes(&s)[3].2 && notes(&s)[0].2 < 20 && notes(&s)[0].2 > 12, "both shortened alike, above the floor");
    run(&mut s, "note.edit", json!({"indexes": [0, 1], "dlen": -100, "shortest": 12}));
    assert!(notes(&s)[0].2 == 12 && notes(&s)[1].2 == 12, "a floor, not nothing");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));

    assert_eq!(run(&mut s, "note.duplicate", json!({"indexes": [1, 2]}))["indexes"], json!([4, 5]));
    assert_eq!(notes(&s)[4..], [(72, 74, 24), (96, 76, 24)], "the copy starts where the original span ends");
    assert_eq!(run(&mut s, "edit.cut", json!({"indexes": [0, 3, 3]}))["copied"], 2);
    assert_eq!(notes(&s).len(), 4);
    run(&mut s, "pattern.add", json!({}));
    assert_eq!(run(&mut s, "edit.paste", json!({"start": 384}))["indexes"], json!([0, 1]));
    assert_eq!(notes_in(&s, 1), [(384, 60, 20), (480, 65, 20)]);
    run(&mut s, "edit.paste", json!({}));
    assert_eq!(notes_in(&s, 1)[2..], [(0, 60, 20), (96, 65, 20)]);
    assert_eq!(run(&mut s, "note.removeMany", json!({"indexes": [0, 2]}))["removed"], 2);
    assert_eq!(notes_in(&s, 1), [(480, 65, 20), (96, 65, 20)]);
    assert_eq!(run(&mut s, "edit.copy", json!({}))["copied"], 2);
    for bad in [json!({"indexes": [9]}), json!({"indexes": "all"}), json!({"indexes": [-1]})] {
        assert!(s.execute("note.edit", &bad).is_err());
    }
}

#[test]
fn a_patterns_notes_for_the_channel_paste_into_another_at_a_tick_in_one_step() {
    let mut s = Session::default();
    for (start, key) in [(0, 60), (96, 64)] {
        run(&mut s, "note.add", json!({"start": start, "key": key, "len": 20}));
    }
    run(&mut s, "pattern.add", json!({}));
    run(&mut s, "note.add", json!({"start": 0, "key": 50, "len": 20}));
    let steps = s.undo.len();
    assert_eq!(run(&mut s, "note.pastePattern", json!({"from": 0, "start": 384}))["indexes"], json!([1, 2]));
    assert_eq!(notes_in(&s, 1), [(0, 50, 20), (384, 60, 20), (480, 64, 20)]);
    assert_eq!(s.undo.len(), steps + 1);
    // Into the pattern itself, at its start when no tick is given.
    run(&mut s, "note.pastePattern", json!({"from": 0, "pattern": 0}));
    assert_eq!(notes_in(&s, 0), [(0, 60, 20), (96, 64, 20), (0, 60, 20), (96, 64, 20)]);
    // A pattern with nothing for the channel, or one that is not there, pastes nothing.
    let before = s.project.clone();
    for bad in [json!({"from": 0, "channel": 1}), json!({"from": 9}), json!({}), json!({"from": -1}), json!({"from": 0, "channel": 99})] {
        assert!(s.execute("note.pastePattern", &bad).is_err(), "{bad}");
    }
    assert!(Arc::ptr_eq(&s.project, &before) || *s.project == *before);
}

fn notes_in(s: &Session, pattern: usize) -> Vec<(u32, u8, u32)> {
    s.project.patterns[pattern].notes[&1].iter().map(|n| (n.start, n.key, n.len)).collect()
}

#[test]
fn automation_commands() {
    let mut s = Session::default();
    run(&mut s, "mixer.addEffect", json!({"insert": 1, "kind": "filter"}));
    let a = run(&mut s, "automation.add", json!({"target": {"type": "effect-param", "insert": 1, "slot": 0, "param": 1}, "place": true}));
    assert_eq!((a["automation"].as_u64(), a["clip"].as_u64()), (Some(0), Some(0)));
    assert_eq!(s.project.automation[0].name, "Filter Cutoff");
    assert_eq!(s.project.clips[0].len, 4 * 384);
    run(&mut s, "automation.points", json!({"automation": 0, "points": [[384, 1.0], [0, 0.0]]}));
    assert_eq!(run(&mut s, "automation.point", json!({"automation": 0, "tick": 192, "value": 9}))["index"], 1);
    run(&mut s, "automation.point", json!({"automation": 0, "index": 1, "tick": 9999, "value": 0.25}));
    let pts: Vec<_> = s.project.automation[0].points.iter().map(|p| (p.tick, p.value)).collect();
    assert_eq!(pts, [(0, 0.0), (384, 0.25), (384, 1.0)], "a moved point stops at its neighbour");
    assert_eq!(s.project.automation[0].value_at(96.0, 130.0), Some(0.0625));
    run(&mut s, "automation.removePoint", json!({"automation": 0, "index": 1}));
    run(&mut s, "automation.add", json!({"target": {"type": "channel-pan", "channel": 1}, "points": [[0, 0.5]]}));
    run(&mut s, "playlist.addClip", json!({"automation": 1, "track": 3, "start": 0}));
    run(&mut s, "automation.remove", json!({"automation": 0}));
    assert_eq!(s.project.clips.len(), 1);
    assert_eq!(s.project.clips[0].source, ClipSource::Automation { index: 0 });
    for bad in [
        json!({"target": {"type": "warp"}}),
        json!({"target": {"type": "channel-volume", "channel": 99}}),
        json!({"target": {"type": "effect-mix", "insert": 1, "slot": 5}}),
        json!({}),
    ] {
        assert!(s.execute("automation.add", &bad).is_err(), "{bad}");
    }
    assert!(s.execute("playlist.addClip", &json!({"automation": 7, "start": 0})).is_err());
}

#[test]
fn an_automation_clips_star_stays_with_it() {
    let mut s = Session::default();
    for name in ["First", "Second"] {
        run(&mut s, "automation.add", json!({"target": {"type": "tempo"}, "name": name}));
    }
    assert_eq!(run(&mut s, "automation.favorite", json!({"automation": 1})), json!({"automation": 1, "on": true}));
    // Deleting the clip before it moves the star along with it, to no other clip.
    run(&mut s, "automation.remove", json!({"automation": 0}));
    assert_eq!(s.project.automation.iter().map(|a| (a.name.as_str(), a.favorite)).collect::<Vec<_>>(), [("Second", true)]);
    run(&mut s, "automation.favorite", json!({"automation": 0, "on": false}));
    assert!(!s.project.automation[0].favorite);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.project.automation[0].favorite, "starring is a step of the history");
    // Saved only when starred.
    let saved = serde_json::to_string(&s.project.automation).unwrap();
    assert!(saved.contains(r#""favorite":true"#), "{saved}");
    // Malformed requests change no star: not a negative or fractional index, not an `on` that is no switch.
    for bad in [
        json!({"automation": 5}),
        json!({}),
        json!({"automation": -1}),
        json!({"automation": 0.5}),
        json!({"automation": "0"}),
        json!({"automation": 0, "on": "no"}),
        json!({"automation": 0, "on": 0}),
        json!({"automation": 0, "on": null}),
    ] {
        assert!(s.execute("automation.favorite", &bad).is_err(), "{bad}");
        assert!(s.project.automation[0].favorite, "{bad}");
    }
}

#[test]
fn automation_reaches_the_tempo_and_instrument_parameters() {
    let mut s = Session::default();
    let decay = PluginKind::DrumSynth.param_index("decay").unwrap();
    let d = PluginKind::DrumSynth.params()[decay];
    let a = run(&mut s, "automation.add", json!({"target": {"type": "channel-param", "channel": 1, "param": decay}, "place": true}));
    run(&mut s, "automation.add", json!({"target": {"type": "tempo"}, "place": true}));
    // A new clip lies flat where its target stands, so making it changes nothing yet.
    let clips: Vec<_> = s.project.automation.iter().map(|a| (a.name.as_str(), a.points.iter().map(|p| (p.tick, p.value)).collect::<Vec<_>>())).collect();
    let (level, tempo) = ((d.default - d.min) / (d.max - d.min), 120.0 / 512.0);
    assert_eq!(clips, [("Kick Decay", vec![(0, level), (1536, level)]), ("Tempo", vec![(0, tempo), (1536, tempo)])]);
    assert_eq!((a["automation"].as_u64(), a["clip"].as_u64(), s.project.clips.len()), (Some(0), Some(0), 2));
    // The clips are part of the project and of what `inspect` shows; the song's length in seconds follows the tempo curve.
    let seen = s.inspect();
    assert_eq!(seen["project"]["automation"][0]["target"], json!({"type": "channel-param", "channel": 1, "param": decay}));
    assert_eq!(seen["project"]["automation"][1]["target"], json!({"type": "tempo"}));
    let secs = |s: &Session| s.inspect()["transport"]["song_secs"].as_f64().unwrap();
    assert!((secs(&s) - 16.0 * 60.0 / 130.0).abs() < 1e-3, "{}", secs(&s));
    run(&mut s, "automation.points", json!({"automation": 1, "points": [[0, 50.0 / 512.0]]}));
    assert!((secs(&s) - 16.0).abs() < 1e-3, "sixteen beats at 60 BPM: {}", secs(&s));
    run(&mut s, "transport.mode", json!({}));
    assert!((s.secs_at(96.0) - 1.0).abs() < 1e-3 && (s.secs_at(1536.0 + 96.0) - 16.0 - 60.0 / 130.0).abs() < 1e-3);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.project.automation[1].points.len(), 2, "one undo step");
    for bad in [
        json!({"target": {"type": "channel-param", "channel": 99, "param": 0}}),
        json!({"target": {"type": "channel-param", "channel": 1, "param": 99}}),
        json!({"target": {"type": "channel-param", "channel": 1, "param": -1}}),
        json!({"target": {"type": "channel-param", "channel": 1}}),
    ] {
        assert!(s.execute("automation.add", &bad).is_err(), "{bad}");
    }
    assert_eq!(s.project.automation.len(), 2);
}

#[test]
fn stems_export_one_file_per_sounding_channel() {
    let dir = std::env::temp_dir().join(format!("loopcraft-stems-test-{}", std::process::id()));
    let mut s = Session::default();
    run(&mut s, "channel.step", json!({"channel": 0, "step": 0}));
    run(&mut s, "channel.step", json!({"channel": 2, "step": 4}));
    run(&mut s, "channel.set", json!({"channel": 2, "name": "Hi/Hat?"}));
    let out = run(&mut s, "file.exportStems", json!({"path": dir.to_str().unwrap(), "sample_rate": 8000, "tail": 0.2, "bits": 16}));
    let files: Vec<&str> = out["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(files.len(), 2);
    assert!(files[0].ends_with("01 Kick.wav") && files[1].ends_with("03 Hi_Hat_.wav"), "{files:?}");
    assert!(std::fs::metadata(files[1]).unwrap().len() > 1000);
    assert!(!s.project.channels[0].solo, "the project itself is untouched");
    assert_eq!(run(&mut s, "file.exit", json!({}))["exit"], true);
    assert_eq!(run(&mut s, "help.about", json!({}))["open"], true);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn history_is_labelled_and_can_be_walked() {
    let mut s = Session::default();
    run(&mut s, "transport.tempo", json!({"bpm": 100}));
    run(&mut s, "channel.step", json!({"step": 1}));
    run(&mut s, "pattern.add", json!({}));
    assert_eq!(s.history(), (vec!["Set tempo", "Toggle step", "New pattern"], vec![]));
    assert_eq!(run(&mut s, "edit.step", json!({"steps": -2}))["moved"], 2);
    assert_eq!(run(&mut s, "edit.history", json!({})), json!({"undo": ["Set tempo"], "redo": ["Toggle step", "New pattern"]}));
    assert_eq!(s.project.patterns.len(), 1);
    assert_eq!(run(&mut s, "edit.step", json!({"steps": 99}))["moved"], 2);
    assert_eq!(s.project.patterns.len(), 2);
}

/// The SoundFont writer of `loopcraft-audiofile`'s tests, to load a real file through a session.
#[path = "../../audiofile/src/sf2_fixture.rs"]
mod sf2_fixture;

#[test]
fn a_soundfont_file_loads_and_plays_its_zones_in_tune() {
    use sf2_fixture::{Sample, build, range};
    let dir = std::env::temp_dir().join(format!("loopcraft-sf2-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
    // Two key zones at 44.1 kHz: one cycle of 100 Hz, looped, recorded at key 60 and played up to
    // key 63; half a second of 300 Hz recorded at key 72 above that.
    let sine =
        |period: usize, cycles: usize| (0..period * cycles).map(|i| ((std::f32::consts::TAU * i as f32 / period as f32).sin() * 20000.0) as i16).collect();
    let low = Sample { data: sine(441, 1), rate: 44100, pitch: 60, gens: vec![(43, range(0, 63)), (54, 1)] };
    let high = Sample { data: sine(147, 150), rate: 44100, pitch: 72, gens: vec![(43, range(64, 127))] };
    let file = build(&[low, high], &[], 1);
    std::fs::write(at("tiny.sf2"), &file).unwrap();
    std::fs::write(at("cut.sf2"), &file[..file.len() - 9]).unwrap();
    std::fs::write(at("noise.sf2"), [0xA5; 999]).unwrap();

    let mut s = Session::default();
    run(&mut s, "transport.tempo", json!({"bpm": 120}));
    for broken in ["cut.sf2", "noise.sf2", "missing.sf2"] {
        let added = run(&mut s, "channel.add", json!({"kind": "sound-font", "sample": at(broken)}));
        let newest = added["warnings"].as_array().unwrap().last().unwrap().as_str().unwrap();
        assert!(newest.contains(broken) && s.soundfont(&at(broken)).is_none(), "{added}");
    }
    // The file can be swapped on the channel, as a sampler's can; an effect or a synth takes none.
    let swapped = run(&mut s, "channel.sample", json!({"path": at("tiny.sf2")}));
    assert!(!swapped.to_string().contains("tiny.sf2"), "the sound file is not among the warnings: {swapped}");
    assert!(s.execute("channel.sample", &json!({"channel": 0, "path": at("tiny.sf2")})).is_err());
    let font = s.soundfont(&at("tiny.sf2")).unwrap();
    assert_eq!((font.name.as_str(), font.presets[0].name.as_str(), font.presets[0].regions.len()), ("Tiny", "Test", 2));

    // A note every second, each half a second long: the root and an octave below it in the low
    // zone, the root and an octave above it in the high one.
    for (beat, key) in [(0, 60), (2, 48), (4, 72), (6, 84)] {
        run(&mut s, "note.add", json!({"start": beat * 96, "len": 96, "key": key}));
    }
    let audio = loopcraft_audio::render_offline(s.project.clone(), s.bank(), 44100, PlayMode::Pattern(0), 0.0);
    let span = |from: f64, to: f64| &audio.channels[0][(from * 44100.0) as usize..(to * 44100.0) as usize];
    let cycles = |from: f64| span(from, from + 0.2).windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    for (from, hz) in [(0.1, 100), (1.1, 50), (2.1, 300), (3.02, 600)] {
        assert!(cycles(from).abs_diff(hz / 5) <= 1, "at {from} s: {} cycles in a fifth of a second, not {hz} Hz", cycles(from));
    }
    // The looped cycle (10 ms of audio) lasts the whole note and ends with it; the sample without
    // a loop is over after its quarter of a second at twice its speed.
    let peak = |from: f64, to: f64| span(from, to).iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak(0.4, 0.49) > 0.2 && peak(0.6, 0.95) == 0.0 && peak(3.1, 3.2) > 0.2 && peak(3.3, 3.5) == 0.0);
    assert!(audio.peak() <= 1.0 && audio.channels.iter().flatten().all(|x| x.is_finite()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn note_commands_that_change_nothing_leave_no_undo_step_and_no_unsaved_work() {
    let mut s = Session::default();
    let fresh = s.project.clone();
    // Each addresses a channel that has no notes in the pattern: there is nothing for it to do.
    for (id, p) in [
        ("note.clear", json!({})),
        ("note.removeMany", json!({})),
        ("note.edit", json!({"dkey": 3, "dstart": 24})),
        ("note.duplicate", json!({})),
        ("edit.copy", json!({})),
        ("edit.cut", json!({})),
        ("edit.paste", json!({})),
        ("channel.step", json!({"step": 2, "on": false})),
        ("step.clear", json!({})),
        ("step.rotate", json!({"by": 1})),
        ("pattern.transpose", json!({"semitones": 2})),
    ] {
        run(&mut s, id, p.clone());
        assert!(!s.can_undo() && !s.dirty && s.revision == 0 && Arc::ptr_eq(&s.project, &fresh), "{id} {p} changed an empty channel");
    }
    // Asking for a note that is not there fails, and leaves as little.
    assert!(s.execute("note.remove", &json!({"index": 0})).is_err() && s.execute("note.set", &json!({"index": 0, "key": 60})).is_err());
    assert!(!s.can_undo() && !s.dirty && s.project.patterns[0].notes.is_empty());

    // The list comes with the first note and goes with the last: the project is as it was before.
    let id = s.project.channels[0].id;
    run(&mut s, "note.add", json!({"start": 0, "key": 60}));
    assert_eq!(s.project.patterns[0].notes.get(&id).map(Vec::len), Some(1));
    for (take, p) in
        [("note.remove", json!({"index": 0})), ("note.clear", json!({})), ("channel.step", json!({"step": 0, "on": false})), ("edit.cut", json!({}))]
    {
        run(&mut s, take, p);
        assert!(*s.project == *fresh && !s.project.patterns[0].notes.contains_key(&id), "{take} left an empty list behind");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project.patterns[0].notes[&id].len(), 1);
    }
    // A project that comes with empty lists (an older file) is held to the same.
    let mut old = (*fresh).clone();
    old.patterns[0].notes.insert(id, Vec::new());
    assert!(Session::new(old.clone()).project.patterns[0].notes.is_empty());
    s.replace_project(old, None);
    assert!(s.project.patterns[0].notes.is_empty());
}
