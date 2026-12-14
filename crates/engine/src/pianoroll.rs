//! Piano-roll tools: quantize, legato, chords, arpeggios, strumming, humanising, flipping, scale
//! snapping, slicing, chopping, thinning and gluing, the claw machine and flams, the level tools (scale levels, an LFO over
//! velocity, pan, fine pitch, filter cutoff or resonance) and the per-note switches and amounts (mute, slide, fine pitch,
//! transpose, length, and all of them at once in `note.props`). Each addresses `channel?`,
//! `pattern?` and `indexes?` (every note when omitted) like `note.edit`; `note.stamp` lays down a
//! chord or a scale run from one root. Chord and scale spellings are the textbook interval tables;
//! the random source is SplitMix64 (Steele, Lea & Flood, "Fast Splittable Pseudorandom Number
//! Generators", 2014), so a given `seed` always gives the same result. [`State`] is what the piano
//! roll's own switches are set to.

use std::collections::{BTreeMap, BTreeSet};

use loopcraft_project::{Note, PPQ, STEP, Tick};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{Command, apply_note, cmd, flag, need, notes_mut, text};
use crate::{Error, Result, Session};

macro_rules! addressed {
    ($rest:literal) => {
        concat!("channel?, pattern?, indexes? (all when omitted)", $rest)
    };
}

pub const COMMANDS: &[Command] = &[
    cmd(
        "note.quantize",
        "Quantize notes",
        "",
        "",
        addressed!(", grid? (ticks, default 24), strength? (0–1, default 1), ends? (also quantize lengths)"),
        quantize,
    ),
    cmd("note.legato", "Legato", "", "", addressed!(""), legato),
    cmd("note.staccato", "Staccato", "", "", addressed!(", factor? (0–1, default 0.5)"), staccato),
    cmd("note.chord", "Build chords", "", "", addressed!(", kind (major|minor|dim|aug|sus2|sus4|maj7|min7|dom7|power)"), chord),
    cmd(
        "note.arpeggiate",
        "Arpeggiate",
        "",
        "",
        addressed!(", grid? (ticks, default 24), direction? (up|down|updown), range? (octaves the run climbs through, 1–4)"),
        arpeggiate,
    ),
    cmd("note.strum", "Strum", "", "", addressed!(", amount (ticks between chord tones; negative strums downwards)"), strum),
    cmd(
        "note.randomize",
        "Randomize notes",
        "",
        "",
        addressed!(", velocity? (0–1 amount), timing? (ticks), seed? (integer, for reproducibility)"),
        |s, p| scatter(s, p, 0.0, 0.0),
    ),
    cmd(
        "note.humanize",
        "Humanize notes",
        "",
        "",
        addressed!(", velocity? (0–1 amount, default 0.08), timing? (ticks, default 4), seed? (integer, for reproducibility)"),
        |s, p| scatter(s, p, 0.08, 4.0),
    ),
    cmd(
        "note.scaleLevels",
        "Scale levels",
        "",
        "",
        addressed!(
            ", field? (velocity|pan|fine|cutoff|resonance, default velocity), multiply? (0–4, default 1), offset? (-1–1 of the field's range, default 0), tension? (-1–1: bends the levels up or down before they are scaled)"
        ),
        scale_levels,
    ),
    cmd(
        "note.lfo",
        "Level LFO",
        "",
        "",
        addressed!(
            ", field? (velocity|pan|fine|cutoff|resonance, default velocity), shape? (sine|triangle|saw|random), rate (beats a cycle, 0.0625–64), depth (0–1 of the field's range), phase? (0–1 of a cycle), center? (the level it swings around, in the field's units; each note's own when omitted), seed? (integer, for the random shape)"
        ),
        lfo,
    ),
    cmd(
        "note.thin",
        "Thin out notes",
        "",
        "",
        addressed!(", every (2–64: one note in this many goes, in time order), offset? (which one of them, default 0)"),
        thin,
    ),
    cmd(
        "note.chop",
        "Chop notes",
        "",
        "",
        addressed!(", grid? (ticks, default 24; notes longer than it become repeated notes this far apart), gate? (0–1 of each piece that sounds, default 1)"),
        chop,
    ),
    cmd("note.flip", "Flip notes", "", "", addressed!(", axis (time|pitch)"), flip),
    cmd(
        "note.claw",
        "Claw machine",
        "",
        "",
        addressed!(
            ", period? (beats: 1, 2, 4, 8 or 16; default 1), parts? (2, 3 or 4 parts of a period, or 0 or none to cut nothing; default 4), cut? (which part goes, from 1; default the last), spread? (-1–1: time runs fast at a period's start and slow at its end, or the other way; default 0), close_up? (the gap is closed and the notes keep their lengths, instead of what is left filling the period again), keep_short? (notes squeezed under a 64th stay, a 64th long)"
        ),
        claw,
    ),
    cmd(
        "note.flam",
        "Flam",
        "",
        "",
        addressed!(
            ", ms? (-100–100) or ticks? (-96–96): how far apart the two strokes are (negative: a grace note leads the stroke, positive: a second stroke follows it; default -33 ms), early? (the strokes end where the note was instead of starting there), velocity? (0–1 of the note's, for the added stroke; default 0.66)"
        ),
        flam,
    ),
    cmd(
        "note.scale",
        "Snap to scale",
        "",
        "",
        addressed!(", root (0–11), kind (major|minor|dorian|phrygian|lydian|mixolydian|harmonic-minor|pentatonic-major|pentatonic-minor|blues)"),
        |s, p| snap_to(s, p, "root", "kind"),
    ),
    cmd(
        "note.limit",
        "Limit to scale",
        "",
        "",
        addressed!(", key (0–11), scale (as note.scale's kind): note.scale under the names the generators use"),
        |s, p| snap_to(s, p, "key", "scale"),
    ),
    cmd("note.slice", "Slice notes", "", "", addressed!(", tick"), slice),
    cmd("note.glue", "Glue notes", "", "", addressed!(""), glue),
    cmd("note.mute", "Mute notes", "", "", addressed!(", muted? (each note toggles when omitted)"), |s, p| switch(s, p, "muted", |n| &mut n.muted)),
    cmd("note.slide", "Slide notes", "", "", addressed!(", on? (each note toggles when omitted)"), |s, p| switch(s, p, "on", |n| &mut n.slide)),
    cmd("note.transpose", "Transpose notes", "", "", addressed!(", semitones (shortened where the notes would leave the keyboard)"), transpose),
    cmd("note.setLength", "Set note length", "", "", addressed!(", len (ticks)"), set_length),
    cmd("note.fine", "Fine-tune notes", "", "", addressed!(", cents (-100–100)"), fine),
    cmd(
        "note.props",
        "Note properties",
        "",
        "",
        addressed!(
            ", velocity? (0–1), pan? (-1–1), fine? (cents), cutoff? and resonance? (-1–1, added to the instrument's filter knobs), start?, len? (ticks), muted?, slide?, relative? (the numbers are added to each note's own)"
        ),
        props,
    ),
    cmd(
        "note.stamp",
        "Stamp notes",
        "",
        "",
        "channel?, pattern?, start (ticks), key, len?, vel?, pan? (as note.add), kind (a chord of note.chord, or \"scale\": a run up the scale from the key), scale? (the run's, as note.scale's kind; default major)",
        stamp,
    ),
];

/// Chord kinds and the semitones their other tones sit above the root.
pub const CHORDS: &[(&str, &[u8])] = &[
    ("major", &[4, 7]),
    ("minor", &[3, 7]),
    ("dim", &[3, 6]),
    ("aug", &[4, 8]),
    ("sus2", &[2, 7]),
    ("sus4", &[5, 7]),
    ("maj7", &[4, 7, 11]),
    ("min7", &[3, 7, 10]),
    ("dom7", &[4, 7, 10]),
    ("power", &[7]),
    ("octave", &[12]),
];

/// Scale kinds and their tones as semitones above the root.
pub const SCALES: &[(&str, &[u8])] = &[
    ("major", &[0, 2, 4, 5, 7, 9, 11]),
    ("minor", &[0, 2, 3, 5, 7, 8, 10]),
    ("dorian", &[0, 2, 3, 5, 7, 9, 10]),
    ("phrygian", &[0, 1, 3, 5, 7, 8, 10]),
    ("lydian", &[0, 2, 4, 6, 7, 9, 11]),
    ("mixolydian", &[0, 2, 4, 5, 7, 9, 10]),
    ("harmonic-minor", &[0, 2, 3, 5, 7, 8, 11]),
    ("pentatonic-major", &[0, 2, 4, 7, 9]),
    ("pentatonic-minor", &[0, 3, 5, 7, 10]),
    ("blues", &[0, 3, 5, 6, 7, 10]),
];

/// Whether `key` is one of `tones` (semitones above `root`, as in [`SCALES`]).
pub fn in_scale(key: u8, root: u8, tones: &[u8]) -> bool {
    tones.contains(&((key % 12 + 12 - root % 12) % 12))
}

const MAX_TICK: i64 = loopcraft_project::MAX_TICK as i64;
/// The coarsest grid or offset a tool takes: 64 quarter notes.
const MAX_GRID: f64 = 96.0 * 64.0;
/// The most notes one command may create.
pub(crate) const MAX_NEW: usize = 16_384;

#[derive(Clone, Copy)]
pub(crate) enum Direction {
    Up,
    Down,
    UpDown,
}

/// The ways an arpeggio runs, by name.
pub(crate) const DIRECTIONS: &[(&str, Direction)] = &[("up", Direction::Up), ("down", Direction::Down), ("updown", Direction::UpDown)];

