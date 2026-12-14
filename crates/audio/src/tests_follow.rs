//! A held note follows its instrument: a parameter that is automated, or turned by hand, moves
//! the tone inside the note, without restarting it and without an allocation.

use super::*;
use loopcraft_project::{AutoPoint, AutomationClip, Channel, Clip, Note, Plugin, PluginKind, osc3};

const SR: u32 = 24000;

/// One note of the Triple Osc held for a bar, its low-pass taken from `from` to `to` across it.
fn sweep(from: f32, to: f32) -> Arc<Project> {
    let mut p = Project { tempo: 120.0, ..Project::default() };
    p.patterns[0].notes.clear();
    let ch = p.add_channel(Channel { plugin: Plugin::new(PluginKind::TripleOsc), ..Channel::default() }).unwrap();
    let id = p.channels[ch].id;
    p.patterns[0].notes.insert(id, vec![Note { key: 48, start: 0, len: 384, ..Note::default() }]);
    let target = Target::ChannelParam { channel: id, param: osc3::CUTOFF };
    p.automation.push(AutomationClip { target, points: vec![AutoPoint::at(0, from), AutoPoint::at(384, to)], ..AutomationClip::default() });
    for (track, source) in [ClipSource::Pattern { index: 0 }, ClipSource::Automation { index: 0 }].into_iter().enumerate() {
        p.clips.push(Clip { track, start: 0, len: 384, offset: 0, source, muted: false, group: 0, audio: Default::default() });
    }
    Arc::new(p)
}

/// How much of the left side's energy between the frames `at` is in its sample-to-sample
/// movement: low for a dull tone, high for a bright one.
fn brightness(left: &[f32], at: std::ops::Range<usize>) -> f32 {
    let part = &left[at];
    let moved: f32 = part.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum();
    moved / part.iter().map(|s| s * s).sum::<f32>().max(1e-9)
}

#[test]
fn a_filter_sweep_opens_a_held_note() {
    let bar = 2 * SR as usize;
    let render = |from, to| render_offline(sweep(from, to), Arc::new(SampleBank::new()), SR, PlayMode::Song, 0.0).channels[0].clone();
    let (swept, shut) = (render(0.2, 0.9), render(0.2, 0.2));
    assert!(swept.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    let (early, late) = (bar / 8..bar / 4, bar * 3 / 4..bar * 7 / 8);
    // The one note of the bar is much brighter near its end than near its start...
    assert!(brightness(&swept, late.clone()) > 8.0 * brightness(&swept, early.clone()), "{} {}", brightness(&swept, late), brightness(&swept, early));
    // ...which it is not with the filter left where it was.
    assert!(brightness(&shut, late.clone()) < 2.0 * brightness(&shut, early.clone()), "{} {}", brightness(&shut, late), brightness(&shut, early));
}

#[test]
fn following_allocates_nothing_and_steps_no_further_than_a_block() {
    let mut r = Renderer::new(sweep(0.2, 0.9), Arc::new(SampleBank::new()), SR as f32);
    (r.mode, r.looping) = (PlayMode::Song, false);
    r.play();
    let mut block = [0.0f32; 256];
    r.render(&mut block);
    let warm = r.load.allocations;
    let (mut last, mut jump) = (block[254], 0.0f32);
    for _ in 0..300 {
        r.render(&mut block);
        // The filter keeps its state when its cutoff moves: no click where two blocks meet.
        jump = jump.max((block[0] - last).abs());
        last = block[254];
    }
    assert_eq!(r.load.allocations, warm);
    assert!(jump < 0.2, "{jump}");
}

#[test]
fn a_knob_turned_by_hand_moves_a_note_that_is_held() {
    let mut p = Project::default();
    let ch = p.add_channel(Channel { plugin: Plugin::new(PluginKind::Fm), ..Channel::default() }).unwrap();
    let mut r = Renderer::new(Arc::new(p.clone()), Arc::new(SampleBank::new()), SR as f32);
    r.note_on(ch, 60, 1.0);
    let heard = |r: &mut Renderer| {
        let mut block = vec![0.0f32; 4096];
        r.render(&mut block);
        brightness(&block.iter().step_by(2).copied().collect::<Vec<_>>(), 1024..2048)
    };
    let before = heard(&mut r);
    // More modulation: more partials, in the note that is already sounding.
    p.channels[ch].plugin.set(1, 0.0);
    r.set_project(Arc::new(p.clone()));
    let plain = heard(&mut r);
    p.channels[ch].plugin.set(1, 8.0);
    r.set_project(Arc::new(p));
    let rich = heard(&mut r);
    assert!(before.is_finite() && rich > 4.0 * plain, "{before} {plain} {rich}");
}
