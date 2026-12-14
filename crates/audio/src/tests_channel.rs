//! The channel functions: what [`channel::expand`] makes of a note, and how it sounds.

use super::channel::{Event, MAX_EVENTS, Played, Tone, cuts, expand, start};
use super::*;
use loopcraft_project::{Channel, ChannelSettings, Note, Plugin, PluginKind, STEP, drum};

const SR: u32 = 24000;

fn settings(set: &[(&str, f32)]) -> ChannelSettings {
    let mut s = ChannelSettings::default();
    for (id, value) in set {
        assert!(s.set(id, *value), "{id}");
    }
    s
}

fn channel(set: &[(&str, f32)]) -> Channel {
    Channel { settings: settings(set), ..Channel::default() }
}

fn note(key: u8, len: f64) -> Played {
    Played { key, vel: 0.8, pan: 0.0, fine: 0.0, cutoff: 0.0, resonance: 0.0, len, seed: 7 }
}

fn expanded(channels: &[Channel], note: &Played, chord: &[u8]) -> Vec<Event> {
    let chord: Vec<Tone> = chord.iter().map(|key| Tone::of(*key)).collect();
    expanded_tones(channels, note, &chord)
}

fn expanded_tones(channels: &[Channel], note: &Played, chord: &[Tone]) -> Vec<Event> {
    let mut out = Vec::with_capacity(MAX_EVENTS);
    expand(channels, 0, note, chord, &mut out);
    assert_eq!(out.capacity(), MAX_EVENTS, "nothing is allocated");
    out
}

fn keys(set: &[(&str, f32)], note: &Played, chord: &[u8]) -> Vec<u8> {
    expanded(&[channel(set)], note, chord).iter().map(|e| e.key).collect()
}

// ---- the pure function ----

#[test]
fn a_plain_channel_plays_the_note_as_written() {
    let played = Played { key: 62, vel: 0.5, pan: -0.25, fine: 0.3, cutoff: -0.5, resonance: 0.25, len: 48.0, seed: 0 };
    assert_eq!(
        expanded(&[channel(&[])], &played, &[]),
        [Event { channel: 0, at: 0.0, key: 62, vel: 0.5, pan: -0.25, fine: 0.3, cutoff: -0.5, resonance: 0.25, len: 48.0 }]
    );
    assert!(expanded(&[], &played, &[]).is_empty(), "a channel that is not there plays nothing");
}

#[test]
fn the_arpeggiator_walks_the_chord_in_its_direction_at_its_rate() {
    let (chord, bar) = ([60, 64, 67], note(60, 8.0 * f64::from(STEP)));
    assert_eq!(keys(&[("arp", 1.0)], &bar, &chord), [60, 64, 67, 60, 64, 67, 60, 64]);
    assert_eq!(keys(&[("arp", 2.0)], &bar, &chord), [67, 64, 60, 67, 64, 60, 67, 64]);
    assert_eq!(keys(&[("arp", 3.0)], &bar, &chord), [60, 64, 67, 64, 60, 64, 67, 64], "up and down, the ends once");
    assert_eq!(keys(&[("arp", 1.0), ("arp_range", 2.0)], &bar, &chord), [60, 64, 67, 72, 76, 79, 60, 64]);
    assert_eq!(keys(&[("arp", 2.0), ("arp_range", 2.0)], &bar, &chord), [79, 76, 72, 67, 64, 60, 79, 76]);
    assert_eq!(keys(&[("arp", 1.0), ("arp_repeat", 2.0)], &bar, &chord), [60, 60, 64, 64, 67, 67, 60, 60]);
    // A note alone runs over its octaves; one tone up and down is that tone.
    assert_eq!(keys(&[("arp", 3.0), ("arp_range", 3.0)], &bar, &[]), [60, 72, 84, 72, 60, 72, 84, 72]);
    assert_eq!(keys(&[("arp", 3.0)], &note(60, 72.0), &[]), [60, 60, 60]);
    // Tones above the keyboard are rests.
    assert_eq!(keys(&[("arp", 1.0), ("arp_range", 2.0)], &bar, &[120]), [120, 120, 120, 120]);

    // A step every division, held for the gate; the last one ends with the note.
    let steps = expanded(&[channel(&[("arp", 1.0), ("arp_rate", 6.0), ("arp_gate", 0.5)])], &note(60, 120.0), &chord);
    assert_eq!(steps.iter().map(|e| (e.at, e.len, e.key)).collect::<Vec<_>>(), [(0.0, 24.0, 60), (48.0, 24.0, 64), (96.0, 24.0, 67)]);
    let cut = expanded(&[channel(&[("arp", 1.0)])], &note(60, 30.0), &[]);
    assert_eq!(cut.iter().map(|e| (e.at, e.len)).collect::<Vec<_>>(), [(0.0, 24.0 * 0.8f32 as f64), (24.0, 6.0)]);
    // The channel's length scale is the arpeggio's too.
    assert_eq!(keys(&[("arp", 1.0), ("gate", 0.5)], &bar, &chord), [60, 64, 67, 60]);
}

