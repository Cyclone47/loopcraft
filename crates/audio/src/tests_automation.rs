//! Automation depth on the render path: shaped curves, the clip LFO and the newer targets are
//! heard, read the same on every render, and written in place without an allocation.

use super::*;
use loopcraft_project::{
    AutoPoint, AutomationClip, Channel, ChannelSettings, Clip, CurveMode, EffectSlot, Lfo, LfoShape, Note, Plugin, PluginKind, STEP, Send,
};

const SR: u32 = 24000;

fn clip(track: usize, start: u32, len: u32, source: ClipSource) -> Clip {
    Clip { track, start, len, offset: 0, source, muted: false, group: 0, audio: Default::default() }
}

fn shaped(mode: CurveMode, tension: f32, from: f32, to: f32) -> Vec<AutoPoint> {
    vec![AutoPoint { tick: 0, value: from, tension, mode, steps: 3 }, AutoPoint::at(384, to)]
}

/// Two bars of a kick and a bass line through a distortion that sends on to another mixer track,
/// with a clip for a bar from the second beat on each of the newer targets, every shape and two LFOs.
fn song() -> Project {
    let mut p = Project { tempo: 120.0, ..Project::default() };
    let kick = p.channels[0].id;
    p.patterns[0].notes.insert(kick, (0..8).map(|b| Note { start: b * 4 * STEP, ..Note::default() }).collect());
    let bass = p.add_channel(Channel { plugin: Plugin::new(PluginKind::TripleOsc), insert: 2, ..Channel::default() }).unwrap();
    let bass = p.channels[bass].id;
    p.patterns[0].notes.insert(bass, (0..16).map(|b| Note { key: 48, start: b * 2 * STEP, len: STEP, ..Note::default() }).collect());
    p.mixer[2].effects = vec![EffectSlot { plugin: Plugin::new(PluginKind::Distortion), ..EffectSlot::default() }];
    p.mixer[2].sends = vec![Send { to: 3, level: 0.5, sidechain: false }];
    p.mixer[3].effects = vec![EffectSlot { plugin: Plugin::new(PluginKind::Delay), ..EffectSlot::default() }];
    p.clips.push(clip(0, 0, 768, ClipSource::Pattern { index: 0 }));
    let fine = ChannelSettings::FIELDS.iter().position(|f| f.desc.id == "fine").unwrap();
    let lfo = |shape, sync, multiply| Lfo { on: true, shape, sync, multiply, beats: 0.5, hz: 5.0, depth: 0.8, phase: 0.1 };
    let curves = [
        (Target::SendLevel { insert: 2, to: 3 }, shaped(CurveMode::Stairs, 0.3, 0.0, 1.0), Lfo::default()),
        (Target::EffectEnabled { insert: 2, slot: 0 }, shaped(CurveMode::Pulse, 0.0, 0.0, 1.0), Lfo::default()),
        (Target::ChannelPitch { channel: bass }, shaped(CurveMode::Smooth, -0.5, 0.5, 0.6), Lfo::default()),
        (Target::ChannelSetting { channel: bass, setting: fine }, shaped(CurveMode::HalfSine, 0.4, 0.2, 0.9), Lfo::default()),
        (Target::EffectMix { insert: 3, slot: 0 }, shaped(CurveMode::Hold, 0.0, 0.3, 1.0), Lfo::default()),
        (Target::ChannelVolume { channel: kick }, shaped(CurveMode::Single, 0.7, 0.9, 0.4), lfo(LfoShape::Random, true, true)),
        (Target::InsertPan { insert: 2 }, shaped(CurveMode::Single, 0.0, 0.5, 0.5), lfo(LfoShape::Sine, false, false)),
    ];
    for (index, (target, points, lfo)) in curves.into_iter().enumerate() {
        p.automation.push(AutomationClip { target, points, lfo, ..AutomationClip::default() });
        p.clips.push(clip(1 + index, 96, 384, ClipSource::Automation { index }));
    }
    p
}

fn looping(project: Arc<Project>) -> Renderer {
    let mut r = Renderer::new(project, Arc::new(SampleBank::new()), SR as f32);
    r.mode = PlayMode::Song;
    r.play();
    r
}

fn played(r: &mut Renderer, block: usize, blocks: usize) -> Vec<f32> {
    let mut buf = vec![0.0f32; block * 2];
    (0..blocks)
        .flat_map(|_| {
            r.render(&mut buf);
            buf.clone()
        })
        .collect()
}

