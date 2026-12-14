//! Arrangement commands: working on playlist clips as blocks of song, time markers, and tidying
//! the channel list.

use std::sync::Arc;

use loopcraft_project::{AudioProps, Clip, ClipSource, MAX_TICK, Marker, MarkerKind, Project, Tick, Track};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{Command, cmd, fits_track, flag, index, missing, need, notes_mut, num, text, tick};
use crate::steps::{MANY, each};
use crate::{COMMANDS as ALL, Error, Result, Session};

/// The playlist's time selection and tool, and what the zoom commands ask of the playlist.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The selected stretch of the song (start, end) in ticks: what the time commands work on.
    pub time: Option<(Tick, Tick)>,
    /// The stretch of the song a zoom command wants on screen, until the playlist takes it.
    #[serde(skip)]
    pub show: Option<(Tick, Tick)>,
    /// What the pointer does on the grid.
    pub tool: crate::views::Tool,
    /// Whether the lane of the tempo curve and the signature changes shows under the ruler.
    pub tempo_lane: bool,
    /// The playlist track that is armed for recording: audio takes go to it.
    /// shortcut: a place, not the track itself: inserting, deleting or moving a track above it
    /// leaves the light where it was. Follow the track if arming is ever kept with the project.
    pub armed: Option<usize>,
}

impl State {
    /// What is the user's and not the project's or a window's: it stays when those go.
    pub(crate) fn kept(&self) -> State {
        State { tool: self.tool, tempo_lane: self.tempo_lane, ..State::default() }
    }
}

/// Clips cut or copied in the playlist, their starts counted from the start of what was copied,
/// and how long that was.
#[derive(Default)]
pub struct Clipboard {
    clips: Vec<Clip>,
    len: Tick,
    /// The project they were copied in. Clips name their pattern or automation clip by its place
    /// in the project, which may be another by the time they are pasted: see [`relocate`].
    from: Option<Arc<Project>>,
}

/// What a copied clip played in the project `then`, found in the project as it is `now`; `None`
/// when it is gone since. A pattern or an automation clip is the one in its old place if that one
/// is unchanged, else its equal wherever that is by now, else (none came or went, and the one in
/// its place is `alike`) the one in its place, edited since.
/// shortcut: one that was edited and has moved since is taken for gone; give patterns and
/// automation clips ids of their own if that is ever met.
fn relocate(then: &Project, now: &Project, source: &ClipSource) -> Option<ClipSource> {
    fn find<T: PartialEq>(then: &[T], now: &[T], i: usize, alike: impl Fn(&T, &T) -> bool) -> Option<usize> {
        // What was not there when it was copied has not gone since.
        let (Some(was), is) = (then.get(i), now.get(i)) else { return Some(i) };
        let edited = || is.filter(|is| then.len() == now.len() && alike(was, is)).map(|_| i);
        if is == Some(was) { Some(i) } else { now.iter().position(|other| other == was).or_else(edited) }
    }
    if std::ptr::eq(then, now) {
        return Some(source.clone());
    }
    let has = |project: &Project, id: u32| project.channels.iter().any(|c| c.id == id);
    Some(match *source {
        ClipSource::Pattern { index } => {
            ClipSource::Pattern { index: find(&then.patterns, &now.patterns, index, |a, b| a.name == b.name || a.notes == b.notes)? }
        }
        ClipSource::Automation { index } => ClipSource::Automation { index: find(&then.automation, &now.automation, index, |a, b| a.target == b.target)? },
        ClipSource::Audio { channel } => (has(now, channel) || !has(then, channel)).then(|| source.clone())?,
    })
}

pub use loopcraft_project::MAX_TRACKS;
const TIME: &str = "start?, end? (ticks; the time selection when omitted)";

pub const COMMANDS: &[Command] = &[
    cmd("playlist.duplicateClip", "Duplicate clip", "", "", "clip (the copy follows it on the same track)", duplicate_clip),
    cmd("playlist.sliceClip", "Slice clip", "", "", "clip, tick (song position inside the clip)", slice_clip),
    cmd("playlist.moveClips", "Move clips", "", "", "clips (indexes), dstart? (ticks), dtrack? (tracks); the group keeps its shape", move_clips),
    cmd("playlist.removeClips", "Delete clips", "", "", "clips (indexes)", remove_clips),
    cmd("playlist.duplicateClips", "Duplicate clips", "", "", "clips (indexes; the copies follow the group's span)", duplicate_clips),
    cmd("playlist.muteClips", "Mute clips", "", "", "clips (indexes), muted? (toggles when omitted)", mute_clips),
    cmd("playlist.makeUnique", "Make clip unique", "", "", "clip (a pattern clip: it gets its own copy of the pattern)", make_unique),
    cmd("playlist.soloTrack", "Solo playlist track", "", "", "track (mutes every other track; again unmutes them all)", solo_track),
    cmd("transport.loop", "Set loop region", "", "", "start, end (ticks; song mode loops over the region)", set_loop),
    cmd("transport.clearLoop", "Clear loop region", "", "", "", clear_loop),
    cmd("playlist.insertSpace", "Insert space", "", "", "tick, len (everything from tick on moves later; a clip across tick is cut there)", |s, p| {
        shift(s, p, true)
    }),
    cmd(
        "playlist.deleteSpace",
        "Delete space",
        "",
        "",
        "tick, len (what lies in the range goes, clips across its edges are cut there; the rest closes up)",
        |s, p| shift(s, p, false),
    ),
    cmd("playlist.selectTime", "Select time", "", "", "start, end (ticks; neither clears the selection)", select_time),
    cmd("playlist.cutTime", "Cut time", "", "", TIME, |s, p| take_time(s, p, true, true)),
    cmd("playlist.copyTime", "Copy time", "", "", TIME, |s, p| take_time(s, p, true, false)),
    cmd("playlist.deleteTime", "Delete time", "", "", TIME, |s, p| take_time(s, p, false, true)),
    cmd("playlist.pasteTime", "Paste time", "", "", "at? (ticks; the start of the time selection, else the playhead; what follows moves later)", paste_time),
    cmd("playlist.insertSilence", "Insert silence", "", "", TIME, insert_silence),
    cmd("playlist.loopSelection", "Loop the time selection", "", "", TIME, |s, p| {
        time_range(s, p).and_then(|(start, end)| set_loop(s, &json!({"start": start, "end": end})))
    }),
    cmd("playlist.selectClipsInTime", "Select clips in the time selection", "", "", TIME, select_clips_in_time),
    cmd("playlist.copyClips", "Copy clips", "", "", "clips (indexes)", |s, p| copy_clips(s, p, false)),
    cmd("playlist.cutClips", "Cut clips", "", "", "clips (indexes)", |s, p| copy_clips(s, p, true)),
    cmd(
        "playlist.pasteClips",
        "Paste clips",
        "",
        "",
        "at? (ticks; the playhead when omitted), track? (where the topmost clip lands; its own when omitted)",
        paste_clips,
    ),
    cmd("playlist.insertTrack", "Insert track", "", "", "track (the new, empty track takes this place; later ones move down)", insert_track),
    cmd("playlist.deleteTrack", "Delete track", "", "", "track (its clips go with it; later tracks move up)", delete_track),
    cmd("playlist.moveTrack", "Move track", "", "", "track, to (index; its clips move with it)", move_track),
    cmd("playlist.zoomFit", "Zoom to fit the song", "", "Ctrl+Shift+F", "", zoom_fit),
    cmd("playlist.zoomSelection", "Zoom to selection", "", "Ctrl+Shift+E", "clips? (indexes; the time selection when omitted)", zoom_selection),
    cmd(
        "marker.add",
        "Add time marker",
        "",
        "Alt+T",
        "tick? (the playhead when omitted), name?, kind? (plain|loop|end|signature|jump|pause|stop|record|skip), to? (where a jump marker goes on, in ticks), \
         numerator?, denominator?",
        marker_add,
    ),
    cmd(
        "marker.set",
        "Change time marker",
        "",
        "",
        "marker, name?, tick?, kind? (plain|loop|end|signature|jump|pause|stop|record|skip), to? (where a jump marker goes on, in ticks), numerator? (1–32), \
         denominator? (1, 2, 4, 8, 16 or 32): a signature marker goes to the nearest bar line, and the ones after it move on to their next bar line when the bars \
         before them change; the jumps to a marker that moves follow it",
        marker_set,
    ),
    cmd(
        "marker.signature",
        "Add time signature change",
        "",
        "",
        "tick? or bar? (1 = the first, as the ruler counts; the playhead when both are omitted), numerator (1–32), denominator? (1, 2, 4, 8, 16 or 32; the one in \
         force there), or name ('7/8'): from the nearest bar line on the song is in that signature; it replaces a change already there, and at the start of the \
         song it is the project's own signature",
        marker_signature,
    ),
    cmd("marker.remove", "Delete time marker", "", "", "marker", marker_remove),
    cmd("marker.next", "Jump to next marker", "", "Alt+Right", "", |s, _| to_marker(s, &json!({"delta": 1}))),
    cmd("marker.prev", "Jump to previous marker", "", "Alt+Left", "", |s, _| to_marker(s, &json!({"delta": -1}))),
    cmd("transport.toMarker", "Jump to marker", "", "", "delta (1 = next, -1 = previous)", to_marker),
    cmd(
        "playlist.quantizeJumps",
        "Quantise song jumps",
        "",
        "",
        "value (none|beat|bar|2bars|4bars: the line a jump waits for while the song plays)",
        |s, p| {
            s.edit().jumps = crate::perform::word(p, "value", "none, beat, bar, 2bars and 4bars")?;
            Ok(json!({"value": s.project.jumps}))
        },
    ),
    cmd("channel.moveUp", "Move channel up", "", "Alt+Up", MANY, |s, p| each(s, p, false, |s, p| nudge_channel(s, p, true))),
    cmd("channel.moveDown", "Move channel down", "", "Alt+Down", MANY, |s, p| each(s, p, true, |s, p| nudge_channel(s, p, false))),
    cmd("channel.fillSteps", "Fill steps", "", "", "channel?, pattern?, every (steps: 2, 4, 8…), offset? (steps)", fill_steps),
    cmd("channel.routeToFree", "Route to free mixer track", "", "", MANY, |s, p| each(s, p, false, route_to_free)),
    cmd("options.project", "Project settings", "", "", "title? (or name), beats_per_bar? (1–32)", project_settings),
    cmd("view.tempoTapper", "Tap tempo", "View/Tap tempo", "Ctrl+Shift+T", "seconds (a clock reading; tap again within two seconds)", tap_tempo),
    cmd("view.undoHistory", "Undo history", "View/Undo history", "", "", |s, _| {
        // The history is a folder of the browser's project tree.
        s.view.browser = true;
        Ok(Value::Null)
    }),
    cmd("edit.history", "Undo history", "", "", "", |s, _| {
        let (undo, redo) = s.history();
        Ok(json!({"undo": undo, "redo": redo}))
    }),
    cmd("channel.selectUnused", "Select unused channels", "Tools/Select unused channels", "", "", select_unused),
];