#[test]
fn each_arpeggiated_tone_keeps_its_own_notes_filter_through_octaves_and_echoes() {
    let chord = [Tone { key: 60, cutoff: -0.5, resonance: 0.25 }, Tone { key: 64, cutoff: 0.5, resonance: -0.25 }];
    let set = [("arp", 1.0), ("arp_range", 2.0), ("echoes", 1.0)];
    let bar = Played { cutoff: -0.5, resonance: 0.25, ..note(60, 4.0 * f64::from(STEP)) };
    let played: Vec<(u8, f32, f32)> = expanded_tones(&[channel(&set)], &bar, &chord).iter().map(|e| (e.key, e.cutoff, e.resonance)).collect();
    let (low, high) = ((-0.5, 0.25), (0.5, -0.25));
    let tone = |key: u8, (cutoff, resonance): (f32, f32)| [(key, cutoff, resonance); 2];
    assert_eq!(played, [tone(60, low), tone(64, high), tone(72, low), tone(76, high)].concat());
    // A chord with filters sorted into order, one tone a key.
    let mut messy = vec![chord[1], chord[0], Tone::of(64)];
    Tone::order(&mut messy);
    assert_eq!(messy, [chord[0], Tone::of(64)]);
}

#[test]
fn a_random_arpeggio_is_the_same_for_the_same_note() {
    let (chord, random) = ([60, 64, 67], [("arp", 4.0), ("arp_rate", 0.0)]);
    let run = |seed: u32| keys(&random, &Played { seed, ..note(60, 96.0) }, &chord);
    assert_eq!(run(7), run(7));
    assert_ne!(run(7), run(8), "another note, another arpeggio");
    assert!(run(7).len() == 16 && run(7).iter().all(|k| chord.contains(k)));
    assert!(chord.iter().all(|k| run(7).contains(k)), "{:?}", run(7));
}

#[test]
fn echoes_repeat_the_note_softer_shifted_and_from_side_to_side() {
    let set = [("echoes", 3.0), ("echo_time", 6.0), ("echo_feedback", 0.5), ("echo_pitch", 12.0), ("echo_pan", 1.0)];
    let out = expanded(&[channel(&set)], &note(60, 24.0), &[]);
    assert_eq!(
        out.iter().map(|e| (e.at, e.key, e.pan, e.len)).collect::<Vec<_>>(),
        [(0.0, 60, 0.0, 24.0), (48.0, 72, 1.0, 24.0), (96.0, 84, -1.0, 24.0), (144.0, 96, 1.0, 24.0)]
    );
    assert_eq!(out.iter().map(|e| e.vel).collect::<Vec<_>>(), [0.8, 0.4, 0.2, 0.1]);
    // Echoes that leave the keyboard are dropped, the ones before them stay.
    assert_eq!(keys(&[("echoes", 4.0), ("echo_pitch", 24.0)], &note(100, 24.0), &[]), [100, 124]);
    assert_eq!(keys(&[("echoes", 2.0), ("echo_pitch", -24.0)], &note(30, 24.0), &[]), [30, 6]);
    // Every step of an arpeggio echoes, and a note never becomes more than the cap.
    assert_eq!(keys(&[("arp", 1.0), ("echoes", 1.0), ("echo_pitch", 1.0)], &note(60, 48.0), &[60, 64]), [60, 61, 64, 65]);
    let many = expanded(&[channel(&[("arp", 1.0), ("arp_rate", 0.0), ("echoes", 16.0)])], &note(60, 9600.0), &[]);
    assert_eq!(many.len(), MAX_EVENTS);
}

