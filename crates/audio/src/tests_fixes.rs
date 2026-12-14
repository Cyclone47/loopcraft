//! Regression tests for fixes to what the renderer plays.

use super::tests_clipprops::song;
use super::*;
use loopcraft_project::AudioProps;

const RATE: usize = 8000;

/// A four-second ramp played by a clip that shows `len` ticks of it from `offset` on (a beat is a second).
fn trimmed(ramp: &[f32], offset: Tick, len: Tick, reversed: bool) -> Vec<f32> {
    let (mut project, bank) = song(ramp.to_vec(), AudioProps { reversed, ..AudioProps::default() });
    let clip = &mut Arc::make_mut(&mut project).clips[0];
    (clip.offset, clip.len) = (offset, len);
    render_offline(project, bank, RATE as u32, PlayMode::Song, 0.0).channels.swap_remove(0)
}

#[test]
fn a_trimmed_reversed_clip_plays_what_it_shows_backwards() {
    let ramp: Vec<f32> = (0..RATE * 4).map(|i| i as f32 / (RATE * 8) as f32).collect();
    let near = |what: &str, got: f32, want: f32| assert!((got - want).abs() < 1e-3, "{what}: {got} is not {want}");
    // The second and third second of the four: forwards from one second in, reversed back from three.
    let (forwards, backwards) = (trimmed(&ramp, PPQ, PPQ * 2, false), trimmed(&ramp, PPQ, PPQ * 2, true));
    let last = RATE * 3 - 1;
    // (Past the sampler envelope's half-millisecond attack.)
    for at in [8, 100, RATE, RATE * 2 - 100] {
        near("forwards", forwards[at], ramp[RATE + at]);
        near("backwards", backwards[at], ramp[last - at]);
    }
    // A clip that reaches past the end of the sample shows one second of it: that second plays
    // backwards from the clip's start, and then the clip is as silent as it is forwards.
    let (forwards, backwards) = (trimmed(&ramp, PPQ * 3, PPQ * 2, false), trimmed(&ramp, PPQ * 3, PPQ * 2, true));
    for at in [8, 100, RATE - 100] {
        near("forwards past the end", forwards[at], ramp[RATE * 3 + at]);
        near("backwards past the end", backwards[at], ramp[RATE * 4 - 1 - at]);
    }
    assert!(forwards[RATE + 400..].iter().chain(&backwards[RATE + 400..]).all(|s| s.abs() < 1e-3), "nothing plays past what the clip shows");
}

/// The pitch of a signal by its strongest autocorrelation lag near `expect` Hz, in cents off it.
fn cents_off(x: &[f32], rate: f32, expect: f32) -> f32 {
    let score = |lag: usize| x.iter().zip(&x[lag..]).map(|(a, b)| f64::from(a * b)).sum::<f64>();
    let centre = (rate / expect).round() as usize;
    let best = (centre - 3..=centre + 3).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(centre);
    // A parabola through the peak and its neighbours finds the lag between samples.
    let (l, m, r) = (score(best - 1), score(best), score(best + 1));
    let lag = best as f64 + 0.5 * (l - r) / (l - 2.0 * m + r);
    (1200.0 * (f64::from(rate) / lag / f64::from(expect)).log2()) as f32
}

#[test]
fn the_plucked_string_plays_in_tune() {
    for (key, damp) in [(48, 0.3), (60, 0.3), (72, 0.3), (84, 0.3), (72, 0.0), (72, 1.0)] {
        let mut p = Project::default();
        let plugin = loopcraft_project::Plugin::new(loopcraft_project::PluginKind::Pluck);
        let ch = p.add_channel(loopcraft_project::Channel { plugin, ..Default::default() }).unwrap();
        p.channels[ch].plugin.set(1, damp);
        let id = p.channels[ch].id;
        p.patterns[0].notes = [(id, vec![loopcraft_project::Note { key, len: PPQ * 4, ..Default::default() }])].into();
        let out = render_offline(Arc::new(p), Arc::new(SampleBank::new()), 48000, PlayMode::Pattern(0), 0.0);
        let cents = cents_off(&out.channels[0][4800..28800], 48000.0, loopcraft_dsp::note_hz(f32::from(key) - 60.0));
        assert!(cents.abs() < 4.0, "key {key} at damping {damp}: {cents} cents off");
    }
}

#[test]
fn a_short_clip_of_a_one_shot_sampler_ends_with_the_clip() {
    // A steady tone four seconds long, shown for a quarter of a second by a clip from its start.
    let tone: Vec<f32> = (0..RATE * 4).map(|i| (i as f32 * 0.3).sin() * 0.5).collect();
    let (mut project, bank) = song(tone, AudioProps::default());
    {
        let p = Arc::make_mut(&mut project);
        p.channels[0].plugin.set(loopcraft_project::sampler::ONE_SHOT, 1.0);
        p.clips[0].len = PPQ / 4;
        // A later clip keeps the song going, so what rings after the first would be heard.
        let mut far = p.clips[0].clone();
        far.start = PPQ * 3;
        p.clips.push(far);
    }
    let out = render_offline(project, bank, RATE as u32, PlayMode::Song, 0.0).channels.swap_remove(0);
    let level = |from: usize, to: usize| out[from..to].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(level(0, RATE / 5) > 0.2, "the clip sounds");
    assert!(level(RATE / 2, RATE * 2) < 1e-3, "and is over with its end: {}", level(RATE / 2, RATE * 2));
}
