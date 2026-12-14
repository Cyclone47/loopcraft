//! Working with audio in the playlist: crossfades between audio clips, cutting clips at the
//! playhead, at a sample's transients and around its silences, and what of its sample a clip
//! plays ([`ClipAudio`]). A clip's own gain, fades, stretch and pitch are `playlist.clipProps`
//! (`audioedit.rs`); bouncing and freezing are in `bounce.rs`.

use std::sync::Arc;

use loopcraft_audio::ticks_to_secs;
use loopcraft_dsp::AudioBuffer;
use loopcraft_project::{Clip, ClipSource, FadeCurve, MAX_TICK, STEP, Tick, sampler};
use serde_json::{Value, json};

use crate::arrange::{clip_at, clip_list, cut, piece, playhead};
use crate::commands::{Command, cmd, num, tick};
use crate::{Error, Result, Session};

pub const COMMANDS: &[Command] = &[
    cmd(
        "playlist.crossfade",
        "Crossfade clips",
        "",
        "",
        "clips (indexes: those of them that overlap or meet) | clip (with its neighbours); curve? (linear|equalPower|sCurve; equalPower), len? (ticks two clips that only meet are made to overlap by, as far as their samples go on; a step)",
        crossfade,
    ),
    cmd("playlist.split", "Split at playhead", "", "", "clips (indexes), tick? (the playhead)", split),
    cmd("playlist.chop", "Chop at transients", "", "", "clip (an audio clip), sensitivity? (0–1: how faint a transient still cuts; 0.5)", chop),
    cmd(
        "playlist.stripSilence",
        "Strip silence",
        "",
        "",
        "clip (an audio clip), threshold? (dB below full scale that counts as silence; -48), min? (the shortest silence taken out, in milliseconds; 100)",
        strip_silence,
    ),
];

/// The most clips one chop or strip leaves.
const MAX_PARTS: usize = 1024;

/// What an audio clip plays of its channel's sample.
pub struct ClipAudio<'a> {
    pub buf: &'a Arc<AudioBuffer>,
    /// The frames of the sample the clip can reach: its sampler's region, end exclusive.
    pub span: (f64, f64),
    /// The frames a tick of the clip runs through, as it is stretched or repitched.
    pub per_tick: f64,
}

impl ClipAudio<'_> {
    /// How long the whole of the sample is as the clip plays it, in ticks.
    pub fn ticks(&self) -> f64 {
        (self.span.1 - self.span.0) / self.per_tick
    }

    /// The frame of the sample at `tick` of what the clip plays (its offset counts from 0).
    pub fn frame(&self, tick: f64) -> f64 {
        self.span.0 + tick * self.per_tick
    }

    /// The loudest sample of `frame`, over the channels.
    fn level(&self, frame: usize) -> f32 {
        self.buf.channels.iter().filter_map(|c| c.get(frame)).fold(0.0, |top, s| top.max(s.abs()))
    }
}

impl Session {
    /// What `clip` plays of its sample; `None` for a clip that is not audio, or whose sample is not loaded.
    /// shortcut: the sampler's own pitch and tempo-following stretch are not counted in, as the
    /// playlist's waveform does not count them; read them here when a clip of such a sampler is cut wrongly.
    pub fn clip_audio(&self, clip: &Clip) -> Option<ClipAudio<'_>> {
        let ClipSource::Audio { channel } = clip.source else { return None };
        let plugin = &self.project.channels.iter().find(|c| c.id == channel)?.plugin;
        let buf = self.sample(&plugin.sample).filter(|buf| buf.frames() > 0)?;
        let ((lo, hi), _) = sampler::regions(plugin);
        let frames = buf.frames() as f64;
        let per_tick = f64::from(buf.sample_rate.max(1)) * ticks_to_secs(&self.project, 1) * clip.audio.speed();
        Some(ClipAudio { buf, span: (f64::from(lo) * frames, f64::from(hi) * frames), per_tick: per_tick.max(1e-9) })
    }
}