#[test]
fn range_transpose_and_velocity_are_the_channels() {
    let range = [("key_low", 48.0), ("key_high", 72.0)];
    assert_eq!((keys(&range, &note(47, 24.0), &[]), keys(&range, &note(48, 24.0), &[]), keys(&range, &note(73, 24.0), &[])), (vec![], vec![48], vec![]));
    assert!(keys(&[("key_low", 80.0), ("key_high", 20.0)], &note(60, 24.0), &[]).is_empty(), "an empty range plays nothing");
    assert_eq!(keys(&[("coarse", -12.0)], &note(60, 24.0), &[]), [48]);
    assert!(keys(&[("coarse", 48.0)], &note(100, 24.0), &[]).is_empty() && keys(&[("coarse", -48.0)], &note(10, 24.0), &[]).is_empty());
    let one = |set: &[(&str, f32)]| expanded(&[channel(set)], &Played { fine: 0.25, ..note(60, 24.0) }, &[])[0];
    assert_eq!((one(&[("fine", 50.0)]).fine, one(&[("gate", 2.0)]).len, one(&[("gate", 0.5)]).len), (0.75, 48.0, 12.0));
    assert_eq!((one(&[]).vel, one(&[("vel_amount", 0.0)]).vel, one(&[("fixed_vel", 0.25)]).vel), (0.8, 1.0, 0.25));
    assert!((one(&[("vel_amount", 0.5)]).vel - 0.9).abs() < 1e-6 && (one(&[("vel_amount", 0.5), ("fixed_vel", 0.5)]).vel - 0.75).abs() < 1e-6);
    // A held key keeps its length; its arpeggio runs until the key comes up.
    assert_eq!(one(&[]).len, 24.0);
    assert!(expanded(&[channel(&[("gate", 0.5)])], &note(60, f64::INFINITY), &[])[0].len.is_infinite());
    let held = expanded(&[channel(&[("arp", 1.0)])], &note(60, f64::INFINITY), &[]);
    assert!(held.len() == MAX_EVENTS && held.iter().all(|e| e.at.is_finite() && e.len == 24.0 * 0.8f32 as f64));
}

#[test]
fn a_layer_forwards_the_note_to_its_children_once() {
    let mut channels: Vec<Channel> =
        [&[][..], &[("coarse", 12.0), ("echoes", 1.0)], &[("key_low", 61.0)], &[]].iter().zip(1..).map(|(set, id)| Channel { id, ..channel(set) }).collect();
    channels[0].settings.layer = vec![2, 3, 99, 4];
    // Layers nest; one that comes back to a channel already playing ends there.
    channels[3].settings.layer = vec![1, 4, 2];
    let play = |channels: &[Channel], key: u8| expanded(channels, &note(key, 24.0), &[]).iter().map(|e| (e.channel, e.key, e.at)).collect::<Vec<_>>();
    assert_eq!(play(&channels, 60), [(0, 60, 0.0), (1, 72, 0.0), (1, 72, 48.0), (3, 60, 0.0), (1, 72, 0.0), (1, 72, 48.0)]);
    assert_eq!(play(&channels, 61).iter().filter(|e| e.0 == 2).count(), 1, "each child with its own settings");
    channels[1].muted = true;
    assert_eq!(play(&channels, 60), [(0, 60, 0.0), (3, 60, 0.0)], "a muted child is silent");
    channels[0].settings.layer = vec![1];
    assert_eq!(play(&channels, 60), [(0, 60, 0.0)], "a channel layered under itself plays once");
    // A chain deeper than layers go ends, it does not overflow.
    let chain: Vec<Channel> =
        (1..=40).map(|id| Channel { id, settings: ChannelSettings { layer: vec![id + 1], ..Default::default() }, ..Channel::default() }).collect();
    assert_eq!(play(&chain, 60).len(), 8);
}