pub(crate) fn clip_at(s: &Session, p: &Value) -> Result<(usize, Clip)> {
    let i = need(p, "clip")? as usize;
    s.project.clips.get(i).cloned().map(|c| (i, c)).ok_or_else(|| missing("clip", i))
}

fn duplicate_clip(s: &mut Session, p: &Value) -> Result<Value> {
    let (_, clip) = clip_at(s, p)?;
    let clips = &mut s.edit().clips;
    clips.push(Clip { start: clip.end().min(MAX_TICK), group: 0, ..clip });
    Ok(json!({"clip": clips.len() - 1}))
}

fn slice_clip(s: &mut Session, p: &Value) -> Result<Value> {
    let (i, clip) = clip_at(s, p)?;
    let at = tick(p, "tick").ok_or_else(|| Error::BadParam("'tick' is required".into()))?;
    if at <= clip.start || at >= clip.end() {
        return Err(Error::BadParam(format!("tick {at} is not inside the clip ({}–{})", clip.start, clip.end())));
    }
    let made = cut(s.edit(), i, &[at]);
    Ok(json!({"clip": made.last()}))
}

/// Cuts clip `i` at each of the song ticks `cuts` (ascending) that lies inside it: the first part
/// stays in the clip's place, the others join the end of the list, where they are returned.
pub(crate) fn cut(project: &mut Project, i: usize, cuts: &[Tick]) -> Vec<usize> {
    let Some(clip) = project.clips.get(i).cloned() else { return Vec::new() };
    let inside = cuts.iter().copied().filter(|at| *at > clip.start && *at < clip.end());
    let mut edges: Vec<Tick> = std::iter::once(clip.start).chain(inside).chain(std::iter::once(clip.end())).collect();
    edges.dedup();
    let mut parts = edges.windows(2).filter_map(|edge| piece(&clip, edge[0], edge[1]));
    if let (Some(first), Some(head)) = (project.clips.get_mut(i), parts.next()) {
        *first = head;
    }
    let made = project.clips.len();
    project.clips.extend(parts);
    (made..project.clips.len()).collect()
}

/// The part of a clip that lies in the song from `from` to `to`, if any. What is cut away is cut
/// from the source as well (the rest plays what it played), and takes the fade at its end with it.
/// A cut inside a fade leaves each side its share: the part that keeps the clip's end keeps the
/// whole fade (too short to finish it, it stops at the level the fade had reached there), and the
/// other part gets what is left of the fade, which so ends when it did.
/// shortcut: that other part fades from (or to) silence, not from the level the fade had reached,
/// so the level steps at the cut; give `AudioProps` a level to fade from if that is heard.
pub(crate) fn piece(clip: &Clip, from: Tick, to: Tick) -> Option<Clip> {
    let (start, end) = (clip.start.max(from), clip.end().min(to));
    let audio = AudioProps {
        fade_in: clip.audio.fade_in.saturating_sub(start - clip.start),
        fade_out: clip.audio.fade_out.saturating_sub(clip.end().saturating_sub(end)),
        ..clip.audio
    };
    (end > start).then(|| Clip { start, len: end - start, offset: clip.offset.saturating_add(start - clip.start).min(MAX_TICK), audio, ..clip.clone() })
}

/// Replaces the song from `from` to `to` with `gap` ticks of silence: what lies in the range goes,
/// clips across its edges are cut there, and everything after it (markers too) follows the change
/// in length. With `from` equal to `to` nothing goes: the song opens up at that point.
fn ripple(project: &mut Project, from: Tick, to: Tick, gap: Tick) {
    // (What is pushed past the end of time stops there.)
    let land = |at: Tick| at.saturating_sub(to).saturating_add(from).saturating_add(gap).min(MAX_TICK);
    // A clip that reaches across the whole range leaves two parts: the later ones join the end of
    // the list, so the clips before them keep their indexes.
    let mut tails = Vec::new();
    let clips = std::mem::take(&mut project.clips).into_iter().filter_map(|clip| {
        let tail = piece(&clip, to, Tick::MAX).map(|tail| Clip { start: land(tail.start), ..tail });
        match piece(&clip, 0, from) {
            Some(head) => {
                tails.extend(tail);
                Some(head)
            }
            None => tail,
        }
    });
    project.clips = clips.collect();
    project.clips.extend(tails);
    project.markers.retain(|m| m.tick < from || m.tick >= to);
    project.markers.iter_mut().filter(|m| m.tick >= to).for_each(|m| m.tick = land(m.tick));
    // A jump goes where what it went to went, and from what is gone to where it was.
    project.markers.iter_mut().filter(|m| m.kind == MarkerKind::Jump && m.to >= from).for_each(|m| m.to = if m.to >= to { land(m.to) } else { from });
    // A change of time signature that the move took off its bar line goes on to the next.
    project.settle_signatures();
}

/// `start` and `end` when the parameters name a range: both or neither, the end after the start.
fn range(p: &Value) -> Result<Option<(Tick, Tick)>> {
    match (tick(p, "start"), tick(p, "end")) {
        (None, None) => Ok(None),
        (Some(start), Some(end)) if end > start => Ok(Some((start, end))),
        (Some(start), Some(end)) => Err(Error::BadParam(format!("the range must end after it starts ({start}–{end})"))),
        _ => Err(Error::BadParam("'start' and 'end' (ticks) go together".into())),
    }
}

/// The range a time command works on: the one it is given, else the time selection.
fn time_range(s: &Session, p: &Value) -> Result<(Tick, Tick)> {
    let none = || Error::BadParam("no time is selected: select some (playlist.selectTime) or pass 'start' and 'end' (ticks)".into());
    range(p)?.or(s.view.arrange.time).ok_or_else(none)
}

fn select_time(s: &mut Session, p: &Value) -> Result<Value> {
    s.view.arrange.time = range(p)?;
    Ok(json!({"time": s.view.arrange.time}))
}

/// Copies the range to the clipboard (`copy`), takes it out of the song (`remove`), or both.
fn take_time(s: &mut Session, p: &Value, copy: bool, remove: bool) -> Result<Value> {
    let (from, to) = time_range(s, p)?;
    if copy {
        let clips = s.project.clips.iter().filter_map(|c| piece(c, from, to)).map(|c| Clip { start: c.start - from, ..c }).collect();
        s.clips = Clipboard { clips, len: to - from, from: Some(s.project.clone()) };
    }
    if remove {
        ripple(s.edit(), from, to, 0);
        s.view.arrange.time = None;
    }
    Ok(json!({"start": from, "end": to}))
}

/// Adds the clipboard's clips at `at`, the topmost on track `top` (its own when `None`): the rest
/// keep their places below it, as far as there are tracks. Returns the new clips' indexes. A clip
/// whose pattern, audio or automation clip is gone since it was copied is left out; with all of
/// them gone, nothing is pasted and the command says so.
fn place(s: &mut Session, at: Tick, top: Option<usize>) -> Result<Vec<usize>> {
    let first = s.clips.clips.iter().map(|c| c.track).min().unwrap_or(0);
    let last = s.project.tracks.len().saturating_sub(1);
    let then = s.clips.from.as_ref().unwrap_or(&s.project);
    let landed = |c: &Clip| {
        let source = relocate(then, &s.project, &c.source)?;
        Some(Clip {
            source,
            start: c.start.saturating_add(at).min(MAX_TICK),
            track: (c.track - first).saturating_add(top.unwrap_or(first)).min(last),
            ..c.clone()
        })
    };
    let copies: Vec<Clip> = s.clips.clips.iter().filter_map(landed).collect();
    if copies.is_empty() && !s.clips.clips.is_empty() {
        return Err(Error::NotFound("what the copied clips played: it is no longer in the project, so there is nothing to paste".into()));
    }
    for clip in &copies {
        fits_track(&s.project, clip.track, &clip.source)?;
    }
    let clips = &mut s.edit().clips;
    let from = clips.len();
    clips.extend(copies);
    crate::workspace::fresh_groups(clips, from);
    Ok((from..clips.len()).collect())
}

pub(crate) fn playhead(s: &Session) -> Tick {
    s.with_renderer(|r| r.pos_ticks()).clamp(0.0, f64::from(MAX_TICK)) as Tick
}

/// Opens the song up at `at` by the length that was copied and puts the copy there.
fn paste_time(s: &mut Session, p: &Value) -> Result<Value> {
    let len = s.clips.len;
    if len == 0 {
        return Err(Error::BadParam("nothing is copied: copy some time or some clips first".into()));
    }
    let at = tick(p, "at").or(s.view.arrange.time.map(|time| time.0)).unwrap_or_else(|| playhead(s));
    ripple(s.edit(), at, at, len);
    let clips = place(s, at, None)?;
    let end = at.saturating_add(len).min(MAX_TICK);
    s.view.arrange.time = Some((at, end));
    Ok(json!({"start": at, "end": end, "clips": clips}))
}

fn insert_silence(s: &mut Session, p: &Value) -> Result<Value> {
    let (from, to) = time_range(s, p)?;
    ripple(s.edit(), from, from, to - from);
    Ok(json!({"start": from, "end": to}))
}

