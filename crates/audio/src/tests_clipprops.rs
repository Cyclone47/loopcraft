use super::*;
use loopcraft_project::{AudioProps, Channel, Clip, Plugin, PluginKind};

const RATE: usize = 8000;

/// A four-second audio clip of `sample` at 60 BPM (a beat is a second), played as `audio` asks.
pub(super) fn song(sample: Vec<f32>, audio: AudioProps) -> (Arc<Project>, Arc<SampleBank>) {
    let mut p = Project { tempo: 60.0, ..Project::default() };
    let mut plugin = Plugin::new(PluginKind::Sampler);
    plugin.sample = "take".into();
    let ch = p.add_channel(Channel { plugin, volume: 1.0, ..Channel::default() }).unwrap();
    let source = ClipSource::Audio { channel: p.channels[ch].id };
    p.clips.push(Clip { track: 0, start: 0, len: PPQ * 4, offset: 0, source, muted: false, group: 0, audio });
    let mut bank = SampleBank::new();
    bank.insert("take".into(), Arc::new(AudioBuffer { sample_rate: RATE as u32, channels: vec![sample] }));
    (Arc::new(p), Arc::new(bank))
}

fn play(sample: Vec<f32>, audio: AudioProps) -> Vec<f32> {
    let (project, bank) = song(sample, audio);
    render_offline(project, bank, RATE as u32, PlayMode::Song, 0.0).channels.swap_remove(0)
}

fn steady() -> Vec<f32> {
    vec![0.5; RATE * 4]
}

#[test]
fn a_clip_gain_scales_the_clip() {
    let plain = play(steady(), AudioProps::default());
    let quiet = play(steady(), AudioProps { gain: -6.0206, ..AudioProps::default() });
    let loud = play(steady(), AudioProps { gain: 6.0206, ..AudioProps::default() });
    for at in [10, RATE, RATE * 3] {
        assert!(
            (plain[at] - 0.5).abs() < 1e-3 && (quiet[at] - 0.25).abs() < 1e-3 && (loud[at] - 1.0).abs() < 1e-3,
            "{at}: {} {} {}",
            plain[at],
            quiet[at],
            loud[at]
        );
    }
    // A gain no file should hold is held to the range, and the master to full scale.
    let absurd = play(steady(), AudioProps { gain: 900.0, ..AudioProps::default() });
    assert!(absurd.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
}

#[test]
fn clip_fades_shape_the_envelope_without_a_step() {
    // In over the first second, out over the last two.
    let faded = AudioProps { fade_in: PPQ, fade_out: PPQ * 2, ..AudioProps::default() };
    let out = play(steady(), faded);
    let near = |at: usize, want: f32| assert!((out[at] - want).abs() < 2e-3, "frame {at}: {} is not {want}", out[at]);
    near(0, 0.0);
    near(RATE / 2, 0.25);
    near(RATE, 0.5);
    near(RATE * 3 / 2, 0.5);
    near(RATE * 3, 0.25);
    near(RATE * 4 - 1, 0.0);
    let step = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(step < 1e-3, "the ramps are click-free: {step}");

    // Playback that starts inside the clip is as far into the fade as the clip is.
    let (project, bank) = song(steady(), faded);
    let mut r = Renderer::new(project, bank, RATE as f32);
    r.mode = PlayMode::Song;
    r.seek(f64::from(PPQ) / 2.0);
    r.play();
    let mut block = [0.0f32; 64];
    r.render(&mut block);
    // Read past the sampler envelope's half-millisecond attack.
    assert!((block[40] - 0.25).abs() < 2e-3, "{}", block[40]);
}

#[test]
fn a_reversed_clip_plays_the_mirror_image() {
    let ramp: Vec<f32> = (0..RATE * 4).map(|i| i as f32 / (RATE * 8) as f32).collect();
    let forwards = play(ramp.clone(), AudioProps::default());
    let backwards = play(ramp.clone(), AudioProps { reversed: true, ..AudioProps::default() });
    let last = ramp.len() - 1;
    // (Past the sampler envelope's half-millisecond attack.)
    for at in [8, 100, RATE, RATE * 3, last - 100] {
        assert!((forwards[at] - ramp[at]).abs() < 1e-3, "forwards at {at}: {}", forwards[at]);
        assert!((backwards[at] - ramp[last - at]).abs() < 1e-3, "backwards at {at}: {} is not {}", backwards[at], ramp[last - at]);
    }
    // Reversed with a fade in: the loud end of the ramp comes first, and comes in from nothing.
    let both = play(ramp, AudioProps { reversed: true, fade_in: PPQ, ..AudioProps::default() });
    assert!(both[0].abs() < 1e-3 && (both[RATE * 2] - backwards[RATE * 2]).abs() < 1e-3);
}
