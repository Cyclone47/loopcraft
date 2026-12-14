//! Slicer commands: a sliced sample laid out as notes, one per slice where the slice sits in the
//! sample, so a chopped loop first plays back as itself and can then be rearranged.

use loopcraft_audio::{SLICE_KEYS, slices, ticks_to_secs};
use loopcraft_project::{MAX_TICK, Note, Plugin, PluginKind, ROOT_KEY};
use serde_json::{Value, json};

use crate::commands::{Command, cmd, index, missing, notes_mut};
use crate::{Error, Result, Session};

pub const COMMANDS: &[Command] =
    &[cmd("slicer.toPattern", "Slices to pattern", "", "", "channel? (selected), pattern? (selected; the channel's notes in it are replaced)", to_pattern)];

impl Session {
    /// The frames (end exclusive) of every playable slice of a Slicer's sample: slice `n` is on key
    /// `ROOT_KEY + n`. Empty for another plugin, and while the sample is not loaded.
    pub fn slice_frames(&self, plugin: &Plugin) -> Vec<(usize, usize)> {
        let Some((audio, slicing)) = slices(plugin, &self.bank).filter(|_| plugin.kind == PluginKind::Slicer) else { return Vec::new() };
        (0..SLICE_KEYS).map_while(|n| slicing.bounds(audio.frames(), n)).collect()
    }
}

/// Replaces the channel's notes in the pattern with one per slice, placed and as long as the
/// slice is in the sample at the project tempo.
fn to_pattern(s: &mut Session, p: &Value) -> Result<Value> {
    let i = index(p, "channel", s.channel)?;
    let ch = s.project.channels.get(i).ok_or_else(|| missing("channel", i))?;
    let (frames, rate) = (s.slice_frames(&ch.plugin), s.sample(&ch.plugin.sample).map_or(0, |audio| audio.sample_rate));
    if frames.is_empty() || rate == 0 {
        return Err(Error::BadParam(format!("channel {i} is not a slicer with a loaded sample")));
    }
    // A transposed channel plays its slices faster or slower.
    let pitch = if ch.pitch.is_finite() { ch.pitch.clamp(-48.0, 48.0) } else { 0.0 };
    let per_tick = ticks_to_secs(&s.project, 1) * f64::from(rate) * 2f64.powf(f64::from(pitch) / 12.0);
    let tick = |frame: usize| (frame as f64 / per_tick).round().min(f64::from(MAX_TICK)) as u32;
    let notes: Vec<Note> = frames
        .iter()
        .zip(ROOT_KEY..)
        .map(|(&(from, to), key)| Note { start: tick(from), len: tick(to).saturating_sub(tick(from)).max(1), key, vel: 1.0, ..Note::default() })
        .collect();
    let (count, end) = (notes.len(), notes.last().map_or(0, |n| n.start + n.len));
    *notes_mut(s, p)? = notes;
    Ok(json!({"channel": i, "slices": count, "ticks": end}))
}

#[cfg(test)]
mod tests {
    use loopcraft_audio::{PlayMode, render_offline};
    use loopcraft_dsp::AudioBuffer;
    use loopcraft_project::slicer;

    use super::*;

    /// A session at 120 BPM whose selected channel is a Slicer, at full volume and without fades,
    /// on `audio`.
    fn session(audio: &AudioBuffer) -> Session {
        let mut s = Session::default();
        s.add_sample("loop", audio.clone());
        s.execute("transport.tempo", &json!({"bpm": 120})).unwrap();
        s.execute("channel.add", &json!({"kind": "slicer", "sample": "loop"})).unwrap();
        s.execute("channel.set", &json!({"volume": 1.0})).unwrap();
        s.execute("channel.param", &json!({"param": "fade", "value": 0})).unwrap();
        s
    }

    fn notes(s: &Session) -> Vec<(u32, u32, u8)> {
        let id = s.project.channels[s.channel].id;
        s.project.patterns[s.pattern].notes.get(&id).map_or(Vec::new(), |notes| notes.iter().map(|n| (n.start, n.len, n.key)).collect())
    }