/// Every clip that sounds inside the range (with the rest of its group): the playlist selects them.
fn select_clips_in_time(s: &mut Session, p: &Value) -> Result<Value> {
    let (from, to) = time_range(s, p)?;
    let inside = s.project.clips.iter().enumerate().filter(|(_, c)| c.start < to && c.end() > from).map(|(i, _)| i).collect();
    let clips = crate::workspace::grouped(&s.project, inside);
    s.view.composer.select = Some(clips.clone());
    Ok(json!({"clips": clips}))
}

fn copy_clips(s: &mut Session, p: &Value, cut: bool) -> Result<Value> {
    let list = clip_list(s, p)?;
    let chosen = || list.iter().filter_map(|i| s.project.clips.get(*i));
    let from = chosen().map(|c| c.start).min().unwrap_or(0);
    let len = chosen().map(Clip::end).max().unwrap_or(0).saturating_sub(from);
    s.clips = Clipboard { clips: chosen().map(|c| Clip { start: c.start - from, ..c.clone() }).collect(), len, from: Some(s.project.clone()) };
    if cut {
        remove_clips(s, p)?;
    }
    Ok(json!({"copied": list.len()}))
}

fn paste_clips(s: &mut Session, p: &Value) -> Result<Value> {
    if s.clips.clips.is_empty() {
        return Err(Error::BadParam("no clips are copied: cut or copy some first".into()));
    }
    let top = p.get("track").filter(|track| !track.is_null()).map(|_| track_at(s, p)).transpose()?;
    let clips = place(s, tick(p, "at").unwrap_or_else(|| playhead(s)), top)?;
    Ok(json!({"clips": clips}))
}

/// The `track` parameter: a track the playlist has.
pub(crate) fn track_at(s: &Session, p: &Value) -> Result<usize> {
    let i = p.get("track").and_then(Value::as_u64).ok_or_else(|| Error::BadParam("'track' (index) is required".into()))? as usize;
    if i < s.project.tracks.len() { Ok(i) } else { Err(missing("track", i)) }
}

/// Renumbers the tracks the clips are on: `to` says where a track went, `None` that it is gone,
/// and its clips with it.
fn retrack(project: &mut Project, to: impl Fn(usize) -> Option<usize>) {
    project.clips.retain_mut(|clip| to(clip.track).map(|track| clip.track = track).is_some());
}

fn insert_track(s: &mut Session, p: &Value) -> Result<Value> {
    let count = s.project.tracks.len();
    // One past the last track adds a track at the end.
    let i = index(p, "track", count)?;
    if i > count {
        return Err(missing("track", i));
    }
    if count >= MAX_TRACKS {
        return Err(Error::BadParam(format!("a playlist holds at most {MAX_TRACKS} tracks")));
    }
    let project = s.edit();
    project.tracks.insert(i, Track::default());
    retrack(project, |track| Some(if track >= i { track.saturating_add(1) } else { track }));
    Ok(json!({"track": i}))
}

fn delete_track(s: &mut Session, p: &Value) -> Result<Value> {
    let i = track_at(s, p)?;
    if s.project.tracks.len() < 2 {
        return Err(Error::BadParam("the playlist keeps its last track".into()));
    }
    let project = s.edit();
    project.tracks.remove(i);
    retrack(project, |track| if track == i { None } else { Some(if track > i { track - 1 } else { track }) });
    Ok(Value::Null)
}

fn move_track(s: &mut Session, p: &Value) -> Result<Value> {
    let i = track_at(s, p)?;
    let to = p.get("to").and_then(Value::as_u64).ok_or_else(|| Error::BadParam("'to' (track index) is required".into()))? as usize;
    if to >= s.project.tracks.len() {
        return Err(missing("track", to));
    }
    if to != i {
        let project = s.edit();
        let track = project.tracks.remove(i);
        project.tracks.insert(to, track);
        // The tracks between the two places each step one towards where it came from.
        retrack(project, |track| {
            Some(if track == i {
                to
            } else if (i..=to).contains(&track) {
                track - 1
            } else if (to..=i).contains(&track) {
                track + 1
            } else {
                track
            })
        });
    }
    Ok(json!({"track": to}))
}

fn zoom_fit(s: &mut Session, _: &Value) -> Result<Value> {
    s.view.arrange.show = Some((0, s.project.song_len().max(s.project.bar_ticks())));
    Ok(Value::Null)
}

/// Shows the span of the given clips, else the time selection.
fn zoom_selection(s: &mut Session, p: &Value) -> Result<Value> {
    let span = if p.get("clips").and_then(Value::as_array).is_some_and(|clips| !clips.is_empty()) {
        let list = clip_list(s, p)?;
        let chosen = || list.iter().filter_map(|i| s.project.clips.get(*i));
        chosen().map(|c| c.start).min().zip(chosen().map(Clip::end).max())
    } else {
        s.view.arrange.time
    };
    let (start, end) = span.ok_or_else(|| Error::BadParam("nothing is selected: select clips or some time first".into()))?;
    s.view.arrange.show = Some((start, end.max(start.saturating_add(1))));
    Ok(json!({"start": start, "end": end}))
}

/// The `clips` parameter: the clips it names and the rest of their groups, each once, in ascending order.
pub(crate) fn clip_list(s: &Session, p: &Value) -> Result<Vec<usize>> {
    let list = p.get("clips").and_then(Value::as_array).filter(|l| !l.is_empty());
    let list = list.ok_or_else(|| Error::BadParam("'clips' (a list of clip indexes, at least one) is required".into()))?;
    let mut clips = list
        .iter()
        .map(|v| {
            let i = crate::commands::whole(v).ok_or_else(|| Error::BadParam(format!("'clips' holds clip indexes, not {v}")))?;
            if i < s.project.clips.len() { Ok(i) } else { Err(missing("clip", i)) }
        })
        .collect::<Result<Vec<_>>>()?;
    clips.sort_unstable();
    clips.dedup();
    Ok(crate::workspace::grouped(&s.project, clips))
}

/// Moves a group of clips in time and across tracks. The group keeps its shape: it stops as a
/// whole at the start of the song and at the first and last track.
fn move_clips(s: &mut Session, p: &Value) -> Result<Value> {
    let list = clip_list(s, p)?;
    let delta = |key: &str| crate::commands::delta(p, key);
    let last = i64::try_from(s.project.tracks.len().saturating_sub(1)).unwrap_or(i64::MAX);
    let track = |c: &Clip| i64::try_from(c.track).unwrap_or(i64::MAX);
    let chosen = || list.iter().filter_map(|i| s.project.clips.get(*i));
    let first_start = chosen().map(|c| i64::from(c.start)).min().unwrap_or(0);
    let (top, bottom) = (chosen().map(track).min().unwrap_or(0), chosen().map(track).max().unwrap_or(0));
    let (dstart, dtrack) = (delta("dstart").max(-first_start), delta("dtrack").min(last.saturating_sub(bottom)).max(-top));
    // Nothing to do is not an edit (a drag held against the edge asks for this every frame).
    if dstart != 0 || dtrack != 0 {
        if dtrack != 0 {
            for clip in chosen() {
                fits_track(&s.project, track(clip).saturating_add(dtrack).clamp(0, last) as usize, &clip.source)?;
            }
        }
        let clips = &mut s.edit().clips;
        for (_, clip) in clips.iter_mut().enumerate().filter(|(i, _)| list.binary_search(i).is_ok()) {
            clip.start = i64::from(clip.start).saturating_add(dstart).clamp(0, i64::from(MAX_TICK)) as u32;
            clip.track = track(clip).saturating_add(dtrack).clamp(0, last) as usize;
        }
    }
    Ok(json!({"dstart": dstart, "dtrack": dtrack}))
}

fn remove_clips(s: &mut Session, p: &Value) -> Result<Value> {
    let list = clip_list(s, p)?;
    let mut at = 0;
    s.edit().clips.retain(|_| {
        at += 1;
        list.binary_search(&(at - 1)).is_err()
    });
    Ok(json!({"removed": list.len()}))
}

/// Copies a group of clips to just after the span it covers, so repeating it tiles the song.
fn duplicate_clips(s: &mut Session, p: &Value) -> Result<Value> {
    let list = clip_list(s, p)?;
    let chosen: Vec<Clip> = list.iter().filter_map(|i| s.project.clips.get(*i).cloned()).collect();
    let from = chosen.iter().map(|c| c.start).min().unwrap_or(0);
    let span = chosen.iter().map(Clip::end).max().unwrap_or(0).saturating_sub(from);
    let clips = &mut s.edit().clips;
    let first = clips.len();
    clips.extend(chosen.into_iter().map(|c| Clip { start: c.start.saturating_add(span).min(MAX_TICK), ..c }));
    crate::workspace::fresh_groups(clips, first);
    Ok(json!({"clips": (first..clips.len()).collect::<Vec<_>>()}))
}

/// Mutes or unmutes a group of clips; with no `muted`, unmutes when all are muted, else mutes.
fn mute_clips(s: &mut Session, p: &Value) -> Result<Value> {
    let list = clip_list(s, p)?;
    let all = list.iter().all(|i| s.project.clips.get(*i).is_some_and(|c| c.muted));
    let muted = flag(p, "muted").unwrap_or(!all);
    let clips = &mut s.edit().clips;
    for (_, clip) in clips.iter_mut().enumerate().filter(|(i, _)| list.binary_search(i).is_ok()) {
        clip.muted = muted;
    }
    Ok(json!({"muted": muted}))
}

/// Gives a pattern clip its own copy of its pattern (and selects the copy), so editing it leaves
/// the other clips of that pattern alone.
fn make_unique(s: &mut Session, p: &Value) -> Result<Value> {
    let (i, clip) = clip_at(s, p)?;
    let ClipSource::Pattern { index } = clip.source else { return Err(Error::BadParam(format!("clip {i} is not a pattern clip"))) };
    let clone = ALL.iter().find(|c| c.id == "pattern.clone").ok_or_else(|| Error::UnknownCommand("pattern.clone".into()))?;
    let made = (clone.run)(s, &json!({"pattern": index}))?;
    let pattern = made["pattern"].as_u64().ok_or_else(|| Error::NotFound("the cloned pattern".into()))? as usize;
    // The copy is a pattern its track does not hold yet.
    fits_track(&s.project, clip.track, &ClipSource::Pattern { index: pattern })?;
    if let Some(clip) = s.edit().clips.get_mut(i) {
        clip.source = ClipSource::Pattern { index: pattern };
    }
    Ok(json!({"pattern": pattern}))
}

