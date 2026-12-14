//! The Convolution Reverb's impulse responses. A reverb plays the audio file it was given, or one
//! synthesised from the effect's parameters, the same every time. A room, a hall and a plate are noise under a decay
//! envelope (the diffuse tail, after Moorer, "About this reverberation business", CMJ 3, 1979)
//! with a handful of early reflections ahead of it; a spring is a pulse going round a loop of
//! all-pass filters, which smear it a little more on every trip. A low-pass that closes as the
//! tail goes on stands for the air and the walls taking the highs first.
//!
//! Making a response ready takes a transform per 512 taps, so the renderer never does it: whoever
//! owns the renderer has them made ([`Impulses::build`]; the session on its worker, an offline
//! render before its first block) and hands them over, and until they arrive a reverb plays the
//! nearest response there is, or nothing but the dry signal.
//!
//! A reverb goes over to a new response in a short fade, and lets go of the old one as it ends:
//! the last few responses replaced are kept here for that long, so that the audio thread is not
//! the one to free them.
//!
//! A file is decoded into the sample bank like a sampler's, and its response is made from that:
//! resampled to the output rate, cut at the decay with a short fade, and of unit energy like the
//! others, so the pre-delay, the cuts and the mix work on it as on a synthesised one. A file that
//! is not in the bank (missing, unreadable), holds only silence or claims a sample rate outside
//! [`IMPULSE_RATES`] leaves the synthesised space, on both sides.
//!
//! The responses follow what the project stores. An automation clip on the space, size or decay
//! cannot have them remade block by block: while one plays, the stored values are heard.

use std::f32::consts::TAU;
use std::sync::Arc;

use loopcraft_dsp::{AudioBuffer, Impulse, Noise, resample};
use loopcraft_project::{Plugin, PluginKind, Project, convolution as cv};

use crate::SampleBank;

/// What sets one space apart from another.
struct Space {
    /// The early reflections: how many, and when the last one arrives at full size, in seconds.
    early: usize,
    spread: f32,
    /// How long the tail takes to build up at full size, in seconds.
    build: f32,
    /// The low-pass on the response: where it starts and where it has closed to by the end, in Hz.
    bright: f32,
    dark: f32,
    /// The high-pass on the response, in Hz.
    low: f32,
    /// For a spring, the seconds a pulse takes round it at full size; 0 for a space of air.
    spring: f32,
}

/// Room, hall, plate, spring.
const SPACES: [Space; 4] = [
    Space { early: 12, spread: 0.04, build: 0.004, bright: 12000.0, dark: 3000.0, low: 120.0, spring: 0.0 },
    Space { early: 8, spread: 0.11, build: 0.05, bright: 9000.0, dark: 1500.0, low: 80.0, spring: 0.0 },
    Space { early: 0, spread: 0.0, build: 0.002, bright: 16000.0, dark: 5000.0, low: 200.0, spring: 0.0 },
    Space { early: 0, spread: 0.0, build: 0.0, bright: 5500.0, dark: 3000.0, low: 150.0, spring: 0.06 },
];

/// The level of the first early reflection over that of a sample of the tail.
const EARLY: f32 = 5.0;
/// The all-passes in a spring's loop at 44.1 kHz, and their coefficient.
const SPRING_STAGES: f32 = 120.0;
const SPRING_COEF: f32 = 0.6;

/// What a synthesised response is made from: the space, its size (0..1) and its decay in seconds.
pub(crate) type Key = (usize, f32, f32);

/// What a reverb asks for: the synthesised response, and the file it plays instead (empty for none).
fn key(p: &Plugin) -> Option<(Key, &str)> {
    (p.kind == PluginKind::Convolution).then(|| ((p.get(cv::IMPULSE) as usize, p.get(cv::SIZE), p.get(cv::DECAY)), p.sample.as_str()))
}

/// The responses `project` plays.
fn wanted(project: &Project) -> impl Iterator<Item = (Key, &str)> {
    project.mixer.iter().flat_map(|insert| &insert.effects).filter_map(|slot| key(&slot.plugin))
}

/// A file's decoded audio, as the bank holds it: told from another by where it lives, not by
/// what it holds, which would take as long to compare as it is long.
#[derive(Clone)]
struct Recording(Arc<AudioBuffer>);