#[test]
fn cut_groups_and_mono_say_which_notes_end() {
    let channels = [channel(&[("cut", 2.0)]), channel(&[("cut_by", 2.0)]), channel(&[("mono", 1.0)]), channel(&[("cut", 3.0), ("cut_by", 3.0)]), channel(&[])];
    let table: Vec<Vec<usize>> = (0..5).map(|by| (0..5).filter(|&of| cuts(&channels, by, of)).collect()).collect();
    assert_eq!(table, [vec![1], vec![], vec![2], vec![3], vec![]], "group 0 is no group");
    assert!(!cuts(&channels, 0, 9) && !cuts(&channels, 9, 0));
}

#[test]
fn swing_and_shift_move_where_a_note_starts() {
    let at = |set: &[(&str, f32)], tick: u32| start(&channel(set), tick, 8.0, 0.5);
    assert_eq!((at(&[], 0), at(&[], 24), at(&[], 48), at(&[], 30)), (0.0, 32.0, 48.0, 30.0), "every second sixteenth is late");
    assert_eq!((at(&[("swing", 0.0)], 24), at(&[("swing", 0.5)], 24)), (24.0, 28.0));
    assert_eq!((at(&[("offset", 20.0)], 24), at(&[("offset", -20.0)], 48), at(&[("offset", -100.0)], 0)), (42.0, 38.0, 0.0), "never before the start");
}

// ---- how it sounds ----

fn bank() -> Arc<SampleBank> {
    Arc::new(SampleBank::new())
}

/// A pure tone (FM with no modulation) at full volume.
fn tone(set: &[(&str, f32)]) -> Channel {
    let mut plugin = Plugin::new(PluginKind::Fm);
    assert!(plugin.set(1, 0.0));
    Channel { plugin, volume: 1.0, settings: settings(set), ..Channel::default() }
}

fn hat(open: bool, set: &[(&str, f32)]) -> Channel {
    let mut plugin = Plugin::new(PluginKind::DrumSynth);
    assert!(plugin.set(drum::KIND, if open { 4.0 } else { 3.0 }));
    Channel { plugin, volume: 1.0, settings: settings(set), ..Channel::default() }
}

/// An empty project at 120 BPM (a step is an eighth of a second) with `channels`, each playing its notes.
fn project(channels: Vec<(Channel, Vec<Note>)>) -> Project {
    let mut p = Project { tempo: 120.0, channels: Vec::new(), ..Project::default() };
    for (channel, notes) in channels {
        let ch = p.add_channel(channel).unwrap();
        p.patterns[0].notes.insert(p.channels[ch].id, notes);
    }
    p
}

fn render(p: &Project) -> AudioBuffer {
    let out = render_offline(Arc::new(p.clone()), bank(), SR, PlayMode::Pattern(0), 2.0);
    assert!(out.channels.iter().flatten().all(|s| s.is_finite()) && out.peak() <= 1.0);
    out
}

fn at(step: u32, len: u32, key: u8) -> Note {
    Note { start: step * STEP, len: len * STEP, key, vel: 1.0, ..Note::default() }
}

fn energy(buf: &AudioBuffer, from: f64, to: f64) -> f32 {
    let sr = f64::from(buf.sample_rate);
    buf.channels[0][(from * sr) as usize..((to * sr) as usize).min(buf.frames())].iter().map(|s| s * s).sum()
}

/// The pitch between two times, from the first to the last upward zero crossing.
fn hz(buf: &AudioBuffer, from: f64, to: f64) -> f64 {
    let (sr, x) = (f64::from(buf.sample_rate), &buf.channels[0]);
    let crossings: Vec<f64> = ((from * sr) as usize..(to * sr) as usize)
        .filter(|&i| x[i] <= 0.0 && x[i + 1] > 0.0)
        .map(|i| i as f64 + f64::from(x[i]) / f64::from(x[i] - x[i + 1]))
        .collect();
    match (crossings.first(), crossings.last()) {
        (Some(a), Some(b)) if b > a => (crossings.len() - 1) as f64 * sr / (b - a),
        _ => 0.0,
    }
}

fn near(hz: f64, key: u8) -> bool {
    (hz / f64::from(loopcraft_dsp::note_hz(f32::from(key))) - 1.0).abs() < 0.01
}