/// Mutes every track but this one; when that is already so, unmutes them all.
fn solo_track(s: &mut Session, p: &Value) -> Result<Value> {
    let i = track_at(s, p)?;
    let solo = !s.project.tracks.iter().enumerate().all(|(j, t)| t.muted == (j != i));
    for (j, track) in s.edit().tracks.iter_mut().enumerate() {
        track.muted = solo && j != i;
    }
    Ok(json!({"solo": solo}))
}

fn set_loop(s: &mut Session, p: &Value) -> Result<Value> {
    let (start, end) = range(p)?.ok_or_else(|| Error::BadParam("'start' and 'end' (ticks) are required".into()))?;
    s.loop_range = Some((start, end));
    Ok(json!({"start": start, "end": end}))
}

fn clear_loop(s: &mut Session, _: &Value) -> Result<Value> {
    s.loop_range = None;
    Ok(Value::Null)
}

fn shift(s: &mut Session, p: &Value, insert: bool) -> Result<Value> {
    let from = tick(p, "tick").ok_or_else(|| Error::BadParam("'tick' is required".into()))?;
    let len = tick(p, "len").filter(|l| *l > 0).ok_or_else(|| Error::BadParam("'len' (ticks, more than 0) is required".into()))?;
    let (to, gap) = if insert { (from, len) } else { (from.saturating_add(len), 0) };
    ripple(s.edit(), from, to, gap);
    Ok(Value::Null)
}

/// What a marker is asked to be: nothing when the command does not say.
fn marker_kind(p: &Value) -> Result<Option<MarkerKind>> {
    let named = |kind: &Value| serde_json::from_value(kind.clone()).map_err(|_| Error::BadParam(format!("kind {kind} is none a marker has: see marker.add")));
    p.get("kind").map(named).transpose()
}

/// Puts `marker` in its place among the others and answers with where it lies. A signature marker
/// takes the signature `p` names (else the one it had, else the one in force there), goes to the
/// nearest bar line and replaces one already on it; the signature markers after it keep their tick
/// while that is still a bar line and else move on to the next ([`Project::settle_signatures`]).
/// At the start of the song it is the project's own signature, and no marker.
fn place_marker(project: &mut Project, mut marker: Marker, p: &Value) -> Result<Option<usize>> {
    let signature = marker.kind == MarkerKind::Signature;
    (marker.numerator, marker.denominator) = if signature {
        let bars = project.bars();
        let there = *bars.at(marker.tick);
        let kept = Some((marker.numerator, marker.denominator)).filter(|kept| kept.0 > 0).unwrap_or((there.beats, there.unit));
        let (beats, unit) = crate::views::signature(p, kept)?;
        if !(1..=32).contains(&beats) {
            return Err(Error::BadParam(format!("a bar has 1 to 32 beats, not {beats}")));
        }
        marker.tick = bars.round(marker.tick);
        marker.name = format!("{beats}/{unit}");
        project.markers.retain(|m| m.kind != MarkerKind::Signature || m.tick != marker.tick);
        (beats, unit)
    } else {
        (0, 0)
    };
    if marker.kind != MarkerKind::Jump {
        marker.to = 0;
    }
    let at = marker.tick;
    project.markers.push(marker);
    project.markers.sort_by_key(|m| m.tick);
    project.settle_signatures();
    Ok(project.markers.iter().position(|m| m.tick == at && (!signature || m.kind == MarkerKind::Signature)))
}

fn marker_add(s: &mut Session, p: &Value) -> Result<Value> {
    let at = tick(p, "tick").unwrap_or_else(|| playhead(s));
    let kind = marker_kind(p)?.unwrap_or_default();
    let project = s.edit();
    let name = text(p, "name").map_or_else(|| format!("Marker {}", project.markers.len() + 1), |n| n.chars().take(64).collect());
    let signature = json!({"numerator": p.get("numerator"), "denominator": p.get("denominator")});
    let to = tick(p, "to").unwrap_or(0);
    Ok(json!({"marker": place_marker(project, Marker { tick: at, name, kind, to, ..Marker::default() }, &signature)?}))
}

fn marker_signature(s: &mut Session, p: &Value) -> Result<Value> {
    let at = match num(p, "bar") {
        Some(bar) => s.project.bars().bar_tick((bar.clamp(1.0, f64::from(MAX_TICK)) as u32) - 1).min(MAX_TICK),
        None => tick(p, "tick").unwrap_or_else(|| playhead(s)),
    };
    let project = s.edit();
    let marker = place_marker(project, Marker { tick: at, kind: MarkerKind::Signature, ..Marker::default() }, p)?;
    let (bars, tick) = (project.bars(), marker.and_then(|i| project.markers.get(i)).map_or(0, |m| m.tick));
    let there = bars.at(tick);
    Ok(json!({"marker": marker, "tick": tick, "bar": there.bar_of(tick) + 1, "numerator": there.beats, "denominator": there.unit}))
}

fn marker_set(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "marker")? as usize;
    let kind = marker_kind(p)?;
    let project = s.edit();
    if i >= project.markers.len() {
        return Err(missing("marker", i));
    }
    // Taken out and put back: the bar line a signature marker goes to is one of the song without it.
    let mut marker = project.markers.remove(i);
    marker.kind = kind.unwrap_or(marker.kind);
    if let Some(name) = text(p, "name").filter(|_| marker.kind != MarkerKind::Signature) {
        marker.name = name.chars().take(64).collect();
    }
    let was = marker.tick;
    marker.tick = tick(p, "tick").unwrap_or(marker.tick);
    marker.to = tick(p, "to").unwrap_or(marker.to);
    // What is typed for a signature marker is its signature ("7/8").
    let typed = p.get("name").filter(|_| marker.kind == MarkerKind::Signature);
    let signature = json!({"numerator": p.get("numerator"), "denominator": p.get("denominator"), "name": typed});
    let placed = place_marker(project, marker, &signature)?;
    // The jumps to it follow it to where it went.
    if let Some(now) = placed.and_then(|i| project.markers.get(i)).map(|m| m.tick).filter(|now| *now != was) {
        project.markers.iter_mut().filter(|m| m.kind == MarkerKind::Jump && m.to == was).for_each(|m| m.to = now);
    }
    Ok(json!({"marker": placed}))
}

fn marker_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let i = need(p, "marker")? as usize;
    let project = s.edit();
    if i >= project.markers.len() {
        return Err(missing("marker", i));
    }
    project.markers.remove(i);
    project.settle_signatures();
    Ok(Value::Null)
}

fn to_marker(s: &mut Session, p: &Value) -> Result<Value> {
    let forward = need(p, "delta")? >= 0.0;
    let pos = s.with_renderer(|r| r.pos_ticks());
    let ticks = s.project.markers.iter().map(|m| f64::from(m.tick));
    let target = if forward { ticks.filter(|t| *t > pos + 0.5).reduce(f64::min) } else { ticks.filter(|t| *t < pos - 0.5).reduce(f64::max) };
    let Some(target) = target else { return Err(Error::NotFound(format!("no marker {} the playhead", if forward { "after" } else { "before" }))) };
    s.with_renderer(|r| r.jump(target));
    Ok(json!({"tick": target}))
}

fn nudge_channel(s: &mut Session, p: &Value, up: bool) -> Result<Value> {
    let i = index(p, "channel", s.channel)?;
    let len = s.project.channels.len();
    let to = if up { i.checked_sub(1) } else { Some(i + 1).filter(|j| *j < len) };
    let Some(to) = to.filter(|_| i < len) else { return Err(Error::BadParam("the channel is already at that end of the rack".into())) };
    let was = crate::commands::channel_ids(s);
    let project = s.edit();
    project.channels.swap(i, to);
    project.follow_channels(&was);
    s.channel = to;
    Ok(json!({"channel": to}))
}

/// Replaces the channel's steps in the first bar with one every `every` steps.
fn fill_steps(s: &mut Session, p: &Value) -> Result<Value> {
    let every = need(p, "every")?.clamp(1.0, 64.0) as u32;
    let offset = num(p, "offset").unwrap_or(0.0).clamp(0.0, 63.0) as u32;
    let steps = s.project.bar_ticks() / loopcraft_project::STEP;
    let notes = notes_mut(s, p)?;
    notes.retain(|n| n.start >= steps * loopcraft_project::STEP);
    notes.extend((offset..steps).step_by(every as usize).map(|step| loopcraft_project::Note { start: step * loopcraft_project::STEP, ..Default::default() }));
    Ok(json!({"steps": (offset..steps).step_by(every as usize).count()}))
}

/// Sends the channel to the first mixer track nothing else feeds and names the track after it.
fn route_to_free(s: &mut Session, p: &Value) -> Result<Value> {
    let i = index(p, "channel", s.channel)?;
    let project = s.edit();
    let used: Vec<usize> = project.channels.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, c)| c.insert).collect();
    let free = (1..project.mixer.len()).find(|m| !used.contains(m)).ok_or_else(|| Error::BadParam("every mixer track is in use".into()))?;
    let channel = project.channels.get_mut(i).ok_or_else(|| missing("channel", i))?;
    channel.insert = free;
    let (name, color) = (channel.name.clone(), channel.color);
    if let Some(track) = project.mixer.get_mut(free) {
        track.name = name;
        track.color = color;
    }
    s.insert = free;
    Ok(json!({"insert": free}))
}

fn project_settings(s: &mut Session, p: &Value) -> Result<Value> {
    let project = s.edit();
    // `name` is what the menu's prompt hands over.
    if let Some(title) = text(p, "title").or_else(|| text(p, "name")) {
        project.title = title.chars().take(120).collect();
    }
    if let Some(beats) = num(p, "beats_per_bar") {
        project.beats_per_bar = beats.clamp(1.0, 32.0) as u32;
        project.settle_signatures();
    }
    Ok(json!({"title": project.title, "beats_per_bar": project.beats_per_bar}))
}

