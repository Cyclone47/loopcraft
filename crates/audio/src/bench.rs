//! What the renderer costs, for people to read: none of this runs in CI (wall-clock time is not
//! something a test can assert on a busy machine). Run it in a release build, one at a time:
//! `cargo test --release -p loopcraft-audio bench -- --ignored --nocapture --test-threads=1`.
//! Every figure is the best of several passes ([`PASSES`], fewer for the long ones), in milliseconds of one core per second of
//! audio, with the worst single block of that pass beside it; each table ends with how far the
//! passes were apart, which is the noise of the machine. The projects built here are also what the
//! deterministic guards in [`super::tests_cost`] count over.

use std::time::Instant;

use loopcraft_project::{AutoPoint, AutomationClip, Channel, Clip, EffectSlot, Insert, Lfo, Note, Plugin, PluginKind, Send, osc3};

use super::tests::kit;
use super::*;
use crate::more::Song;

pub(super) const RATES: [u32; 3] = [44100, 48000, 96000];
pub(super) const BLOCKS: [usize; 3] = [64, 256, 1024];
const PASSES: usize = 12;

/// The cost of `secs` of audio at `sr` in blocks of `block` frames, `one_block` rendering each:
/// (milliseconds a second of audio, the worst block in milliseconds, the slowest pass over the best).
pub(super) fn cost(sr: u32, block: usize, (passes, secs): (usize, f64), mut one_block: impl FnMut()) -> (f64, f64, f64) {
    let blocks = ((secs * f64::from(sr)) as usize / block).max(1);
    // The first quarter of a second is not counted: notes start, scratch grows, caches fill.
    (0..(sr as usize / 4 / block).max(1)).for_each(|_| one_block());
    let passes: Vec<(f64, f64)> = (0..passes)
        .map(|_| {
            let (mut total, mut worst) = (0.0f64, 0.0f64);
            for _ in 0..blocks {
                let start = Instant::now();
                one_block();
                let took = start.elapsed().as_secs_f64();
                total += took;
                worst = worst.max(took);
            }
            (total * 1000.0 / (blocks * block) as f64 * f64::from(sr), worst * 1000.0)
        })
        .collect();
    let best = passes.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let slowest = passes.iter().map(|p| p.0).fold(0.0, f64::max);
    (best, passes.iter().map(|p| p.1).fold(f64::INFINITY, f64::min), slowest / best.max(1e-9) - 1.0)
}

/// A table: a row per name, a column per rate and block size.
fn table(title: &str, rows: impl IntoIterator<Item = (String, Vec<(f64, f64, f64)>)>) {
    println!("\n## {title}: ms of CPU per second of audio (worst block, ms)");
    let columns = RATES.iter().flat_map(|sr| BLOCKS.iter().map(move |block| format!("{:>16}", format!("{}k/{block}", sr / 1000))));
    println!("{:<18}{}", "", columns.collect::<String>());
    let mut noise = Vec::new();
    for (name, cells) in rows {
        noise.extend(cells.iter().map(|c| c.2));
        println!("{name:<18}{}", cells.iter().map(|(ms, worst, _)| format!("{:>16}", format!("{ms:.2} ({worst:.3})"))).collect::<String>());
    }
    noise.sort_by(f64::total_cmp);
    let at = |share: f64| noise.get(((noise.len() as f64 - 1.0) * share) as usize).copied().unwrap_or(0.0) * 100.0;
    println!("noise between passes: median {:.1}%, worst {:.1}%", at(0.5), at(1.0));
}

/// Every rate and block size for the renderer `make` starts.
fn grid(passes: (usize, f64), make: impl Fn(u32) -> Renderer) -> Vec<(f64, f64, f64)> {
    let cell = |(sr, block): (u32, usize)| {
        let (mut r, mut buf) = (make(sr), vec![0.0f32; block * 2]);
        cost(sr, block, passes, || r.render(&mut buf))
    };
    RATES.iter().flat_map(|sr| BLOCKS.iter().map(move |block| (*sr, *block))).map(cell).collect()
}

/// A renderer looping `project` as a song (or, without clips, its first pattern).
pub(super) fn looping(project: &Arc<Project>, bank: &Arc<SampleBank>, sr: u32) -> Renderer {
    let mut r = Renderer::new(project.clone(), bank.clone(), sr as f32);
    r.mode = if project.clips.is_empty() { PlayMode::Pattern(0) } else { PlayMode::Song };
    r.play();
    r
}

/// The kit of the tests, and a second of a tone under the name the busy song and the samplers play.
pub(super) fn bank() -> Arc<SampleBank> {
    let mut bank = kit();
    let tone = (0..44100).map(|i| (i as f32 * 220.0 * std::f32::consts::TAU / 44100.0).sin() * 0.4).collect();
    bank.insert("tone".into(), Arc::new(AudioBuffer { sample_rate: 44100, channels: vec![tone] }));
    Arc::new(bank)
}