#[test]
fn shapes_lfos_and_the_newer_targets_are_heard_the_same_on_every_render() {
    let project = Arc::new(song());
    let offline = |project: &Arc<Project>| render_offline(project.clone(), Arc::new(SampleBank::new()), SR, PlayMode::Song, 0.5);
    let out = offline(&project);
    assert!(out.peak() > 0.05 && out.channels.iter().flatten().all(|s| s.is_finite() && s.abs() <= 1.0));
    assert_eq!(fingerprint(&out), fingerprint(&offline(&project)), "the random LFO is no dice: a bounce is the same twice");
    // The live output is the bounce, block for block (the song is four seconds long).
    let live = played(&mut looping(project.clone()), 1024, 3 * SR as usize / 1024);
    let bounced: Vec<f32> = out.channels[0].iter().zip(&out.channels[1]).flat_map(|(l, r)| [*l, *r]).take(live.len()).collect();
    assert!(live == bounced, "what plays is what is bounced");
    // And each clip is heard: muting any one of them makes another song.
    for muted in 1..project.clips.len() {
        let mut without = (*project).clone();
        without.clips[muted].muted = true;
        assert_ne!(fingerprint(&offline(&Arc::new(without))), fingerprint(&out), "{:?}", project.automation[muted - 1].target);
    }
}

#[test]
fn a_switch_curve_is_the_switch_and_a_send_curve_the_send() {
    let level = |target: Target, value: f32| {
        let mut p = song();
        p.clips.truncate(1);
        p.automation = vec![AutomationClip { target, points: vec![AutoPoint::at(0, value)], ..AutomationClip::default() }];
        p.clips.push(clip(1, 0, 768, ClipSource::Automation { index: 0 }));
        p
    };
    // No tail: past the song's end the curve is over and the stored switch is back.
    let bounce = |p: Project| render_offline(Arc::new(p), Arc::new(SampleBank::new()), SR, PlayMode::Song, 0.0);
    // Held off, the effect is as good as switched off in the project; held on, as good as on.
    let switch = Target::EffectEnabled { insert: 2, slot: 0 };
    let stored = |enabled: bool| {
        let mut p = level(switch.clone(), 0.0);
        (p.mixer[2].effects[0].enabled, p.clips[1].muted) = (enabled, true);
        fingerprint(&bounce(p))
    };
    assert_eq!((fingerprint(&bounce(level(switch.clone(), 0.2))), fingerprint(&bounce(level(switch.clone(), 0.5)))), (stored(false), stored(true)));
    assert_ne!(stored(false), stored(true));
    // The send's curve is its level: the delay on the track it feeds is heard as far as the curve is up.
    let send = Target::SendLevel { insert: 2, to: 3 };
    let energy = |p: Project| bounce(p).channels.iter().flatten().map(|s| f64::from(*s).powi(2)).sum::<f64>();
    let (shut, half, open) = (energy(level(send.clone(), 0.0)), energy(level(send.clone(), 0.5)), energy(level(send, 1.0)));
    assert!(shut < half && half < open, "{shut} {half} {open}");
}

#[test]
fn the_newer_targets_are_written_in_place_and_put_back() {
    let project = Arc::new(song());
    let mut live = realtime::Live::of(&project).unwrap();
    for pos in [0.0, 96.0, 200.0, 479.0, 480.0, 700.0, 300.0, 20.0] {
        let mut copy = (*project).clone();
        let playing = automation_at(&project, pos).map(|(target, value)| copy.apply_automation(target, value)).count();
        let inside = (96.0..480.0).contains(&pos);
        assert_eq!((playing, live.automate(&project, Some(pos), &[])), (if inside { 7 } else { 0 }, inside), "at {pos}");
        assert!(live.project.channels == copy.channels && live.project.mixer == copy.mixer && live.project.tempo == copy.tempo, "at {pos}");
        assert_eq!(inside, copy != *project, "at {pos}");
    }
}

#[test]
fn a_warm_renderer_plays_them_without_an_allocation() {
    for block in [64, 1024] {
        let mut r = looping(Arc::new(song()));
        played(&mut r, block, 8 * SR as usize / block);
        let warm = (r.load.allocations, r.held());
        let out = played(&mut r, block, 8 * SR as usize / block);
        assert!(out.iter().any(|s| s.abs() > 0.05));
        assert_eq!((r.load.allocations, r.held()), warm, "{block} frames a block");
    }
}