    /// How alike two signals are (1 = the same but for their level), and the second's level over the first's.
    fn alike(a: &[f32], b: &[f32]) -> (f32, f32) {
        let dot = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f32>();
        (dot(a, b) / (dot(a, a) * dot(b, b)).sqrt(), (dot(b, b) / dot(a, a)).sqrt())
    }

    #[test]
    fn a_chopped_loop_plays_back_as_itself() {
        // Two seconds at 8 kHz: one bar at 120 BPM.
        let audio =
            AudioBuffer { sample_rate: 8000, channels: vec![(0..16000).map(|i| 0.4 * (i as f32 * 0.04).sin() + 0.3 * (i as f32 * 0.0063).sin()).collect()] };
        let mut s = session(&audio);
        let out = s.execute("slicer.toPattern", &json!({})).unwrap();
        assert_eq!((out["slices"].as_u64(), out["ticks"].as_u64()), (Some(16), Some(384)));
        assert_eq!(notes(&s), (0..16).map(|n| (n * 24, 24, 60 + n as u8)).collect::<Vec<_>>(), "sixteen slices of a bar are its sixteenths");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(notes(&s).is_empty(), "one undo step");
        s.execute("edit.redo", &json!({})).unwrap();
        let play = |s: &Session| render_offline(s.project.clone(), s.bank(), 8000, PlayMode::Pattern(s.pattern), 0.0);
        let (same, level) = alike(&audio.channels[0], &play(&s).channels[0][..16000]);
        assert!(same > 0.999 && (level - 1.0).abs() < 0.01, "likeness {same}, level {level}");
        // Held slices as long as their notes are the loop too; rearranged, it is another loop.
        s.execute("channel.param", &json!({"param": "play", "value": 1})).unwrap();
        assert!(alike(&audio.channels[0], &play(&s).channels[0][..16000]).0 > 0.99);
        let id = s.project.channels[s.channel].id;
        std::sync::Arc::make_mut(&mut s.project).patterns[0].notes.get_mut(&id).unwrap().iter_mut().for_each(|n| n.key = 135 - n.key);
        s.sync();
        assert!(alike(&audio.channels[0], &play(&s).channels[0][..16000]).0 < 0.5);

        // At half the tempo the slices sit half as many ticks apart, and an octave up, half again.
        s.execute("transport.tempo", &json!({"bpm": 60})).unwrap();
        s.execute("channel.param", &json!({"param": "slices", "value": 4})).unwrap();
        s.execute("slicer.toPattern", &json!({})).unwrap();
        assert_eq!(notes(&s), [(0, 48, 60), (48, 48, 61), (96, 48, 62), (144, 48, 63)]);
        s.execute("channel.set", &json!({"pitch": 12.0})).unwrap();
        s.execute("slicer.toPattern", &json!({"channel": s.channel, "pattern": 0})).unwrap();
        assert_eq!(notes(&s), [(0, 24, 60), (24, 24, 61), (48, 24, 62), (72, 24, 63)]);
    }

