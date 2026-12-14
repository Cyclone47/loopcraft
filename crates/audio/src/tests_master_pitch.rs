//! The master pitch: every instrument's notes move by it (audio clips keep the pitch they were
//! recorded at), a change bends held notes without a click, at 0 a render is what it was to the
//! bit, and a warm renderer still allocates nothing while it moves.

use std::f64::consts::TAU;

use loopcraft_project::{Channel, Clip, Plugin, PluginKind, osc3, sampler};

use super::tests::{biggest_step, kit};
use super::tests_realtime::{OFFLINE, PINNED, busy};
use super::voice::Voice;
use super::*;

const SR: u32 = 48000;
/// A4: the key the sines below sound at 440 Hz.
const A4: u8 = 69;

/// `secs` of a sine at `hz`, at half scale.
fn sine(hz: f64, secs: f64) -> Arc<AudioBuffer> {
    let frames = (secs * f64::from(SR)) as usize;
    Arc::new(AudioBuffer { sample_rate: SR, channels: vec![(0..frames).map(|i| (TAU * hz * i as f64 / f64::from(SR)).sin() as f32 * 0.5).collect()] })
}

/// The frequency of the sine in `x`, from its rising zero crossings (each placed between its two frames).
fn hz(x: &[f32], sr: f32) -> f32 {
    let ups: Vec<f32> = x.windows(2).enumerate().filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0).map(|(i, w)| i as f32 + w[0] / (w[0] - w[1])).collect();
    assert!(ups.len() > 10, "{} crossings", ups.len());
    (ups.len() - 1) as f32 * sr / (ups[ups.len() - 1] - ups[0])
}

/// How far `got` is from `want`, in cents.
fn cents_off(got: f32, want: f32) -> f32 {
    (1200.0 * (got / want).log2()).abs()
}

/// A project of one channel holding a sine at 440 Hz on A4: a Triple Osc of one sine oscillator,
/// or a sampler playing a recorded one with its root on A4. Its channel's index, and the bank.
fn project(kind: PluginKind, cents: f32) -> (Project, usize, Arc<SampleBank>) {
    let mut plugin = Plugin::new(kind);
    let mut bank = SampleBank::new();
    if kind == PluginKind::TripleOsc {
        // Osc 1 alone (osc 3 is silent by default), as a sine.
        assert!(plugin.set(osc3::WAVE, 0.0) && plugin.set(osc3::OSC_STRIDE + osc3::LEVEL, 0.0));
    } else {
        plugin.sample = "sine".into();
        assert!(plugin.set(sampler::ROOT, f32::from(A4)));
        bank.insert("sine".into(), sine(440.0, 4.0));
    }
    let mut p = Project { channels: Vec::new(), master_pitch: cents, ..Project::default() };
    let ch = p.add_channel(Channel { plugin, insert: 1, ..Channel::default() }).unwrap();
    (p, ch, Arc::new(bank))
}

/// A renderer of `p` holding A4 on channel `ch`.
fn holding(p: &Project, ch: usize, bank: &Arc<SampleBank>) -> Renderer {
    let mut r = Renderer::new(Arc::new(p.clone()), bank.clone(), SR as f32);
    r.note_on(ch, A4, 0.8);
    r
}

/// The left side of the next `blocks` blocks of 256 frames; `between` runs before each.
fn play(r: &mut Renderer, blocks: usize, mut between: impl FnMut(&mut Renderer, usize)) -> Vec<f32> {
    let mut buf = [0.0f32; 512];
    let mut out = Vec::with_capacity(blocks * 256);
    for block in 0..blocks {
        between(r, block);
        r.render(&mut buf);
        out.extend(buf.as_chunks::<2>().0.iter().map(|f| f[0]));
    }
    out
}

#[test]
fn an_octave_up_doubles_a_sine_and_seven_hundred_cents_down_is_a_fifth_below() {
    for kind in [PluginKind::TripleOsc, PluginKind::Sampler] {
        for (cents, want) in [(0.0, 440.0), (1200.0, 880.0), (-700.0, 440.0 * 2f32.powf(-7.0 / 12.0))] {
            let (p, ch, bank) = project(kind, cents);
            // Half a second, past the attack.
            let x = play(&mut holding(&p, ch, &bank), 94, |_, _| {});
            let got = hz(&x[4800..], SR as f32);
            assert!(cents_off(got, want) < 0.1, "{kind:?} at {cents} cents: {got} Hz, not {want}");
        }
    }
}