/// `tones` (lowest first) in the order an arpeggio plays them, once through.
pub(crate) fn run_of<T: Clone>(mut tones: Vec<T>, direction: Direction) -> Vec<T> {
    match direction {
        Direction::Up => {}
        Direction::Down => tones.reverse(),
        // Up, then back down without repeating the top or bottom tone.
        Direction::UpDown => {
            let back: Vec<T> = tones.iter().rev().skip(1).take(tones.len().saturating_sub(2)).cloned().collect();
            tones.extend(back);
        }
    }
    tones
}

/// SplitMix64 (see the module notes): the same seed always gives the same numbers.
pub(crate) struct Rng(pub u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// The next number, mapped to -1..1.
    pub(crate) fn signed(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

pub(crate) fn bad(message: String) -> Error {
    Error::BadParam(message)
}

/// A number in `min..=max`; `default` when left out.
fn ranged(p: &Value, key: &str, min: f64, max: f64, default: Option<f64>) -> Result<f64> {
    let value = match p.get(key).filter(|v| !v.is_null()) {
        None => default,
        Some(v) => v.as_f64(),
    };
    value.filter(|v| (min..=max).contains(v)).ok_or_else(|| bad(format!("'{key}' must be a number from {min} to {max}")))
}

/// A named option out of `table`; `default` when left out.
fn choice<T: Copy>(p: &Value, key: &str, table: &[(&str, T)], default: Option<T>) -> Result<T> {
    let found = match p.get(key).filter(|v| !v.is_null()) {
        None => default,
        Some(_) => text(p, key).and_then(|name| table.iter().find(|(n, _)| *n == name)).map(|(_, v)| *v),
    };
    found.ok_or_else(|| bad(format!("'{key}' must be one of: {}", table.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "))))
}

/// The addressed notes and `indexes` as sorted, distinct positions in them (every note when omitted).
fn picked<'a>(s: &'a mut Session, p: &Value) -> Result<(&'a mut Vec<Note>, Vec<usize>)> {
    let notes = notes_mut(s, p)?;
    let len = notes.len();
    let Some(list) = p.get("indexes").filter(|v| !v.is_null()) else { return Ok((notes, (0..len).collect())) };
    let mut out = list
        .as_array()
        .ok_or_else(|| bad("'indexes' must be a list of note indexes".into()))?
        .iter()
        .map(|v| crate::commands::whole(v).filter(|i| *i < len).ok_or_else(|| Error::NotFound(format!("note {v}"))))
        .collect::<Result<Vec<_>>>()?;
    out.sort_unstable();
    out.dedup();
    Ok((notes, out))
}

/// Applies `f` to each picked note and reports how many it changed.
fn change(notes: &mut [Note], indexes: &[usize], mut f: impl FnMut(&mut Note)) -> Value {
    let mut changed = 0;
    for i in indexes {
        let Some(n) = notes.get_mut(*i) else { continue };
        let before = n.clone();
        f(n);
        changed += usize::from(*n != before);
    }
    json!({"changed": changed})
}

/// Drops the notes at `gone` (sorted).
fn remove(notes: &mut Vec<Note>, gone: &[usize]) {
    let mut i = 0;
    notes.retain(|_| {
        i += 1;
        gone.binary_search(&(i - 1)).is_err()
    });
}

/// The picked notes that start together, by start tick.
fn chords(notes: &[Note], indexes: &[usize]) -> BTreeMap<u32, Vec<usize>> {
    let mut groups: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, n) in indexes.iter().filter_map(|i| Some((*i, notes.get(*i)?))) {
        groups.entry(n.start).or_default().push(i);
    }
    groups
}

fn end(n: &Note) -> i64 {
    i64::from(n.start) + i64::from(n.len)
}

fn to_tick(v: i64) -> u32 {
    v.clamp(0, MAX_TICK) as u32
}

fn to_len(v: i64) -> u32 {
    v.clamp(1, MAX_TICK) as u32
}

fn new_indexes(from: usize, notes: &[Note]) -> Vec<usize> {
    (from..notes.len()).collect()
}

fn quantize(s: &mut Session, p: &Value) -> Result<Value> {
    let grid = ranged(p, "grid", 1.0, MAX_GRID, Some(f64::from(STEP)))? as i64;
    let strength = ranged(p, "strength", 0.0, 1.0, Some(1.0))?;
    let ends = flag(p, "ends").unwrap_or(false);
    let snap = |v: i64| (v + grid / 2) / grid * grid;
    let pull = |v: i64, to: i64| v + ((to - v) as f64 * strength).round() as i64;
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| {
        let (start, stop) = (i64::from(n.start), end(n));
        let to = snap(start);
        n.start = to_tick(pull(start, to));
        if ends {
            // A quantized note keeps at least one grid step of length.
            n.len = to_len(pull(stop, snap(stop).max(to + grid)) - i64::from(n.start));
        }
    }))
}

fn legato(s: &mut Session, p: &Value) -> Result<Value> {
    let (notes, indexes) = picked(s, p)?;
    let starts: BTreeSet<u32> = indexes.iter().filter_map(|i| notes.get(*i)).map(|n| n.start).collect();
    Ok(change(notes, &indexes, |n| {
        if let Some(next) = starts.range(n.start.saturating_add(1)..).next() {
            n.len = next.saturating_sub(n.start).max(1);
        }
    }))
}

fn staccato(s: &mut Session, p: &Value) -> Result<Value> {
    let factor = ranged(p, "factor", 0.0, 1.0, Some(0.5))?;
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| n.len = to_len((f64::from(n.len) * factor).round() as i64)))
}

/// The stamp that is not a chord: the tones of a scale one after the other.
pub const STAMP_RUN: &str = "scale";

/// What the stamp `kind` lays down from `root`: the root with the other tones of a chord of
/// [`CHORDS`] on top, or ([`STAMP_RUN`]) the tones of `scale` one after the other, each as long as
/// the root, up to the octave. `None` when the chord or the scale is not one we know.
pub fn stamped(kind: &str, scale: &str, root: &Note) -> Option<Vec<Note>> {
    let tone = |above: u8, nth: u32| Note {
        key: root.key.saturating_add(above).min(127),
        start: root.start.saturating_add(nth.saturating_mul(root.len)).min(loopcraft_project::MAX_TICK),
        ..root.clone()
    };
    let mut made: Vec<Note> = if kind == STAMP_RUN {
        let tones = SCALES.iter().find(|s| s.0 == scale)?.1;
        (0..).zip(tones.iter().copied().chain([12])).map(|(nth, above)| tone(above, nth)).collect()
    } else {
        let tones = CHORDS.iter().find(|c| c.0 == kind)?.1;
        [0].iter().chain(tones).map(|above| tone(*above, 0)).collect()
    };
    // At the top of the keyboard tones meet on the last key.
    made.dedup_by_key(|n| (n.key, n.start));
    Some(made)
}

fn stamp(s: &mut Session, p: &Value) -> Result<Value> {
    need(p, "start")?;
    need(p, "key")?;
    let mut root = Note::default();
    apply_note(p, &mut root);
    let chords = || CHORDS.iter().map(|c| c.0).collect::<Vec<_>>().join(", ");
    let made = stamped(text(p, "kind").unwrap_or_default(), text(p, "scale").unwrap_or("major"), &root)
        .ok_or_else(|| bad(format!("'kind' must be \"{STAMP_RUN}\" (with 'scale' as note.scale's kind) or one of: {}", chords())))?;
    let notes = notes_mut(s, p)?;
    let from = notes.len();
    notes.extend(made);
    Ok(json!({"indexes": new_indexes(from, notes)}))
}

fn chord(s: &mut Session, p: &Value) -> Result<Value> {
    let tones = choice(p, "kind", CHORDS, None)?;
    let (notes, indexes) = picked(s, p)?;
    let from = notes.len();
    for root in indexes.iter().filter_map(|i| notes.get(*i).cloned()).collect::<Vec<_>>() {
        for tone in tones {
            let key = root.key.saturating_add(*tone).min(127);
            if !notes.iter().any(|n| n.key == key && n.start == root.start) {
                notes.push(Note { key, ..root.clone() });
            }
        }
    }
    Ok(json!({"indexes": new_indexes(from, notes)}))
}

fn arpeggiate(s: &mut Session, p: &Value) -> Result<Value> {
    let grid = ranged(p, "grid", 1.0, MAX_GRID, Some(f64::from(STEP)))? as u32;
    let direction = choice(p, "direction", DIRECTIONS, Some(Direction::Up))?;
    let range = ranged(p, "range", 1.0, 4.0, Some(1.0))? as u8;
    let (notes, indexes) = picked(s, p)?;
    let (mut run, mut gone) = (Vec::new(), Vec::new());
    for (start, group) in chords(notes, &indexes) {
        // The chord, and again an octave up for each further octave of the range that fits the keyboard.
        let octaves =
            |n: &Note| (0..range).filter_map(|up| Some(Note { key: n.key.checked_add(12 * up).filter(|key| *key <= 127)?, ..n.clone() })).collect::<Vec<_>>();
        let mut tones: Vec<Note> = group.iter().filter_map(|i| notes.get(*i)).flat_map(octaves).collect();
        tones.sort_by_key(|n| n.key);
        tones.dedup_by_key(|n| n.key);
        if tones.len() < 2 {
            continue;
        }
        let tones = run_of(tones, direction);
        let span = group.iter().filter_map(|i| notes.get(*i)).map(|n| n.len).max().unwrap_or(grid).max(1);
        let steps = span.div_ceil(grid);
        if run.len().saturating_add(steps as usize) > MAX_NEW {
            return Err(bad(format!("'grid' {grid} would make more than {MAX_NEW} notes; use a coarser grid")));
        }
        for (step, tone) in (0..steps).zip(tones.iter().cycle()) {
            let at = step * grid;
            run.push(Note { start: start.saturating_add(at).min(loopcraft_project::MAX_TICK), len: grid.min(span.saturating_sub(at)).max(1), ..tone.clone() });
        }
        gone.extend(group);
    }
    gone.sort_unstable();
    remove(notes, &gone);
    let from = notes.len();
    notes.extend(run);
    Ok(json!({"indexes": new_indexes(from, notes), "removed": gone.len()}))
}