    #[test]
    fn transient_slices_land_on_the_hits() {
        // A beat at 120 BPM: hits on the first, second and fourth quarter, and a soft one between.
        let mut x = vec![0.0f32; 16000];
        for (frame, level) in [(0, 0.9), (4000, 0.9), (6000, 0.2), (12000, 0.8)] {
            for (t, sample) in x.iter_mut().skip(frame).take(400).enumerate() {
                *sample += level * (-(t as f32) / 60.0).exp() * if t % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        let mut s = session(&AudioBuffer { sample_rate: 8000, channels: vec![x] });
        s.execute("channel.param", &json!({"param": "mode", "value": 1})).unwrap();
        s.execute("slicer.toPattern", &json!({})).unwrap();
        assert_eq!(notes(&s), [(0, 96, 60), (96, 192, 61), (288, 96, 62)], "the soft hit is under the default sensitivity");
        s.execute("channel.param", &json!({"param": "sensitivity", "value": 1})).unwrap();
        s.execute("slicer.toPattern", &json!({})).unwrap();
        assert_eq!(notes(&s), [(0, 96, 60), (96, 48, 61), (144, 144, 62), (288, 96, 63)]);
        let plugin = &s.project.channels[s.channel].plugin;
        assert_eq!((plugin.get(slicer::MODE), s.slice_frames(plugin)), (1.0, vec![(0, 4000), (4000, 6000), (6000, 12000), (12000, 16000)]));
    }

    #[test]
    fn marker_slices_are_the_cue_points_of_the_file_else_its_transients() {
        // Two seconds at 8 kHz with hits on the first and third quarter, and three cue points
        // elsewhere: a file read from disk.
        let mut x = vec![0.0f32; 16000];
        for frame in [0, 8000] {
            for (t, sample) in x.iter_mut().skip(frame).take(400).enumerate() {
                *sample = 0.9 * (-(t as f32) / 60.0).exp() * if t % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        let audio = AudioBuffer { sample_rate: 8000, channels: vec![x] };
        let dir = std::env::temp_dir().join(format!("loopcraft-slicer-markers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (marked, plain) = (dir.join("marked.wav"), dir.join("plain.wav"));
        let wav = loopcraft_audiofile::encode_wav(&audio, loopcraft_audiofile::WavFormat::Pcm16);
        std::fs::write(&marked, loopcraft_audiofile::mark_wav(wav.clone(), &[2000, 6000, 12000]).unwrap()).unwrap();
        std::fs::write(&plain, wav).unwrap();

        let mut s = session(&audio);
        s.execute("channel.add", &json!({"kind": "slicer", "sample": marked.to_str().unwrap()})).unwrap();
        s.execute("channel.param", &json!({"param": "mode", "value": 2})).unwrap();
        let plugin = &s.project.channels[s.channel].plugin;
        assert_eq!(s.slice_frames(plugin), [(0, 2000), (2000, 6000), (6000, 12000), (12000, 16000)]);
        let out = s.execute("slicer.toPattern", &json!({})).unwrap();
        assert_eq!(out["slices"].as_u64(), Some(4));
        assert_eq!(notes(&s), [(0, 48, 60), (48, 96, 61), (144, 144, 62), (288, 96, 63)]);
        // The other modes do not look at the markers.
        s.execute("channel.param", &json!({"param": "mode", "value": 1})).unwrap();
        let transients = s.slice_frames(&s.project.channels[s.channel].plugin);
        assert_eq!(transients, [(0, 8000), (8000, 16000)]);

        // A file without markers is cut at its transients in Markers mode too.
        s.execute("channel.add", &json!({"kind": "slicer", "sample": plain.to_str().unwrap()})).unwrap();
        s.execute("channel.param", &json!({"param": "mode", "value": 2})).unwrap();
        assert_eq!(s.slice_frames(&s.project.channels[s.channel].plugin), transients);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn markers_past_the_last_key_join_the_last_slice_so_the_keys_play_the_whole_sample() {
        let audio = AudioBuffer { sample_rate: 8000, channels: vec![vec![0.25; 16000]] };
        let mut s = session(&audio);
        s.execute("channel.param", &json!({"param": "mode", "value": 2})).unwrap();
        let cut = |s: &mut Session, markers: usize| {
            s.add_marked_sample("loop", audio.clone(), (1..=markers).map(|n| n * 200).collect());
            s.slice_frames(&s.project.channels[s.channel].plugin)
        };
        // 67 markers inside: a slice on every key, the last from the last marker to the end.
        let all = cut(&mut s, SLICE_KEYS - 1);
        assert_eq!((all.len(), all.last().copied()), (SLICE_KEYS, Some((67 * 200, 16000))));
        // 68 and 70: the same 68 slices, the last running on over the markers it has no key for.
        for markers in [SLICE_KEYS, SLICE_KEYS + 2] {
            assert_eq!(cut(&mut s, markers), all, "{markers} markers");
        }
        s.execute("slicer.toPattern", &json!({})).unwrap();
        let written = notes(&s);
        let last = written.last().copied().unwrap();
        assert_eq!((written.len(), last.0 + last.1, last.2), (SLICE_KEYS, 384, 127), "the pattern plays the whole sample");
    }

    #[test]
    fn curves_and_controllers_drive_the_mode_between_the_two_choices_they_always_did() {
        use loopcraft_project::{AutoPoint, AutomationClip, Lfo, LfoShape, Target};
        let audio = AudioBuffer { sample_rate: 8000, channels: vec![vec![0.25; 16000]] };
        let mut s = session(&audio);
        // The sample has markers: whatever now reached the Markers mode would cut at them.
        s.add_marked_sample("loop", audio.clone(), vec![2000, 6000]);
        let (i, id) = (s.channel, s.project.channels[s.channel].id);
        let target = Target::ChannelParam { channel: id, param: slicer::MODE };
        let (equal, transients) = (16, vec![(0, 16000)]);
        let cuts_at = |s: &Session, level: f32| {
            let mut p = (*s.project).clone();
            p.apply_automation(&target, level);
            s.slice_frames(&p.channels[i].plugin)
        };
        // What a mixer controller hands on (its output, clamped), and every level a curve sets:
        // under half way is Equal parts, from there to the top Transients, never Markers.
        for level in [0.0, 0.25, 0.49] {
            assert_eq!(cuts_at(&s, level).len(), equal, "{level}");
        }
        for level in [0.5, 0.75, 1.0] {
            assert_eq!(cuts_at(&s, level), transients, "{level}");
        }
        // A curve at the top with a full-depth square LFO adding to it: clamped at its peak, as before.
        let point = |tick, value| AutoPoint { tick, value, ..AutoPoint::default() };
        let lfo = Lfo { on: true, shape: LfoShape::Square, depth: 1.0, ..Lfo::default() };
        let clip = AutomationClip { target: target.clone(), points: vec![point(0, 1.0)], lfo, ..AutomationClip::default() };
        let levels: Vec<f32> = (0..96).map(|tick| clip.value_at(f64::from(tick), s.project.tempo).unwrap()).collect();
        assert!(levels.contains(&1.0) && levels.contains(&0.5), "{levels:?}");
        assert!(levels.iter().all(|level| cuts_at(&s, *level) == transients));
        // A MIDI controller linked to the mode, at a quarter and at the top.
        s.execute("options.midiRemote", &json!({"on": true})).unwrap();
        s.execute("controller.link", &json!({"target": {"type": "channel-param", "channel": id, "param": slicer::MODE}, "cc": 20})).unwrap();
        for (value, mode) in [(0.25, 0.0), (1.0, 1.0)] {
            assert_eq!(s.execute("controller.input", &json!({"cc": 20, "value": value})).unwrap()["linked"], true);
            assert_eq!(s.project.channels[i].plugin.get(slicer::MODE), mode, "CC at {value}");
        }
        // Markers is chosen by hand.
        s.execute("channel.param", &json!({"param": "mode", "value": 2})).unwrap();
        assert_eq!(s.slice_frames(&s.project.channels[i].plugin).len(), 3);
    }

    #[test]
    fn what_cannot_be_sliced_is_an_error_and_changes_nothing() {
        let mut s = session(&AudioBuffer { sample_rate: 8000, channels: vec![vec![0.5; 800]] });
        s.add_sample("empty", AudioBuffer::default());
        s.add_sample("no rate", AudioBuffer { sample_rate: 0, channels: vec![vec![0.5; 800]] });
        for sample in ["empty", "no rate", "missing"] {
            s.execute("channel.add", &json!({"kind": "slicer", "sample": sample})).unwrap();
        }
        s.execute("channel.add", &json!({"kind": "sampler", "sample": "loop"})).unwrap();
        let (before, last) = (s.project.clone(), s.channel);
        for bad in [json!({"channel": 0}), json!({"channel": 99}), json!({"channel": -1}), json!({"channel": last - 4, "pattern": 9})] {
            assert!(s.execute("slicer.toPattern", &bad).is_err(), "{bad}");
        }
        for channel in last - 3..=last {
            assert!(s.execute("slicer.toPattern", &json!({"channel": channel})).is_err(), "channel {channel}");
        }
        // A sample that is not there has no slices, and neither has a sampler's.
        assert!([last - 1, last].iter().all(|&channel| s.slice_frames(&s.project.channels[channel].plugin).is_empty()));
        assert!(std::sync::Arc::ptr_eq(&before, &s.project));
        // A wild pitch in a hand-edited file is survived.
        std::sync::Arc::make_mut(&mut s.project).channels[last - 4].pitch = f32::NAN;
        assert!(s.execute("slicer.toPattern", &json!({"channel": last - 4})).is_ok());
    }
}
