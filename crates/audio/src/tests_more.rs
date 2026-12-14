//! The bass line synth, the drum machine, the convolution reverb, the pitch and frequency
//! shifters, the stereo imager and the spectrum analyser.

use super::*;
use loopcraft_project::{
    Channel, EffectSlot, Note, ParamDesc, Plugin, PluginKind, ROOT_KEY, STEP, analyser as an, bass_line as bass, convolution as cv, drum_machine as kit,
    freq_shifter as fs, imager as im, pitch_shifter as ps,
};

pub(super) const SR: f32 = 44100.0;

pub(super) fn plugin_with(kind: PluginKind, set: &[(usize, f32)]) -> Plugin {
    let mut plugin = Plugin::new(kind);
    for &(i, v) in set {
        assert!(plugin.set(i, v));
    }
    plugin
}

/// A voice of `plugin` at 44.1 kHz: `key` struck at `vel` and held, as left-side samples.
pub(super) fn voice_of(plugin: Plugin, key: u8, vel: f32, frames: usize) -> Vec<f32> {
    let ch = Channel { plugin, ..Channel::default() };
    let Some(mut v) = voice::Voice::new(0, &ch, &SampleBank::new(), None, SR, key, vel, 0.0, 0, f64::INFINITY, 0.0) else { return Vec::new() };
    std::iter::from_fn(|| v.next()).take(frames).map(|(l, _)| l).collect()
}

/// One bar of `notes` on a channel of `plugin` at 120 BPM and full volume, with nothing after it.
fn bar(plugin: Plugin, notes: Vec<Note>) -> AudioBuffer {
    let mut p = Project { tempo: 120.0, ..Project::default() };
    let ch = p.add_channel(Channel { plugin, volume: 1.0, ..Channel::default() }).unwrap();
    p.patterns[0].notes = [(p.channels[ch].id, notes)].into();
    render_offline(Arc::new(p), Arc::new(SampleBank::new()), 44100, PlayMode::Pattern(0), 0.0)
}

/// The left side between two times, as far as the audio goes.
fn span(buf: &AudioBuffer, from: f64, to: f64) -> &[f32] {
    let at = |secs: f64| ((secs * f64::from(buf.sample_rate)) as usize).min(buf.frames());
    &buf.channels[0][at(from)..at(to)]
}

pub(super) fn energy(x: &[f32]) -> f32 {
    x.iter().map(|s| s * s).sum()
}

pub(super) fn rms(x: &[f32]) -> f32 {
    (energy(x) / x.len().max(1) as f32).sqrt()
}

/// Rising zero crossings per second.
fn hz(x: &[f32]) -> f32 {
    x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 * SR / x.len() as f32
}

pub(super) fn sine(hz: f32, amp: f32, frames: usize) -> Vec<f32> {
    (0..frames).map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / SR).sin()).collect()
}

/// The amplitude of the sine at `hz` in `x` (Hann window, one bin of a DFT).
pub(super) fn level_at(x: &[f32], hz: f32) -> f32 {
    let n = x.len() as f64;
    let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, s)| {
        let windowed = f64::from(*s) * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n).cos());
        let (sin, cos) = (std::f64::consts::TAU * f64::from(hz) * i as f64 / f64::from(SR)).sin_cos();
        (re + windowed * cos, im + windowed * sin)
    });
    (4.0 * re.hypot(im) / n) as f32
}

/// `left` and `right` through one effect at 44.1 kHz and 120 BPM, in blocks, with nothing on the
/// sidechain bus and the impulse responses the effect asks for. Also hands back the chain.
fn through_sides(slot: EffectSlot, left: &[f32], right: &[f32]) -> ([Vec<f32>; 2], fx::FxChain) {
    let mut project = Project::default();
    project.mixer[1].effects = vec![slot];
    let impulses = Impulses::build(&project, &SampleBank::new(), SR, &Impulses::default());
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    let mut chain = fx::FxChain::default();
    for (l, r) in l.chunks_mut(500).zip(r.chunks_mut(500)) {
        chain.process(&project.mixer[1].effects, l, r, &Default::default(), &impulses, SR, 120.0);
    }
    ([l, r], chain)
}

/// `input` on both sides through `plugin`; the left side of what comes out.
pub(super) fn through(plugin: Plugin, input: &[f32]) -> Vec<f32> {
    let ([left, _], _) = through_sides(EffectSlot { plugin, ..EffectSlot::default() }, input, input);
    left
}

// ---- bass line synth ----