/// The audio clip the command names, with what it plays: forwards, as the cutting commands need it.
fn forwards<'a>(s: &'a Session, p: &Value, what: &str) -> Result<(usize, Clip, ClipAudio<'a>)> {
    let (i, clip) = clip_at(s, p)?;
    let audio = s.clip_audio(&clip).ok_or_else(|| Error::BadParam(format!("clip {i} is not an audio clip with a sample loaded")))?;
    if clip.audio.reversed {
        return Err(Error::BadParam(format!("clip {i} plays backwards: play it forwards to {what}")));
    }
    Ok((i, clip, audio))
}

pub(crate) fn curve(p: &Value, key: &str) -> Result<Option<FadeCurve>> {
    let named =
        |curve: &Value| serde_json::from_value(curve.clone()).map_err(|_| Error::BadParam(format!("{key} {curve} is not one of linear, equalPower, sCurve")));
    p.get(key).filter(|curve| !curve.is_null()).map(named).transpose()
}

/// Fades each clip out into the one that follows it on its track where the two play the same
/// channel and overlap: the fade out of the one and the fade in of the other take the overlap.
/// Two that only meet are first made to overlap, each by what its sample still holds there.
fn crossfade(s: &mut Session, p: &Value) -> Result<Value> {
    let chosen = if p.get("clips").is_some() { clip_list(s, p)? } else { vec![clip_at(s, p)?.0] };
    let (shape, want) = (curve(p, "curve")?.unwrap_or(FadeCurve::EqualPower), tick(p, "len").unwrap_or(STEP));
    // One clip crosses into its neighbours; of several, those that are both chosen.
    let involved = |a: usize, b: usize| if chosen.len() == 1 { chosen.contains(&a) || chosen.contains(&b) } else { chosen.contains(&a) && chosen.contains(&b) };
    let clips = &s.project.clips;
    let follows = |a: &Clip, b: &Clip| {
        matches!(a.source, ClipSource::Audio { .. })
            && a.source == b.source
            && a.track == b.track
            && b.start > a.start
            && b.start <= a.end()
            && b.end() > a.end()
    };
    let mut pairs = Vec::new();
    for (i, a) in clips.iter().enumerate() {
        let next = clips.iter().enumerate().filter(|(j, b)| follows(a, b) && involved(i, *j)).min_by_key(|(_, b)| b.start);
        let Some((j, b)) = next else { continue };
        // How far the first can play on past its end, and the second start before its start.
        let on = s.clip_audio(a).filter(|_| !a.audio.reversed).map_or(0.0, |audio| audio.ticks() - f64::from(a.offset) - f64::from(a.len));
        let (on, back) = (on.clamp(0.0, f64::from(want)) as Tick, if b.audio.reversed { 0 } else { b.offset.min(want).min(a.len.saturating_sub(1)) });
        let meet = a.end() == b.start;
        let later = if meet { on.min(want / 2).max(want.saturating_sub(back).min(on)) } else { 0 };
        let earlier = if meet { back.min(want - later) } else { 0 };
        let overlap = a.end().saturating_add(later).saturating_sub(b.start - earlier).min(a.len.saturating_add(later)).min(b.len.saturating_add(earlier));
        if overlap > 0 {
            pairs.push((i, j, later, earlier, overlap));
        }
    }
    if pairs.is_empty() {
        let why = "no two audio clips of one channel overlap there, or meet with audio left to cross over";
        return Err(Error::BadParam(format!("{why}: drag one over the other first")));
    }
    let clips = &mut s.edit().clips;
    for &(i, j, later, earlier, overlap) in &pairs {
        if let Some(a) = clips.get_mut(i) {
            a.len = a.len.saturating_add(later).min(MAX_TICK);
            (a.audio.fade_out, a.audio.curve_out) = (overlap, shape);
        }
        if let Some(b) = clips.get_mut(j) {
            (b.start, b.offset, b.len) = (b.start - earlier, b.offset - earlier, b.len.saturating_add(earlier).min(MAX_TICK));
            (b.audio.fade_in, b.audio.curve_in) = (overlap, shape);
        }
    }
    Ok(json!({"crossfades": pairs.iter().map(|(i, j, .., overlap)| json!({"from": i, "to": j, "len": overlap})).collect::<Vec<_>>(), "clips": chosen}))
}

