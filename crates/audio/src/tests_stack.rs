//! Stack depth of the render path. The audio callback runs on a thread the host makes, with a
//! stack whose size is not ours to choose, and a stack that overflows ends the process with no
//! failing test named. So the heaviest song is staged and rendered here on a thread with a small
//! stack and a telling name: scratch that moves from the heap onto the stack kills this test, by
//! that name, long before it can kill a callback. (Measured when this was written: staging and
//! rendering this song takes some 33 KB.)

use super::*;
use loopcraft_project::{Channel, EffectSlot, Note, Plugin, PluginKind};

/// The stack the render path must fit in with room to spare: on Windows some 100 KB of it can be
/// used, which is the most one call chain of ours may take.
const STACK: usize = 128 * 1024;

/// Every generator on a channel of its own, each with an arpeggiated, echoed chord and layered
/// over the next one (so the deepest layer chain and more notes than there are voices), into an
/// insert that carries every effect, as does the master.
fn heaviest() -> (Arc<Project>, Arc<SampleBank>) {
    let mut p = Project::default();
    let every_effect =
        || PluginKind::ALL.iter().filter(|k| !k.is_generator()).map(|k| EffectSlot { plugin: Plugin::new(*k), ..EffectSlot::default() }).collect();
    (p.mixer[0].effects, p.mixer[1].effects) = (every_effect(), every_effect());
    for kind in PluginKind::ALL.iter().filter(|k| k.is_generator()) {
        let mut channel = Channel { plugin: Plugin { sample: "tone".into(), ..Plugin::new(*kind) }, insert: 1, ..Channel::default() };
        for (id, value) in [("arp", 1.0), ("arp_range", 2.0), ("echoes", 2.0)] {
            assert!(channel.settings.set(id, value), "{id}");
        }
        let at = p.add_channel(channel).unwrap();
        let chord = [48, 55, 60, 64, 67, 72].map(|key| Note { key, len: 192, ..Note::default() });
        p.patterns[0].notes.insert(p.channels[at].id, chord.to_vec());
    }
    let ids: Vec<u32> = p.channels.iter().map(|c| c.id).collect();
    for (channel, next) in p.channels.iter_mut().zip(ids.iter().skip(1)) {
        channel.settings.layer = vec![*next];
    }
    let tone = (0..8000).map(|i| (i as f32 * 0.05).sin() * 0.4).collect();
    let mut bank = SampleBank::new();
    bank.insert("tone".into(), Arc::new(AudioBuffer { sample_rate: 16000, channels: vec![tone] }));
    (Arc::new(p), Arc::new(bank))
}

#[test]
fn the_heaviest_song_is_staged_and_rendered_on_a_small_stack() {
    let (project, bank) = heaviest();
    let work = move || {
        // As a device plays it, block by block, with a change of project staged on the way.
        let mut r = Renderer::new(project.clone(), bank.clone(), 22050.0);
        r.play();
        let (mut block, mut peak, mut most) = ([0.0f32; 512], 0.0f32, 0);
        for n in 0..40 {
            if n == 20 {
                let staged = r.basis().stage(project.clone());
                drop(r.install(staged));
            }
            r.render(&mut block);
            assert!(block.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            (peak, most) = (block.iter().fold(peak, |peak, s| peak.max(s.abs())), most.max(r.voice_count()));
        }
        // And as an export renders it.
        let out = render_offline(project, bank, 22050, PlayMode::Pattern(0), 0.2);
        (peak, most, out.peak())
    };
    let thread = std::thread::Builder::new().name("the render path on a 128 KB stack".into()).stack_size(STACK);
    let (peak, most, exported) = thread.spawn(work).unwrap().join().unwrap();
    assert!(peak > 0.01 && exported > 0.01, "it sounds: {peak} {exported}");
    // (A kit with no samples in it leaves a few of them unused.)
    assert!(most > MAX_VOICES * 9 / 10, "nearly every voice there is was sounding: {most}");
}