#[test]
fn bass_line_glides_on_a_slide_note_and_an_accent_is_louder_and_brighter() {
    // No resonance and no sweep: close to the bare tone, so its pitch can be counted.
    let plain = plugin_with(PluginKind::BassLine, &[(bass::RESONANCE, 0.0), (bass::ENV_MOD, 0.0), (bass::CUTOFF, 0.5), (bass::DRIVE, 0.0)]);
    let held = Note { key: 45, len: PPQ * 4, ..Note::default() };
    let slide = Note { key: 57, start: PPQ, len: PPQ, slide: true, ..Note::default() };
    let out = bar(plain.clone(), vec![held.clone(), slide]);
    let near = |hz: f32, want: f32| (hz / want - 1.0).abs() < 0.02;
    assert!(near(hz(span(&out, 0.1, 0.45)), 110.0), "its own pitch first: {}", hz(span(&out, 0.1, 0.45)));
    let rising = [hz(span(&out, 0.5, 0.75)), hz(span(&out, 0.75, 1.0))];
    assert!(110.0 < rising[0] && rising[0] < rising[1] && rising[1] < 220.0, "then it rises: {rising:?}");
    assert!(near(hz(span(&out, 1.1, 1.9)), 220.0), "and stays on the slide's key: {}", hz(span(&out, 1.1, 1.9)));
    assert!(near(
        hz(span(&bar(plugin_with(PluginKind::BassLine, &[(bass::TUNE, 12.0), (bass::RESONANCE, 0.0), (bass::ENV_MOD, 0.0)]), vec![held]), 0.1, 1.9)),
        220.0
    ));

    // The same note struck at full velocity: louder before the velocity itself is counted, and
    // with more of its level in the highs. With the accent at nothing, velocity changes neither.
    let brightness = |x: &[f32]| rms(&x.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>()) / rms(x);
    let note = |accent: f32, vel: f32| voice_of(plugin_with(PluginKind::BassLine, &[(bass::ACCENT, accent)]), 45, vel, 8820);
    let (soft, hard) = (note(1.0, 0.78), note(1.0, 1.0));
    assert!(rms(&hard) > rms(&soft) * 1.25, "{} vs {}", rms(&hard), rms(&soft));
    assert!(brightness(&hard[..2205]) > brightness(&soft[..2205]) * 1.15, "{} vs {}", brightness(&hard[..2205]), brightness(&soft[..2205]));
    assert!(note(0.0, 1.0) == note(0.0, 0.78) && note(1.0, 0.5) == soft);

    // The filter's envelope closes it again, and the two shapes differ.
    let swept = voice_of(plugin_with(PluginKind::BassLine, &[(bass::ENV_MOD, 1.0), (bass::DECAY, 0.1), (bass::CUTOFF, 0.2)]), 45, 0.78, 22050);
    assert!(brightness(&swept[..882]) > brightness(&swept[17640..]) * 1.5, "{} vs {}", brightness(&swept[..882]), brightness(&swept[17640..]));
    assert!(voice_of(plugin_with(PluginKind::BassLine, &[(bass::WAVE, 1.0)]), 45, 0.78, 4410) != voice_of(Plugin::new(PluginKind::BassLine), 45, 0.78, 4410));
}

// ---- drum machine ----

#[test]
fn drum_machine_sounds_a_piece_per_key_and_a_closed_hat_chokes_the_open_hat() {
    let piece = |key: u8| voice_of(Plugin::new(PluginKind::DrumMachine), key, 1.0, 8 * 44100);
    let pieces: Vec<Vec<f32>> = (ROOT_KEY..ROOT_KEY + kit::PIECES.len() as u8).map(piece).collect();
    for (name, sound) in kit::PIECES.iter().zip(&pieces) {
        let peak = sound.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.1 && peak <= 1.0 && sound.len() > 2000 && sound.len() < 8 * 44100, "{name}: peak {peak} over {} frames", sound.len());
    }
    assert!((1..pieces.len()).all(|n| pieces[n] != pieces[n - 1]), "no two neighbours are the same drum");
    // The kit comes round again above and below, so no key is silent.
    assert!(piece(ROOT_KEY + kit::PIECES.len() as u8) == pieces[0] && piece(ROOT_KEY - 1) == pieces[10] && !piece(0).is_empty() && !piece(127).is_empty());

    // Its few knobs reach the pieces they name, and only those.
    let with = |param: usize, value: f32, key: u8| voice_of(plugin_with(PluginKind::DrumMachine, &[(param, value)]), key, 1.0, 8 * 44100);
    assert!(hz(&with(kit::KICK_TUNE, 12.0, 60)[4410..8820]) > hz(&pieces[0][4410..8820]) * 1.5);
    assert!(with(kit::KICK_DECAY, 3.0, 60).len() > pieces[0].len() * 2 && with(kit::HAT_DECAY, 3.0, 63).len() > pieces[3].len() * 2);
    assert!(rms(&with(kit::SNARE_SNAP, 1.0, 61)) > rms(&with(kit::SNARE_SNAP, 0.0, 61)) * 1.5 && with(kit::SNARE_TONE, 1.0, 61) != pieces[1]);
    assert!(rms(&with(kit::DRIVE, 1.0, 60)) > rms(&pieces[0]) * 1.2 && with(kit::KICK_TUNE, 12.0, 61) == pieces[1]);

    // An open hat rings for most of a second. A closed hat 10 ms later (inside the same block)
    // cuts it off, whichever of the two the pattern lists first; any other piece leaves it ringing.
    let (open, closed, clap) =
        (Note { key: 63, ..Note::default() }, Note { key: 62, start: 2, ..Note::default() }, Note { key: 64, start: 2, ..Note::default() });
    let play = |notes: Vec<Note>| bar(Plugin::new(PluginKind::DrumMachine), notes);
    let (ringing, choked, listed_first) = (play(vec![open.clone()]), play(vec![open.clone(), closed.clone()]), play(vec![closed.clone(), open.clone()]));
    assert!(energy(span(&ringing, 0.2, 0.4)) > 1e-3 && energy(span(&play(vec![open.clone(), clap]), 0.2, 0.4)) > 1e-3);
    assert!(energy(span(&choked, 0.2, 0.4)) == 0.0 && energy(span(&choked, 0.0, 0.01)) > 1e-3, "{}", energy(span(&choked, 0.2, 0.4)));
    assert!(choked == listed_first, "the order of the notes makes no difference");
    // A closed hat a step later, in a later block, and one on another channel's kit.
    let later = play(vec![open.clone(), Note { start: STEP, ..closed.clone() }]);
    assert!(span(&later, 0.0, 0.12) == span(&ringing, 0.0, 0.12) && energy(span(&later, 0.3, 0.4)) == 0.0);
    let mut two = Project { tempo: 120.0, ..Project::default() };
    for note in [open, closed] {
        let ch = two.add_channel(Channel { plugin: Plugin::new(PluginKind::DrumMachine), volume: 1.0, ..Channel::default() }).unwrap();
        let id = two.channels[ch].id;
        two.patterns[0].notes.insert(id, vec![note]);
    }
    let two = render_offline(Arc::new(two), Arc::new(SampleBank::new()), 44100, PlayMode::Pattern(0), 0.0);
    assert!(energy(span(&two, 0.2, 0.4)) > 1e-3, "another kit's hat is left alone");
}