/// Cuts every one of the clips that lies across the playhead in two there.
fn split(s: &mut Session, p: &Value) -> Result<Value> {
    let (list, at) = (clip_list(s, p)?, tick(p, "tick").unwrap_or_else(|| playhead(s)));
    let across: Vec<usize> = list.iter().copied().filter(|i| s.project.clips.get(*i).is_some_and(|c| c.start < at && at < c.end())).collect();
    if across.is_empty() {
        return Err(Error::BadParam(format!("none of the clips lies across tick {at}: put the playhead inside one")));
    }
    let project = s.edit();
    let made: Vec<usize> = across.iter().flat_map(|i| cut(project, *i, &[at])).collect();
    Ok(json!({"tick": at, "clips": list.into_iter().chain(made).collect::<Vec<_>>()}))
}

/// Cuts clip `i` at the song ticks `cuts` and answers with the clips it is now.
fn parts(s: &mut Session, i: usize, mut cuts: Vec<Tick>) -> Result<Value> {
    cuts.sort_unstable();
    cuts.dedup();
    if cuts.len() >= MAX_PARTS {
        return Err(Error::BadParam(format!("that would cut the clip into {} parts: {MAX_PARTS} is the most", cuts.len() + 1)));
    }
    let made = cut(s.edit(), i, &cuts);
    Ok(json!({"clips": std::iter::once(i).chain(made).collect::<Vec<_>>()}))
}

/// Cuts an audio clip at the transients of its sample: each part starts on a hit.
fn chop(s: &mut Session, p: &Value) -> Result<Value> {
    let (i, clip, audio) = forwards(s, p, "chop it")?;
    let floor = 1.0 - num(p, "sensitivity").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
    // The sample's transients are kept with it; one that is not there (it was never registered) is looked through here.
    let ClipSource::Audio { channel } = clip.source else { return Err(Error::BadParam(format!("clip {i} is not an audio clip"))) };
    let kept = s.project.channels.iter().find(|c| c.id == channel).and_then(|c| s.bank.onsets.get(&c.plugin.sample)).cloned();
    let onsets = kept.unwrap_or_else(|| loopcraft_dsp::onsets(audio.buf).into());
    let at = |frame: usize| ((frame as f64 - audio.span.0) / audio.per_tick - f64::from(clip.offset)).round() + f64::from(clip.start);
    let inside = |at: &f64| *at > f64::from(clip.start) && *at < f64::from(clip.end());
    let cuts: Vec<Tick> = onsets.iter().filter(|o| o.strength >= floor).map(|o| at(o.frame)).filter(inside).map(|at| at as Tick).collect();
    if cuts.is_empty() {
        return Err(Error::BadParam("no transient that strong lies inside the clip: raise the sensitivity".into()));
    }
    parts(s, i, cuts)
}