#[test]
fn every_instrument_that_plays_notes_follows_it() {
    // The Drum Pads, a SoundFont and the Slicer, voice by voice: a pad playing a sine of 480 Hz,
    // the kit's font (a looped sine of 100 Hz on key 60), and the kit's ramp cut into slices.
    let mut pads = Plugin::new(PluginKind::DrumPads);
    assert!(pads.set_pad(0, "sine"));
    let mut bank = kit();
    bank.insert("sine".into(), sine(480.0, 1.0));
    let font = Plugin { sample: "kit".into(), ..Plugin::new(PluginKind::SoundFont) };
    let slicer = Plugin { sample: "kit".into(), ..Plugin::new(PluginKind::Slicer) };
    let voice = |plugin: &Plugin, sr: f32, key: u8| {
        Voice::new(0, &Channel { plugin: plugin.clone(), ..Channel::default() }, &bank, None, sr, key, 1.0, 0.0, 0, f64::INFINITY, 0.0).unwrap()
    };
    for (name, plugin, sr, base) in [("Drum Pads", &pads, SR as f32, 480.0), ("SoundFont", &font, 44100.0, 100.0)] {
        for cents in [1200.0f32, -700.0] {
            let speed = (cents / 1200.0).exp2();
            let mut v = voice(plugin, sr, 60);
            let x: Vec<f32> = std::iter::from_fn(|| v.next_at(speed)).map(|(l, _)| l).take(sr as usize / 5).collect();
            let got = hz(&x, sr);
            assert!(cents_off(got, base * speed) < 0.1, "{name} at {cents} cents: {got} Hz, not {}", base * speed);
        }
    }
    // A slice of 1000 frames is over in 500 an octave up.
    let mut v = voice(&slicer, 44100.0, 61);
    assert_eq!(std::iter::from_fn(|| v.next_at(2.0)).count(), 500);
}

#[test]
fn audio_clips_keep_the_pitch_they_were_recorded_at() {
    let (mut p, ch, bank) = project(PluginKind::Sampler, 0.0);
    let channel = p.channels[ch].id;
    p.clips.push(Clip { track: 0, start: 0, len: 384, offset: 0, source: ClipSource::Audio { channel }, muted: false, group: 0, audio: Default::default() });
    let render = |cents: f32| render_offline(Arc::new(Project { master_pitch: cents, ..p.clone() }), bank.clone(), SR, PlayMode::Song, 0.0);
    let (as_recorded, moved) = (render(0.0), render(700.0));
    assert!(as_recorded.peak() > 0.1);
    assert_eq!(fingerprint(&moved), fingerprint(&as_recorded));
}

#[test]
fn at_no_master_pitch_a_render_is_what_it_was_to_the_bit() {
    // The busy song of the realtime tests, its fingerprint taken before there was a master pitch.
    for cents in [0.0, -0.0] {
        let (mut project, bank) = busy();
        Arc::make_mut(&mut project).master_pitch = cents;
        let out = render_offline(project, bank, 24000, PlayMode::Song, 1.0);
        assert!(out.peak() > 0.05);
        assert!(!PINNED || fingerprint(&out) == OFFLINE, "{cents} cents: {:#018x}", fingerprint(&out));
    }
}

#[test]
fn a_sweep_bends_held_notes_without_a_click() {
    for kind in [PluginKind::TripleOsc, PluginKind::Sampler] {
        let (mut p, ch, bank) = project(kind, 0.0);
        let mut r = holding(&p, ch, &bank);
        // Up an octave in half a second, down two in the next second, back in the last half,
        // as a hand turns the knob: a new value every block (as a drag sends it).
        let blocks = 2 * SR as usize / 256;
        let x = play(&mut r, blocks, |r, block| {
            p.master_pitch = 1200.0 * (TAU * block as f64 / blocks as f64).sin() as f32;
            r.set_project(Arc::new(p.clone()));
        });
        // A sine of amplitude a at f Hz moves at most a * 2π f / rate from one frame to the
        // next; the sweep never goes above 880 Hz. Past the envelope's decay:
        let held = &x[SR as usize / 2..];
        let a = held.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let most = a * std::f32::consts::TAU * 880.0 / SR as f32;
        assert!(a > 0.05 && biggest_step(held) <= most * 1.02, "{kind:?}: a step of {} where a sine moves {most} at most", biggest_step(held));
    }
}

#[test]
fn a_warm_renderer_allocates_nothing_while_the_master_pitch_moves() {
    let (mut p, ch, bank) = project(PluginKind::TripleOsc, 350.0);
    let mut r = holding(&p, ch, &bank);
    play(&mut r, 100, |_, _| {});
    let warm = (r.load.allocations, r.held());
    let x = play(&mut r, 200, |r, block| {
        // Staged off the renderer as the session does it, swapped in, and what it replaced let go after.
        p.master_pitch = (block as f32 * 37.0) % 2400.0 - 1200.0;
        let staged = r.basis().stage(Arc::new(p.clone()));
        drop(r.install(staged));
    });
    assert!(x.iter().all(|s| s.is_finite() && s.abs() <= 1.0) && x.iter().any(|s| s.abs() > 0.05));
    assert_eq!((r.load.allocations, r.held()), warm);
}