#[test]
fn the_bass_line_and_the_drum_machine_are_finite_and_within_full_scale_at_every_extreme() {
    for kind in [PluginKind::BassLine, PluginKind::DrumMachine] {
        let all = |pick: fn(&ParamDesc) -> f32| kind.params().iter().map(pick).enumerate().collect::<Vec<_>>();
        // The defaults, everything at its lowest, everything at its highest, and each parameter
        // alone at either end.
        let (lowest, highest) = (all(|d| d.min), all(|d| d.max));
        let mut settings = vec![Vec::new(), lowest.clone(), highest.clone()];
        settings.extend(lowest.into_iter().chain(highest).map(|one| vec![one]));
        let mut heard = false;
        for set in &settings {
            for (key, sr, bend) in [(0, 8000.0, 48.0), (60, 44100.0, 0.0), (72, 48000.0, -48.0), (127, 192_000.0, 48.0), (127, 8000.0, 0.0)] {
                // A transposed channel, a note struck harder than hard, a glide as far as a voice
                // bends, a choke, then the release.
                let ch = Channel { plugin: plugin_with(kind, set), pitch: bend / 4.0, ..Channel::default() };
                let mut v = voice::Voice::new(0, &ch, &SampleBank::new(), None, sr, key, 1.5, 0.0, 0, 1500.0, 0.0).unwrap();
                v.glide(200, bend, 600.0);
                v.fade_out(2500);
                let out: Vec<(f32, f32)> = std::iter::from_fn(|| v.next()).take(3000).collect();
                assert!(out.iter().all(|(l, r)| l.is_finite() && r.is_finite() && l.abs() <= 1.0 && r.abs() <= 1.0), "{kind:?} {set:?}: key {key} at {sr} Hz");
                heard |= set.is_empty() && out.iter().any(|(l, _)| l.abs() > 0.05);
            }
        }
        assert!(heard, "{kind:?} makes sound");
        // In a project too, as two octaves at once through the mixer.
        let out = bar(Plugin::new(kind), (0..24).map(|i| Note { key: 48 + i, vel: 1.0, len: PPQ, ..Note::default() }).collect());
        assert!(out.channels.iter().flatten().all(|s| s.is_finite()) && out.peak() <= 1.0 && out.peak() > 0.05, "{kind:?}");
    }
}

// ---- convolution reverb ----

fn reverb(set: &[(usize, f32)]) -> Plugin {
    plugin_with(PluginKind::Convolution, &[&[(cv::MIX, 1.0)], set].concat())
}

fn impulse(frames: usize) -> Vec<f32> {
    let mut x = vec![0.0; frames];
    x[0] = 1.0;
    x
}

#[test]
fn convolution_reverb_plays_its_impulse_response_and_the_tail_follows_the_decay() {
    let silence = vec![0.0; 30000];
    for space in 0..4 {
        // An impulse on the left: the left response comes out on the left, sample for sample, and
        // nothing on the right. The two sides have responses of their own.
        let key = (space, 0.5, 0.5);
        let ([left, right], _) =
            through_sides(EffectSlot { plugin: reverb(&[(cv::IMPULSE, space as f32), (cv::DECAY, 0.5)]), ..EffectSlot::default() }, &impulse(30000), &silence);
        let want = impulse::taps(key, SR, 0);
        assert_eq!(want.len(), 22050);
        let apart = left.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(apart < 1e-5 && left[22050..].iter().all(|s| s.abs() < 1e-5) && right.iter().all(|s| *s == 0.0), "space {space}: {apart}");
        assert!((energy(&want) - 1.0).abs() < 1e-3 && want != impulse::taps(key, SR, 1) && want == impulse::taps(key, SR, 0), "space {space}");
        assert!(space == 0 || want != impulse::taps((space - 1, 0.5, 0.5), SR, 0));
    }

    // The time by which all but a thousandth of the energy has come out, in seconds.
    let ring_out = |set: &[(usize, f32)]| {
        let out = through(reverb(set), &impulse(5 * 44100));
        let (total, mut so_far) = (energy(&out), 0.0);
        out.iter()
            .position(|s| {
                so_far += s * s;
                so_far >= total * 0.999
            })
            .unwrap() as f32
            / SR
    };
    for space in [0.0, 1.0, 2.0] {
        let (short, long) = (ring_out(&[(cv::IMPULSE, space), (cv::DECAY, 0.5)]), ring_out(&[(cv::IMPULSE, space), (cv::DECAY, 2.0)]));
        assert!(short < 0.5 && long < 2.0 && (long / short - 4.0).abs() < 1.0, "space {space}: {short} s and {long} s");
    }
    // A larger space puts its early reflections further apart: the energy arrives later.
    assert!(ring_out(&[(cv::IMPULSE, 1.0), (cv::SIZE, 1.0)]) > ring_out(&[(cv::IMPULSE, 1.0), (cv::SIZE, 0.0)]));

    // Pre-delay moves the response back, the mix leaves the dry signal in, the cuts take their ends off.
    let plain = through(reverb(&[]), &impulse(8820));
    let delayed = through(reverb(&[(cv::PRE_DELAY, 100.0)]), &impulse(8820 + 4410));
    assert!(delayed[..4410].iter().all(|s| *s == 0.0) && delayed[4410..].iter().zip(&plain).all(|(a, b)| (a - b).abs() < 1e-5));
    let half = through(reverb(&[(cv::MIX, 0.5)]), &impulse(8820));
    assert!((half[0] - (0.5 + plain[0] * 0.5)).abs() < 1e-6 && (half[4000] - plain[4000] * 0.5).abs() < 1e-6);
    let noise = {
        let mut noise = loopcraft_dsp::Noise::default();
        (0..44100).map(|_| noise.next() * 0.25).collect::<Vec<f32>>()
    };
    let band = |set: &[(usize, f32)], hz: f32| {
        level_at(&through(reverb(&[&[(cv::IMPULSE, 2.0)], set].concat()), &[sine(hz, 0.5, 44100), noise.clone()].concat())[4410..44100], hz)
    };
    assert!(band(&[(cv::LOW_CUT, 2000.0)], 100.0) < band(&[], 100.0) * 0.05 && band(&[(cv::LOW_CUT, 2000.0)], 8000.0) > band(&[], 8000.0) * 0.8);
    assert!(band(&[(cv::HIGH_CUT, 500.0)], 8000.0) < band(&[], 8000.0) * 0.05 && band(&[(cv::HIGH_CUT, 500.0)], 100.0) > band(&[], 100.0) * 0.8);
}