/// Takes the silent stretches out of an audio clip: what sounds stays where it is, as clips of its own.
fn strip_silence(s: &mut Session, p: &Value) -> Result<Value> {
    let (i, clip, audio) = forwards(s, p, "strip its silence")?;
    let floor = loopcraft_dsp::db_to_gain(num(p, "threshold").unwrap_or(-48.0).clamp(-120.0, 0.0) as f32);
    let least = (num(p, "min").unwrap_or(100.0).clamp(1.0, 60_000.0) / 1000.0 * f64::from(audio.buf.sample_rate)).max(1.0) as usize;
    // The frames the clip plays; past the end of the sample it plays nothing.
    let (from, to) = (audio.frame(f64::from(clip.offset)), audio.frame(f64::from(clip.offset) + f64::from(clip.len)));
    let (from, to) = (from.max(0.0) as usize, to.max(0.0) as usize);
    let sounds = |frame: usize| frame < audio.span.1 as usize && audio.level(frame) >= floor;
    // The song tick a frame plays at: a silence loses only the ticks that lie wholly in it.
    let tick_of = |frame: usize| (frame as f64 - audio.span.0) / audio.per_tick - f64::from(clip.offset) + f64::from(clip.start);
    let (mut kept, mut at, mut quiet) = (Vec::new(), clip.start, None);
    for frame in (from..to).chain(std::iter::once(usize::MAX)) {
        match (frame != usize::MAX && !sounds(frame), quiet) {
            (true, None) => quiet = Some(frame),
            (false, Some(since)) => {
                let until = frame.min(to);
                let (start, end) = ((tick_of(since).ceil() as Tick).max(clip.start), (tick_of(until).floor() as Tick).min(clip.end()));
                // A silence that runs to the end of the clip takes the end with it.
                let end = if until == to { clip.end() } else { end };
                if until - since >= least && end > start {
                    kept.push((at, start));
                    at = end;
                }
                quiet = None;
            }
            _ => {}
        }
    }
    kept.push((at, clip.end()));
    kept.retain(|(start, end)| end > start);
    // What went: the gaps between what is left, and an end that no longer reaches the clip's.
    let whole = usize::from(kept.first().is_some_and(|(start, _)| *start == clip.start)) + usize::from(kept.last().is_some_and(|(_, end)| *end == clip.end()));
    let silences = (kept.len() + 1).saturating_sub(whole);
    if kept.is_empty() {
        return Err(Error::BadParam(format!("clip {i} is silent from end to end: delete it instead")));
    }
    if kept == [(clip.start, clip.end())] {
        return Ok(json!({"clips": [i], "removed": 0}));
    }
    if kept.len() > MAX_PARTS {
        return Err(Error::BadParam(format!("that would leave {} clips: {MAX_PARTS} is the most; ask for longer silences", kept.len())));
    }
    let mut left = kept.iter().filter_map(|(start, end)| piece(&clip, *start, *end));
    let clips = &mut s.edit().clips;
    if let (Some(first), Some(head)) = (clips.get_mut(i), left.next()) {
        *first = head;
    }
    let made = clips.len();
    clips.extend(left);
    Ok(json!({"clips": std::iter::once(i).chain(made..clips.len()).collect::<Vec<_>>(), "removed": silences}))
}

#[cfg(test)]
mod tests {
    use loopcraft_project::{Channel, Plugin, PluginKind};

    use super::*;

    const RATE: u32 = 9600;