fn strum(s: &mut Session, p: &Value) -> Result<Value> {
    let amount = ranged(p, "amount", -MAX_GRID, MAX_GRID, None)? as i64;
    let (notes, indexes) = picked(s, p)?;
    let mut changed = 0;
    for mut group in chords(notes, &indexes).into_values() {
        group.sort_by_key(|i| notes.get(*i).map(|n| n.key));
        if amount < 0 {
            group.reverse();
        }
        for (step, i) in (0i64..).zip(group) {
            let Some(n) = notes.get_mut(i) else { continue };
            // Later tones start later but end where they did, so none can pass its own end.
            let shift = (step * amount.abs()).clamp(0, (i64::from(n.len) - 1).max(0)) as u32;
            n.start = n.start.saturating_add(shift).min(loopcraft_project::MAX_TICK);
            n.len = n.len.saturating_sub(shift).max(1);
            changed += usize::from(shift > 0);
        }
    }
    Ok(json!({"changed": changed}))
}

/// The random source a command asked for by `seed`. Without one each call differs, yet a replayed
/// session still gives the same notes.
fn seeded(s: &Session, p: &Value) -> Result<Rng> {
    Ok(Rng(match p.get("seed").filter(|v| !v.is_null()) {
        None => s.revision,
        Some(v) => v.as_u64().or_else(|| v.as_i64().map(|v| v as u64)).ok_or_else(|| bad("'seed' must be an integer".into()))?,
    }))
}

/// Randomize and humanize: velocities and starts stray by up to `velocity` and `timing`, which
/// default to what the command is for.
fn scatter(s: &mut Session, p: &Value, velocity: f64, timing: f64) -> Result<Value> {
    let velocity = ranged(p, "velocity", 0.0, 1.0, Some(velocity))? as f32;
    let timing = ranged(p, "timing", 0.0, MAX_GRID, Some(timing))?;
    let mut random = seeded(s, p)?;
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| {
        n.vel = (n.vel + random.signed() as f32 * velocity).clamp(0.0, 1.0);
        n.start = to_tick(i64::from(n.start) + (random.signed() * timing).round() as i64);
    }))
}

fn flip(s: &mut Session, p: &Value) -> Result<Value> {
    let in_time = choice(p, "axis", &[("time", true), ("pitch", false)], None)?;
    let (notes, indexes) = picked(s, p)?;
    let of = |f: fn(&Note) -> i64, max: bool| {
        let values = indexes.iter().filter_map(|i| notes.get(*i)).map(f);
        if max { values.max() } else { values.min() }.unwrap_or(0)
    };
    let sum = if in_time { of(|n| i64::from(n.start), false) + of(end, true) } else { of(|n| i64::from(n.key), false) + of(|n| i64::from(n.key), true) };
    Ok(change(notes, &indexes, |n| {
        if in_time {
            n.start = to_tick(sum - end(n));
        } else {
            n.key = (sum - i64::from(n.key)).clamp(0, 127) as u8;
        }
    }))
}

/// The key of the scale nearest to `key`; the lower one when two are equally near.
pub fn nearest_in_scale(key: u8, root: u8, tones: &[u8]) -> u8 {
    let at = i16::from(key);
    let fits = |k: &i16| u8::try_from(*k).is_ok_and(|k| k <= 127 && in_scale(k, root, tones));
    (0..=6).flat_map(|d| [at - d, at + d]).find(fits).map_or(key, |k| k as u8)
}

/// Moves the picked notes onto the scale that the parameters `root` and `kind` name.
fn snap_to(s: &mut Session, p: &Value, root: &str, kind: &str) -> Result<Value> {
    let root = ranged(p, root, 0.0, 11.0, None)? as u8;
    let tones = choice(p, kind, SCALES, None)?;
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| n.key = nearest_in_scale(n.key, root, tones)))
}

/// A level every note has: the least and the most it takes, and where the note keeps it.
type Level = (f32, f32, fn(&mut Note) -> &mut f32);

/// The levels by the names the lane and its tools know them by; the first is the default.
const LEVELS: &[(&str, Level)] = &[
    ("velocity", (0.0, 1.0, |n| &mut n.vel)),
    ("pan", (-1.0, 1.0, |n| &mut n.pan)),
    ("fine", (-100.0, 100.0, |n| &mut n.fine)),
    ("cutoff", (-1.0, 1.0, |n| &mut n.cutoff)),
    ("resonance", (-1.0, 1.0, |n| &mut n.resonance)),
];

fn level(p: &Value) -> Result<Level> {
    choice(p, "field", LEVELS, LEVELS.first().map(|named| named.1))
}

fn scale_levels(s: &mut Session, p: &Value) -> Result<Value> {
    let (min, max, of) = level(p)?;
    let multiply = ranged(p, "multiply", 0.0, 4.0, Some(1.0))? as f32;
    let offset = ranged(p, "offset", -1.0, 1.0, Some(0.0))? as f32;
    // Levels are bent as fractions of the range: tension above 0 lifts the quiet ones, below 0 holds them down.
    let bend = 4f32.powf(-ranged(p, "tension", -1.0, 1.0, Some(0.0))? as f32);
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| {
        let level = of(n);
        let part = (*level / max).clamp(-1.0, 1.0);
        *level = ((part.abs().powf(bend).copysign(part) * multiply + offset) * max).clamp(min, max);
    }))
}

#[derive(Clone, Copy)]
enum Shape {
    Sine,
    Triangle,
    Saw,
    Random,
}

/// The LFO's shapes by name; all but the random one start at the centre, rising.
pub const SHAPES: &[&str] = &["sine", "triangle", "saw", "random"];

fn lfo(s: &mut Session, p: &Value) -> Result<Value> {
    const BY_NAME: [Shape; 4] = [Shape::Sine, Shape::Triangle, Shape::Saw, Shape::Random];
    let (min, max, of) = level(p)?;
    let shapes: Vec<(&str, Shape)> = SHAPES.iter().copied().zip(BY_NAME).collect();
    let shape = choice(p, "shape", &shapes, Some(Shape::Sine))?;
    let cycle = ranged(p, "rate", 1.0 / 16.0, 64.0, None)? * f64::from(PPQ);
    let depth = ranged(p, "depth", 0.0, 1.0, None)?;
    let phase = ranged(p, "phase", 0.0, 1.0, Some(0.0))?;
    let center = match p.get("center").filter(|v| !v.is_null()) {
        None => None,
        Some(_) => Some(ranged(p, "center", f64::from(min), f64::from(max), None)? as f32),
    };
    let mut random = seeded(s, p)?;
    let (notes, indexes) = picked(s, p)?;
    // The cycle starts with the first of the picked notes.
    let origin = indexes.iter().filter_map(|i| notes.get(*i)).map(|n| n.start).min().unwrap_or(0);
    Ok(change(notes, &indexes, |n| {
        let turn = (f64::from(n.start.saturating_sub(origin)) / cycle + phase).fract();
        let wave = match shape {
            Shape::Sine => (turn * std::f64::consts::TAU).sin(),
            Shape::Triangle => 4.0 * ((turn + 0.75).fract() - 0.5).abs() - 1.0,
            Shape::Saw => 2.0 * (turn + 0.5).fract() - 1.0,
            Shape::Random => random.signed(),
        };
        let level = of(n);
        *level = (center.unwrap_or(*level) + (wave * depth) as f32 * max).clamp(min, max);
    }))
}

fn thin(s: &mut Session, p: &Value) -> Result<Value> {
    let every = ranged(p, "every", 2.0, 64.0, None)? as usize;
    let offset = ranged(p, "offset", 0.0, 63.0, Some(0.0))? as usize % every;
    let (notes, mut indexes) = picked(s, p)?;
    indexes.sort_by_key(|i| notes.get(*i).map(|n| (n.start, n.key)));
    let mut gone: Vec<usize> = indexes.into_iter().skip(offset).step_by(every).collect();
    gone.sort_unstable();
    remove(notes, &gone);
    Ok(json!({"removed": gone.len()}))
}

fn chop(s: &mut Session, p: &Value) -> Result<Value> {
    let grid = ranged(p, "grid", 1.0, MAX_GRID, Some(f64::from(STEP)))? as u32;
    let gate = ranged(p, "gate", 0.0, 1.0, Some(1.0))?;
    let sounding = |len: u32| to_len((f64::from(len) * gate).round() as i64);
    let (notes, indexes) = picked(s, p)?;
    let from = notes.len();
    for i in indexes {
        let Some(whole) = notes.get(i).filter(|n| n.len > grid).cloned() else { continue };
        let pieces = whole.len.div_ceil(grid);
        if (notes.len() - from).saturating_add(pieces as usize) > MAX_NEW {
            return Err(bad(format!("'grid' {grid} would make more than {MAX_NEW} notes; use a coarser grid")));
        }
        // The first piece is the note itself, so it keeps its place among the others.
        let piece = |nth: u32| Note {
            start: whole.start.saturating_add(nth * grid).min(loopcraft_project::MAX_TICK),
            len: sounding(grid.min(whole.len - nth * grid)),
            ..whole.clone()
        };
        if let Some(n) = notes.get_mut(i) {
            *n = piece(0);
        }
        notes.extend((1..pieces).map(piece));
    }
    Ok(json!({"indexes": new_indexes(from, notes)}))
}