#[test]
fn impulse_responses_are_made_ahead_of_the_audio_and_follow_the_project_and_the_sample_rate() {
    let with = |effects: Vec<Plugin>| {
        let mut p = Project { tempo: 120.0, ..Project::default() };
        let id = p.channels[0].id;
        p.patterns[0].notes.insert(id, vec![Note::default()]);
        p.mixer[1].effects = effects.into_iter().map(|plugin| EffectSlot { plugin, ..EffectSlot::default() }).collect();
        Arc::new(p)
    };
    let (dry, hall, long) = (with(vec![]), with(vec![reverb(&[])]), with(vec![reverb(&[(cv::DECAY, 4.0)]), reverb(&[])]));
    // A new renderer has what its project plays, so the first block already reverberates.
    let render = |p: &Arc<Project>| render_offline(p.clone(), Arc::new(SampleBank::new()), 44100, PlayMode::Pattern(0), 1.0);
    assert!(energy(span(&render(&dry), 2.2, 2.6)) == 0.0 && energy(span(&render(&hall), 2.2, 2.6)) > 1e-6, "the reverb rings on after the bar");

    let mut r = Renderer::new(hall.clone(), Arc::new(SampleBank::new()), 44100.0);
    let (made, none) = (r.impulses(), SampleBank::new());
    assert!(made.fits(&hall, &none) && !made.fits(&dry, &none) && !made.fits(&long, &none) && Impulses::default().fits(&dry, &none) && made.rate() == 44100.0);
    // What a project newly asks for is made by the caller; what it still plays is kept, not made again.
    let more = Impulses::build(&long, &none, 44100.0, &made);
    assert!(more.fits(&long, &none) && !more.fits(&hall, &none));
    let (kept, again) = (more.get(&hall.mixer[1].effects[0].plugin).unwrap(), made.get(&hall.mixer[1].effects[0].plugin).unwrap());
    assert!(Arc::ptr_eq(kept, again), "the response both projects play is the same one");
    // Until a response has arrived the nearest there is plays, and with none at all the dry signal.
    let wanted = &long.mixer[1].effects[0].plugin;
    assert!(Arc::ptr_eq(made.get(wanted).unwrap(), again) && !Arc::ptr_eq(more.get(wanted).unwrap(), kept));
    assert!(Impulses::default().get(wanted).is_none() && made.get(&Plugin::new(PluginKind::Reverb)).is_none());
    r.set_project(long.clone());
    assert!(Arc::ptr_eq(&r.set_impulses(Arc::new(more)), &made) && r.impulses().fits(&long, &none));
    // Responses made for another rate are turned away, and a new rate has them made again.
    let other = Arc::new(Impulses::build(&long, &none, 48000.0, &r.impulses()));
    assert!(Arc::ptr_eq(&r.set_impulses(other.clone()), &other) && r.impulses().rate() == 44100.0);
    r.set_sample_rate(48000.0);
    assert!(r.impulses().rate() == 48000.0 && r.impulses().fits(&long, &none));
    assert_eq!(impulse::taps((1, 0.5, 2.0), 48000.0, 0).len(), 96000);
    // Nothing a file can hold makes a response that is not a number, or longer than the longest.
    for key in [(9, 0.5, 1.0), (0, f32::NAN, f32::NAN), (3, 9.0, 1e9), (2, -1.0, 0.0), (3, 0.0, 0.2)] {
        let taps = impulse::taps(key, 8000.0, 1);
        assert!(taps.len() <= 32000 && taps.iter().all(|s| s.is_finite()), "{key:?}");
    }
}