/// The kinds to time: all of them, or with `LOOPCRAFT_BENCH=Fm,Reverb` the ones named.
fn wanted(kind: &PluginKind) -> bool {
    std::env::var("LOOPCRAFT_BENCH").map_or(true, |only| only.split(',').any(|name| name.eq_ignore_ascii_case(&format!("{kind:?}"))))
}

/// But for the Drum Pads, which came after the fingerprints of [`super::tests_exact`] were taken over
/// these (and over the stress project made of them) and have their own in [`super::tests_pads`].
pub(super) fn generators() -> impl Iterator<Item = PluginKind> {
    PluginKind::ALL.iter().copied().filter(|k| k.is_generator() && *k != PluginKind::DrumPads)
}

pub(super) fn effects() -> impl Iterator<Item = PluginKind> {
    PluginKind::ALL.iter().copied().filter(|k| !k.is_generator())
}

/// The keys of a chord of `notes` on an instrument of `kind`: the Slicer has a slice on few keys
/// and the SoundFont of the kit loops below key 64.
fn chord(kind: PluginKind, notes: usize) -> impl Iterator<Item = u8> {
    const KEYS: [u8; 8] = [45, 52, 57, 60, 64, 67, 72, 76];
    let narrow = matches!(kind, PluginKind::Slicer | PluginKind::SoundFont);
    (0..notes).map(move |n| if narrow { 60 + (n % 3) as u8 } else { KEYS[n % KEYS.len()] })
}

/// A plugin of `kind` playing the kit, with every parameter `turned` that far up its range (as it comes, without).
/// Of the sampler, the parameters the fingerprints of [`super::tests_exact`] were taken with: what
/// it has had since is left as it comes, which is how those prove that it then changes nothing
/// ([`super::tests_sampler2`] turns the rest).
pub(super) fn plugin(kind: PluginKind, turned: Option<f32>) -> Plugin {
    let mut plugin = Plugin { sample: "kit".into(), ..Plugin::new(kind) };
    let pinned = if kind == PluginKind::Sampler { loopcraft_project::sampler::CLASSIC } else { usize::MAX };
    for (index, d) in kind.params().iter().enumerate().take(pinned) {
        if let Some(turned) = turned {
            plugin.set(index, d.min + (d.max - d.min) * turned);
        }
    }
    plugin
}

/// One instrument on its own, an eight-note chord struck on every beat of a bar and held for it.
pub(super) fn solo(plugin: Plugin) -> Arc<Project> {
    let kind = plugin.kind;
    let mut p = Project { channels: Vec::new(), ..Project::default() };
    let ch = p.add_channel(Channel { plugin, volume: 0.2, insert: 1, ..Channel::default() }).unwrap();
    let notes = (0..4).flat_map(|beat| chord(kind, 8).map(move |key| Note { key, start: beat * PPQ, len: PPQ - 6, ..Note::default() }));
    p.patterns[0].notes.insert(p.channels[ch].id, notes.collect());
    Arc::new(p)
}

/// A second of sound with something in every band, per side: what an effect is timed on.
pub(super) fn busy_input(sr: u32) -> [Vec<f32>; 2] {
    let mut noise = loopcraft_dsp::Noise::default();
    let mut side = |shift: f32| {
        let tone = |i: usize, hz: f32| ((i as f32 * hz / sr as f32 + shift).fract() * std::f32::consts::TAU).sin();
        // A beat four times a second, so that the dynamics have something to follow.
        let beat = |i: usize| 1.0 - (i as f32 * 4.0 / sr as f32).fract();
        (0..sr as usize).map(|i| (0.2 * tone(i, 110.0) + 0.15 * tone(i, 1320.0) + 0.1 * tone(i, 7040.0) + 0.1 * noise.next()) * beat(i)).collect()
    };
    [side(0.0), side(0.25)]
}

/// An effect chain of one effect as it is made, what it convolves with, and its slot.
pub(super) fn one_effect(plugin: Plugin, sr: u32) -> (fx::FxChain, Impulses, Vec<EffectSlot>) {
    let slots = vec![EffectSlot { plugin, ..EffectSlot::default() }];
    let mut p = Project::default();
    p.mixer[1].effects = slots.clone();
    (fx::FxChain::new(&slots, sr as f32), Impulses::build(&p, &SampleBank::new(), sr as f32, &Impulses::default()), slots)
}