/// The last tick a note may lie at.
const TICK_END: u32 = loopcraft_project::MAX_TICK;

/// Where the fraction `s` (0..1) of a period lands under a time spread of `t` (-1..1): above 0 the
/// period runs fast at its start and slow at its end, its start `(1 + 101^t) / 2` times as fast;
/// below 0 the same, mirrored in time. 0 leaves it.
fn spread(s: f64, t: f64) -> f64 {
    if t.abs() < 1e-9 {
        return s;
    }
    let rate = (1.0 + 101f64.powf(t.abs())) / 2.0;
    let bend = |s: f64| (1.0 - rate.powf(-s)) / (1.0 - 1.0 / rate);
    if t > 0.0 { bend(s) } else { 1.0 - bend(1.0 - s) }
}

/// The claw machine: one part of every period is cut out and the gap closed (or what is left
/// stretched back over the whole period), then time is bent inside each period. A note that lay
/// wholly in the cut goes; one squeezed shorter than a 64th goes too, unless `keep_short`.
fn claw(s: &mut Session, p: &Value) -> Result<Value> {
    let beats = named_number(p, "period", 1.0)?;
    if ![1.0, 2.0, 4.0, 8.0, 16.0].contains(&beats) {
        return Err(bad("'period' must be 1, 2, 4, 8 or 16 beats".into()));
    }
    let parts = named_number(p, "parts", 4.0)?;
    if ![0.0, 2.0, 3.0, 4.0].contains(&parts) {
        return Err(bad("'parts' must be 2, 3 or 4, or 0 to cut nothing".into()));
    }
    let nth = ranged(p, "cut", 1.0, parts.max(1.0), Some(parts.max(1.0)))?.round();
    let cut = (parts > 0.0).then_some((nth as u32, parts as u32));
    let bend = ranged(p, "spread", -1.0, 1.0, Some(0.0))?;
    let (stretch, drop_short) = (!flag(p, "close_up").unwrap_or(false), !flag(p, "keep_short").unwrap_or(false));
    let period = beats * f64::from(PPQ);
    let (from, width) = cut.map_or((0.0, 0.0), |(k, n)| (period * f64::from(k - 1) / f64::from(n), period / f64::from(n)));
    let left = period - width;
    // A tick's place once the cut is closed.
    let kept = |x: f64| {
        let (whole, part) = ((x / period).floor(), x - (x / period).floor() * period);
        whole * left
            + if part <= from {
                part
            } else if part <= from + width {
                from
            } else {
                part - width
            }
    };
    let to = |x: f64| {
        let y = if stretch && left > 0.0 { kept(x) * period / left } else { kept(x) };
        let whole = (y / period).floor();
        (whole * period + period * spread(y / period - whole, bend)).round_ties_even().clamp(0.0, f64::from(TICK_END)) as u32
    };
    let shortest = PPQ / 16;
    let (notes, indexes) = picked(s, p)?;
    let mut gone = vec![false; notes.len()];
    for i in indexes {
        let (Some(n), Some(goes)) = (notes.get_mut(i), gone.get_mut(i)) else { continue };
        let (start, stop) = (f64::from(n.start), f64::from(n.start) + f64::from(n.len));
        if kept(stop) - kept(start) < 1e-9 {
            *goes = true;
            continue;
        }
        let (a, b) = (to(start), to(stop));
        let len = b.saturating_sub(a);
        if len < shortest && drop_short {
            *goes = true;
            continue;
        }
        (n.start, n.len) = (a, len.max(shortest));
    }
    let before = notes.len();
    let mut at = 0;
    notes.retain(|_| {
        at += 1;
        !gone.get(at - 1).copied().unwrap_or(false)
    });
    Ok(json!({"removed": before - notes.len()}))
}

/// A whole number given as a number or as the text of one (a dialog's choice, where "none" is 0);
/// `default` when left out.
fn named_number(p: &Value, key: &str, default: f64) -> Result<f64> {
    match p.get(key) {
        Some(Value::String(named)) if named == "none" => Ok(0.0),
        Some(Value::String(named)) => named.parse::<f64>().map_err(|_| bad(format!("'{key}' must be a number"))),
        _ => ranged(p, key, 0.0, 64.0, Some(default)),
    }
}

/// Flams: each note gets a second stroke, `ticks` apart, at `velocity` of its own. Leading
/// (negative), the added stroke is a grace note on the note's start and the note itself moves
/// later; following (positive), the note stays and the stroke comes after it. `early` moves the
/// pair the other way, so that the later stroke falls where the note was.
fn flam(s: &mut Session, p: &Value) -> Result<Value> {
    let ticks = match (p.get("ticks").filter(|v| !v.is_null()), p.get("ms").filter(|v| !v.is_null())) {
        (Some(_), Some(_)) => return Err(bad("give 'ms' or 'ticks', not both".into())),
        (Some(_), None) => ranged(p, "ticks", -f64::from(PPQ), f64::from(PPQ), None)?,
        (None, _) => ranged(p, "ms", -100.0, 100.0, Some(-33.0))? * f64::from(s.project.tempo) * f64::from(PPQ) / 60_000.0,
    }
    .round() as i64;
    let early = flag(p, "early").unwrap_or(false);
    let share = ranged(p, "velocity", 0.0, 1.0, Some(0.66))? as f32;
    let (notes, indexes) = picked(s, p)?;
    if ticks == 0 {
        return Ok(json!({"indexes": []}));
    }
    if indexes.len() > MAX_NEW {
        return Err(bad(format!("a flam adds a note to each of the {} notes, more than {MAX_NEW}", indexes.len())));
    }
    let apart = ticks.unsigned_abs().min(u64::from(TICK_END)) as u32;
    let from = notes.len();
    for i in indexes {
        let Some(n) = notes.get_mut(i) else { continue };
        let at = n.start;
        let stroke = Note { vel: (n.vel * share).clamp(0.0, 1.0), ..n.clone() };
        let added = match (ticks < 0, early) {
            // A grace note on the beat, the stroke after it.
            (true, false) => {
                n.start = at.saturating_add(apart).min(TICK_END);
                Note { len: apart, ..stroke }
            }
            // A grace note before the beat, the stroke on it; nothing before the pattern's start.
            (true, true) if at == 0 => continue,
            (true, true) => {
                let lead = at.saturating_sub(apart);
                Note { start: lead, len: at - lead, ..stroke }
            }
            // The stroke on the beat, a second after it.
            (false, false) => Note { start: at.saturating_add(apart).min(TICK_END), ..stroke },
            // The stroke early, the second on the beat.
            (false, true) => {
                n.start = at.saturating_sub(apart);
                stroke
            }
        };
        notes.push(added);
    }
    Ok(json!({"indexes": new_indexes(from, notes)}))
}

fn slice(s: &mut Session, p: &Value) -> Result<Value> {
    let at = ranged(p, "tick", 0.0, MAX_TICK as f64, None)? as u32;
    let (notes, indexes) = picked(s, p)?;
    let from = notes.len();
    for i in indexes {
        let Some(n) = notes.get_mut(i) else { continue };
        let stop = n.start.saturating_add(n.len);
        if n.start < at && at < stop {
            n.len = at - n.start;
            let tail = Note { start: at, len: stop - at, ..n.clone() };
            notes.push(tail);
        }
    }
    Ok(json!({"indexes": new_indexes(from, notes)}))
}

fn glue(s: &mut Session, p: &Value) -> Result<Value> {
    let (notes, mut indexes) = picked(s, p)?;
    indexes.sort_by_key(|i| notes.get(*i).map(|n| (n.key, n.start)));
    let (mut gone, mut head) = (Vec::new(), None::<usize>);
    for i in indexes {
        let Some(n) = notes.get(i).cloned() else { continue };
        match head.and_then(|h| notes.get_mut(h)) {
            Some(h) if h.key == n.key && i64::from(n.start) <= end(h) => {
                h.len = to_len(end(h).max(end(&n)) - i64::from(h.start));
                gone.push(i);
            }
            _ => head = Some(i),
        }
    }
    gone.sort_unstable();
    remove(notes, &gone);
    Ok(json!({"removed": gone.len()}))
}

/// A switch parameter: on, off, or left out.
fn on_or_off(p: &Value, key: &str) -> Result<Option<bool>> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or_else(|| bad(format!("'{key}' must be true or false"))),
    }
}

/// Sets one switch of the picked notes to `key`, or flips each when that is left out.
fn switch(s: &mut Session, p: &Value, key: &str, of: fn(&mut Note) -> &mut bool) -> Result<Value> {
    let to = on_or_off(p, key)?;
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| {
        let on = of(n);
        *on = to.unwrap_or(!*on);
    }))
}