/// One tap. From the second tap of a run on, the tempo follows the average gap between taps.
fn tap_tempo(s: &mut Session, p: &Value) -> Result<Value> {
    let now = need(p, "seconds")?;
    if s.taps.last().is_some_and(|last| now - last > 2.0 || now < *last) {
        s.taps.clear();
    }
    s.taps.push(now);
    // The last eight taps: enough to steady the hand, few enough to follow a change.
    let keep = s.taps.len().saturating_sub(8);
    s.taps.drain(..keep);
    let (Some(first), Some(last)) = (s.taps.first(), s.taps.last()) else { return Ok(Value::Null) };
    if s.taps.len() < 2 || last <= first {
        return Ok(json!({"taps": s.taps.len()}));
    }
    let bpm = (60.0 * (s.taps.len() - 1) as f64 / (last - first)).clamp(10.0, 522.0);
    s.edit().tempo = (bpm * 10.0).round() as f32 / 10.0;
    Ok(json!({"taps": s.taps.len(), "bpm": s.project.tempo}))
}

/// Channels with no notes in any pattern and no audio clip: selects the first and lists them all.
fn select_unused(s: &mut Session, _: &Value) -> Result<Value> {
    let project = &s.project;
    let unused: Vec<usize> = project
        .channels
        .iter()
        .enumerate()
        .filter(|(_, ch)| {
            let notes = project.patterns.iter().any(|p| p.notes.get(&ch.id).is_some_and(|n| !n.is_empty()));
            let audio = project.all_clips().any(|c| c.source == ClipSource::Audio { channel: ch.id });
            !notes && !audio
        })
        .map(|(i, _)| i)
        .collect();
    // They become the rack's selection, so the next delete takes them all.
    let ids = unused.iter().filter_map(|i| project.channels.get(*i).map(|c| c.id)).collect();
    if let Some(first) = unused.first() {
        (s.channel, s.view.rack.selected) = (*first, ids);
    }
    Ok(json!({"channels": unused}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }

    #[test]
    fn clips_duplicate_slice_and_shift() {
        let mut s = Session::default();
        run(&mut s, "playlist.addClip", json!({"start": 384, "len": 768}));
        assert_eq!(run(&mut s, "playlist.duplicateClip", json!({"clip": 0}))["clip"], 1);
        assert_eq!(s.project.clips[1].start, 1152);
        assert_eq!(run(&mut s, "playlist.sliceClip", json!({"clip": 0, "tick": 576}))["clip"], 2);
        let spans: Vec<_> = s.project.clips.iter().map(|c| (c.start, c.len, c.offset)).collect();
        assert_eq!(spans, [(384, 192, 0), (1152, 768, 0), (576, 576, 192)]);
        for bad in [json!({"clip": 0, "tick": 384}), json!({"clip": 0, "tick": 9999}), json!({"clip": 9, "tick": 400}), json!({"clip": 0})] {
            assert!(s.execute("playlist.sliceClip", &bad).is_err(), "{bad}");
        }
        run(&mut s, "marker.add", json!({"tick": 1152, "name": "Drop"}));
        run(&mut s, "playlist.insertSpace", json!({"tick": 576, "len": 384}));
        assert_eq!(s.project.clips.iter().map(|c| c.start).collect::<Vec<_>>(), [384, 1536, 960]);
        assert_eq!(s.project.markers[0].tick, 1536);
        // The clip from 960 to 1536 lies across the end of what goes: what is left of it closes up.
        run(&mut s, "playlist.deleteSpace", json!({"tick": 900, "len": 200}));
        assert_eq!(s.project.clips.iter().map(|c| (c.start, c.len, c.offset)).collect::<Vec<_>>(), [(384, 192, 0), (1336, 768, 0), (900, 436, 332)]);
        assert!(s.execute("playlist.insertSpace", &json!({"tick": 0, "len": 0})).is_err());
    }

    #[test]
    fn inserting_and_deleting_space_cut_the_clips_across_its_edges() {
        let mut s = song();
        let before = s.project.clone();
        // The song opens up at 192: the pattern clip over it leaves a part on each side.
        run(&mut s, "playlist.insertSpace", json!({"tick": 192, "len": 384}));
        let opened = [(0, 0, 192, 0), (1, 768, 384, 10), (2, 96, 96, 5), (3, 624, 96, 0), (3, 1152, 384, 0), (0, 576, 576, 192), (2, 576, 96, 101)];
        assert_eq!((shapes(&s), marks(&s)), (opened.to_vec(), vec![684, 1344]));
        run(&mut s, "edit.undo", json!({}));
        // 192–576 goes, as `playlist.deleteTime` takes it: the audio clip keeps what lay after it.
        run(&mut s, "playlist.deleteSpace", json!({"tick": 192, "len": 384}));
        assert_eq!(shapes(&s), [(0, 0, 192, 0), (1, 192, 192, 202), (2, 96, 96, 5), (3, 384, 384, 0), (0, 192, 192, 576)]);
        assert_eq!((fades(&s, 1), marks(&s)), ((0, 48), vec![576]));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project, before, "one undo step each");
    }

    fn spans(s: &Session) -> Vec<(usize, u32)> {
        s.project.clips.iter().map(|c| (c.track, c.start)).collect()
    }

    #[test]
    fn clip_groups_move_duplicate_mute_and_go() {
        let mut s = Session::default();
        for (track, start) in [(0, 0), (1, 384), (2, 768)] {
            run(&mut s, "playlist.addClip", json!({"track": track, "start": start}));
        }
        let moved = run(&mut s, "playlist.moveClips", json!({"clips": [1, 0, 1], "dstart": 96, "dtrack": 2}));
        assert_eq!((moved["dstart"].as_i64(), moved["dtrack"].as_i64()), (Some(96), Some(2)));
        assert_eq!(spans(&s), [(2, 96), (3, 480), (2, 768)]);
        // The group stops as a whole at the song start and the first track, keeping its shape.
        let moved = run(&mut s, "playlist.moveClips", json!({"clips": [0, 1], "dstart": -5000, "dtrack": -9}));
        assert_eq!((moved["dstart"].as_i64(), moved["dtrack"].as_i64()), (Some(-96), Some(-2)));
        assert_eq!(spans(&s), [(0, 0), (1, 384), (2, 768)]);
        let last = s.project.tracks.len() - 1;
        run(&mut s, "playlist.moveClips", json!({"clips": [0, 1], "dtrack": 1e12}));
        assert_eq!(spans(&s), [(last - 1, 0), (last, 384), (2, 768)]);
        run(&mut s, "playlist.moveClips", json!({"clips": [0, 1], "dtrack": -1e12}));
        // A move that goes nowhere is not an undo step.
        let revision = s.revision;
        run(&mut s, "playlist.moveClips", json!({"clips": [0, 1], "dstart": -1, "dtrack": -1}));
        assert_eq!(s.revision, revision);

        // The copies follow the group's span (0 to 768) and are reported.
        assert_eq!(run(&mut s, "playlist.duplicateClips", json!({"clips": [0, 1]}))["clips"], json!([3, 4]));
        assert_eq!(spans(&s)[3..], [(0, 768), (1, 1152)]);

        assert_eq!(run(&mut s, "playlist.muteClips", json!({"clips": [0, 3]}))["muted"], true);
        assert_eq!(run(&mut s, "playlist.muteClips", json!({"clips": [0, 1]}))["muted"], true, "a mixed group mutes");
        assert_eq!(s.project.clips.iter().map(|c| c.muted).collect::<Vec<_>>(), [true, true, false, true, false]);
        assert_eq!(run(&mut s, "playlist.muteClips", json!({"clips": [0, 1, 3]}))["muted"], false);
        run(&mut s, "playlist.muteClips", json!({"clips": [4], "muted": true}));
        assert!(s.project.clips[4].muted && !s.project.clips[0].muted);

        assert_eq!(run(&mut s, "playlist.removeClips", json!({"clips": [4, 0, 0]}))["removed"], 2);
        assert_eq!(spans(&s), [(1, 384), (2, 768), (0, 768)]);

        let before = s.project.clone();
        for command in ["playlist.moveClips", "playlist.removeClips", "playlist.duplicateClips", "playlist.muteClips"] {
            for bad in [json!({}), json!({"clips": []}), json!({"clips": [0, 3]}), json!({"clips": [-1]}), json!({"clips": ["a"]}), json!({"clips": 0})] {
                assert!(s.execute(command, &bad).is_err(), "{command} {bad}");
            }
        }
        assert_eq!(s.project, before, "a refused command changes nothing");
    }

    /// A song with a clip across each edge of 192–576, one across both, one inside and one after:
    /// (track, start, len, offset) of pattern, audio (with fades), automation, pattern, pattern.
    fn song() -> Session {
        let mut s = Session::default();
        let clip = |track, start, len, offset, source| Clip { track, start, len, offset, source, muted: false, group: 0, audio: AudioProps::default() };
        let audio = AudioProps { fade_in: 48, fade_out: 48, ..AudioProps::default() };
        let project = s.edit();
        project.clips = vec![
            clip(0, 0, 768, 0, ClipSource::Pattern { index: 0 }),
            Clip { audio, ..clip(1, 384, 384, 10, ClipSource::Audio { channel: 1 }) },
            clip(2, 96, 192, 5, ClipSource::Automation { index: 0 }),
            clip(3, 240, 96, 0, ClipSource::Pattern { index: 0 }),
            clip(3, 768, 384, 0, ClipSource::Pattern { index: 0 }),
        ];
        project.markers = vec![Marker { tick: 300, name: "In".into(), ..Marker::default() }, Marker { tick: 960, name: "After".into(), ..Marker::default() }];
        s
    }

    fn shapes(s: &Session) -> Vec<(usize, u32, u32, u32)> {
        s.project.clips.iter().map(|c| (c.track, c.start, c.len, c.offset)).collect()
    }

    fn fades(s: &Session, clip: usize) -> (u32, u32) {
        (s.project.clips[clip].audio.fade_in, s.project.clips[clip].audio.fade_out)
    }

    fn marks(s: &Session) -> Vec<u32> {
        s.project.markers.iter().map(|m| m.tick).collect()
    }

    #[test]
    fn deleting_and_cutting_time_cut_the_clips_across_its_edges_and_close_the_gap() {
        for command in ["playlist.deleteTime", "playlist.cutTime"] {
            let mut s = song();
            let before = s.project.clone();
            assert_eq!(run(&mut s, "playlist.selectTime", json!({"start": 192, "end": 576}))["time"], json!([192, 576]));
            assert_eq!(s.inspect()["view"]["arrange"]["time"], json!([192, 576]));
            assert_eq!(run(&mut s, command, json!({})), json!({"start": 192, "end": 576}));
            // The clip across the whole range leaves two parts, the later one at the end of the list.
            assert_eq!(shapes(&s), [(0, 0, 192, 0), (1, 192, 192, 202), (2, 96, 96, 5), (3, 384, 384, 0), (0, 192, 192, 576)], "{command}");
            assert_eq!((fades(&s, 1), marks(&s)), ((0, 48), vec![576]), "the cut end loses its fade; the marker inside goes");
            assert_eq!(s.view.arrange.time, None, "the selected time is gone");
            // Only a cut fills the clipboard.
            assert_eq!(s.execute("playlist.pasteTime", &json!({"at": 0})).is_ok(), command == "playlist.cutTime");
            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "edit.undo", json!({}));
            assert_eq!(s.project, before, "one undo step each");
        }
    }

    #[test]
    fn time_is_copied_pasted_and_opened_up_as_silence() {
        let mut s = song();
        let before = s.project.clone();
        run(&mut s, "playlist.copyTime", json!({"start": 192, "end": 576}));
        assert!(s.project == before && !s.can_undo(), "copying changes nothing");
        // Everything moves later by the copied length, then the parts that lay in the range land.
        let pasted = run(&mut s, "playlist.pasteTime", json!({"at": 0}));
        assert_eq!(pasted, json!({"start": 0, "end": 384, "clips": [5, 6, 7, 8]}));
        assert_eq!(shapes(&s)[..5], [(0, 384, 768, 0), (1, 768, 384, 10), (2, 480, 192, 5), (3, 624, 96, 0), (3, 1152, 384, 0)]);
        assert_eq!(shapes(&s)[5..], [(0, 0, 384, 192), (1, 192, 192, 10), (2, 0, 96, 101), (3, 48, 96, 0)]);
        assert_eq!((fades(&s, 6), marks(&s), s.view.arrange.time), ((48, 0), vec![684, 1344], Some((0, 384))));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project, before, "one undo step");

        // Pasting inside a clip cuts it there; with no position, at the start of the time selection.
        run(&mut s, "playlist.selectTime", json!({"start": 900, "end": 1000}));
        run(&mut s, "playlist.pasteTime", json!({}));
        assert_eq!((shapes(&s)[4], shapes(&s)[5]), ((3, 768, 132, 0), (3, 1284, 252, 132)));
        run(&mut s, "edit.undo", json!({}));

        run(&mut s, "playlist.selectTime", json!({"start": 192, "end": 576}));
        run(&mut s, "playlist.insertSilence", json!({}));
        let opened = [(0, 0, 192, 0), (1, 768, 384, 10), (2, 96, 96, 5), (3, 624, 96, 0), (3, 1152, 384, 0), (0, 576, 576, 192), (2, 576, 96, 101)];
        assert_eq!((shapes(&s), fades(&s, 1), marks(&s)), (opened.to_vec(), (48, 48), vec![684, 1344]));
        assert_eq!(s.view.arrange.time, Some((192, 576)), "the selection is the silence");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project, before, "one undo step");

        assert_eq!(run(&mut s, "playlist.loopSelection", json!({})), json!({"start": 192, "end": 576}));
        assert_eq!(s.loop_range, Some((192, 576)));
        assert_eq!(run(&mut s, "playlist.selectClipsInTime", json!({}))["clips"], json!([0, 1, 2, 3]));
        assert_eq!(s.view.composer.select.take(), Some(vec![0, 1, 2, 3]), "the playlist is told");
        assert_eq!(
            run(&mut s, "playlist.selectClipsInTime", json!({"start": 768, "end": 769}))["clips"],
            json!([4]),
            "a clip that ends where the range starts is outside"
        );

        for bad in [json!({"start": 5}), json!({"end": 5}), json!({"start": 9, "end": 9}), json!({"start": 9, "end": 3})] {
            assert!(s.execute("playlist.selectTime", &bad).is_err(), "{bad}");
        }
        assert_eq!(run(&mut s, "playlist.selectTime", json!({}))["time"], Value::Null);
        for command in ["cutTime", "copyTime", "deleteTime", "insertSilence", "loopSelection", "selectClipsInTime"] {
            assert!(s.execute(&format!("playlist.{command}"), &json!({})).is_err(), "{command} with no time selected");
        }
        assert!(Session::default().execute("playlist.pasteTime", &json!({"at": 0})).is_err(), "nothing is copied");
        assert_eq!(s.project, before);
    }

    #[test]
    fn clips_are_cut_copied_and_pasted_as_a_block() {
        let mut s = song();
        assert!(s.execute("playlist.pasteClips", &json!({})).is_err(), "nothing is copied");
        assert_eq!(run(&mut s, "playlist.copyClips", json!({"clips": [2, 1]}))["copied"], 2);
        assert!(!s.can_undo());
        // The block keeps its shape: the earliest clip lands at `at`, the topmost on `track`.
        assert_eq!(run(&mut s, "playlist.pasteClips", json!({"at": 1000}))["clips"], json!([5, 6]));
        assert_eq!(shapes(&s)[5..], [(1, 1288, 384, 10), (2, 1000, 192, 5)]);
        assert_eq!(run(&mut s, "playlist.pasteClips", json!({"at": 0, "track": 7}))["clips"], json!([7, 8]));
        assert_eq!((shapes(&s)[7..].to_vec(), fades(&s, 7)), (vec![(7, 288, 384, 10), (8, 0, 192, 5)], (48, 48)));
        let last = s.project.tracks.len() - 1;
        run(&mut s, "playlist.pasteClips", json!({"at": 0, "track": last}));
        assert_eq!(shapes(&s)[9..].iter().map(|c| c.0).collect::<Vec<_>>(), [last, last], "it stops at the last track");
        // With no position it lands at the playhead.
        s.with_renderer(|r| r.seek(96.0));
        run(&mut s, "playlist.pasteClips", json!({}));
        assert_eq!(shapes(&s)[12], (2, 96, 192, 5));

        let count = s.project.clips.len();
        assert_eq!(run(&mut s, "playlist.cutClips", json!({"clips": [0]}))["copied"], 1);
        assert_eq!(s.project.clips.len(), count - 1);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project.clips.len(), count, "a cut is one undo step");
        run(&mut s, "playlist.track", json!({"track": 4, "locked": true}));
        let before = s.project.clone();
        run(&mut s, "playlist.pasteClips", json!({"at": 0, "track": null}));
        run(&mut s, "edit.undo", json!({}));
        for bad in [json!({"track": 4}), json!({"track": 999}), json!({"track": -1})] {
            assert!(s.execute("playlist.pasteClips", &bad).is_err(), "{bad}");
        }
        assert!(s.execute("playlist.copyClips", &json!({"clips": [99]})).is_err() && s.execute("playlist.cutClips", &json!({})).is_err());
        assert_eq!(s.project, before);
    }

    #[test]
    fn pasted_clips_find_what_they_played_or_stay_away() {
        let mut s = Session::default();
        for name in ["A", "B", "C"] {
            run(&mut s, "pattern.add", json!({"name": name}));
        }
        run(&mut s, "channel.step", json!({"pattern": 2, "step": 4}));
        run(&mut s, "automation.add", json!({"target": {"type": "tempo"}}));
        for (track, source) in [("pattern", 2), ("pattern", 3), ("automation", 0)].into_iter().enumerate() {
            let mut clip = json!({"track": track, "start": 0});
            clip[source.0] = json!(source.1);
            run(&mut s, "playlist.addClip", clip);
        }
        let pasted = |s: &mut Session| {
            let clips = run(s, "playlist.pasteClips", json!({"at": 768}))["clips"].as_array().unwrap().clone();
            clips.iter().map(|i| s.project.clips[i.as_u64().unwrap() as usize].source.clone()).collect::<Vec<_>>()
        };
        run(&mut s, "playlist.copyClips", json!({"clips": [0, 1, 2]}));
        // A goes, and B and C are one place up: the copies still play B and C.
        run(&mut s, "pattern.remove", json!({"pattern": 1}));
        assert_eq!(pasted(&mut s), [ClipSource::Pattern { index: 1 }, ClipSource::Pattern { index: 2 }, ClipSource::Automation { index: 0 }]);
        // C and the automation clip go: what played them is left out, and nothing takes their place.
        run(&mut s, "pattern.remove", json!({"pattern": 2}));
        run(&mut s, "automation.remove", json!({"automation": 0}));
        assert_eq!(pasted(&mut s), [ClipSource::Pattern { index: 1 }]);
        // Copied anew and edited where it is, B is still B.
        run(&mut s, "playlist.copyClips", json!({"clips": [0]}));
        run(&mut s, "channel.step", json!({"pattern": 1, "step": 8}));
        assert_eq!(pasted(&mut s), [ClipSource::Pattern { index: 1 }]);
        // With B gone there is nothing to paste: the command says so and changes nothing, until an undo brings B back.
        run(&mut s, "pattern.remove", json!({"pattern": 1}));
        let before = s.project.clone();
        for command in ["playlist.pasteClips", "playlist.pasteTime"] {
            let refused = s.execute(command, &json!({"at": 0})).unwrap_err();
            assert!(matches!(&refused, Error::NotFound(m) if m.contains("nothing to paste")), "{command}: {refused}");
        }
        assert_eq!(s.project, before);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(pasted(&mut s), [ClipSource::Pattern { index: 1 }]);
    }

    #[test]
    fn tracks_are_inserted_deleted_and_moved_with_their_clips() {
        let mut s = song();
        for (track, name) in ["A", "B", "C", "D"].into_iter().enumerate() {
            run(&mut s, "playlist.track", json!({"track": track, "name": name}));
        }
        let tracks = |s: &Session| s.project.clips.iter().map(|c| c.track).collect::<Vec<_>>();
        let names = |s: &Session| s.project.tracks.iter().take(5).map(|t| t.name.clone()).collect::<Vec<_>>().join(",");
        let count = s.project.tracks.len();
        assert_eq!(run(&mut s, "playlist.insertTrack", json!({"track": 2}))["track"], 2);
        assert_eq!((tracks(&s), names(&s), s.project.tracks.len()), (vec![0, 1, 3, 4, 4], "A,B,,C,D".into(), count + 1));
        assert_eq!(run(&mut s, "playlist.insertTrack", json!({}))["track"], count + 1, "with no place, at the end");
        run(&mut s, "playlist.deleteTrack", json!({"track": count + 1}));

        assert_eq!(run(&mut s, "playlist.moveTrack", json!({"track": 0, "to": 3}))["track"], 3);
        assert_eq!((tracks(&s), names(&s)), (vec![3, 0, 2, 4, 4], "B,,C,A,D".into()));
        run(&mut s, "playlist.moveTrack", json!({"track": 4, "to": 1}));
        assert_eq!((tracks(&s), names(&s)), (vec![4, 0, 3, 1, 1], "B,D,,C,A".into()));
        let revision = s.revision;
        run(&mut s, "playlist.moveTrack", json!({"track": 1, "to": 1}));
        assert_eq!(s.revision, revision, "a move that goes nowhere is no edit");

        // The clips on a deleted track go with it; later tracks move up.
        run(&mut s, "playlist.deleteTrack", json!({"track": 1}));
        assert_eq!((tracks(&s), names(&s), s.project.tracks.len()), (vec![3, 0, 2], "B,,C,A,".into(), count));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(tracks(&s), [4, 0, 3, 1, 1], "one undo step");

        run(&mut s, "playlist.track", json!({"track": 0, "height": "large"}));
        assert_eq!((s.project.tracks[0].height, s.inspect()["project"]["tracks"][0]["height"].clone()), (80.0, json!(80.0)));
        let before = s.project.clone();
        let bad = [
            ("playlist.track", json!({"track": 0, "name": "X", "height": "huge"})),
            ("playlist.insertTrack", json!({"track": 999})),
            ("playlist.deleteTrack", json!({"track": 999})),
            ("playlist.deleteTrack", json!({})),
            ("playlist.moveTrack", json!({"track": 0})),
            ("playlist.moveTrack", json!({"track": 0, "to": 999})),
            ("playlist.moveTrack", json!({"track": -1, "to": 0})),
        ];
        for (command, bad) in bad {
            assert!(s.execute(command, &bad).is_err(), "{command} {bad}");
        }
        assert_eq!(s.project, before, "a refused command changes nothing");

        s.edit().tracks.truncate(1);
        assert!(s.execute("playlist.deleteTrack", &json!({"track": 0})).is_err(), "the last track stays");
        s.edit().tracks.resize(MAX_TRACKS, Track::default());
        assert!(s.execute("playlist.insertTrack", &json!({"track": 0})).is_err(), "the playlist is full");
        // A project saved before tracks had heights loads with normal ones.
        let old: Track = serde_json::from_str(r#"{"name": "Old", "muted": true}"#).unwrap();
        assert_eq!((old.height, old.muted), (loopcraft_project::TRACK_H, true));
    }

    #[test]
    fn zooming_asks_the_playlist_to_show_a_stretch_of_the_song() {
        let mut s = song();
        assert!(s.execute("playlist.zoomSelection", &json!({})).is_err() && s.execute("playlist.zoomSelection", &json!({"clips": []})).is_err());
        run(&mut s, "playlist.zoomFit", json!({}));
        assert_eq!(s.view.arrange.show.take(), Some((0, 1152)));
        run(&mut s, "playlist.zoomSelection", json!({"clips": [3, 2]}));
        assert_eq!(s.view.arrange.show.take(), Some((96, 336)));
        run(&mut s, "playlist.selectTime", json!({"start": 384, "end": 768}));
        run(&mut s, "playlist.zoomSelection", json!({}));
        assert_eq!(s.view.arrange.show.take(), Some((384, 768)));
        assert!(s.execute("playlist.zoomSelection", &json!({"clips": [99]})).is_err());
        run(&mut Session::default(), "playlist.zoomFit", json!({}));
        assert!(!s.can_undo(), "the view is not a project edit");
    }

    #[test]
    fn a_clip_gets_its_own_pattern_and_a_track_solos() {
        let mut s = Session::default();
        run(&mut s, "channel.step", json!({"channel": 0, "step": 4}));
        run(&mut s, "playlist.addClip", json!({"start": 0}));
        run(&mut s, "playlist.addClip", json!({"start": 384}));
        assert_eq!(run(&mut s, "playlist.makeUnique", json!({"clip": 1}))["pattern"], 1);
        assert_eq!(s.project.clips.iter().map(|c| c.source.clone()).collect::<Vec<_>>(), [ClipSource::Pattern { index: 0 }, ClipSource::Pattern { index: 1 }]);
        assert_eq!((s.project.patterns.len(), s.pattern), (2, 1));
        assert_eq!(s.project.patterns[1].notes, s.project.patterns[0].notes);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((s.project.patterns.len(), &s.project.clips[1].source), (1, &ClipSource::Pattern { index: 0 }), "one undo step");
        let stray = Clip { source: ClipSource::Automation { index: 0 }, ..s.project.clips[0].clone() };
        s.edit().clips.push(stray);
        for bad in [json!({"clip": 2}), json!({"clip": 9}), json!({})] {
            assert!(s.execute("playlist.makeUnique", &bad).is_err(), "{bad}");
        }
        assert_eq!(s.project.patterns.len(), 1);

        let muted = |s: &Session| s.project.tracks.iter().enumerate().filter(|(_, t)| t.muted).map(|(i, _)| i).collect::<Vec<_>>();
        let others: Vec<usize> = (0..s.project.tracks.len()).filter(|i| *i != 2).collect();
        assert_eq!(run(&mut s, "playlist.soloTrack", json!({"track": 2}))["solo"], true);
        assert_eq!(muted(&s), others);
        assert_eq!(run(&mut s, "playlist.soloTrack", json!({"track": 2}))["solo"], false, "again restores");
        assert!(muted(&s).is_empty());
        run(&mut s, "playlist.track", json!({"track": 2, "muted": true}));
        run(&mut s, "playlist.soloTrack", json!({"track": 2}));
        assert_eq!(muted(&s), others, "soloing a muted track unmutes it");
        for bad in [json!({"track": 999}), json!({"track": -1}), json!({})] {
            assert!(s.execute("playlist.soloTrack", &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_loop_region_is_session_state_that_survives_edits() {
        let mut s = Session::default();
        assert_eq!(s.inspect()["transport"]["loop"], Value::Null);
        assert_eq!(run(&mut s, "transport.loop", json!({"start": 384, "end": 768})), json!({"start": 384, "end": 768}));
        for bad in [json!({"start": 768, "end": 768}), json!({"start": 768, "end": 384}), json!({"start": 0}), json!({"end": 96}), json!({})] {
            assert!(s.execute("transport.loop", &bad).is_err(), "{bad}");
        }
        run(&mut s, "playlist.addClip", json!({"start": 0}));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.inspect()["transport"]["loop"], json!({"start": 384, "end": 768}));
        run(&mut s, "transport.clearLoop", json!({}));
        assert_eq!((s.loop_range, &s.inspect()["transport"]["loop"]), (None, &Value::Null));
        assert!(!s.can_undo(), "the loop is not a project edit");
        run(&mut s, "transport.clearLoop", json!({}));
    }

    #[test]
    fn markers_sort_rename_and_guide_the_playhead() {
        let mut s = Session::default();
        run(&mut s, "marker.add", json!({"tick": 768}));
        assert_eq!(run(&mut s, "marker.add", json!({"tick": 384, "name": "Verse"}))["marker"], 0);
        run(&mut s, "marker.set", json!({"marker": 1, "name": "Chorus"}));
        assert_eq!(s.project.markers.iter().map(|m| (m.tick, m.name.as_str())).collect::<Vec<_>>(), [(384, "Verse"), (768, "Chorus")]);
        assert_eq!(run(&mut s, "transport.toMarker", json!({"delta": 1}))["tick"], 384.0);
        assert_eq!(run(&mut s, "transport.toMarker", json!({"delta": 1}))["tick"], 768.0);
        assert!(s.execute("transport.toMarker", &json!({"delta": 1})).is_err());
        assert_eq!(run(&mut s, "transport.toMarker", json!({"delta": -1}))["tick"], 384.0);
        assert_eq!(run(&mut s, "marker.next", json!({}))["tick"], 768.0);
        assert_eq!(run(&mut s, "marker.prev", json!({}))["tick"], 384.0);
        assert!(s.execute("marker.prev", &json!({})).is_err(), "none before the first");
        run(&mut s, "marker.remove", json!({"marker": 0}));
        assert!(s.execute("marker.remove", &json!({"marker": 5})).is_err());
        assert_eq!(s.project.markers.len(), 1);
    }

    #[test]
    fn signature_markers_lie_on_bar_lines_and_number_the_bars() {
        let mut s = Session::default();
        let signatures =
            |s: &Session| s.project.markers.iter().filter(|m| m.kind == MarkerKind::Signature).map(|m| (m.tick, m.name.clone())).collect::<Vec<_>>();
        let bar_of = |s: &Session, tick: u32| s.project.bars().locate(tick).0 + 1;
        // 4/4, then 3/4 from bar 3, 7/8 from bar 5 and 4/4 again from bar 7.
        assert_eq!(
            run(&mut s, "marker.signature", json!({"bar": 3, "numerator": 3})),
            json!({"marker": 0, "tick": 768, "bar": 3, "numerator": 3, "denominator": 4})
        );
        assert_eq!(run(&mut s, "marker.signature", json!({"bar": 5, "name": "7/8"}))["tick"], 1344);
        assert_eq!(run(&mut s, "marker.signature", json!({"bar": 7, "numerator": 4, "denominator": 4}))["tick"], 2016);
        assert_eq!(signatures(&s), [(768, "3/4".to_string()), (1344, "7/8".into()), (2016, "4/4".into())]);
        assert_eq!([0, 767, 768, 1056, 1344, 1680, 2016, 2400].map(|tick| bar_of(&s, tick)), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(s.inspect()["project"]["markers"][1], json!({"tick": 1344, "name": "7/8", "kind": "signature", "numerator": 7, "denominator": 8}));
        // A tick off the bar line goes to the nearest one of the signature in force there; one already there is replaced.
        assert_eq!(
            run(&mut s, "marker.signature", json!({"tick": 1300, "numerator": 5, "denominator": 8})),
            json!({"marker": 1, "tick": 1344, "bar": 5, "numerator": 5, "denominator": 8})
        );
        // The bars after it are shorter now (240 ticks): the 4/4 at 2016 is off the bar line and moves on to the next.
        assert_eq!(signatures(&s), [(768, "3/4".to_string()), (1344, "5/8".into()), (2064, "4/4".into())]);
        // Edited through marker.set: another signature, another bar (moved by hand, it goes to the nearest bar line).
        assert_eq!(run(&mut s, "marker.set", json!({"marker": 1, "name": "9/8"}))["marker"], 1);
        assert_eq!(signatures(&s)[1], (1344, "9/8".to_string()));
        assert_eq!(run(&mut s, "marker.set", json!({"marker": 1, "numerator": 7}))["marker"], 1);
        assert_eq!(
            signatures(&s)[1..],
            [(1344, "7/8".to_string()), (2352, "4/4".into())],
            "which kept its tick while that was a bar line, and moved on when it was not"
        );
        assert_eq!(run(&mut s, "marker.set", json!({"marker": 2, "tick": 2100}))["marker"], 2);
        assert_eq!(signatures(&s)[2], (2016, "4/4".to_string()));
        // Deleting one re-flows the later ones: 1344 is still a bar line of 3/4, 2016 is not one of 4/4 alone.
        run(&mut s, "marker.remove", json!({"marker": 1}));
        assert_eq!(signatures(&s), [(768, "3/4".to_string()), (2208, "4/4".into())], "five bars of 3/4 after 768");
        run(&mut s, "marker.remove", json!({"marker": 0}));
        assert_eq!(signatures(&s), [(2304, "4/4".to_string())]);
        // So does a change of the project's own signature. At the first bar a change is that signature, and no marker.
        run(&mut s, "pattern.timeSignature", json!({"name": "5/4"}));
        assert_eq!(signatures(&s), [(2400, "4/4".to_string())]);
        assert_eq!(run(&mut s, "marker.signature", json!({"bar": 1, "name": "6/8"}))["marker"], Value::Null);
        assert_eq!((s.project.beats_per_bar, s.project.beat_unit, signatures(&s)), (6, 8, vec![(2592, "4/4".to_string())]));
        // Any marker can become one, and back; what is no signature is refused and changes nothing.
        run(&mut s, "marker.add", json!({"tick": 300, "name": "Verse"}));
        run(&mut s, "marker.set", json!({"marker": 0, "kind": "signature", "numerator": 2, "denominator": 2}));
        assert_eq!(signatures(&s)[0], (288, "2/2".to_string()));
        run(&mut s, "marker.set", json!({"marker": 0, "kind": "plain", "name": "Verse"}));
        assert_eq!((signatures(&s).len(), s.project.markers[0].numerator), (1, 0));
        let kept = s.project.clone();
        for bad in [
            json!({"numerator": 0}),
            json!({"numerator": 33}),
            json!({"numerator": 3, "denominator": 3}),
            json!({"name": "waltz"}),
            json!({"numerator": 3, "denominator": 64}),
        ] {
            assert!(matches!(s.execute("marker.signature", &bad), Err(Error::BadParam(_))), "{bad}");
        }
        assert!(std::sync::Arc::ptr_eq(&kept, &s.project));
        assert_eq!((*s.project).clone().sanitise(), Vec::<String>::new());
        // A file with a change off the bar line is repaired on the way in.
        let mut damaged = Project { markers: vec![Marker::signature(100, 3, 4), Marker::signature(100, 9, 5)], ..Project::default() };
        assert_eq!((damaged.sanitise().len(), damaged.markers.as_slice()), (1, &[Marker { name: "9/5".into(), ..Marker::signature(384, 9, 4) }][..]));
    }

    #[test]
    fn loop_and_end_markers_shape_song_playback() {
        let mut s = Session::default();
        run(&mut s, "playlist.addClip", json!({"start": 0, "len": 3840}));
        run(&mut s, "transport.mode", json!({"mode": "song"}));
        let looped = |s: &Session| s.inspect()["transport"]["loop"].clone();
        let range = |start: u32, end: u32| json!({"start": start, "end": end});
        // A file from before markers had kinds loads them plain.
        assert_eq!(serde_json::from_str::<Marker>(r#"{"tick": 5, "name": "old"}"#).unwrap().kind, MarkerKind::Plain);

        // A loop marker sends playback back to the start of the song, or to the marker before it.
        run(&mut s, "marker.add", json!({"tick": 1536, "name": "Again", "kind": "loop"}));
        assert_eq!((looped(&s), s.loop_range), (range(0, 1536), None), "the region is the markers', not one the user set");
        run(&mut s, "marker.add", json!({"tick": 768, "name": "Verse"}));
        assert_eq!(looped(&s), range(768, 1536));
        // Two seconds from just before the marker are some 416 ticks at 130 BPM: past it, were it not for the loop.
        let pos = s.with_renderer(|r| {
            r.play();
            r.seek(1400.0);
            r.render(&mut vec![0.0; 2 * 2 * 48000]);
            r.pos_ticks()
        });
        assert!((768.0..1536.0).contains(&pos), "{pos}");
        // Past it the next loop marker counts; with none ahead the song plays through.
        run(&mut s, "transport.stop", json!({}));
        run(&mut s, "transport.seek", json!({"tick": 1600}));
        assert_eq!(looped(&s), Value::Null);
        run(&mut s, "marker.add", json!({"tick": 3072, "kind": "loop"}));
        assert_eq!(looped(&s), range(1536, 3072));
        // A marker made plain again loops nothing.
        run(&mut s, "marker.set", json!({"marker": 2, "kind": "plain"}));
        assert_eq!((looped(&s), s.project.markers[2].kind), (Value::Null, MarkerKind::Plain));

        // An end marker is where the song ends: playback wraps or stops there and an export is that long.
        assert_eq!(s.project.song_len(), 3840);
        run(&mut s, "marker.set", json!({"marker": 2, "kind": "end"}));
        assert_eq!((s.project.song_len(), s.inspect()["transport"]["song_ticks"].as_u64()), (3072, Some(3072)));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.project.song_len(), 3840, "undo takes the end back");

        assert!(matches!(s.execute("marker.add", &json!({"kind": "bridge"})), Err(Error::BadParam(_))));
        assert!(matches!(s.execute("marker.set", &json!({"marker": 0, "kind": 7})), Err(Error::BadParam(_))));
    }

    #[test]
    fn rack_housekeeping() {
        let mut s = Session::default();
        assert_eq!(run(&mut s, "channel.moveDown", json!({"channel": 0}))["channel"], 1);
        assert_eq!(s.project.channels[1].name, "Kick");
        assert!(s.execute("channel.moveDown", &json!({"channel": 3})).is_err() && s.execute("channel.moveUp", &json!({"channel": 0})).is_err());
        run(&mut s, "channel.moveUp", json!({}));
        run(&mut s, "note.add", json!({"channel": 0, "start": 500, "key": 60}));
        assert_eq!(run(&mut s, "channel.fillSteps", json!({"channel": 0, "every": 4}))["steps"], 4);
        let starts: Vec<u32> = s.project.patterns[0].notes[&1].iter().map(|n| n.start).collect();
        assert_eq!(starts, [500, 0, 96, 192, 288], "notes beyond the first bar are kept");
        assert_eq!(run(&mut s, "channel.fillSteps", json!({"channel": 0, "every": 8, "offset": 2}))["steps"], 2);
        let extra = run(&mut s, "channel.add", json!({"kind": "pluck", "name": "Harp"}))["channel"].as_u64().unwrap();
        assert_eq!(run(&mut s, "channel.routeToFree", json!({"channel": extra}))["insert"], 5);
        assert_eq!((s.project.mixer[5].name.as_str(), s.insert), ("Harp", 5));
    }

    #[test]
    fn tapping_sets_the_tempo_and_project_settings_clamp() {
        let mut s = Session::default();
        assert_eq!(run(&mut s, "view.tempoTapper", json!({"seconds": 10.0}))["taps"], 1);
        for t in [10.5, 11.0, 11.5] {
            run(&mut s, "view.tempoTapper", json!({"seconds": t}));
        }
        assert_eq!(s.project.tempo, 120.0);
        assert_eq!(run(&mut s, "view.tempoTapper", json!({"seconds": 30.0}))["taps"], 1, "a long pause starts a new run");
        assert_eq!(s.project.tempo, 120.0);
        assert!(s.execute("view.tempoTapper", &json!({})).is_err());
        let out = run(&mut s, "options.project", json!({"title": "Night Drive", "beats_per_bar": 99}));
        assert_eq!((out["title"].as_str(), out["beats_per_bar"].as_u64()), (Some("Night Drive"), Some(32)));
        assert_eq!(run(&mut s, "options.project", json!({"name": "Typed in the prompt"}))["title"], "Typed in the prompt");
        run(&mut s, "options.project", json!({"beats_per_bar": 3}));
        assert_eq!(s.project.bar_ticks(), 288);
    }

    #[test]
    fn unused_channels_are_found() {
        let mut s = Session::default();
        run(&mut s, "channel.step", json!({"channel": 1, "step": 0}));
        assert_eq!(run(&mut s, "channel.selectUnused", json!({}))["channels"], json!([0, 2, 3]));
        assert_eq!(s.channel, 0);
        // They are the rack's selection: one delete leaves the channel in use.
        run(&mut s, "channel.remove", json!({}));
        assert_eq!(s.project.channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Clap"]);
    }
}