/// Runs `chain` over the next `block` frames of `input` (from `at`, round and round), keyed by
/// the same sound a quarter of a second on; `silent` feeds it nothing instead.
pub(super) fn feed(
    chain: &mut fx::FxChain,
    slots: &[EffectSlot],
    impulses: &Impulses,
    input: &[Vec<f32>; 2],
    at: &mut usize,
    bufs: &mut [Vec<f32>; 4],
    sr: u32,
    silent: bool,
) {
    let (frames, len) = (bufs[0].len(), input[0].len().max(1));
    for (side, buf) in bufs.iter_mut().enumerate() {
        let from = if side < 2 { *at } else { *at + len / 4 };
        for (i, s) in buf.iter_mut().enumerate() {
            *s = if silent { 0.0 } else { input[side % 2][(from + i) % len] };
        }
    }
    let tps = 120.0 * f64::from(PPQ) / (60.0 * f64::from(sr));
    let song = Song { pos: *at as f64 * tps, tps, ..Song::default() };
    *at += frames;
    let [l, r, kl, kr] = bufs;
    let key = [std::mem::take(kl), std::mem::take(kr)];
    chain.process_at(slots, l, r, &key, impulses, &crate::Hosts::default(), &[], sr as f32, 120.0, song);
    let [kl2, kr2] = key;
    (*kl, *kr) = (kl2, kr2);
}

/// Forty mixer tracks and sixty channels: every instrument and every effect several times over,
/// sends and sidechains between the tracks, arpeggios and echoes, and automation with LFOs on it.
pub(super) fn stress() -> Arc<Project> {
    const INSERTS: usize = 40;
    let mut p = Project { tempo: 128.0, channels: Vec::new(), ..Project::default() };
    p.mixer = vec![Insert::default(); INSERTS + 1];
    let (kinds, fx): (Vec<_>, Vec<_>) = (generators().collect(), effects().collect());
    for i in 0..60usize {
        let kind = kinds[i % kinds.len()];
        let mut ch = Channel { plugin: plugin(kind, None), volume: 0.15, insert: 1 + i % INSERTS, ..Channel::default() };
        if i % 5 == 0 {
            assert!(ch.settings.set("arp", 1.0) && ch.settings.set("arp_range", 2.0));
        }
        if i % 7 == 0 {
            assert!(ch.settings.set("echoes", 2.0) && ch.settings.set("echo_pan", 0.5));
        }
        let ch = p.add_channel(ch).unwrap();
        // A three-note chord every half bar, each channel a sixteenth after the one before.
        let starts = (0..8u32).map(|n| n * 2 * PPQ + (i as u32 % 4) * STEP);
        let notes = starts.flat_map(|start| chord(kind, 3).map(move |key| Note { key: key + (i % 3) as u8, start, len: PPQ, ..Note::default() }));
        p.patterns[0].notes.insert(p.channels[ch].id, notes.collect());
    }
    for (i, insert) in p.mixer.iter_mut().enumerate().skip(1) {
        insert.effects = (0..3).map(|slot| EffectSlot { plugin: Plugin::new(fx[(i * 3 + slot) % fx.len()]), ..EffectSlot::default() }).collect();
        // Every compressor and gate listens to its sidechain bus, which the track before feeds.
        for slot in insert.effects.iter_mut().filter(|slot| matches!(slot.plugin.kind, PluginKind::Compressor | PluginKind::Gate)) {
            slot.plugin.set(5, 1.0);
        }
        insert.volume = 0.5;
        if i % 4 == 1 && i + 3 <= INSERTS {
            insert.sends.push(Send { to: i + 3, level: 0.3, sidechain: false });
        }
        if i < INSERTS {
            insert.sends.push(Send { to: i + 1, level: 0.5, sidechain: true });
        }
    }
    p.mixer[0].effects = [PluginKind::Eq, PluginKind::Limiter].map(|kind| EffectSlot { plugin: Plugin::new(kind), ..EffectSlot::default() }).into();
    let (len, osc) = (p.pattern_len(0), p.channels.iter().find(|ch| ch.plugin.kind == PluginKind::TripleOsc).map_or(0, |ch| ch.id));
    let clip = |track: usize, source: ClipSource| Clip { track, start: 0, len, offset: 0, source, muted: false, group: 0, audio: Default::default() };
    p.clips.push(clip(0, ClipSource::Pattern { index: 0 }));
    let targets = (1..=4)
        .flat_map(|i| {
            [
                Target::InsertVolume { insert: i * 7 },
                Target::InsertPan { insert: i * 9 },
                Target::EffectMix { insert: i * 5, slot: 1 },
                Target::EffectParam { insert: i * 3, slot: 0, param: 0 },
            ]
        })
        .chain([Target::ChannelParam { channel: osc, param: osc3::CUTOFF }, Target::ChannelVolume { channel: osc }]);
    for (index, target) in targets.enumerate() {
        let lfo = Lfo { on: true, beats: 1.0 + index as f32, depth: 0.3, ..Lfo::default() };
        p.automation.push(AutomationClip { target, points: vec![AutoPoint::at(0, 0.3), AutoPoint::at(len, 0.7)], lfo, ..AutomationClip::default() });
        p.clips.push(clip(1 + index, ClipSource::Automation { index }));
    }
    Arc::new(p)
}