    /// A session at 60 BPM (a tick is 100 frames) with a sampler channel playing `sample`.
    fn session(sample: Vec<f32>) -> (Session, usize) {
        let mut s = Session::default();
        s.add_sample("take.wav", AudioBuffer { sample_rate: RATE, channels: vec![sample] });
        let project = s.edit();
        project.tempo = 60.0;
        let i =
            project.add_channel(Channel { plugin: Plugin { sample: "take.wav".into(), ..Plugin::new(PluginKind::Sampler) }, ..Channel::default() }).unwrap();
        (s, i)
    }

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }

    fn shapes(s: &Session) -> Vec<(u32, u32, u32)> {
        s.project.clips.iter().map(|c| (c.start, c.len, c.offset)).collect()
    }

    fn fades(s: &Session, clip: usize) -> (u32, FadeCurve, u32, FadeCurve) {
        let a = s.project.clips[clip].audio;
        (a.fade_in, a.curve_in, a.fade_out, a.curve_out)
    }

    /// Ten seconds (960 ticks) of a steady level.
    fn steady() -> Vec<f32> {
        vec![0.5; RATE as usize * 10]
    }

    #[test]
    fn overlapping_clips_cross_over_and_meeting_ones_are_made_to_overlap() {
        let (mut s, ch) = session(steady());
        for (track, start, len) in [(0, 0, 200), (0, 150, 200), (1, 0, 96), (1, 96, 96), (2, 0, 96)] {
            run(&mut s, "playlist.addClip", json!({"audio": ch, "track": track, "start": start, "len": len}));
        }
        run(&mut s, "playlist.addClip", json!({"track": 2, "start": 96}));
        // Two that overlap: the overlap is the fade out of the one and the fade in of the other.
        let out = run(&mut s, "playlist.crossfade", json!({"clips": [0, 1]}));
        assert_eq!(out["crossfades"], json!([{"from": 0, "to": 1, "len": 50}]));
        assert_eq!((fades(&s, 0), fades(&s, 1)), ((0, FadeCurve::Linear, 50, FadeCurve::EqualPower), (50, FadeCurve::EqualPower, 0, FadeCurve::Linear)));
        assert_eq!(shapes(&s)[..2], [(0, 200, 0), (150, 200, 0)], "nothing moved");
        // Two that meet: the first plays on, as the second has nothing before its start.
        run(&mut s, "playlist.crossfade", json!({"clip": 3, "curve": "sCurve", "len": 48}));
        assert_eq!((shapes(&s)[2], shapes(&s)[3]), ((0, 144, 0), (96, 96, 0)));
        assert_eq!((fades(&s, 2).2, fades(&s, 3).0, fades(&s, 3).1), (48, 48, FadeCurve::SCurve));
        run(&mut s, "edit.undo", json!({}));
        // With audio on both sides each gives half.
        run(&mut s, "playlist.setClip", json!({"clip": 3, "offset": 96}));
        run(&mut s, "playlist.crossfade", json!({"clip": 2, "len": 48, "curve": "linear"}));
        assert_eq!((shapes(&s)[2], shapes(&s)[3], fades(&s, 2).2, fades(&s, 3).0), ((0, 120, 0), (72, 120, 72), 48, 48));
        // At the end of its sample the first has nothing to play on with: the second starts earlier.
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "playlist.setClip", json!({"clip": 2, "offset": 864}));
        run(&mut s, "playlist.crossfade", json!({"clips": [2, 3], "len": 48}));
        assert_eq!((shapes(&s)[2], shapes(&s)[3]), ((0, 96, 864), (48, 144, 48)));

        // Nothing to cross: one clip alone, a pattern clip beside it, clips of other tracks, a bad curve.
        let before = s.project.clone();
        for bad in [
            json!({"clip": 4}),
            json!({"clips": [4, 5]}),
            json!({"clips": [0, 2]}),
            json!({"clip": 99}),
            json!({}),
            json!({"clips": [0, 1], "curve": "wobbly"}),
        ] {
            assert!(s.execute("playlist.crossfade", &bad).is_err(), "{bad}");
        }
        assert_eq!(s.project, before);
    }

    #[test]
    fn clips_split_at_the_playhead_and_chop_at_their_transients() {
        // A hit every second (96 ticks), from half a second in.
        let mut sample = vec![0.0f32; RATE as usize * 4];
        for hit in 0..4 {
            for (t, x) in sample.iter_mut().skip(RATE as usize / 2 + hit * RATE as usize).take(600).enumerate() {
                *x = 0.8 * (-(t as f32) / 120.0).exp() * if t % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        let (mut s, ch) = session(sample);
        run(&mut s, "playlist.addClip", json!({"audio": ch, "track": 0, "start": 100, "len": 384}));
        run(&mut s, "playlist.addClip", json!({"track": 1, "start": 0, "len": 384}));
        run(&mut s, "playlist.clipProps", json!({"clip": 0, "fade_in": 10, "fade_out": 10}));
        let before = s.project.clone();

        let out = run(&mut s, "playlist.split", json!({"clips": [0, 1], "tick": 200}));
        assert_eq!((out["clips"].clone(), shapes(&s)), (json!([0, 1, 2, 3]), vec![(100, 100, 0), (0, 200, 0), (200, 284, 100), (200, 184, 200)]));
        run(&mut s, "edit.undo", json!({}));
        // With no tick, at the playhead; only the clips across it are cut.
        s.with_renderer(|r| r.seek(390.0));
        assert_eq!(run(&mut s, "playlist.split", json!({"clips": [0, 1]}))["clips"], json!([0, 1, 2]));
        assert_eq!(shapes(&s), [(100, 290, 0), (0, 384, 0), (390, 94, 290)]);
        run(&mut s, "edit.undo", json!({}));
        assert!(s.execute("playlist.split", &json!({"clips": [0], "tick": 100})).is_err() && s.execute("playlist.split", &json!({"tick": 200})).is_err());

        // The hits are at 48, 144, 240 and 336 ticks of the sample: each starts a clip, with the offset that keeps it in place.
        let out = run(&mut s, "playlist.chop", json!({"clip": 0}));
        assert_eq!(out["clips"], json!([0, 2, 3, 4, 5]));
        let chopped: Vec<_> = [0, 2, 3, 4, 5].iter().map(|i| shapes(&s)[*i]).collect();
        assert_eq!(chopped, [(100, 48, 0), (148, 96, 48), (244, 96, 144), (340, 96, 240), (436, 48, 336)]);
        assert_eq!((fades(&s, 0).0, fades(&s, 0).2, fades(&s, 3).0, fades(&s, 5).2), (10, 0, 0, 10), "the outer ends keep their fades");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project, before, "one undo step");
        // A clip that starts inside the sample is cut where its own hits are; a stretched one where they land.
        run(&mut s, "playlist.setClip", json!({"clip": 0, "offset": 100, "len": 150}));
        run(&mut s, "playlist.chop", json!({"clip": 0, "sensitivity": 1}));
        assert_eq!(shapes(&s), [(100, 44, 100), (0, 384, 0), (144, 96, 144), (240, 10, 240)]);
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "playlist.clipProps", json!({"clip": 0, "stretch": 2}));
        run(&mut s, "playlist.chop", json!({"clip": 0}));
        assert_eq!(shapes(&s)[2..], [(196, 192, 96), (388, 192, 288), (580, 192, 480), (772, 96, 672)]);
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "edit.undo", json!({}));

        let before = s.project.clone();
        run(&mut s, "playlist.clipProps", json!({"clip": 0, "reversed": true}));
        for (bad, why) in [(json!({"clip": 0}), "backwards"), (json!({"clip": 1}), "not an audio clip"), (json!({"clip": 9}), "clip 9")] {
            for command in ["playlist.chop", "playlist.stripSilence"] {
                let refused = s.execute(command, &bad).unwrap_err().to_string();
                assert!(refused.contains(why), "{command} {bad}: {refused}");
            }
        }
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "playlist.setClip", json!({"clip": 0, "len": 40}));
        assert!(s.execute("playlist.chop", &json!({"clip": 0})).unwrap_err().to_string().contains("sensitivity"));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project, before);
    }

    #[test]
    fn a_cut_inside_a_fade_shares_the_fade_and_the_level_never_jumps_up() {
        let (mut s, ch) = session(steady());
        run(&mut s, "playlist.addClip", json!({"audio": ch, "track": 0, "start": 100, "len": 500}));
        run(&mut s, "playlist.clipProps", json!({"clip": 0, "fade_in": 200, "fade_out": 200}));
        let played =
            |s: &Session| loopcraft_audio::render_offline(s.project.clone(), s.bank(), RATE, loopcraft_audio::PlayMode::Song, 0.0).channels.swap_remove(0);
        let whole = played(&s);
        // Inside the fade in: the first part keeps the fade, which it is too short to finish; the second has the 80 ticks left of it.
        run(&mut s, "playlist.split", json!({"clips": [0], "tick": 220}));
        assert_eq!(shapes(&s), [(100, 120, 0), (220, 380, 120)]);
        assert_eq!((fades(&s, 0).0, fades(&s, 0).2, fades(&s, 1).0, fades(&s, 1).2), (200, 0, 80, 200));
        // Inside the fade out: the second part keeps it, the first has what was left before the cut.
        run(&mut s, "playlist.split", json!({"clips": [1], "tick": 480}));
        assert_eq!((fades(&s, 1).0, fades(&s, 1).2, fades(&s, 2).0, fades(&s, 2).2), (80, 80, 0, 200));
        // A property set on a part leaves the fade it was not asked about as long as it was.
        run(&mut s, "playlist.clipProps", json!({"clip": 0, "curve_in": "sCurve"}));
        run(&mut s, "playlist.clipProps", json!({"clip": 0, "curve_in": "linear"}));
        assert_eq!(fades(&s, 0).0, 200);
        // As heard (a tick is 100 frames): the same up to the first cut, between the fades and from the
        // second cut on, where each part is at the level the fade had reached. After the first cut and
        // before the second the level dips (see `arrange::piece`), and is never above what it was,
        // but for what the first part still rings on by as its note is let go.
        let cut = played(&s);
        let frames = |from: usize, to: usize| from * 100 + 50..to * 100 - 50;
        for same in [frames(0, 220), frames(300, 400), frames(480, 600)] {
            let apart = same.clone().map(|at| (whole[at] - cut[at]).abs()).fold(0.0, f32::max);
            assert!(apart < 0.01, "{same:?}: {apart}");
        }
        assert!(whole[21_900].abs() > 0.2 && cut[22_100].abs() < whole[22_100].abs() && cut[47_900].abs() < 0.01);
        let over = whole.iter().zip(&cut).map(|(whole, cut)| cut.abs() - whole.abs()).fold(0.0, f32::max);
        assert!(over < 0.05, "{over}");
    }

    #[test]
    fn silence_is_stripped_out_of_a_clip() {
        // Sound for a second, silence for two, sound for one, then a short gap and sound to the end.
        let mut sample = vec![0.5f32; RATE as usize * 6];
        for (from, to) in [(1.0, 3.0), (4.0, 4.05)] {
            sample[(from * RATE as f32) as usize..(to * RATE as f32) as usize].fill(0.0);
        }
        let (mut s, ch) = session(sample);
        run(&mut s, "playlist.addClip", json!({"audio": ch, "track": 0, "start": 10, "len": 768}));
        run(&mut s, "playlist.clipProps", json!({"clip": 0, "fade_in": 5, "fade_out": 5, "gain": -3}));
        let before = s.project.clone();
        // The two seconds go; the gap is shorter than a silence has to be; past its end the sample is silence too.
        let out = run(&mut s, "playlist.stripSilence", json!({"clip": 0}));
        assert_eq!((out["clips"].clone(), out["removed"].as_u64()), (json!([0, 1]), Some(2)));
        assert_eq!(shapes(&s), [(10, 96, 0), (298, 288, 288)]);
        assert_eq!((fades(&s, 0).0, fades(&s, 0).2, fades(&s, 1).0, s.project.clips[1].audio.gain), (5, 0, 0, -3.0));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project, before, "one undo step");
        // Asked for shorter silences, the gap goes as well.
        run(&mut s, "playlist.stripSilence", json!({"clip": 0, "min": 20}));
        assert_eq!(shapes(&s), [(10, 96, 0), (298, 96, 288), (398, 188, 388)]);
        run(&mut s, "edit.undo", json!({}));

        // Nothing silent in it is nothing to undo; all of it silent is refused.
        run(&mut s, "playlist.setClip", json!({"clip": 0, "len": 90}));
        let steps = s.history().0.len();
        assert_eq!(run(&mut s, "playlist.stripSilence", json!({"clip": 0}))["removed"], 0);
        assert_eq!(s.history().0.len(), steps);
        run(&mut s, "playlist.setClip", json!({"clip": 0, "offset": 120, "len": 90}));
        assert!(s.execute("playlist.stripSilence", &json!({"clip": 0})).unwrap_err().to_string().contains("silent from end to end"));
        // A threshold above the sound makes silence of it.
        run(&mut s, "playlist.setClip", json!({"clip": 0, "offset": 0, "len": 90}));
        assert!(s.execute("playlist.stripSilence", &json!({"clip": 0, "threshold": -1})).is_err());
    }
}