#[test]
fn a_convolution_reverb_plays_the_file_it_is_given_and_falls_back_without_it() {
    // A stereo response at 22.05 kHz: an echo after 0.1 s on the left, after 0.2 s on the right, then a second of noise.
    let mut noise = loopcraft_dsp::Noise::default();
    let mut side = |at: usize| {
        (0..26460)
            .map(|i| {
                if i == at {
                    1.0
                } else if i > 4410 {
                    noise.next() * 0.01
                } else {
                    0.0
                }
            })
            .collect::<Vec<f32>>()
    };
    let mut bank = SampleBank::new();
    bank.insert("ir.wav".into(), Arc::new(AudioBuffer { sample_rate: 22050, channels: vec![side(2205), side(4410)] }));
    let mut project = Project::default();
    project.mixer[1].effects = vec![EffectSlot { plugin: Plugin { sample: "ir.wav".into(), ..reverb(&[(cv::DECAY, 0.5)]) }, ..EffectSlot::default() }];
    let (none, plugin) = (SampleBank::new(), project.mixer[1].effects[0].plugin.clone());
    let made = Impulses::build(&project, &bank, SR, &Impulses::default());
    assert!(made.fits(&project, &bank) && !made.fits(&project, &none), "a file that comes or goes has the response made again");
    let fallback = Impulses::build(&project, &none, SR, &made);
    assert!(fallback.fits(&project, &none) && !Arc::ptr_eq(made.get(&plugin).unwrap(), fallback.get(&plugin).unwrap()));

    // Resampled to the output rate, cut at the decay: the echoes where they were in seconds.
    let file = bank.get("ir.wav").unwrap();
    let [left, right] = impulse::recorded(file, 0.5, SR).unwrap();
    let loudest = |x: &[f32]| x.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
    assert_eq!((left.len(), right.len(), loudest(&left), loudest(&right)), (22050, 22050, 4410, 8820));
    assert!((energy(&left).max(energy(&right)) - 1.0).abs() < 1e-3 && left[22049].abs() < 1e-4, "unit energy, faded out where it is cut");
    // A mono file plays on both sides; nothing to play is no response.
    let mono = AudioBuffer { sample_rate: 8000, channels: vec![side(800)] };
    let [l, r] = impulse::recorded(&mono, 4.0, SR).unwrap();
    // (8 kHz to 44.1 kHz is 80 frames to 441.)
    assert!(l == r && l.len() == 26460 * 441 / 80, "a file shorter than the decay is as long as it is");
    for silent in [
        AudioBuffer::default(),
        AudioBuffer { sample_rate: 8000, channels: vec![vec![0.0; 100]] },
        AudioBuffer { sample_rate: 0, channels: vec![vec![1.0; 100]] },
    ] {
        assert!(impulse::recorded(&silent, 1.0, SR).is_none() && crate::unplayable_impulse(&silent).is_some());
    }
    let wild = AudioBuffer { sample_rate: 8000, channels: vec![vec![f32::NAN, f32::INFINITY, 0.5, -0.5]] };
    assert!(impulse::recorded(&wild, f32::NAN, SR).unwrap().iter().flatten().all(|s| s.is_finite()));
    // A rate no response is read at is turned away before any resampling, and reported.
    for rate in [1, 3_999, 384_001, u32::MAX] {
        let odd = AudioBuffer { sample_rate: rate, channels: vec![side(10)] };
        assert!(impulse::recorded(&odd, 4.0, SR).is_none() && crate::unplayable_impulse(&odd).is_some_and(|why| why.contains("sample rate")), "{rate}");
    }
    assert!(crate::unplayable_impulse(file).is_none());
    // Nor is a response made for an output at such a rate (an edited clip's own, say).
    for out in [1.0, 3_999.0, 384_001.0, f32::MAX, f32::NAN] {
        assert!(impulse::recorded(file, 4.0, out).is_none(), "{out}");
    }
    // Rates that are each fine but would have the resampler table megabytes of taps (4001 phases
    // of 3072) are turned away too; the usual output rates take a file at any rate there is.
    let far = AudioBuffer { sample_rate: 384_000, channels: vec![side(10)] };
    assert!(impulse::recorded(&far, 0.1, 4001.0).is_none() && crate::impulse_rate_problem(384_000, 4001).is_some());
    for out in [44_100, 48_000, 88_200, 96_000, 192_000] {
        assert!(crate::IMPULSE_RATES.clone().all(|from| crate::impulse_rate_problem(from, out).is_none()), "{out}");
    }

    // A decay that ends before the first sound of the file leaves it playing, silently.
    let late = AudioBuffer { sample_rate: 22050, channels: vec![side(6615)] };
    let [l, r] = impulse::recorded(&late, 0.2, SR).unwrap();
    assert!(l.len() == 8820 && l.iter().chain(&r).all(|s| *s == 0.0) && crate::unplayable_impulse(&late).is_none());
    assert!(impulse::recorded(&late, 0.4, SR).unwrap()[0].iter().any(|s| *s != 0.0), "a longer decay reaches it");

    // The sides share one gain: a quieter side stays as much quieter, a silent one silent.
    let quiet = side(2205).iter().map(|s| s * 0.25).collect();
    let [loud, soft] = impulse::recorded(&AudioBuffer { sample_rate: 22050, channels: vec![side(2205), quiet] }, 0.5, SR).unwrap();
    assert!((energy(&loud) - 1.0).abs() < 1e-3 && (energy(&soft) - 0.25 * 0.25).abs() < 0.005, "{} {}", energy(&loud), energy(&soft));
    let one_sided = AudioBuffer { sample_rate: 22050, channels: vec![vec![0.0; 26460], side(4410)] };
    let [silent, heard] = impulse::recorded(&one_sided, 0.5, SR).unwrap();
    assert!(silent.iter().all(|s| *s == 0.0) && (energy(&heard) - 1.0).abs() < 1e-3);
    let mut one = project.clone();
    one.mixer[1].effects[0].plugin.sample = "one.wav".into();
    let mut with_one = SampleBank::new();
    with_one.insert("one.wav".into(), Arc::new(one_sided));
    let mut chain = fx::FxChain::default();
    let (mut l, mut r) = (vec![0.0; 30000], impulse(30000));
    let made = Impulses::build(&one, &with_one, SR, &Impulses::default());
    for (l, r) in l.chunks_mut(500).zip(r.chunks_mut(500)) {
        chain.process(&one.mixer[1].effects, l, r, &Default::default(), &made, SR, 120.0);
    }
    assert!(l.iter().all(|s| *s == 0.0) && energy(&r) > 0.1, "no synthesised space on the silent side");

    // Another effect's recording is never borrowed while a response is being made: with nothing
    // but it, a synthesised space or another file plays dry; beside a space, that space plays.
    let recording = made.get(&one.mixer[1].effects[0].plugin).unwrap();
    let mut space = reverb(&[(cv::DECAY, 0.5)]);
    assert!(made.get(&space).is_none(), "a synthesised space waits on the dry signal, not on a file");
    space.sample = "other.wav".into();
    assert!(made.get(&space).is_none());
    let mut two = one.clone();
    two.mixer[2].effects = vec![EffectSlot { plugin: reverb(&[]), ..EffectSlot::default() }];
    let both = Impulses::build(&two, &with_one, SR, &made);
    assert!(both.get(&space).is_some_and(|got| !Arc::ptr_eq(got, recording)));

    // Through the effect: the left echo, pre-delayed, on the left alone.
    let impulses = Impulses::build(&project, &bank, SR, &Impulses::default());
    let mut chain = fx::FxChain::default();
    let mut slot = project.mixer[1].effects[0].clone();
    slot.plugin.set(cv::PRE_DELAY, 50.0);
    let (mut l, mut r) = (impulse(30000), vec![0.0; 30000]);
    for (l, r) in l.chunks_mut(500).zip(r.chunks_mut(500)) {
        chain.process(std::slice::from_ref(&slot), l, r, &Default::default(), &impulses, SR, 120.0);
    }
    assert!(loudest(&l) == 4410 + 2205 && r.iter().all(|s| *s == 0.0));
}