#[test]
fn an_arpeggio_plays_the_chord_tones_in_order_at_its_rate() {
    let chord = vec![at(0, 8, 67), at(0, 8, 60), at(0, 8, 64)];
    let out = render(&project(vec![(tone(&[("arp", 1.0)]), chord.clone())]));
    for (step, key) in [60, 64, 67, 60, 64, 67, 60, 64].into_iter().enumerate() {
        let t = step as f64 * 0.125;
        assert!(near(hz(&out, t + 0.02, t + 0.09), key), "step {step}: {}", hz(&out, t + 0.02, t + 0.09));
    }
    assert!(energy(&out, 1.2, 2.0) < 1e-3, "the arpeggio ends with its chord");
    // Twice the rate over two octaves, downwards.
    let fast = render(&project(vec![(tone(&[("arp", 2.0), ("arp_rate", 6.0), ("arp_range", 2.0)]), chord)]));
    for (step, key) in [79, 76, 72, 67].into_iter().enumerate() {
        let t = step as f64 * 0.25;
        assert!(near(hz(&fast, t + 0.02, t + 0.18), key), "step {step}: {}", hz(&fast, t + 0.02, t + 0.18));
    }
}

#[test]
fn echoes_come_at_their_time_and_decay() {
    let echoed = |set: &[(&str, f32)]| render(&project(vec![(hat(false, set), vec![at(0, 1, 60)])]));
    let (dry, out) = (echoed(&[]), echoed(&[("echoes", 3.0), ("echo_time", 6.0), ("echo_feedback", 0.5)]));
    let hits: Vec<f32> = (0..5).map(|n| energy(&out, f64::from(n) * 0.25, f64::from(n) * 0.25 + 0.2)).collect();
    assert_eq!(hits[0], energy(&dry, 0.0, 0.2), "the note itself is untouched");
    assert!(energy(&dry, 0.25, 2.0) == 0.0 && hits[4] == 0.0, "three echoes, no more: {hits:?}");
    for pair in hits[..4].windows(2) {
        assert!((pair[1] / pair[0] - 0.25).abs() < 0.01, "each echo at half the velocity: {hits:?}");
    }
    // Ping-pong: the first echo is on the right, the second on the left.
    let wide = echoed(&[("echoes", 2.0), ("echo_time", 6.0), ("echo_feedback", 1.0), ("echo_pan", 1.0)]);
    let side = |c: usize, from: usize| wide.channels[c][from..from + 4000].iter().map(|s| s * s).sum::<f32>();
    assert!(side(0, 6000) == 0.0 && side(1, 6000) > 0.0 && side(0, 12000) > 0.0 && side(1, 12000) == 0.0);
}

#[test]
fn a_cut_group_chokes_the_open_hat_between_channels() {
    // The closed hat is silent here, so what is heard is the open one.
    let closed = |set: &[(&str, f32)]| Channel { volume: 0.0, ..hat(false, set) };
    let play = |open: &[(&str, f32)], shut: &[(&str, f32)]| render(&project(vec![(hat(true, open), vec![at(0, 1, 60)]), (closed(shut), vec![at(2, 1, 60)])]));
    let (ringing, choked) = (play(&[], &[("cut", 1.0)]), play(&[("cut_by", 1.0)], &[("cut", 1.0)]));
    assert!(energy(&ringing, 0.27, 0.6) > 0.1, "{}", energy(&ringing, 0.27, 0.6));
    assert_eq!(ringing.channels[0][..5900], choked.channels[0][..5900], "untouched until the closed hat plays");
    assert!(energy(&choked, 0.25, 0.257) > 0.0 && energy(&choked, 0.257, 2.0) == 0.0, "gone within a few milliseconds, not with a click");
    assert_eq!(play(&[("cut_by", 2.0)], &[("cut", 1.0)]), ringing, "another group is another matter");
    // A channel that cuts itself: each hit ends the one before.
    let itself = render(&project(vec![(hat(true, &[("cut", 5.0), ("cut_by", 5.0)]), vec![at(0, 1, 60), at(2, 1, 60)])]));
    let once = render(&project(vec![(hat(true, &[]), vec![at(2, 1, 60)])]));
    assert_eq!(itself.channels[0][6200..], once.channels[0][6200..]);
}