impl PartialEq for Recording {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The decoded audio of `file` in `bank`, if it has been loaded.
fn recording(bank: &SampleBank, file: &str) -> Option<Recording> {
    bank.get(file).filter(|_| !file.is_empty()).map(|audio| Recording(audio.clone()))
}

/// `out` at unit energy: noise comes out of the reverb as loud as it went in. `None` when silent.
fn unit(mut out: Vec<f32>) -> Option<Vec<f32>> {
    let energy = out.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>().sqrt() as f32;
    if !(energy.is_finite() && energy > 0.0) {
        return None;
    }
    let gain = 1.0 / energy;
    for s in &mut out {
        *s *= gain;
    }
    Some(out)
}

/// The sample rates a response is read from a file at, and made for, in Hz. The resampler's work
/// grows with how far apart two rates are, so a file that claims a rate outside these is not
/// played, and no file response is made for an output outside them.
pub const IMPULSE_RATES: std::ops::RangeInclusive<u32> = 4_000..=384_000;

/// Why the decoded `audio` cannot be played as an impulse response, if it cannot: the reverb then
/// plays its synthesised space.
pub fn unplayable_impulse(audio: &AudioBuffer) -> Option<String> {
    if !IMPULSE_RATES.contains(&audio.sample_rate) {
        Some(format!(
            "a sample rate of {} Hz is not one an impulse response is read at ({} to {} Hz); the synthesised space plays",
            audio.sample_rate,
            IMPULSE_RATES.start(),
            IMPULSE_RATES.end()
        ))
    } else if audio.channels.iter().flatten().all(|s| !s.is_finite() || *s == 0.0) {
        Some("it holds only silence; the synthesised space plays".into())
    } else {
        None
    }
}

/// The most filter coefficients the resampler may table to take a response from one rate to
/// another: 8 MiB of them. (Its taps run to the end of what is heard, which the decay bounds.)
const MAX_TABLE: u64 = 1 << 21;

/// The coefficients the resampler (`loopcraft_dsp::resample`) tables to go `from` one rate `to`
/// another: a row of taps per phase, when there are no more than its 4096 phases, and none when
/// it works each frame's taps out as it goes. Its own sums, mirrored here: 16 zero crossings a
/// side, stretched by the ratio going down.
fn table_size(from: u32, to: u32) -> u64 {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    if from == 0 || to == 0 || from == to {
        return 0;
    }
    let shared = gcd(from, to).max(1);
    let (up, down) = (u64::from(to / shared), u64::from(from / shared));
    let cut = (up as f64 / down as f64).min(1.0);
    let taps = 2 * (16.0 / cut).ceil() as u64;
    if up <= 4096 { up * taps } else { 0 }
}

/// Why a response cannot be taken `from` a file's rate `to` an output's, if it cannot: either is
/// outside [`IMPULSE_RATES`], or the two are so far apart, in so awkward a ratio, that the
/// resampler's filter would take more memory than a response is worth.
pub fn impulse_rate_problem(from: u32, to: u32) -> Option<String> {
    if !IMPULSE_RATES.contains(&from) || !IMPULSE_RATES.contains(&to) {
        Some(format!("an impulse response is played from and at {} to {} Hz, not {from} Hz to {to} Hz", IMPULSE_RATES.start(), IMPULSE_RATES.end()))
    } else if table_size(from, to) > MAX_TABLE {
        Some(format!("an impulse response at {from} Hz cannot be resampled to {to} Hz"))
    } else {
        None
    }
}

/// The response, left and right, from the file `audio` (a mono file's one channel on both sides)
/// at `rate`: cut at `decay` seconds, fading out over the last tenth before that. The two sides
/// share one gain, which brings the louder to unit energy, so the file's stereo image is kept and
/// a silent side stays silent. A decay that ends before anything in the file is heard leaves a
/// silent response: the file is still the one that plays. `None` when the file cannot be played
/// ([`unplayable_impulse`]) or not at `rate` ([`impulse_rate_problem`]).
pub(crate) fn recorded(audio: &AudioBuffer, decay: f32, rate: f32) -> Option<[Vec<f32>; 2]> {
    // Both rates and the resampler's filter are bounded, so the work stays small whoever asks.
    if !rate.is_finite() || unplayable_impulse(audio).is_some() || impulse_rate_problem(audio.sample_rate, rate as u32).is_some() {
        return None;
    }
    let first = audio.channels.first()?;
    let decay = if decay.is_finite() { decay.clamp(0.05, cv::MAX_DECAY) } else { cv::MAX_DECAY };
    // Only what is heard is resampled: a long file costs no more than the longest response.
    let heard = (decay * audio.sample_rate as f32).ceil() as usize + 1;
    let clean = |c: &Vec<f32>| c.iter().take(heard).map(|s| if s.is_finite() { *s } else { 0.0 }).collect::<Vec<f32>>();
    let cut = AudioBuffer { sample_rate: audio.sample_rate, channels: vec![clean(first), clean(audio.channels.get(1).unwrap_or(first))] };
    let end = ((decay * rate) as usize).max(1);
    let fade = end as f32 * 0.1;
    let mut sides = resample(&cut, rate as u32).channels.into_iter().map(|mut out| {
        out.truncate(end);
        for (i, s) in out.iter_mut().enumerate() {
            *s *= ((end - i) as f32 / fade).min(1.0);
        }
        out
    });
    let (mut left, mut right) = (sides.next()?, sides.next()?);
    let energy = |x: &[f32]| x.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>().sqrt() as f32;
    let louder = energy(&left).max(energy(&right));
    if !louder.is_finite() {
        return None;
    }
    if louder <= 0.0 {
        return Some([vec![0.0; left.len().max(1)], vec![0.0; right.len().max(1)]]);
    }
    for s in left.iter_mut().chain(right.iter_mut()) {
        *s /= louder;
    }
    Some([left, right])
}

/// A pulse going round a loop of `period` samples: every trip takes `gain` off its level and puts
/// it through the all-passes once more, which hold the high frequencies back longer.
fn spring(out: &mut [f32], period: f32, gain: f32, stages: usize) {
    let mut line = vec![0.0f32; (period as usize).max(2)];
    let mut stages = vec![0.0f32; stages];
    let mut at = 0;
    for (i, s) in out.iter_mut().enumerate() {
        let mut x = line.get(at).copied().unwrap_or(0.0) + if i == 0 { 1.0 } else { 0.0 };
        for z in &mut stages {
            let y = SPRING_COEF * x + *z;
            *z = x - SPRING_COEF * y;
            x = y;
        }
        *s = x;
        if let Some(kept) = line.get_mut(at) {
            *kept = x * gain;
        }
        at = (at + 1) % line.len();
    }
}

/// One side's response at `rate`, `decay` seconds long and of unit energy: noise comes out of
/// the reverb as loud as it went in, whatever the space.
pub(crate) fn taps((space, size, decay): Key, rate: f32, side: usize) -> Vec<f32> {
    let Some(shape) = SPACES.get(space) else { return Vec::new() };
    // The parameters arrive clamped; a response is not left to rely on it.
    let within = |x: f32, lo: f32, hi: f32| if x.is_finite() { x.clamp(lo, hi) } else { lo };
    let frames = within(decay, 0.05, cv::MAX_DECAY) * rate;
    let scale = 0.4 + 1.6 * within(size, 0.0, 1.0);
    // Each side has its own noise, which is what makes the reverb wide.
    let mut noise = Noise(0x5EED + (space * 2 + side) as u32 * 7919);
    let mut out = vec![0.0f32; (frames as usize).max(1)];
    if shape.spring > 0.0 {
        // The sides are two springs of slightly different length.
        let period = shape.spring * scale * (1.0 + 0.07 * side as f32) * rate;
        spring(&mut out, period, 10f32.powf(-3.0 * period / frames), ((SPRING_STAGES * rate / 44100.0) as usize).clamp(1, 1000));
    } else {
        // The tail builds up, then falls by 60 dB over its length.
        let (fall, rise) = ((-6.908 / frames).exp(), (-1.0 / (shape.build * scale * rate)).exp());
        let (mut level, mut gap) = (1.0, 1.0);
        for s in &mut out {
            *s = noise.next() * level * (1.0 - gap);
            level *= fall;
            gap *= rise;
        }
        // The early reflections come closer together at first, each weaker than the one before.
        for n in 0..shape.early {
            let at = shape.spread * scale * ((n as f32 + 1.0 + 0.4 * noise.next()) / shape.early as f32).powf(1.3);
            let gain = EARLY * 0.85f32.powi(n as i32) * if noise.next() < 0.0 { -1.0 } else { 1.0 };
            if let Some(s) = out.get_mut((at * rate) as usize) {
                *s += gain;
            }
        }
    }
    let (mut hz, closing) = (shape.bright, (shape.dark / shape.bright).powf(1.0 / frames.max(1.0)));
    let rumble = 1.0 - (-TAU * shape.low / rate).exp();
    let (mut smooth, mut below) = (0.0f32, 0.0f32);
    for s in &mut out {
        smooth += (*s - smooth) * (1.0 - (-TAU * hz / rate).exp());
        below += (smooth - below) * rumble;
        *s = smooth - below;
        hz *= closing;
    }
    let frames = out.len();
    unit(out).unwrap_or_else(|| vec![0.0; frames])
}

#[derive(Clone)]
struct Entry {
    key: Key,
    /// The file asked for, and the audio of it the response was made from: `None` when it was
    /// not loaded, and the synthesised space was made instead.
    file: String,
    recording: Option<Recording>,
    /// Left and right.
    sides: Arc<[Impulse; 2]>,
}

/// How many replaced responses are kept: more than are made while one fade lasts.
const KEPT: usize = 8;

/// The impulse responses of a project's convolution reverbs, made for one sample rate.
#[derive(Default)]
pub struct Impulses {
    rate: f32,
    made: Vec<Entry>,
    /// The responses last replaced, newest first: a reverb may still be fading out of one.
    replaced: Vec<Entry>,
}

impl Entry {
    fn is(&self, key: Key, file: &str) -> bool {
        self.key == key && self.file == file
    }
}

impl Impulses {
    /// The sample rate these were made for.
    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// Whether these are exactly the responses `project` plays with the files in `bank`: nothing
    /// to make and nothing to drop.
    pub fn fits(&self, project: &Project, bank: &SampleBank) -> bool {
        wanted(project).all(|(key, file)| self.made.iter().any(|e| e.is(key, file) && e.recording == recording(bank, file)))
            && self.made.iter().all(|e| wanted(project).any(|(key, file)| e.is(key, file)))
    }