#[test]
fn a_smart_disabled_convolution_reverb_sounds_the_same_and_wakes_without_a_ghost() {
    let renderer = |smart_disable: bool| {
        let mut p = Project { tempo: 120.0, ..Project::default() };
        let id = p.channels[0].id;
        p.patterns[0].notes.insert(id, vec![Note::default()]);
        p.mixer[1].effects =
            vec![EffectSlot { plugin: reverb(&[(cv::DECAY, 4.0), (cv::PRE_DELAY, 250.0), (cv::MIX, 0.5)]), smart_disable, ..EffectSlot::default() }];
        let mut r = Renderer::new(Arc::new(p), Arc::new(SampleBank::new()), 8000.0);
        r.looping = false;
        r.play();
        r
    };
    let render = |r: &mut Renderer, seconds: usize| {
        let mut out = Vec::new();
        let mut block = vec![0.0f32; 1000];
        for _ in 0..seconds * 16 {
            r.render(&mut block);
            out.extend_from_slice(&block);
        }
        out
    };
    let (mut plain, mut smart) = (renderer(false), renderer(true));
    // The note, the gap of the pre-delay and the whole tail: not a sample differs.
    let (a, b) = (render(&mut plain, 6), render(&mut smart, 6));
    assert!(a[16000 * 3..].iter().any(|s| s.abs() > 1e-4) && a == b);
    render(&mut smart, 30);
    render(&mut plain, 30);
    assert_eq!((plain.effects_asleep(), smart.effects_asleep()), (0, 1));
    // Woken by a new note, it plays that note's reverb and nothing left over from before it slept.
    for r in [&mut plain, &mut smart] {
        r.note_on(0, 60, 0.8);
    }
    let (a, b) = (render(&mut plain, 2), render(&mut smart, 2));
    let apart = a.iter().zip(&b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(smart.effects_asleep() == 0 && a.iter().any(|s| s.abs() > 0.05) && apart < 1e-4, "{apart}");
}

/// Prints what the convolution reverb costs: `cargo test --release -p loopcraft-audio convolution_cost -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn convolution_cost() {
    let mut noise = loopcraft_dsp::Noise::default();
    let input: Vec<f32> = (0..10 * 44100).map(|_| noise.next() * 0.1).collect();
    for decay in [1.0, 1.8, 4.0] {
        let slot = EffectSlot { plugin: reverb(&[(cv::DECAY, decay)]), ..EffectSlot::default() };
        let mut project = Project::default();
        project.mixer[1].effects = vec![slot];
        let made = std::time::Instant::now();
        let impulses = Impulses::build(&project, &SampleBank::new(), SR, &Impulses::default());
        let made = made.elapsed();
        let (mut l, mut r) = (input.clone(), input.clone());
        let mut chain = fx::FxChain::default();
        let (started, mut worst) = (std::time::Instant::now(), std::time::Duration::ZERO);
        for (l, r) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
            let block = std::time::Instant::now();
            chain.process(&project.mixer[1].effects, l, r, &Default::default(), &impulses, SR, 120.0);
            worst = worst.max(block.elapsed());
        }
        let per_second = started.elapsed().as_secs_f64() * 100.0;
        println!("decay {decay} s at 44.1 kHz stereo: {per_second:.2} ms per second of audio, worst block of 256 {worst:?}, response made in {made:?}");
    }
}

// ---- pitch shifter, frequency shifter ----

/// Where the energy of `x` lies: its centre in Hz, and the share of it within `width` Hz of `hz`.
fn spectrum_around(x: &[f32], hz: f32, width: f32) -> (f32, f32) {
    const SIZE: usize = 32768;
    let (mut re, mut im) = (vec![0.0; SIZE], vec![0.0; SIZE]);
    for (i, (re, s)) in re.iter_mut().zip(x).enumerate() {
        *re = s * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / SIZE as f32).cos());
    }
    loopcraft_dsp::Fft::new(SIZE).forward(&mut re, &mut im);
    let bins = || re.iter().zip(&im).take(SIZE / 2).enumerate().map(|(bin, (re, im))| (bin as f32 * SR / SIZE as f32, re * re + im * im));
    let total: f32 = bins().map(|(_, power)| power).sum();
    (bins().map(|(at, power)| at * power).sum::<f32>() / total, bins().filter(|(at, _)| (at - hz).abs() <= width).map(|(_, power)| power).sum::<f32>() / total)
}

/// How far a steady tone is from `want` Hz, in cents: by its first and last rising zero crossing,
/// each read between the two samples it falls between.
fn cents_off(x: &[f32], want: f32) -> f32 {
    let rising = x.windows(2).enumerate().filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0);
    let at: Vec<f64> = rising.map(|(i, w)| i as f64 + f64::from(w[0]) / f64::from(w[0] - w[1])).collect();
    let hz = (at.len() - 1) as f64 * f64::from(SR) / (at[at.len() - 1] - at[0]);
    (1200.0 * (hz / f64::from(want)).log2()) as f32
}