#[test]
fn a_mono_channel_plays_one_note_and_glides_with_portamento() {
    // A3 for two beats; A4 starts on the second beat, while it is held.
    let notes = vec![at(0, 8, 57), at(4, 8, 69)];
    let play = |set: &[(&str, f32)]| render(&project(vec![(tone(set), notes.clone())]));
    let (poly, mono, glide) = (play(&[]), play(&[("mono", 1.0)]), play(&[("mono", 1.0), ("porta", 250.0)]));
    let alone = render(&project(vec![(tone(&[]), vec![at(4, 8, 69)])]));
    let level = |out: &AudioBuffer| energy(out, 0.7, 0.9) / energy(&alone, 0.7, 0.9);
    assert!(level(&poly) > 1.5, "without mono both notes sound: {}", level(&poly));
    for out in [&mono, &glide] {
        assert!(near(hz(out, 0.1, 0.45), 57) && near(hz(out, 0.8, 1.4), 69), "{} {}", hz(out, 0.1, 0.45), hz(out, 0.8, 1.4));
        assert!((level(out) - 1.0).abs() < 0.05, "one note's level: {}", level(out));
        assert!(energy(out, 1.9, 3.0) < 1e-3, "it ends with the second note");
    }
    assert!(near(hz(&mono, 0.52, 0.7), 69), "without portamento the new note starts at its key: {}", hz(&mono, 0.52, 0.7));
    let rising = [hz(&glide, 0.5, 0.6), hz(&glide, 0.62, 0.72)];
    assert!(225.0 < rising[0] && rising[0] < rising[1] && rising[1] < 435.0, "the held note glides up: {rising:?}");
    // Notes that do not overlap start afresh, portamento or not.
    let apart = render(&project(vec![(tone(&[("mono", 1.0), ("porta", 250.0)]), vec![at(0, 2, 57), at(4, 4, 69)])]));
    assert!(near(hz(&apart, 0.52, 0.7), 69), "{}", hz(&apart, 0.52, 0.7));
}

#[test]
fn the_polyphony_limit_ends_the_oldest_held_note() {
    let play = |set: &[(&str, f32)]| render(&project(vec![(tone(set), vec![at(0, 8, 57), at(2, 6, 64), at(4, 4, 69)])]));
    let (all, two, one) = (play(&[]), play(&[("max_voices", 2.0)]), play(&[("max_voices", 1.0)]));
    assert_eq!(all.channels[0][..11900], two.channels[0][..11900], "two notes fit");
    let level = |out: &AudioBuffer| energy(out, 0.7, 0.95);
    assert!(level(&all) > level(&two) * 1.2 && level(&two) > level(&one) * 1.2, "{} {} {}", level(&all), level(&two), level(&one));
    assert!(near(hz(&one, 0.3, 0.45), 64) && near(hz(&one, 0.6, 0.95), 69), "the newest note is the one heard");
}

#[test]
fn timing_tuning_and_levels_reach_the_sound() {
    let kick = |set: &[(&str, f32)], swing: f32| {
        let mut p = project(vec![(Channel { settings: settings(set), volume: 1.0, ..Channel::default() }, vec![at(1, 1, 60)])]);
        p.channels[0].plugin = Plugin::new(PluginKind::DrumSynth);
        p.swing = swing;
        render(&p)
    };
    let onset = |out: &AudioBuffer| out.channels[0].iter().position(|s| s.abs() > 1e-4).unwrap() as i64;
    // The second sixteenth is at 3000 frames; full swing makes it a third of a step (1000 frames) late.
    assert!((onset(&kick(&[], 0.0)) - 3000).abs() <= 2 && (onset(&kick(&[], 1.0)) - 4000).abs() <= 2);
    assert!((onset(&kick(&[("swing", 0.5)], 1.0)) - 3500).abs() <= 2 && (onset(&kick(&[("swing", 0.0)], 1.0)) - 3000).abs() <= 2);
    assert!((onset(&kick(&[("offset", 50.0)], 0.0)) - 4200).abs() <= 2 && (onset(&kick(&[("offset", -50.0)], 0.0)) - 1800).abs() <= 2);

    let play = |set: &[(&str, f32)], note: Note| render(&project(vec![(tone(set), vec![note])]));
    let plain = play(&[], at(0, 4, 57));
    assert!(
        near(hz(&play(&[("coarse", 12.0)], at(0, 4, 57)), 0.1, 0.45), 69)
            && near(hz(&play(&[("coarse", -12.0), ("fine", 100.0)], at(0, 4, 57)), 0.1, 0.45), 46)
    );
    assert_eq!(play(&[("key_low", 58.0)], at(0, 4, 57)).peak(), 0.0, "outside its key range the channel is silent");
    assert_eq!(play(&[("gate", 0.5)], at(0, 8, 57)), plain, "half of twice the length");
    let soft = Note { vel: 0.5, ..at(0, 4, 57) };
    let level = |out: &AudioBuffer| (energy(out, 0.1, 0.4) / energy(&plain, 0.1, 0.4)).sqrt();
    assert!((level(&play(&[], soft.clone())) - 0.5).abs() < 0.01 && (level(&play(&[("vel_amount", 0.0)], soft.clone())) - 1.0).abs() < 0.01);
    assert!((level(&play(&[("fixed_vel", 0.25)], soft)) - 0.25).abs() < 0.01);
}

