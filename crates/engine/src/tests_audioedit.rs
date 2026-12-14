//! The audio editor's own chain of edits, its clipboard, effects, marks and measures, and the
//! batch processing of a folder.

use std::path::{Path, PathBuf};

use loopcraft_dsp::AudioBuffer;
use loopcraft_project::{Channel, Plugin, PluginKind, drum_pads, sampler};
use serde_json::{Value, json};

use crate::Session;

/// A session "saved" in its own temporary folder, a sampler channel on a second of stereo tone at
/// 8 kHz that is no file, and the editor open on it.
fn session(name: &str) -> (Session, PathBuf, usize) {
    let dir = std::env::temp_dir().join(format!("loopcraft-audiochain-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Session { path: Some(dir.join("song.loopproj").to_str().unwrap().to_string()), ..Session::default() };
    s.jobs.sliced = true;
    let wave = |phase: f32| (0..8000).map(|i| (i as f32 * 0.05 + phase).sin() * 0.25).collect();
    s.add_sample("vocal.wav", AudioBuffer { sample_rate: 8000, channels: vec![wave(0.0), wave(1.0)] });
    let plugin = Plugin { sample: "vocal.wav".into(), ..Plugin::new(PluginKind::Sampler) };
    let i = s.edit().add_channel(Channel { plugin, ..Channel::default() }).unwrap();
    s.channel = i;
    run(&mut s, "audio.edit", json!({"channel": i}));
    (s, dir, i)
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn shown(s: &Session) -> AudioBuffer {
    (*s.editor_audio().unwrap()).clone()
}

fn files(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("recordings")).map_or(0, |d| d.count())
}

#[test]
fn edits_stay_in_the_editor_with_their_own_undo_until_they_are_applied_as_one_file() {
    let (mut s, dir, i) = session("chain");
    let original = shown(&s);
    run(&mut s, "audio.op", json!({"op": "reverse", "from": 100, "to": 300}));
    run(&mut s, "audio.op", json!({"op": "gain", "db": -6}));
    let out = run(&mut s, "audio.op", json!({"op": "delete", "from": 0, "to": 1000}));
    assert_eq!((out["frames"].as_u64(), out["edits"].as_u64()), (Some(7000), Some(3)));
    assert_eq!(s.view.audio_editor.edits, ["Reverse", "Gain", "Delete"]);
    // Nothing is written, the channel still plays its file, and the project has no step to undo.
    assert!(files(&dir) == 0 && s.project.channels[i].plugin.sample == "vocal.wav" && !s.can_undo() && s.editor_pending());
    let three = shown(&s);

    // The editor's own undo and redo.
    run(&mut s, "audio.undo", json!({}));
    assert_eq!((shown(&s).frames(), &s.view.audio_editor.undone[..]), (8000, &["Delete".to_string()][..]));
    run(&mut s, "audio.undo", json!({}));
    run(&mut s, "audio.redo", json!({}));
    run(&mut s, "audio.redo", json!({}));
    assert_eq!(shown(&s), three);
    assert_eq!(run(&mut s, "audio.redo", json!({}))["changed"], false);

    // Applied: one file, one step of the project's undo; the editor starts afresh on it.
    let applied = run(&mut s, "audio.commit", json!({}));
    let path = applied["path"].as_str().unwrap().to_string();
    assert!(path.ends_with("vocal edit 1.wav") && files(&dir) == 1, "{applied}");
    assert_eq!((s.history().0, s.project.channels[i].plugin.sample.as_str()), (vec!["Apply edits"], path.as_str()));
    assert_eq!((shown(&s), s.view.audio_editor.edits.len(), s.editor_pending()), (three, 0, false));
    // The sampler's regions went back to the whole file: audio moved.
    assert_eq!(sampler::regions(&s.project.channels[i].plugin), ((0.0, 1.0), (0.0, 1.0)));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*s.editor_audio().unwrap(), original);

    // Revert drops what was not applied; nothing to apply writes nothing.
    run(&mut s, "audio.op", json!({"op": "silence"}));
    run(&mut s, "audio.revert", json!({}));
    assert_eq!((shown(&s), s.editor_pending()), (original, false));
    assert_eq!(run(&mut s, "audio.commit", json!({}))["path"], Value::Null);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn closing_the_editor_or_moving_it_to_another_sample_applies_its_edits() {
    let (mut s, dir, i) = session("close");
    run(&mut s, "audio.op", json!({"op": "fadeIn", "curve": "sCurve"}));
    let closed = run(&mut s, "audio.edit", json!({"open": false}));
    assert!(closed["applied"]["path"].as_str().unwrap().ends_with("vocal edit 1.wav"), "{closed}");
    assert_eq!((s.history().0, s.view.audio_editor.channel), (vec!["Edit sample"], None));
    assert_eq!(s.sample(&s.project.channels[i].plugin.sample).unwrap().channels[0][0], 0.0, "faded in from nothing");

    // Another sampler: opening the editor on it applies what the first had.
    s.add_sample("other.wav", AudioBuffer { sample_rate: 8000, channels: vec![vec![0.5; 4000]] });
    let other =
        s.edit().add_channel(Channel { plugin: Plugin { sample: "other.wav".into(), ..Plugin::new(PluginKind::Sampler) }, ..Channel::default() }).unwrap();
    run(&mut s, "audio.edit", json!({"channel": i}));
    run(&mut s, "audio.op", json!({"op": "reverse"}));
    // An edit asked of another sample while these are open is refused: they would be lost.
    assert!(s.execute("audio.op", &json!({"channel": other, "op": "reverse"})).is_err());
    let moved = run(&mut s, "audio.edit", json!({"channel": other}));
    assert!(moved["applied"]["path"].as_str().unwrap().ends_with("vocal edit 2.wav"), "{moved}");
    assert_eq!(s.history().0.len(), 2);
    // An undo of the project that takes the file away drops the editor's edits of it.
    run(&mut s, "audio.op", json!({"op": "reverse"}));
    s.edit().channels[other].plugin.sample = "vocal.wav".into();
    run(&mut s, "transport.tempo", json!({"bpm": 100}));
    assert!(!s.editor_pending() && s.view.audio_editor.edits.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cut_copy_and_paste_work_within_a_sample_and_between_samples() {
    let (mut s, dir, _) = session("clipboard");
    let original = shown(&s);
    assert!(s.execute("audio.op", &json!({"op": "paste"})).is_err(), "nothing copied yet");
    assert!(s.execute("audio.op", &json!({"op": "copy"})).is_err(), "nothing selected");
    run(&mut s, "audio.select", json!({"from": 1000, "to": 1500}));
    assert_eq!(run(&mut s, "audio.op", json!({"op": "copy"}))["copied"], 500);
    assert!(!s.editor_pending(), "a copy is no edit");
    // Pasted at the cursor: in, and the rest moves on.
    run(&mut s, "audio.select", json!({"cursor": 6000}));
    run(&mut s, "audio.op", json!({"op": "paste"}));
    let pasted = shown(&s);
    assert_eq!(pasted.frames(), 8500);
    assert_eq!((&pasted.channels[1][6000..6500], &pasted.channels[1][6500..]), (&original.channels[1][1000..1500], &original.channels[1][6000..]));
    // Cut out of a selection: gone, and in the clipboard.
    run(&mut s, "audio.select", json!({"from": 0, "to": 100}));
    run(&mut s, "audio.op", json!({"op": "cut"}));
    assert_eq!((shown(&s).frames(), s.view.audio_editor.selection, s.view.audio_editor.cursor), (8400, None, 0));
    // Mixed into another sample, mono at another rate: made like it, and added in.
    run(&mut s, "audio.edit", json!({"open": false}));
    s.add_sample("pad.wav", AudioBuffer { sample_rate: 4000, channels: vec![vec![0.1; 1000]] });
    let other =
        s.edit().add_channel(Channel { plugin: Plugin { sample: "pad.wav".into(), ..Plugin::new(PluginKind::Sampler) }, ..Channel::default() }).unwrap();
    run(&mut s, "audio.op", json!({"channel": other, "op": "pasteMix", "cursor": 900}));
    let mixed = shown(&s);
    assert_eq!((mixed.sample_rate, mixed.channels.len(), mixed.frames()), (4000, 1, 1000), "the clip is 100 frames at 8 kHz: 50 at 4 kHz, inside the sample");
    let back = (original.channels[0][50] + original.channels[1][50]) / 2.0;
    assert!((mixed.channels[0][925] - (0.1 + back)).abs() < 0.02, "{} {}", mixed.channels[0][925], 0.1 + back);
    assert_eq!(s.view.audio_editor.channel, Some(s.project.channels[other].id));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn drawing_inserting_stretching_and_the_rest_make_steps_of_the_chain() {
    let (mut s, dir, _) = session("ops");
    // The pencil: values from a frame on, on one channel or every one.
    run(&mut s, "audio.op", json!({"op": "draw", "from": 10, "values": [0.5, -0.5, 2.0], "lane": 1}));
    let drawn = shown(&s);
    assert_eq!(&drawn.channels[1][10..13], &[0.5, -0.5, 1.0]);
    assert_ne!(drawn.channels[0][10], 0.5);
    for bad in [json!({"op": "draw", "values": [0.1]}), json!({"op": "draw", "from": 8000, "values": [0.1]}), json!({"op": "draw", "from": 3})] {
        assert!(s.execute("audio.op", &bad).is_err(), "{bad}");
    }
    run(&mut s, "audio.select", json!({"cursor": 4000}));
    run(&mut s, "audio.op", json!({"op": "insertSilence", "secs": 0.5}));
    assert!(shown(&s).frames() == 12000 && shown(&s).channels[0][4000..8000].iter().all(|x| *x == 0.0));
    run(&mut s, "audio.op", json!({"op": "stretch", "ratio": 2, "from": 0, "to": 1000, "quality": "rhythmic"}));
    run(&mut s, "audio.op", json!({"op": "pitch", "semitones": -3, "from": 0, "to": 500}));
    run(&mut s, "audio.op", json!({"op": "resample", "rate": 16000}));
    assert_eq!((shown(&s).sample_rate, shown(&s).frames()), (16000, 26000));
    run(&mut s, "audio.op", json!({"op": "loudness", "lufs": -20}));
    let level = run(&mut s, "audio.measure", json!({}));
    assert!((level["lufs"].as_f64().unwrap() + 20.0).abs() < 0.3, "{level}");
    run(&mut s, "audio.op", json!({"op": "silence", "from": 24000, "to": 26000}));
    run(&mut s, "audio.op", json!({"op": "trimSilence", "db": -40}));
    assert!(shown(&s).frames() <= 24000);
    for bad in [
        json!({"op": "stretch"}),
        json!({"op": "pitch", "semitones": "up"}),
        json!({"op": "resample"}),
        json!({"op": "repair", "from": 0, "to": 9000}),
        json!({"op": "fadeIn", "curve": "wobbly"}),
        json!({"op": "stretch", "ratio": 2, "quality": "lumpy"}),
    ] {
        assert!(s.execute("audio.op", &bad).is_err(), "{bad}");
    }
    assert_eq!(s.view.audio_editor.edits, ["draw", "Insert silence", "Stretch", "Pitch", "Resample", "Loudness", "Silence", "Trim silence"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_effect_renders_over_the_selection_with_its_tail_now_or_as_a_job() {
    let (mut s, dir, _) = session("effect");
    let original = shown(&s);
    // A delay as the mixer would play it, rung on for a second past a selection of silence.
    run(&mut s, "audio.op", json!({"op": "silence", "from": 2000, "to": 8000}));
    run(&mut s, "mixer.addEffect", json!({"insert": 1, "kind": "delay"}));
    run(&mut s, "audio.op", json!({"op": "effect", "insert": 1, "slot": 0, "from": 0, "to": 2000, "tail": 0.5}));
    let echoed = shown(&s);
    assert_eq!(echoed.frames(), 8000);
    assert!(echoed.channels[0][2500..6000].iter().any(|x| x.abs() > 0.01), "the echoes ring on over what follows");
    assert_eq!(s.view.audio_editor.edits.last().map(String::as_str), Some("Effect: Delay"));

    // In the background: a job with progress, placed when it is done.
    run(&mut s, "audio.revert", json!({}));
    let started = run(&mut s, "audio.op", json!({"op": "effect", "kind": "reverb", "background": true, "from": 0, "to": 4000}));
    assert!(started["job"].as_u64().is_some() && s.jobs().len() == 1, "{started}");
    assert_eq!(shown(&s), original, "nothing changes before it is done");
    while !s.jobs().is_empty() {
        s.poll_jobs();
    }
    assert!(s.jobs.finished.last().unwrap().result.is_ok(), "{:?}", s.jobs.finished);
    assert_ne!(shown(&s), original);
    // Edited meanwhile, the sample is not what the render was made of: it is not placed.
    run(&mut s, "audio.op", json!({"op": "effect", "kind": "chorus", "preset": "", "background": true}));
    run(&mut s, "audio.op", json!({"op": "reverse"}));
    while !s.jobs().is_empty() {
        s.poll_jobs();
    }
    assert!(s.jobs.finished.last().unwrap().result.is_err());
    for bad in [
        json!({"op": "effect"}),
        json!({"op": "effect", "kind": "sampler"}),
        json!({"op": "effect", "insert": 9, "slot": 0}),
        json!({"op": "effect", "kind": "reverb", "preset": "No such"}),
    ] {
        assert!(s.execute("audio.op", &bad).is_err(), "{bad}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_effect_renders_at_a_rate_far_outside_the_usual() {
    let mut s = Session::default();
    s.add_sample("odd.wav", AudioBuffer { sample_rate: 1, channels: vec![vec![0.5; 100]] });
    let plugin = Plugin { sample: "odd.wav".into(), ..Plugin::new(PluginKind::Sampler) };
    let i = s.edit().add_channel(Channel { plugin, ..Channel::default() });
    run(&mut s, "audio.edit", json!({"channel": i}));
    for kind in ["convolution", "reverb"] {
        let refused = s.execute("audio.op", &json!({"op": "effect", "kind": kind, "from": 0, "to": 100}));
        assert!(matches!(&refused, Err(crate::Error::BadParam(m)) if m.contains("1 Hz")), "{refused:?}");
    }
    assert_eq!(shown(&s).sample_rate, 1);

    // Nor at a rate an effect's impulse response would take megabytes of filter to reach.
    let mut s = Session::default();
    s.add_sample("clip.wav", AudioBuffer { sample_rate: 4001, channels: vec![vec![0.5; 100]] });
    s.add_sample("far.wav", AudioBuffer { sample_rate: 384_000, channels: vec![vec![0.5; 100]] });
    let plugin = Plugin { sample: "clip.wav".into(), ..Plugin::new(PluginKind::Sampler) };
    let i = s.edit().add_channel(Channel { plugin, ..Channel::default() });
    run(&mut s, "audio.edit", json!({"channel": i}));
    run(&mut s, "mixer.addEffect", json!({"insert": 1, "kind": "convolution"}));
    run(&mut s, "mixer.effect", json!({"insert": 1, "slot": 0, "sample": "far.wav"}));
    let refused = s.execute("audio.op", &json!({"op": "effect", "insert": 1, "slot": 0, "from": 0, "to": 100}));
    assert!(matches!(&refused, Err(crate::Error::BadParam(m)) if m.contains("far.wav")), "{refused:?}");
    run(&mut s, "mixer.effect", json!({"insert": 1, "slot": 0, "sample": ""}));
    run(&mut s, "audio.op", json!({"op": "effect", "insert": 1, "slot": 0, "from": 0, "to": 100}));
}

#[test]
fn the_envelope_and_the_markers_ride_along_and_markers_make_pads() {
    let (mut s, dir, i) = session("marks");
    run(&mut s, "audio.envelope", json!({"points": [[0, 0], [8000, -60], [4000, -6.0206]]}));
    run(&mut s, "audio.marker", json!({"at": 2000}));
    run(&mut s, "audio.marker", json!({"at": 6000}));
    run(&mut s, "audio.op", json!({"op": "delete", "from": 0, "to": 1000}));
    assert_eq!((&s.view.audio_editor.markers[..], s.view.audio_editor.envelope[1].0), (&[1000, 5000][..], 3000));
    run(&mut s, "audio.undo", json!({}));
    assert_eq!(s.view.audio_editor.markers, [2000, 6000], "an undo puts them back");
    run(&mut s, "audio.redo", json!({}));
    assert_eq!(s.view.audio_editor.markers, [1000, 5000]);
    // Heard and applied under the envelope: half as loud where it says -6 dB.
    let before = shown(&s);
    run(&mut s, "audio.commit", json!({}));
    let file = s.project.channels[i].plugin.sample.clone();
    let written = s.sample(&file).unwrap().clone();
    assert!((written.channels[0][3000] - before.channels[0][3000] * 0.5).abs() < 2e-3 && s.view.audio_editor.envelope.is_empty());

    // The stretches between markers become pads of a new kit, on the file.
    let made = run(&mut s, "audio.markersToPads", json!({}));
    let kit = &s.project.channels[made["channel"].as_u64().unwrap() as usize].plugin;
    assert_eq!((made["pads"].as_u64(), kit.kind, kit.samples.len()), (Some(3), PluginKind::DrumPads, 3));
    let region = |pad: usize| (kit.get(pad * drum_pads::STRIDE + drum_pads::START), kit.get(pad * drum_pads::STRIDE + drum_pads::END));
    assert_eq!((region(0), region(1).0, region(2).1), ((0.0, 1000.0 / 7000.0), 1000.0 / 7000.0, 1.0));
    run(&mut s, "audio.marker", json!({"remove": 0}));
    run(&mut s, "audio.marker", json!({"clear": true}));
    assert!(s.execute("audio.markersToPads", &json!({})).is_err() && s.execute("audio.marker", &json!({"remove": 4})).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_tempo_of_a_loop_is_found_and_set_as_the_samplers_and_a_selection_is_measured() {
    let (mut s, dir, i) = session("tempo");
    // Four seconds at 8 kHz of clicks at 120 BPM, a weaker one between.
    let mut x = vec![0.0f32; 32000];
    for n in 0..16 {
        let level = if n % 2 == 0 { 0.9 } else { 0.4 };
        for (t, v) in x.iter_mut().skip(n * 2000).take(300).enumerate() {
            *v = level * (-(t as f32) / 40.0).exp() * if t % 2 == 0 { 1.0 } else { -1.0 };
        }
    }
    s.add_sample("beat.wav", AudioBuffer { sample_rate: 8000, channels: vec![x] });
    s.edit().channels[i].plugin.sample = "beat.wav".into();
    run(&mut s, "audio.edit", json!({"channel": i}));
    let found = run(&mut s, "audio.tempo", json!({"set": true}));
    let bpm = found["bpm"].as_f64().unwrap();
    assert!((bpm - 120.0).abs() < 1.0 && s.view.audio_editor.tempo == Some(bpm), "{found}");
    assert_eq!(s.project.channels[i].plugin.get(sampler::TEMPO), bpm as f32);
    assert_eq!(s.history().0.last(), Some(&"Detect tempo"));
    assert!(s.execute("audio.tempo", &json!({"from": 0, "to": 100})).is_err(), "no beat in a click's worth");
    let level = run(&mut s, "audio.measure", json!({"from": 0, "to": 300}));
    assert!((level["peak"].as_f64().unwrap() - 20.0 * 0.9f64.log10()).abs() < 0.01 && level["rms"].as_f64().unwrap() < -3.0, "{level}");
    assert_eq!(run(&mut s, "audio.measure", json!({"from": 30000, "to": 30000}))["lufs"], Value::Null);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_is_processed_into_another_and_its_files_are_never_written_over() {
    let dir = std::env::temp_dir().join(format!("loopcraft-batch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.join("loops");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    let tone = |rate: u32, level: f32| {
        let mut x: Vec<f32> = (0..rate as usize).map(|n| (n as f32 * 0.07).sin() * level).collect();
        x[..rate as usize / 10].fill(0.0);
        loopcraft_audiofile::encode_wav(&AudioBuffer { sample_rate: rate, channels: vec![x.clone(), x] }, loopcraft_audiofile::WavFormat::Float32)
    };
    std::fs::write(folder.join("a.wav"), tone(44100, 0.2)).unwrap();
    std::fs::write(folder.join("b.wav"), tone(22050, 0.5)).unwrap();
    std::fs::write(folder.join("broken.wav"), b"RIFF nonsense").unwrap();
    std::fs::write(folder.join("notes.txt"), b"not audio").unwrap();
    let originals: Vec<Vec<u8>> = ["a.wav", "b.wav"].iter().map(|f| std::fs::read(folder.join(f)).unwrap()).collect();
    let mut s = Session::default();
    let path = folder.to_str().unwrap();
    let ops = json!([{"op": "trimSilence"}, "mono", {"op": "resample", "rate": 48000}, {"op": "normalize", "db": -1}]);
    let done = run(&mut s, "audio.batch", json!({"folder": path, "ops": ops}));
    let out = dir.join("loops processed");
    assert_eq!((done["count"].as_u64(), done["files"].as_array().unwrap().len(), done["skipped"].as_array().unwrap().len()), (Some(3), 2, 1), "{done}");
    for name in ["a.wav", "b.wav"] {
        let audio = loopcraft_audiofile::decode(std::fs::read(out.join(name)).unwrap(), Some("wav")).unwrap();
        assert_eq!((audio.sample_rate, audio.channels.len()), (48000, 1));
        assert!((audio.peak() - loopcraft_dsp::db_to_gain(-1.0)).abs() < 0.01 && audio.channels[0][0].abs() > 1e-4, "{name}: trimmed and normalised");
    }
    assert_eq!(["a.wav", "b.wav"].map(|f| std::fs::read(folder.join(f)).unwrap()).to_vec(), originals, "the originals are as they were");
    // Again: new names beside the first ones, in the background, a file a step.
    s.jobs.sliced = true;
    run(&mut s, "audio.batch", json!({"folder": path, "ops": ["reverse"], "background": true}));
    assert_eq!(s_progress(&s), Some(0.0));
    s.poll_jobs();
    assert!(s_progress(&s).is_some_and(|p| p > 0.0 && p < 1.0));
    while !s.jobs().is_empty() {
        s.poll_jobs();
    }
    assert!(out.join("a 2.wav").is_file() && out.join("b 2.wav").is_file());
    // Cancelled, it takes back what it wrote.
    run(&mut s, "audio.batch", json!({"folder": path, "ops": ["mono"], "background": true, "out": dir.join("halfway").to_str().unwrap()}));
    s.poll_jobs();
    s.poll_jobs();
    run(&mut s, "job.cancel", json!({}));
    assert!(!dir.join("halfway").exists());
    // The dialog's choices stand in for ops; the folder itself, a selection's edit, a folder without audio are refused.
    s.view.audio_editor.batch = Some(crate::audioedit::Batch { rate: 8000, ..crate::audioedit::Batch::new(path) });
    let dialog = run(&mut s, "audio.batch", json!({}));
    assert_eq!((dialog["files"].as_array().unwrap().len(), s.view.audio_editor.batch.is_none()), (2, true));
    for bad in [
        json!({"folder": path, "out": path, "ops": ["mono"]}),
        json!({"folder": path, "ops": ["trim"]}),
        json!({"folder": path, "ops": []}),
        json!({"folder": path, "ops": [{"op": "polish"}]}),
        json!({"folder": folder.join("sub").to_str().unwrap(), "ops": ["mono"]}),
        json!({"folder": dir.join("nowhere").to_str().unwrap(), "ops": ["mono"]}),
        json!({"ops": ["mono"]}),
    ] {
        assert!(s.execute("audio.batch", &bad).is_err(), "{bad}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn s_progress(s: &Session) -> Option<f32> {
    s.jobs().first().map(|job| job.progress)
}

#[test]
fn hostile_parameters_change_nothing_and_never_panic() {
    let (mut s, dir, _) = session("hostile");
    let before = shown(&s);
    for bad in [
        json!(5),
        json!([1, 2]),
        json!({"op": 3}),
        json!({"op": "insertSilence", "secs": 1e300}),
        json!({"op": "gain", "db": f64::MAX}),
        json!({"op": "draw", "from": -5, "values": "loud"}),
        json!({"op": "effect", "kind": "reverb", "tail": -1, "from": 5, "to": 5}),
    ] {
        let _ = s.execute("audio.op", &bad);
        let _ = s.execute("audio.envelope", &bad);
        let _ = s.execute("audio.marker", &bad);
        let _ = s.execute("audio.batch", &bad);
    }
    // (A gain of the largest number is held to the most a gain goes; that was an edit.)
    assert!(shown(&s).channels.iter().flatten().all(|x| x.is_finite() && x.abs() <= 1.0));
    run(&mut s, "audio.revert", json!({}));
    assert_eq!(shown(&s), before);
    let _ = std::fs::remove_dir_all(&dir);
}