fn transpose(s: &mut Session, p: &Value) -> Result<Value> {
    let semitones = ranged(p, "semitones", -127.0, 127.0, None)? as i64;
    let (notes, indexes) = picked(s, p)?;
    // Every note moves by the same amount, so chords keep their shape at the keyboard's ends.
    let keys = || indexes.iter().filter_map(|i| notes.get(*i)).map(|n| i64::from(n.key));
    let by = semitones.clamp(-keys().min().unwrap_or(0), 127 - keys().max().unwrap_or(127));
    Ok(change(notes, &indexes, |n| n.key = (i64::from(n.key) + by).clamp(0, 127) as u8))
}

fn set_length(s: &mut Session, p: &Value) -> Result<Value> {
    let len = ranged(p, "len", 1.0, MAX_TICK as f64, None)? as u32;
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| n.len = len))
}

fn fine(s: &mut Session, p: &Value) -> Result<Value> {
    let cents = ranged(p, "cents", -100.0, 100.0, None)? as f32;
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| n.fine = cents))
}

fn props(s: &mut Session, p: &Value) -> Result<Value> {
    let relative = flag(p, "relative").unwrap_or(false);
    // A number that was given: a value in `min..=max`, or with `relative` a change that large at most.
    let given = |key: &str, min: f64, max: f64| match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(_) if relative => ranged(p, key, min - max, max - min, None).map(Some),
        Some(_) => ranged(p, key, min, max, None).map(Some),
    };
    let levels = LEVELS.iter().map(|(key, (min, max, of))| Ok((given(key, f64::from(*min), f64::from(*max))?, *min, *max, *of))).collect::<Result<Vec<_>>>()?;
    let (start, len) = (given("start", 0.0, MAX_TICK as f64)?, given("len", 1.0, MAX_TICK as f64)?);
    let (muted, slide) = (on_or_off(p, "muted")?, on_or_off(p, "slide")?);
    let (notes, indexes) = picked(s, p)?;
    Ok(change(notes, &indexes, |n| {
        for (value, min, max, of) in &levels {
            let level = of(n);
            if let Some(value) = value {
                *level = (if relative { *level } else { 0.0 } + *value as f32).clamp(*min, *max);
            }
        }
        let from = |own: u32| if relative { i64::from(own) } else { 0 };
        if let Some(start) = start {
            n.start = to_tick(from(n.start) + start as i64);
        }
        if let Some(len) = len {
            n.len = to_len(from(n.len) + len as i64);
        }
        (n.muted, n.slide) = (muted.unwrap_or(n.muted), slide.unwrap_or(n.slide));
    }))
}

/// The shortest and the tallest a key row of the piano roll gets, in points.
pub const KEY_HEIGHTS: std::ops::RangeInclusive<f32> = 8.0..=28.0;

/// What the piano roll is set to beyond its notes. Serde data, as the rest of [`crate::View`] is,
/// so `inspect` shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// What the draw tool stamps from the clicked key: a chord of [`CHORDS`] or [`STAMP_RUN`];
    /// empty for single notes.
    pub stamp: String,
    /// Notes drawn and moved land on the highlighted scale.
    pub snap_to_scale: bool,
    /// Ghost notes cannot be grabbed. Unlocked, a click on one edits its channel.
    pub ghost_lock: bool,
    /// Notes are filled by how hard they are played.
    pub velocity_shade: bool,
    /// Height of a key row, in [`KEY_HEIGHTS`].
    pub key_height: f32,
    /// The time selection (start, end) in ticks: what the tools and Select all keep to.
    pub range: Option<(Tick, Tick)>,
    /// The tool dialog: closed, or open on these settings.
    pub dialog: Option<Dialog>,
    /// What the pointer does on the grid.
    pub tool: crate::views::Tool,
    /// The highlighted scale, by its name in [`SCALES`]; empty for none.
    pub scale: String,
    /// The highlighted scale's root, 0 (C) to 11 (B).
    pub root: u8,
    /// Whether the pattern's other channels show behind the grid.
    pub ghosts: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            stamp: String::new(),
            snap_to_scale: false,
            ghost_lock: true,
            velocity_shade: true,
            key_height: 13.0,
            range: None,
            dialog: None,
            tool: crate::views::Tool::default(),
            scale: String::new(),
            root: 0,
            ghosts: true,
        }
    }
}

impl State {
    /// The highlighted scale as its name and tones; `None` when off.
    pub fn highlighted(&self) -> Option<(&'static str, &'static [u8])> {
        SCALES.iter().find(|scale| scale.0 == self.scale).copied()
    }
}