#[test]
fn a_layer_plays_both_children_from_the_song_and_from_the_keys() {
    let mut p = project(vec![(Channel { volume: 0.0, ..tone(&[]) }, vec![at(0, 4, 60)]), (tone(&[]), vec![]), (tone(&[("coarse", 7.0)]), vec![])]);
    (p.channels[1].insert, p.channels[2].insert) = (1, 2);
    p.channels[0].settings.layer = vec![p.channels[1].id, p.channels[2].id];
    let mut block = vec![0.0f32; 4800];
    let mut r = Renderer::new(Arc::new(p.clone()), bank(), SR as f32);
    r.play();
    r.render(&mut block);
    assert!(r.voice_count() == 3 && r.peaks[1][0] > 0.1 && r.peaks[2][0] > 0.1, "{:?}", r.peaks);
    let out = AudioBuffer { sample_rate: SR, channels: vec![block.iter().step_by(2).copied().collect()] };
    let alone = render(&project(vec![(tone(&[]), vec![at(0, 4, 60)])]));
    assert!(energy(&out, 0.03, 0.1) > energy(&alone, 0.03, 0.1) * 1.5, "two tones");
    // A muted child stays out.
    p.channels[2].muted = true;
    let mut r = Renderer::new(Arc::new(p.clone()), bank(), SR as f32);
    r.play();
    r.render(&mut block);
    assert!(r.peaks[1][0] > 0.1 && r.peaks[2][0] == 0.0);

    // A key held on the layer holds its children, and letting go lets them go.
    p.channels[2].muted = false;
    let mut r = Renderer::new(Arc::new(p), bank(), SR as f32);
    r.note_on(0, 60, 1.0);
    r.render(&mut block);
    assert!(r.voice_count() == 3 && r.peaks[1][0] > 0.1 && r.peaks[2][0] > 0.1);
    r.note_off(0, 61);
    r.render(&mut block);
    assert_eq!(r.voice_count(), 3, "another key is not this one");
    r.note_off(0, 60);
    for _ in 0..20 {
        r.render(&mut block);
    }
    assert_eq!((r.voice_count(), r.peaks[1][0]), (0, 0.0));
}