/// The loudest peak of a tone over its quietest, in dB, each taken over 20 ms.
fn ripple_db(x: &[f32]) -> f32 {
    let peaks = || x.as_chunks::<882>().0.iter().map(|part| part.iter().fold(0.0f32, |m, s| m.max(s.abs())));
    20.0 * (peaks().fold(0.0, f32::max) / peaks().fold(f32::MAX, f32::min)).log10()
}

#[test]
fn pitch_shifter_moves_a_sine_by_its_interval() {
    let shifted = |semitones: f32, cents: f32, window: f32| {
        through(plugin_with(PluginKind::PitchShifter, &[(ps::SEMITONES, semitones), (ps::CENTS, cents), (ps::WINDOW, window)]), &sine(440.0, 0.5, 52920))
            [8820..]
            .to_vec()
    };
    let (mut worst_cents, mut worst_ripple) = (0.0f32, 0.0f32);
    for (semitones, cents) in [(12.0, 0.0), (-12.0, 0.0), (7.0, 0.0), (-7.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 100.0), (-5.0, -100.0), (3.0, 37.0)] {
        let want = 440.0 * 2f32.powf((semitones + cents / 100.0) / 12.0);
        for window in [20.0, 50.0, 100.0] {
            // Every grain starts in step with the one before it, so the tone comes out whole: on
            // its pitch, at the level it had, and all of it in one line of the spectrum.
            let out = shifted(semitones, cents, window);
            let (off, ripple, (_, share)) = (cents_off(&out, want), ripple_db(&out), spectrum_around(&out, want, 4.0));
            (worst_cents, worst_ripple) = (worst_cents.max(off.abs()), worst_ripple.max(ripple));
            assert!(
                off.abs() < 3.0 && ripple < 1.0 && share > 0.99,
                "{semitones} {cents} at {window} ms: {off} cents off, {ripple} dB of ripple, {share} in its line"
            );
            assert!((rms(&out) - 0.5 / 2f32.sqrt()).abs() < 0.02, "{semitones} {cents} at {window} ms: {}", rms(&out));
        }
    }
    println!("pitch shifter: at worst {worst_cents} cents off and {worst_ripple} dB of ripple");
    // With no shift the sine passes as it is, half a grain late; the mix brings the dry sound back.
    let still = shifted(0.0, 0.0, 50.0);
    assert!((level_at(&still, 440.0) - 0.5).abs() < 0.01 && (rms(&still) - 0.5 / 2f32.sqrt()).abs() < 0.01);
    let dry = through(plugin_with(PluginKind::PitchShifter, &[(ps::SEMITONES, 12.0), (ps::MIX, 0.0)]), &sine(440.0, 0.5, 4410));
    assert!(dry == sine(440.0, 0.5, 4410));
}

#[test]
fn frequency_shifter_moves_every_partial_by_the_same_hz_and_leaves_one_sideband() {
    let shifted =
        |shift: f32, fine: f32, input: &[f32]| through(plugin_with(PluginKind::FreqShifter, &[(fs::SHIFT, shift), (fs::FINE, fine)]), input)[8820..].to_vec();
    for (hz, shift, fine) in [(1000.0, 250.0, 0.0), (1000.0, -250.0, 0.0), (200.0, 60.0, 5.0), (6000.0, -1000.0, -10.0), (12000.0, 1000.0, 0.0)] {
        let out = shifted(shift, fine, &sine(hz, 0.5, 44100));
        let (moved, mirror) = (hz + shift + fine, hz - shift - fine);
        // The partial where it is wanted at its full level; the input and the other sideband 40 dB down.
        assert!((level_at(&out, moved) - 0.5).abs() < 0.02, "{hz} Hz by {shift}: {}", level_at(&out, moved));
        assert!(
            level_at(&out, hz) < 0.005 && level_at(&out, mirror) < 0.005,
            "{hz} Hz by {shift}: {} at the input, {} mirrored",
            level_at(&out, hz),
            level_at(&out, mirror)
        );
    }
    // An octave does not stay an octave: 500 and 1000 Hz become 600 and 1100, not 600 and 1200.
    let pair: Vec<f32> = sine(500.0, 0.4, 44100).iter().zip(sine(1000.0, 0.4, 44100)).map(|(a, b)| a + b).collect();
    let out = shifted(100.0, 0.0, &pair);
    assert!(level_at(&out, 600.0) > 0.38 && level_at(&out, 1100.0) > 0.38 && level_at(&out, 1200.0) < 0.005);
    // No shift leaves the level as it was.
    assert!((rms(&shifted(0.0, 0.0, &sine(1000.0, 0.5, 44100))) - 0.5 / 2f32.sqrt()).abs() < 0.01);
}

// ---- stereo imager ----