    /// The responses `project` plays at `rate` with the files in `bank`: those of `old` that
    /// still serve, the others made here. This is the slow part, so never call it holding the
    /// renderer lock.
    pub fn build(project: &Project, bank: &SampleBank, rate: f32, old: &Impulses) -> Impulses {
        let mut made: Vec<Entry> = Vec::new();
        for (key, file) in wanted(project) {
            if made.iter().any(|e| e.is(key, file)) {
                continue;
            }
            let recording = recording(bank, file);
            let kept = old.made.iter().find(|e| old.rate == rate && e.is(key, file) && e.recording == recording).cloned();
            made.push(kept.unwrap_or_else(|| {
                // A file that cannot be played leaves the whole response synthesised, both sides.
                let sides = recording.as_ref().and_then(|r| recorded(&r.0, key.2, rate)).unwrap_or_else(|| [0, 1].map(|side| taps(key, rate, side)));
                Entry { key, file: file.to_string(), sides: Arc::new(sides.map(|side| Impulse::new(&side))), recording }
            }));
        }
        let gone = old.made.iter().chain(&old.replaced).filter(|e| old.rate == rate && !made.iter().any(|kept| Arc::ptr_eq(&kept.sides, &e.sides)));
        let replaced = gone.take(KEPT).cloned().collect();
        Impulses { rate, made, replaced }
    }

    /// The response `plugin` plays: while that one is still being made, the nearest there is of
    /// its own file, or else of a synthesised space, its own if any. Another effect's recording
    /// is never borrowed: with nothing near, the dry signal plays.
    pub(crate) fn get(&self, plugin: &Plugin) -> Option<&Arc<[Impulse; 2]>> {
        let ((space, size, decay), file) = key(plugin)?;
        let off = |e: &Entry| {
            (e.key.1 - size).abs() + (e.key.2 - decay).abs() + if e.key.0 == space { 0.0 } else { 100.0 } + if e.file == file { 0.0 } else { 1000.0 }
        };
        self.made.iter().filter(|e| e.file == file || e.recording.is_none()).min_by(|a, b| off(a).total_cmp(&off(b))).map(|e| &e.sides)
    }
}