#[test]
fn a_held_key_arpeggiates_and_echoes_until_it_comes_up() {
    let p = project(vec![
        (tone(&[("arp", 1.0), ("arp_range", 2.0)]), vec![]),
        (tone(&[("echoes", 4.0)]), vec![]),
        (tone(&[("mono", 1.0), ("porta", 100.0)]), vec![]),
    ]);
    let mut r = Renderer::new(Arc::new(p), bank(), SR as f32);
    let mut block = vec![0.0f32; 6000];
    let mut heard = Vec::new();
    r.note_on(0, 57, 1.0);
    assert_eq!(r.voice_count(), MAX_EVENTS);
    for _ in 0..2 {
        r.render(&mut block);
        heard.extend(block.iter().step_by(2).copied());
    }
    let out = AudioBuffer { sample_rate: SR, channels: vec![heard] };
    assert!(near(hz(&out, 0.02, 0.09), 57) && near(hz(&out, 0.145, 0.215), 69), "{} {}", hz(&out, 0.02, 0.09), hz(&out, 0.145, 0.215));
    r.note_off(0, 57);
    assert!(r.voice_count() <= 5, "the steps to come are gone: {}", r.voice_count());
    for _ in 0..4 {
        r.render(&mut block);
    }
    assert_eq!(r.voice_count(), 0);

    r.note_on(1, 57, 1.0);
    assert_eq!(r.voice_count(), 5);
    r.note_off(1, 57);
    assert_eq!(r.voice_count(), 1, "the echoes of a released key are not played");
    // Stopping drops what waits, whoever asked for it.
    r.note_on(1, 57, 1.0);
    r.stop();
    for _ in 0..4 {
        r.render(&mut block);
    }
    assert_eq!(r.voice_count(), 0);

    // Legato on a mono channel: one voice, which the last key pressed holds.
    r.note_on(2, 57, 1.0);
    r.render(&mut block);
    r.note_on(2, 69, 1.0);
    assert_eq!(r.voice_count(), 1);
    r.note_off(2, 57);
    r.render(&mut block);
    assert_eq!(r.voice_count(), 1, "the first key coming up does not end the note");
    r.note_off(2, 69);
    for _ in 0..8 {
        r.render(&mut block);
    }
    assert_eq!(r.voice_count(), 0);
}

#[test]
fn a_random_arpeggio_renders_the_same_every_time() {
    let song = |set: &[(&str, f32)]| {
        let chords = vec![at(0, 8, 60), at(0, 8, 64), at(0, 8, 67), at(8, 8, 62), at(8, 8, 65), at(8, 8, 69)];
        Arc::new(project(vec![(tone(set), chords), (hat(false, &[("echoes", 2.0)]), vec![at(0, 1, 60), at(6, 1, 60)])]))
    };
    let random = song(&[("arp", 4.0), ("arp_rate", 2.0), ("arp_range", 2.0), ("echoes", 1.0), ("echo_feedback", 0.4)]);
    let offline = render_offline(random.clone(), bank(), SR, PlayMode::Pattern(0), 1.0);
    assert_eq!(offline, render_offline(random.clone(), bank(), SR, PlayMode::Pattern(0), 1.0), "bit for bit");
    assert_ne!(offline, render_offline(song(&[("arp", 1.0), ("arp_rate", 2.0), ("arp_range", 2.0)]), bank(), SR, PlayMode::Pattern(0), 1.0));
    assert!(offline.peak() > 0.05 && offline.peak() <= 1.0);
    // The live renderer, block by block as the export takes them, plays the same samples.
    let mut r = Renderer::new(random, bank(), SR as f32);
    r.looping = false;
    r.play();
    let mut block = [0.0f32; 2048];
    for chunk in offline.channels[0].as_chunks::<1024>().0.iter().take(40) {
        r.render(&mut block);
        assert!(chunk.iter().zip(block.iter().step_by(2)).all(|(a, b)| a == b));
    }
}

#[test]
fn settings_from_a_damaged_file_never_make_noise_or_a_crash() {
    let mut p = project(vec![(tone(&[]), (0..16).map(|step| at(step, 3, 60)).collect()), (hat(true, &[]), vec![at(0, 1, 60)])]);
    for values in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30] {
        for (i, layer) in [vec![1, 2, 2, 77], vec![2, 1]].into_iter().enumerate() {
            let v = values;
            p.channels[i].settings = ChannelSettings {
                layer,
                max_voices: v,
                porta: v,
                cut: v,
                cut_by: v,
                arp_range: v,
                arp_rate: v,
                arp_gate: v,
                arp_repeat: v,
                echoes: v,
                echo_time: v,
                echo_feedback: v,
                echo_pitch: v,
                echo_pan: v,
                swing: v,
                offset: v,
                gate: v,
                coarse: 0.0,
                fine: v,
                vel_amount: v,
                fixed_vel: v,
                bend_range: v,
                arp: 1.0,
                mono: v,
                key_low: 0.0,
                key_high: 127.0,
            };
        }
        let out = render(&p);
        assert!(out.frames() >= SR as usize * 2);
    }
}