/// The stress project with a part of the engine left out, to see what the rest costs: its
/// effects, its voices, its automation, or (`mixer`) all but the mixing itself.
fn without(part: &str) -> Arc<Project> {
    let mut p = (*stress()).clone();
    if matches!(part, "effects" | "mixer") {
        p.mixer.iter_mut().flat_map(|insert| &mut insert.effects).for_each(|slot| slot.enabled = false);
    }
    if matches!(part, "voices" | "mixer") {
        p.channels.iter_mut().for_each(|ch| ch.muted = true);
    }
    if matches!(part, "automation" | "mixer") {
        p.clips.truncate(1);
    }
    Arc::new(p)
}

#[test]
#[ignore = "a benchmark: run it in a release build, see the module's first lines"]
fn bench_busy_and_stress() {
    let (busy, tones) = super::tests_realtime::busy();
    let kit = bank();
    let mut rows = vec![("busy".to_string(), grid((PASSES, 2.0), |sr| looping(&busy, &tones, sr)))];
    let parts = [("- no effects", "effects"), ("- no voices", "voices"), ("- no automation", "automation"), ("- mixer alone", "mixer")];
    for (name, project) in std::iter::once(("stress", stress())).chain(parts.map(|(name, part)| (name, without(part)))) {
        rows.push((name.to_string(), grid((4, 2.0), |sr| looping(&project, &kit, sr))));
    }
    table("The busy song and the stress project", rows);
    let r = looping(&stress(), &kit, 48000);
    println!(
        "stress: {} channels, {} mixer tracks, {} effects",
        r.project.channels.len(),
        r.project.mixer.len(),
        r.project.mixer.iter().map(|i| i.effects.len()).sum::<usize>()
    );
}

#[test]
#[ignore = "a benchmark: run it in a release build, see the module's first lines"]
fn bench_instruments() {
    let kit = bank();
    table(
        "Each instrument alone, an eight-note chord",
        generators().filter(wanted).map(|kind| (format!("{kind:?}"), grid((PASSES, 1.0), |sr| looping(&solo(plugin(kind, None)), &kit, sr)))),
    );
}

#[test]
#[ignore = "a benchmark: run it in a release build, see the module's first lines"]
fn bench_effects() {
    let rows = effects().filter(wanted).map(|kind| {
        let cell = |(sr, block): (u32, usize)| {
            let ((mut chain, impulses, slots), input, mut at) = (one_effect(plugin(kind, None), sr), busy_input(sr), 0);
            let mut bufs: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0; block]);
            cost(sr, block, (PASSES, 1.0), || feed(&mut chain, &slots, &impulses, &input, &mut at, &mut bufs, sr, false))
        };
        (format!("{kind:?}"), RATES.iter().flat_map(|sr| BLOCKS.iter().map(move |block| (*sr, *block))).map(cell).collect())
    });
    table("Each effect alone on a busy input", rows);
}

/// What an effect costs once its input has stopped: a second of sound, then silence, timed two
/// seconds at a time. A cost that rises over the busy one as the tail falls is arithmetic on
/// denormal numbers; one that stays there shows a tail that never reaches zero.
#[test]
#[ignore = "a benchmark: run it in a release build, see the module's first lines"]
fn bench_effects_in_silence() {
    const SR: u32 = 48000;
    const WINDOWS: usize = 12;
    println!("\n## Each effect after its input stops, 48k/256: ms per second of audio (busy, then every 2 s of silence); peak left at the end");
    for kind in effects().filter(wanted) {
        let ((mut chain, impulses, slots), input, mut at) = (one_effect(plugin(kind, None), SR), busy_input(SR), 0);
        let mut bufs: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0; 256]);
        let mut timed = |silent: bool, secs: usize, bufs: &mut [Vec<f32>; 4]| {
            let start = Instant::now();
            (0..secs * SR as usize / 256).for_each(|_| feed(&mut chain, &slots, &impulses, &input, &mut at, bufs, SR, silent));
            start.elapsed().as_secs_f64() * 1000.0 / secs as f64
        };
        let busy = timed(false, 1, &mut bufs);
        let quiet: Vec<f64> = (0..WINDOWS).map(|_| timed(true, 2, &mut bufs)).collect();
        let left = bufs[0].iter().chain(&bufs[1]).fold(0.0f32, |peak, s| peak.max(s.abs()));
        println!("{:<18}{busy:>7.2} |{} | {left:e}", format!("{kind:?}"), quiet.iter().map(|ms| format!("{ms:>7.2}")).collect::<String>());
    }
}