/// A piano-roll tool's dialog: which tool (the interface's name for it), and the parameters its
/// command will be run with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Dialog {
    pub tool: String,
    pub params: serde_json::Map<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session whose selected channel holds `notes` as (start, len, key).
    fn session(notes: &[(u32, u32, u8)]) -> Session {
        let mut s = Session::default();
        for (start, len, key) in notes {
            s.execute("note.add", &json!({"start": start, "len": len, "key": key})).unwrap();
        }
        s
    }

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }

    /// The notes as (start, len, key), in stored order.
    fn notes(s: &Session) -> Vec<(u32, u32, u8)> {
        let id = s.project.channels[s.channel].id;
        s.project.patterns[s.pattern].notes.get(&id).map(|ns| ns.iter().map(|n| (n.start, n.len, n.key)).collect()).unwrap_or_default()
    }

    #[test]
    fn quantize_moves_starts_by_strength_and_can_fix_ends() {
        let mut s = session(&[(10, 20, 60), (40, 5, 62)]);
        assert_eq!(run(&mut s, "note.quantize", json!({"strength": 0.5}))["changed"], 2);
        assert_eq!(notes(&s), [(5, 20, 60), (44, 5, 62)]);
        run(&mut s, "note.quantize", json!({"indexes": [1], "ends": true}));
        assert_eq!(notes(&s), [(5, 20, 60), (48, 24, 62)]);
        run(&mut s, "note.quantize", json!({"grid": 96}));
        assert_eq!(notes(&s), [(0, 20, 60), (96, 24, 62)]);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(notes(&s), [(5, 20, 60), (48, 24, 62)]);
    }

    #[test]
    fn legato_reaches_the_next_start_and_staccato_shortens() {
        let mut s = session(&[(0, 10, 60), (0, 10, 64), (48, 10, 62), (96, 10, 60)]);
        assert_eq!(run(&mut s, "note.legato", json!({}))["changed"], 3);
        assert_eq!(notes(&s), [(0, 48, 60), (0, 48, 64), (48, 48, 62), (96, 10, 60)]);
        run(&mut s, "note.staccato", json!({"indexes": [0]}));
        run(&mut s, "note.staccato", json!({"indexes": [3], "factor": 0}));
        assert_eq!(notes(&s), [(0, 24, 60), (0, 48, 64), (48, 48, 62), (96, 1, 60)]);
    }

    #[test]
    fn chord_adds_tones_once_and_stays_in_range() {
        let mut s = session(&[(0, 24, 60), (48, 24, 125)]);
        assert_eq!(run(&mut s, "note.chord", json!({"kind": "min7", "indexes": [0]}))["indexes"], json!([2, 3, 4]));
        assert_eq!(notes(&s)[2..], [(0, 24, 63), (0, 24, 67), (0, 24, 70)]);
        // The tones are there already: nothing is added twice.
        assert_eq!(run(&mut s, "note.chord", json!({"kind": "min7", "indexes": [0]}))["indexes"], json!([]));
        // 125 + 4 and 125 + 7 both clamp to 127: one note.
        assert_eq!(run(&mut s, "note.chord", json!({"kind": "major", "indexes": [1]}))["indexes"], json!([5]));
        assert_eq!(notes(&s)[5], (48, 24, 127));
    }

    #[test]
    fn arpeggiate_runs_across_the_chord() {
        let chord = [(0, 96, 60), (0, 96, 64), (0, 96, 67), (200, 24, 50)];
        let mut s = session(&chord);
        let r = run(&mut s, "note.arpeggiate", json!({}));
        assert_eq!((r["removed"].clone(), r["indexes"].clone()), (json!(3), json!([1, 2, 3, 4])));
        assert_eq!(notes(&s), [(200, 24, 50), (0, 24, 60), (24, 24, 64), (48, 24, 67), (72, 24, 60)]);
        let mut s = session(&chord);
        run(&mut s, "note.arpeggiate", json!({"direction": "updown", "grid": 20}));
        assert_eq!(notes(&s)[1..], [(0, 20, 60), (20, 20, 64), (40, 20, 67), (60, 20, 64), (80, 16, 60)]);
        let mut s = session(&chord);
        run(&mut s, "note.arpeggiate", json!({"direction": "down", "grid": 48}));
        assert_eq!(notes(&s)[1..], [(0, 48, 67), (48, 48, 64)]);
    }

    #[test]
    fn strum_staggers_a_chord_and_keeps_its_end() {
        let mut s = session(&[(0, 96, 67), (0, 96, 60), (0, 4, 64)]);
        assert_eq!(run(&mut s, "note.strum", json!({"amount": 6}))["changed"], 2);
        assert_eq!(notes(&s), [(12, 84, 67), (0, 96, 60), (3, 1, 64)]);
        let mut s = session(&[(0, 96, 67), (0, 96, 60)]);
        run(&mut s, "note.strum", json!({"amount": -10}));
        assert_eq!(notes(&s), [(0, 96, 67), (10, 86, 60)]);
    }

    #[test]
    fn randomize_is_reproducible_and_bounded() {
        let source = [(96, 24, 60), (192, 24, 62), (288, 24, 64)];
        let (mut a, mut b, mut c) = (session(&source), session(&source), session(&source));
        let p = json!({"velocity": 0.5, "timing": 10, "seed": 7});
        assert_eq!(run(&mut a, "note.randomize", p.clone())["changed"], 3);
        run(&mut b, "note.randomize", p);
        run(&mut c, "note.randomize", json!({"velocity": 0.5, "timing": 10, "seed": -8}));
        assert_eq!(a.project, b.project);
        assert_ne!(a.project, c.project);
        let id = a.project.channels[a.channel].id;
        for (n, (start, ..)) in a.project.patterns[0].notes[&id].iter().zip(source) {
            assert!(n.start.abs_diff(start) <= 10 && (0.0..=1.0).contains(&n.vel));
        }
        // No amounts: nothing moves.
        assert_eq!(run(&mut a, "note.randomize", json!({}))["changed"], 0);
    }

    #[test]
    fn flip_mirrors_in_time_and_pitch() {
        let mut s = session(&[(0, 24, 60), (48, 48, 64), (96, 24, 67)]);
        run(&mut s, "note.flip", json!({"axis": "time"}));
        assert_eq!(notes(&s), [(96, 24, 60), (24, 48, 64), (0, 24, 67)]);
        run(&mut s, "note.flip", json!({"axis": "pitch"}));
        assert_eq!(notes(&s), [(96, 24, 67), (24, 48, 63), (0, 24, 60)]);
    }

    #[test]
    fn scale_snaps_to_the_nearest_tone() {
        let mut s = session(&[(0, 24, 61), (0, 24, 64), (0, 24, 66), (0, 24, 127), (0, 24, 0)]);
        // C major: C#→C, E stays, F#→F (the lower of two equally near), 127 (G) stays.
        assert_eq!(run(&mut s, "note.scale", json!({"root": 0, "kind": "major"}))["changed"], 2);
        assert_eq!(notes(&s).iter().map(|n| n.2).collect::<Vec<_>>(), [60, 64, 65, 127, 0]);
        // D pentatonic minor (D F G A C): the bottom C stays, and nothing leaves 0..=127.
        run(&mut s, "note.scale", json!({"root": 2, "kind": "pentatonic-minor"}));
        assert_eq!(notes(&s).iter().map(|n| n.2).collect::<Vec<_>>(), [60, 65, 65, 127, 0]);
        assert!(in_scale(62, 2, SCALES[8].1) && !in_scale(61, 2, SCALES[8].1));
    }

    #[test]
    fn slice_cuts_spanning_notes_and_glue_joins_them_again() {
        let source = [(0, 96, 60), (48, 96, 64), (96, 24, 60), (200, 24, 60)];
        let mut s = session(&source);
        assert_eq!(run(&mut s, "note.slice", json!({"tick": 72}))["indexes"], json!([4, 5]));
        assert_eq!(notes(&s), [(0, 72, 60), (48, 24, 64), (96, 24, 60), (200, 24, 60), (72, 24, 60), (72, 72, 64)]);
        // On an edge or outside: nothing to cut.
        assert_eq!(run(&mut s, "note.slice", json!({"tick": 72}))["indexes"], json!([]));
        assert_eq!(run(&mut s, "note.glue", json!({}))["removed"], 3);
        assert_eq!(notes(&s), [(0, 120, 60), (48, 96, 64), (200, 24, 60)]);
    }

    /// The stored notes of the selected channel.
    fn stored(s: &Session) -> &[Note] {
        &s.project.patterns[s.pattern].notes[&s.project.channels[s.channel].id]
    }

    #[test]
    fn mute_and_slide_flip_each_note_or_set_them_all() {
        let mut s = session(&[(0, 24, 60), (24, 24, 62), (48, 24, 64)]);
        let muted = |s: &Session| stored(s).iter().map(|n| n.muted).collect::<Vec<_>>();
        assert_eq!(run(&mut s, "note.mute", json!({"indexes": [1]}))["changed"], 1);
        assert_eq!(muted(&s), [false, true, false]);
        run(&mut s, "note.mute", json!({}));
        assert_eq!(muted(&s), [true, false, true]);
        assert_eq!(run(&mut s, "note.mute", json!({"muted": true}))["changed"], 1);
        assert_eq!(run(&mut s, "note.mute", json!({"muted": false, "indexes": [0, 2]}))["changed"], 2);
        assert_eq!(muted(&s), [false, true, false]);
        run(&mut s, "note.slide", json!({"indexes": [2]}));
        assert_eq!(run(&mut s, "note.slide", json!({"on": true}))["changed"], 2);
        run(&mut s, "note.slide", json!({"indexes": [0]}));
        assert_eq!(stored(&s).iter().map(|n| n.slide).collect::<Vec<_>>(), [false, true, true]);
        // The switches travel with a note through the tools that copy it.
        run(&mut s, "note.slice", json!({"tick": 36}));
        assert!(stored(&s)[3].muted && stored(&s)[3].slide);
    }

    #[test]
    fn transpose_moves_every_note_alike_and_stops_at_the_keyboard_ends() {
        let mut s = session(&[(0, 24, 60), (0, 24, 64), (0, 24, 120)]);
        assert_eq!(run(&mut s, "note.transpose", json!({"semitones": -12, "indexes": [0, 1]}))["changed"], 2);
        assert_eq!(notes(&s).iter().map(|n| n.2).collect::<Vec<_>>(), [48, 52, 120]);
        // An octave does not fit under the top key: the chord goes as far as it can, in shape.
        run(&mut s, "note.transpose", json!({"semitones": 12}));
        assert_eq!(notes(&s).iter().map(|n| n.2).collect::<Vec<_>>(), [55, 59, 127]);
        assert_eq!(run(&mut s, "note.transpose", json!({"semitones": 1}))["changed"], 0);
        run(&mut s, "note.transpose", json!({"semitones": -127}));
        assert_eq!(notes(&s).iter().map(|n| n.2).collect::<Vec<_>>(), [0, 4, 72]);
    }

    #[test]
    fn set_length_and_fine_give_the_picked_notes_one_value() {
        let mut s = session(&[(0, 24, 60), (24, 10, 62)]);
        assert_eq!(run(&mut s, "note.setLength", json!({"len": 24}))["changed"], 1);
        run(&mut s, "note.setLength", json!({"len": 5, "indexes": [0]}));
        assert_eq!(notes(&s), [(0, 5, 60), (24, 24, 62)]);
        run(&mut s, "note.fine", json!({"cents": -37.5, "indexes": [1]}));
        assert_eq!(stored(&s).iter().map(|n| n.fine).collect::<Vec<_>>(), [0.0, -37.5]);
        // A drag is one undo step.
        for cents in [10, 20, 30] {
            run(&mut s, "note.fine", json!({"cents": cents, "indexes": [0], "drag": "lane#1"}));
        }
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(stored(&s)[0].fine, 0.0);
    }

    #[test]
    fn notes_saved_before_the_new_properties_load_with_them_off() {
        let old: Note = serde_json::from_value(json!({"start": 48, "len": 24, "key": 64, "vel": 0.5, "pan": -0.25})).unwrap();
        assert_eq!(old, Note { start: 48, len: 24, key: 64, vel: 0.5, pan: -0.25, fine: 0.0, cutoff: 0.0, resonance: 0.0, muted: false, slide: false });
    }

    #[test]
    fn empty_selections_and_empty_patterns_change_nothing() {
        let params = |extra: Value| {
            let mut p = json!({"kind": "major", "amount": 6, "axis": "time", "root": 0, "tick": 10, "velocity": 1, "timing": 9, "semitones": 3, "len": 7, "cents": 5, "every": 2, "rate": 1, "depth": 0.5, "key": 0, "scale": "major"});
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            p
        };
        // The stamp is the one that takes no notes: it only adds.
        for c in COMMANDS.iter().filter(|c| c.id != "note.stamp") {
            let mut empty = Session::default();
            run(&mut empty, c.id, params(json!({})));
            assert!(notes(&empty).is_empty(), "{}", c.id);
            let mut s = session(&[(5, 30, 61), (5, 30, 66)]);
            let before = s.project.clone();
            run(&mut s, c.id, params(json!({"indexes": []})));
            assert_eq!(s.project, before, "{}", c.id);
        }
    }

    #[test]
    fn the_claw_machine_cuts_a_part_of_every_period_and_closes_the_gap() {
        // Sixteen steps over four beats, a key each.
        let steps: Vec<(u32, u32, u8)> = (0..16).map(|i| (i * STEP, STEP, 60 + i as u8)).collect();
        let keys = |s: &Session| notes(s).iter().map(|n| n.2).collect::<Vec<_>>();
        // The last quarter of each beat goes, and the rest is stretched over the beat: steps of a third of a beat.
        let mut s = session(&steps);
        assert_eq!(run(&mut s, "note.claw", json!({}))["removed"], 4);
        assert_eq!(keys(&s), (60..76).filter(|k| (k - 60) % 4 != 3).collect::<Vec<_>>());
        assert_eq!(notes(&s)[..3], [(0, 32, 60), (32, 32, 61), (64, 32, 62)]);
        // Without stretching the gap is closed and the steps keep their length.
        let mut s = session(&steps);
        run(&mut s, "note.claw", json!({"close_up": true, "cut": 2}));
        assert_eq!(notes(&s)[..3], [(0, 24, 60), (24, 24, 62), (48, 24, 63)]);
        // Nothing cut: the notes stay where they are.
        let mut s = session(&steps);
        run(&mut s, "note.claw", json!({"parts": "none"}));
        assert_eq!(notes(&s), steps);
        // Thirds of two beats, the middle one cut: the two steps wholly inside it go, in each period;
        // those it only overlaps stay, shortened.
        let mut s = session(&steps);
        run(&mut s, "note.claw", json!({"period": "2", "parts": 3, "cut": 2}));
        assert_eq!(keys(&s), (60..76).filter(|k| ![63, 64, 71, 72].contains(k)).collect::<Vec<_>>());
        // A spread bends time inside the beat but keeps its ends.
        let mut s = session(&steps);
        run(&mut s, "note.claw", json!({"parts": 0, "spread": 0.5}));
        let starts: Vec<u32> = notes(&s).iter().map(|n| n.0).collect();
        assert_eq!((starts[0], starts[4]), (0, 96));
        assert!(starts[1] > 24 && starts[2] > 48, "runs fast at the beat's start: {starts:?}");
        assert!(s.execute("note.claw", &json!({"period": 3})).is_err());
        assert!(s.execute("note.claw", &json!({"parts": 5})).is_err());
        assert!(s.execute("note.claw", &json!({"parts": 3, "cut": 4})).is_err());
    }

    #[test]
    fn a_flam_adds_a_grace_note_or_a_second_stroke_at_a_share_of_the_velocity() {
        let shown = |s: &Session| {
            let id = s.project.channels[s.channel].id;
            let mut v: Vec<(u32, u32, u8, u32)> =
                s.project.patterns[s.pattern].notes[&id].iter().map(|n| (n.start, n.len, n.key, (n.vel * 100.0).round() as u32)).collect();
            v.sort_unstable();
            v
        };
        let mut s = session(&[(96, 96, 60)]);
        s.execute("note.props", &json!({"velocity": 1.0})).unwrap();
        // A grace note 8 ticks long on the beat, the stroke after it.
        run(&mut s, "note.flam", json!({"ticks": -8, "velocity": 0.5}));
        assert_eq!(shown(&s), [(96, 8, 60, 50), (104, 96, 60, 100)]);
        // Early: the grace note before the beat, the stroke on it.
        let mut s = session(&[(96, 96, 60)]);
        s.execute("note.props", &json!({"velocity": 1.0})).unwrap();
        run(&mut s, "note.flam", json!({"ticks": -8, "early": true, "velocity": 0.5}));
        assert_eq!(shown(&s), [(88, 8, 60, 50), (96, 96, 60, 100)]);
        // A second stroke a step later, and one a step early.
        let mut s = session(&[(96, 96, 60)]);
        s.execute("note.props", &json!({"velocity": 1.0})).unwrap();
        run(&mut s, "note.flam", json!({"ticks": 24, "velocity": 0.5}));
        assert_eq!(shown(&s), [(96, 96, 60, 100), (120, 96, 60, 50)]);
        let mut s = session(&[(96, 96, 60)]);
        s.execute("note.props", &json!({"velocity": 1.0})).unwrap();
        run(&mut s, "note.flam", json!({"ticks": 24, "early": true, "velocity": 0.5}));
        assert_eq!(shown(&s), [(72, 96, 60, 100), (96, 96, 60, 50)]);
        // In milliseconds at the tempo: 100 ms at 150 BPM is 24 ticks.
        let mut s = session(&[(96, 96, 60)]);
        s.execute("transport.tempo", &json!({"bpm": 150})).unwrap();
        run(&mut s, "note.flam", json!({"ms": 100}));
        assert_eq!(notes(&s), [(96, 96, 60), (120, 96, 60)]);
        assert!(s.execute("note.flam", &json!({"ms": 10, "ticks": 4})).is_err());
    }

    #[test]
    fn bad_input_is_refused_and_changes_nothing() {
        let mut s = session(&[(0, 24, 60), (0, 24, 64)]);
        let before = s.project.clone();
        for (id, p) in [
            ("note.quantize", json!({"grid": 0})),
            ("note.quantize", json!({"grid": "wide"})),
            ("note.quantize", json!({"strength": 1.5})),
            ("note.quantize", json!({"indexes": [2]})),
            ("note.quantize", json!({"indexes": 0})),
            ("note.quantize", json!({"channel": 99})),
            ("note.legato", json!({"pattern": 99})),
            ("note.legato", json!({"indexes": [-1]})),
            ("note.staccato", json!({"factor": 2})),
            ("note.chord", json!({})),
            ("note.chord", json!({"kind": "jazz"})),
            ("note.arpeggiate", json!({"direction": "sideways"})),
            ("note.arpeggiate", json!({"grid": 1e9})),
            ("note.strum", json!({})),
            ("note.strum", json!({"amount": 1e9})),
            ("note.randomize", json!({"velocity": -1})),
            ("note.randomize", json!({"seed": 1.5})),
            ("note.flip", json!({})),
            ("note.flip", json!({"axis": "diagonal"})),
            ("note.scale", json!({"root": 12, "kind": "major"})),
            ("note.scale", json!({"root": 0})),
            ("note.scale", json!({"root": 0, "kind": 3})),
            ("note.slice", json!({})),
            ("note.slice", json!({"tick": -1})),
            ("note.glue", json!({"indexes": ["a"]})),
            ("note.mute", json!({"muted": 1})),
            ("note.mute", json!({"indexes": [9]})),
            ("note.slide", json!({"on": "yes"})),
            ("note.transpose", json!({})),
            ("note.transpose", json!({"semitones": 128})),
            ("note.setLength", json!({})),
            ("note.setLength", json!({"len": 0})),
            ("note.fine", json!({})),
            ("note.fine", json!({"cents": 101})),
            ("note.arpeggiate", json!({"range": 5})),
            ("note.humanize", json!({"timing": -1})),
            ("note.scaleLevels", json!({"field": "key"})),
            ("note.scaleLevels", json!({"multiply": 5})),
            ("note.lfo", json!({})),
            ("note.lfo", json!({"rate": 0, "depth": 1})),
            ("note.lfo", json!({"rate": 1, "depth": 1, "shape": "square"})),
            ("note.lfo", json!({"rate": 1, "depth": 1, "field": "pan", "center": 2})),
            ("note.thin", json!({})),
            ("note.thin", json!({"every": 1})),
            ("note.chop", json!({"grid": 0})),
            ("note.chop", json!({"gate": 2})),
            ("note.limit", json!({"key": 0})),
            ("note.props", json!({"velocity": 2})),
            ("note.props", json!({"muted": 1})),
            ("note.props", json!({"relative": true, "pan": 3})),
            ("note.stamp", json!({"start": 0, "key": 60})),
            ("note.stamp", json!({"key": 60, "kind": "major"})),
            ("note.stamp", json!({"start": 0, "key": 60, "kind": "jazz"})),
            ("note.stamp", json!({"start": 0, "key": 60, "kind": "scale", "scale": "jazz"})),
        ] {
            let failure = s.execute(id, &p).expect_err(&format!("{id} {p} should fail"));
            assert!(matches!(failure, Error::BadParam(_) | Error::NotFound(_)), "{id} {p}: {failure}");
            assert_eq!(s.project, before, "{id} {p}");
        }
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    fn levels(s: &Session, of: fn(&Note) -> f32) -> Vec<f32> {
        stored(s).iter().map(of).collect()
    }

    #[test]
    fn humanize_is_reproducible_and_strays_a_little_by_default() {
        let source = [(96, 24, 60), (192, 24, 62), (288, 24, 64)];
        let (mut a, mut b, mut c) = (session(&source), session(&source), session(&source));
        assert_eq!(run(&mut a, "note.humanize", json!({"seed": 3}))["changed"], 3);
        run(&mut b, "note.humanize", json!({"seed": 3}));
        run(&mut c, "note.humanize", json!({"seed": 4}));
        assert_eq!(a.project, b.project);
        assert_ne!(a.project, c.project);
        for (n, (start, ..)) in stored(&a).iter().zip(source) {
            assert!(n.start.abs_diff(start) <= 4 && (n.vel - Note::default().vel).abs() <= 0.0801 && (0.0..=1.0).contains(&n.vel));
        }
        assert_eq!(run(&mut a, "note.humanize", json!({"velocity": 0, "timing": 0}))["changed"], 0);
    }

    #[test]
    fn scale_levels_multiplies_offsets_and_bends_inside_the_range() {
        let mut s = session(&[(0, 24, 60), (24, 24, 62)]);
        run(&mut s, "note.props", json!({"velocity": 0.25, "pan": -0.5, "indexes": [0]}));
        run(&mut s, "note.props", json!({"velocity": 0.8, "pan": 0.5, "indexes": [1]}));
        assert_eq!(run(&mut s, "note.scaleLevels", json!({"multiply": 2}))["changed"], 2);
        assert!(close(&levels(&s, |n| n.vel), &[0.5, 1.0]), "the loud one stops at full");
        run(&mut s, "note.scaleLevels", json!({"offset": -0.25}));
        assert!(close(&levels(&s, |n| n.vel), &[0.25, 0.75]));
        run(&mut s, "note.scaleLevels", json!({"field": "pan", "multiply": 0.5, "offset": 0.25}));
        assert!(close(&levels(&s, |n| n.pan), &[0.0, 0.5]));
        // Tension lifts quiet levels (the fourth root at 1) or holds them down (the fourth power at -1).
        run(&mut s, "note.scaleLevels", json!({"tension": 1, "indexes": [0]}));
        run(&mut s, "note.scaleLevels", json!({"tension": -1, "indexes": [1]}));
        assert!(close(&levels(&s, |n| n.vel), &[0.25f32.powf(0.25), 0.75f32.powi(4)]));
        // A bent pan keeps its side, and no amount leaves the range.
        run(&mut s, "note.props", json!({"pan": -0.25}));
        run(&mut s, "note.scaleLevels", json!({"field": "pan", "tension": 1, "multiply": 4, "offset": -1}));
        assert_eq!(levels(&s, |n| n.pan), [-1.0, -1.0]);
    }

    #[test]
    fn the_lfo_writes_its_shape_along_the_notes() {
        // Four notes a quarter of a one-beat cycle apart.
        let mut s = session(&[(0, 24, 60), (24, 24, 60), (48, 24, 60), (72, 24, 60)]);
        let mut pans = |p: Value| {
            let mut params = json!({"field": "pan", "rate": 1, "center": 0});
            params.as_object_mut().unwrap().extend(p.as_object().unwrap().clone());
            run(&mut s, "note.lfo", params);
            levels(&s, |n| n.pan)
        };
        assert!(close(&pans(json!({"depth": 0.5})), &[0.0, 0.5, 0.0, -0.5]));
        assert!(close(&pans(json!({"depth": 1, "shape": "triangle"})), &[0.0, 1.0, 0.0, -1.0]));
        assert!(close(&pans(json!({"depth": 1, "shape": "saw"})), &[0.0, 0.5, -1.0, -0.5]));
        assert!(close(&pans(json!({"depth": 1, "phase": 0.25})), &[1.0, 0.0, -1.0, 0.0]));
        assert!(close(&pans(json!({"depth": 1, "rate": 2, "indexes": [1, 3]})), &[1.0, 0.0, -1.0, 1.0]), "the cycle starts with the first picked note");
        // Without a centre the shape is added to what each note has, and stops at the range's ends.
        let own = Note::default().vel;
        run(&mut s, "note.lfo", json!({"rate": 1, "depth": 1}));
        assert!(close(&levels(&s, |n| n.vel), &[own, 1.0, own, 0.0]));
        // The random shape is the seed's, whoever asks.
        let random = |seed: i64| {
            let mut s = session(&[(0, 24, 60), (24, 24, 60), (48, 24, 60)]);
            assert_eq!(run(&mut s, "note.lfo", json!({"field": "fine", "shape": "random", "rate": 1, "depth": 1, "seed": seed}))["changed"], 3);
            levels(&s, |n| n.fine)
        };
        assert!(random(5) == random(5) && random(5) != random(6) && random(5).iter().all(|cents| (-100.0..=100.0).contains(cents)));
    }

    #[test]
    fn thin_drops_every_nth_note_in_time_order() {
        let mut s = session(&[(72, 24, 60), (0, 24, 60), (24, 24, 62), (48, 24, 64), (96, 24, 65)]);
        assert_eq!(run(&mut s, "note.thin", json!({"every": 2}))["removed"], 3);
        assert_eq!(notes(&s), [(72, 24, 60), (24, 24, 62)]);
        assert_eq!(run(&mut s, "note.thin", json!({"every": 2, "offset": 1}))["removed"], 1);
        assert_eq!(notes(&s), [(24, 24, 62)]);
        // An offset past the group counts round it.
        assert_eq!(run(&mut s, "note.thin", json!({"every": 3, "offset": 5}))["removed"], 0);
    }

    #[test]
    fn chop_repeats_long_notes_on_the_grid_and_refuses_to_flood() {
        let mut s = session(&[(10, 60, 60), (200, 24, 62)]);
        assert_eq!(run(&mut s, "note.chop", json!({}))["indexes"], json!([2, 3]));
        assert_eq!(notes(&s), [(10, 24, 60), (200, 24, 62), (34, 24, 60), (58, 12, 60)]);
        run(&mut s, "edit.undo", json!({}));
        run(&mut s, "note.chop", json!({"grid": 30, "gate": 0.5, "indexes": [0]}));
        assert_eq!(notes(&s), [(10, 15, 60), (200, 24, 62), (40, 15, 60)]);
        // A gate of nothing still leaves notes that sound.
        run(&mut s, "note.chop", json!({"grid": 12, "gate": 0, "indexes": [1]}));
        assert_eq!(notes(&s)[1], (200, 1, 62));
        let mut s = session(&[(0, u32::MAX / 2, 60)]);
        assert!(matches!(s.execute("note.chop", &json!({"grid": 1})), Err(Error::BadParam(_))));
        assert_eq!(notes(&s).len(), 1);
    }

    #[test]
    fn limit_is_scale_snapping_by_the_generators_names() {
        let source = [(0, 24, 61), (0, 24, 66), (0, 24, 127)];
        let (mut a, mut b) = (session(&source), session(&source));
        assert_eq!(run(&mut a, "note.limit", json!({"key": 0, "scale": "major"}))["changed"], 2);
        run(&mut b, "note.scale", json!({"root": 0, "kind": "major"}));
        assert_eq!(a.project, b.project);
        assert_eq!((nearest_in_scale(61, 0, SCALES[0].1), nearest_in_scale(127, 1, SCALES[8].1), nearest_in_scale(0, 1, SCALES[8].1)), (60, 126, 1));
    }

    #[test]
    fn props_set_everything_at_once_or_change_it_by_an_amount() {
        let mut s = session(&[(0, 24, 60), (48, 24, 62)]);
        let all = json!({"velocity": 0.5, "pan": -0.25, "fine": 30, "cutoff": -0.5, "resonance": 0.25, "start": 12, "len": 36, "muted": true, "slide": true, "indexes": [0]});
        assert_eq!(run(&mut s, "note.props", all)["changed"], 1);
        assert_eq!(
            stored(&s)[0],
            Note { start: 12, len: 36, key: 60, vel: 0.5, pan: -0.25, fine: 30.0, cutoff: -0.5, resonance: 0.25, muted: true, slide: true }
        );
        // Relative filter changes stop at the ends of their range.
        run(&mut s, "note.props", json!({"relative": true, "cutoff": -2, "resonance": 1, "indexes": [0]}));
        assert_eq!((stored(&s)[0].cutoff, stored(&s)[0].resonance), (-1.0, 1.0));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(run(&mut s, "note.props", json!({"relative": true, "velocity": 0.75, "start": -30, "len": -100, "fine": -50}))["changed"], 2);
        assert_eq!((notes(&s), levels(&s, |n| n.fine), stored(&s)[0].vel), (vec![(0, 1, 60), (18, 1, 62)], vec![-20.0, -50.0], 1.0));
        assert!(stored(&s)[0].muted && !stored(&s)[1].muted, "what was not given stays");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(notes(&s), [(12, 36, 60), (48, 24, 62)], "one step to undo");
        assert_eq!(run(&mut s, "note.props", json!({}))["changed"], 0);
    }

    #[test]
    fn stamp_lays_down_a_chord_or_a_scale_run_as_one_step() {
        let mut s = Session::default();
        assert_eq!(run(&mut s, "note.stamp", json!({"start": 0, "key": 60, "len": 24, "kind": "dom7"}))["indexes"], json!([0, 1, 2, 3]));
        assert_eq!(notes(&s), [(0, 24, 60), (0, 24, 64), (0, 24, 67), (0, 24, 70)]);
        run(&mut s, "note.stamp", json!({"start": 96, "key": 62, "len": 12, "kind": "scale", "scale": "pentatonic-minor"}));
        assert_eq!(notes(&s)[4..], [(96, 12, 62), (108, 12, 65), (120, 12, 67), (132, 12, 69), (144, 12, 72), (156, 12, 74)]);
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(notes(&s).len(), 4);
        // At the top of the keyboard the tones that do not fit meet on the last key.
        assert_eq!(run(&mut s, "note.stamp", json!({"start": 0, "key": 126, "kind": "major"}))["indexes"], json!([4, 5]));
        assert_eq!(stamped("octave", "", &Note::default()).map(|made| made.len()), Some(2));
        assert!(stamped("scale", "major", &Note::default()).is_some_and(|run| run.len() == 8) && stamped("", "major", &Note::default()).is_none());
    }

    #[test]
    fn arpeggiate_climbs_through_the_octaves_of_its_range() {
        let mut s = session(&[(0, 96, 60), (0, 96, 64)]);
        run(&mut s, "note.arpeggiate", json!({"range": 2}));
        assert_eq!(notes(&s), [(0, 24, 60), (24, 24, 64), (48, 24, 72), (72, 24, 76)]);
        // Octaves that would leave the keyboard are left out.
        let mut s = session(&[(0, 48, 110), (0, 48, 120)]);
        run(&mut s, "note.arpeggiate", json!({"range": 4, "grid": 12}));
        assert_eq!(notes(&s).iter().map(|n| n.2).collect::<Vec<_>>(), [110, 120, 122, 110]);
    }

    #[test]
    fn closing_all_windows_closes_the_tool_dialog_and_keeps_the_switches() {
        let mut s = Session::default();
        s.view.piano = State { stamp: "major".into(), key_height: 20.0, dialog: Some(Dialog::default()), ..State::default() };
        run(&mut s, "view.closeAll", json!({}));
        assert_eq!(s.view.piano, State { stamp: "major".into(), key_height: 20.0, ..State::default() });
        assert_eq!(s.inspect()["view"]["piano"]["stamp"], "major", "inspect shows them");
    }

    #[test]
    fn arpeggiate_refuses_to_flood_the_pattern() {
        let mut s = session(&[(0, u32::MAX / 2, 60), (0, 24, 64)]);
        assert!(matches!(s.execute("note.arpeggiate", &json!({"grid": 1})), Err(Error::BadParam(_))));
        assert_eq!(notes(&s).len(), 2);
    }
}