#[test]
fn stereo_imager_trims_pans_inverts_swaps_and_makes_the_bass_mono() {
    let (low, high, silence) = (sine(60.0, 0.5, 22050), sine(4000.0, 0.5, 22050), vec![0.0; 22050]);
    let image = |set: &[(usize, f32)], left: &[f32], right: &[f32]| {
        through_sides(EffectSlot { plugin: plugin_with(PluginKind::Widener, &[&[(im::WIDTH, 1.0)], set].concat()), ..EffectSlot::default() }, left, right).0
    };
    let close = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
    let scaled = |x: &[f32], gain: f32| x.iter().map(|s| s * gain).collect::<Vec<f32>>();
    // At unity width and with nothing else set it passes the sound on.
    let [l, r] = image(&[], &low, &high);
    assert!(close(&l, &low) && close(&r, &high));
    let [l, r] = image(&[(im::SWAP, 1.0)], &low, &high);
    assert!(close(&l, &high) && close(&r, &low));
    let [l, r] = image(&[(im::INVERT_LEFT, 1.0)], &low, &high);
    assert!(close(&l, &scaled(&low, -1.0)) && close(&r, &high));
    let [l, r] = image(&[(im::INVERT_RIGHT, 1.0), (im::GAIN, -6.0206)], &low, &high);
    assert!(close(&l, &scaled(&low, 0.5)) && close(&r, &scaled(&high, -0.5)));
    // The pan keeps the power: a side panned to takes 3 dB, the other goes silent; half way both are heard.
    let [l, r] = image(&[(im::PAN, 1.0)], &low, &high);
    assert!(rms(&l) < 1e-6 && close(&r, &scaled(&high, 2f32.sqrt())));
    let [l, r] = image(&[(im::PAN, -0.5)], &low, &high);
    assert!(rms(&l) > rms(&low) * 1.2 && rms(&r) < rms(&high) * 0.8 && rms(&r) > rms(&high) * 0.5);
    // Bass on one side only comes out of both alike; highs on one side stay there.
    let [l, r] = image(&[(im::MONO_BELOW, 200.0)], &low, &silence);
    assert!(
        (rms(&l[8820..]) / rms(&r[8820..]) - 1.0).abs() < 0.05 && (rms(&l[8820..]) - rms(&low) * 0.5).abs() < 0.01,
        "{} {}",
        rms(&l[8820..]),
        rms(&r[8820..])
    );
    let [l, r] = image(&[(im::MONO_BELOW, 200.0)], &high, &silence);
    assert!((rms(&l[8820..]) - rms(&high)).abs() < 0.01 && rms(&r[8820..]) < 0.01);
    // The width it always had: none is mono, double leaves a one-sided sound out of phase on the other side.
    let [l, r] = image(&[(im::WIDTH, 0.0)], &high, &silence);
    assert!(close(&l, &scaled(&high, 0.5)) && l == r);
    let [l, r] = image(&[(im::WIDTH, 2.0)], &high, &silence);
    assert!(close(&l, &scaled(&high, 1.5)) && close(&r, &scaled(&high, -0.5)));
}

// ---- spectrum analyser ----

#[test]
fn spectrum_analyser_passes_the_audio_untouched_and_reports_the_peak_of_a_sine() {
    let bins = analyser::SIZE as f32;
    for (bin, amp) in [(100usize, 0.5f32), (7, 0.1), (900, 1.0)] {
        let (input, other) = (sine(bin as f32 * SR / bins, amp, 22050), sine(333.0, 0.2, 22050));
        // Whatever the slot's mix: it only listens.
        let slot = EffectSlot { plugin: Plugin::new(PluginKind::Analyser), mix: 0.5, ..EffectSlot::default() };
        let ([left, right], chain) = through_sides(slot, &input, &input);
        assert!(left == input && right == input);
        let levels = chain.spectrum(0).unwrap();
        let peak = (0..levels.len()).max_by(|a, b| levels[*a].total_cmp(&levels[*b])).unwrap();
        assert_eq!((levels.len(), peak), (analyser::SIZE / 2, bin));
        assert!((levels[bin] - amp).abs() < amp * 0.02 && levels[bin + 4] < amp * 0.001, "{} at bin {bin}", levels[bin]);
        // It measures both sides together.
        let ([left, right], chain) = through_sides(EffectSlot { plugin: Plugin::new(PluginKind::Analyser), ..EffectSlot::default() }, &input, &other);
        assert!(left == input && right == other && (chain.spectrum(0).unwrap()[bin] - amp * 0.5).abs() < amp * 0.02);
        assert!(chain.spectrum(1).is_none());
    }
    // After the sound stops the display falls back, sooner with less smoothing; and what is not a number reads as silence.
    let fallen = |smoothing: f32| {
        let input = [sine(100.0 * SR / bins, 0.5, 22050), vec![0.0; 22050]].concat();
        let (_, chain) =
            through_sides(EffectSlot { plugin: plugin_with(PluginKind::Analyser, &[(an::SMOOTHING, smoothing)]), ..EffectSlot::default() }, &input, &input);
        chain.spectrum(0).unwrap()[100]
    };
    assert!(fallen(0.0) < 1e-6 && fallen(0.6) < 0.01 && fallen(1.0) > fallen(0.6) && fallen(1.0) < 0.5);
    let (_, chain) =
        through_sides(EffectSlot { plugin: Plugin::new(PluginKind::Analyser), ..EffectSlot::default() }, &[f32::NAN; 4096], &[f32::INFINITY; 4096]);
    assert!(chain.spectrum(0).unwrap().iter().all(|level| *level == 0.0));

    // The renderer hands the measurement of a slot to whoever asks, by mixer track and slot.
    let mut p = Project::default();
    // FM with no modulation: a sine.
    let ch = p.add_channel(Channel { plugin: plugin_with(PluginKind::Fm, &[(1, 0.0)]), insert: 2, ..Channel::default() }).unwrap();
    p.mixer[2].effects = vec![EffectSlot::default(), EffectSlot { plugin: Plugin::new(PluginKind::Analyser), ..EffectSlot::default() }];
    let mut r = Renderer::new(Arc::new(p), Arc::new(SampleBank::new()), 44100.0);
    assert!(r.spectrum(2, 1).is_some_and(|levels| levels.iter().all(|level| *level == 0.0)), "silence is all there is before the first block");
    r.note_on(ch, 69, 1.0);
    r.render(&mut vec![0.0; 44100]);
    let levels = r.spectrum(2, 1).unwrap();
    let peak = (0..levels.len()).max_by(|a, b| levels[*a].total_cmp(&levels[*b])).unwrap();
    assert!((peak as f32 * SR / bins - 440.0).abs() < SR / bins && r.spectrum(2, 0).is_none() && r.spectrum(1, 0).is_none() && r.spectrum(99, 0).is_none());
}
