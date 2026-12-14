//! Export: rendering the project to audio files under one set of [`RenderOptions`], and
//! self-contained project packages. A package is a `.zip` holding `project.loopproj` plus every
//! sampler sample under `samples/`, with the sample paths in the packaged project pointing at
//! those entries, so it opens on a machine that has none of the original files.

use std::path::Path;

use loopcraft_audio::{PlayMode, song_secs, ticks_to_secs};
use loopcraft_audiofile::{MP3_BITRATES, MP3_RATES, OGG_BITRATES, WavFormat, dither, encode_flac, encode_mp3, encode_ogg, encode_wav, mark_wav, zip};
use loopcraft_dsp::{AudioBuffer, db_to_gain};
use loopcraft_project::{Plugin, Project};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{Command, cmd, flag, no_history, num, path_of};
use crate::jobs::{self, Part, RenderJob, Source};
use crate::{Error, Result, Session};

/// The parameters of every export command: `path` and the fields of [`RenderOptions`].
pub(crate) const EXPORT_PARAMS: &str = "path (a folder when split), format? (wav|flac|mp3|ogg|midi), mode? (song|pattern|loop), sample_rate? (MP3 32000|44100|48000), \
     bits? (16|24|32; FLAC 16|24), bitrate? (MP3 kbit/s: 128|160|192|256|320 and the format's others; Ogg Vorbis 64–500, about), dither? (at 16 bits), tail_mode? (cut|leave|wrap), tail? (seconds), normalize? (peak in dBFS, -60–0), split? (single|tracks|channels), \
     master_fx? (false bypasses the master effects), background? (true answers at once with {job}: see job.list)";

pub const COMMANDS: &[Command] = &[
    cmd("file.exportFlac", "FLAC file…", "File/Export/FLAC file…", "", EXPORT_PARAMS, |s, p| export(s, p, Format::Flac, Split::Single)),
    cmd("file.exportMp3", "MP3 file…", "File/Export/MP3 file…", "", EXPORT_PARAMS, |s, p| export(s, p, Format::Mp3, Split::Single)),
    cmd("file.exportOgg", "OGG file…", "File/Export/OGG file…", "", EXPORT_PARAMS, |s, p| export(s, p, Format::Ogg, Split::Single)),
    cmd("file.exportZip", "Zipped loop package…", "File/Export/Zipped loop package…", "", "path", export_zip),
    no_history(cmd("file.openZip", "Open zipped loop package…", "File/Open zipped loop package…", "", "path", open_zip)),
];

/// The project inside a package (`project.` + [`crate::PROJECT_EXTENSION`]).
const PROJECT_ENTRY: &str = "project.loopproj";
/// Where a package keeps its samples. Only entries below it are ever unpacked.
const SAMPLES: &str = "samples/";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Wav,
    Flac,
    /// Lossy, at [`RenderOptions::bitrate`]: `bits` and `dither` do not apply.
    Mp3,
    /// Ogg Vorbis: lossy, at about [`RenderOptions::bitrate`]; `bits` and `dither` do not apply.
    Ogg,
    /// The notes rather than the sound: of the options only `mode` applies.
    Midi,
}

/// What of the project is exported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Range {
    /// The song when there is an arrangement, else the selected pattern.
    #[default]
    Auto,
    Song,
    /// The selected pattern.
    Pattern,
    /// The loop region of the song ([`Session::loop_range`]).
    Loop,
}

/// What becomes of the sound that outlasts the range (reverb and delay tails, releases).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tail {
    /// The file ends where the range does.
    Cut,
    /// The file runs on until silence, for at most [`RenderOptions::tail`] seconds.
    #[default]
    Leave,
    /// The remainder is mixed into the start, so the file loops seamlessly.
    Wrap,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Split {
    #[default]
    Single,
    /// One file per mixer insert: the channels routed to it, through its effects and on to the master.
    Tracks,
    /// One file per channel.
    Channels,
}

/// How an export renders. One struct for every export command, the export dialog and the CLI; as
/// JSON its fields are the commands' parameters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderOptions {
    pub format: Format,
    pub mode: Range,
    pub sample_rate: u32,
    /// Bits per sample: 16, 24 or (WAV only) 32-bit float.
    pub bits: u8,
    /// Kilobits per second of an MP3 file, one of [`MP3_BITRATES`]; other formats ignore it.
    pub bitrate: u32,
    /// Triangular dither when writing 16 bits.
    pub dither: bool,
    pub tail_mode: Tail,
    /// The longest tail, in seconds.
    pub tail: f32,
    /// Peak level each file is brought to, in dBFS; `None` leaves the level as mixed.
    pub normalize: Option<f32>,
    pub split: Split,
    /// Off renders without the master insert's effects.
    pub master_fx: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions {
            format: Format::Wav,
            mode: Range::Auto,
            sample_rate: 44100,
            bits: 24,
            bitrate: 192,
            dither: false,
            tail_mode: Tail::Leave,
            tail: 4.0,
            normalize: None,
            split: Split::Single,
            master_fx: true,
        }
    }
}

/// A parameter that names one of an enum's variants; `default` when it is left out.
pub(crate) fn choice<T: serde::de::DeserializeOwned>(p: &Value, key: &str, default: T) -> Result<T> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(default),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| Error::BadParam(format!("'{key}': {e}"))),
    }
}

impl RenderOptions {
    /// These options with the ones in a command's parameters laid over them. Rates and tails are
    /// brought into range; anything else that is off is refused.
    fn with(mut self, p: &Value) -> Result<Self> {
        self.format = choice(p, "format", self.format)?;
        self.mode = choice(p, "mode", self.mode)?;
        self.tail_mode = choice(p, "tail_mode", self.tail_mode)?;
        self.split = choice(p, "split", self.split)?;
        self.sample_rate = num(p, "sample_rate").map_or(self.sample_rate, |r| r.clamp(8000.0, 384_000.0) as u32);
        self.tail = num(p, "tail").map_or(self.tail, |t| t.clamp(0.0, 60.0) as f32);
        self.bits = num(p, "bits").map_or(self.bits, |b| b as u8);
        self.bitrate = num(p, "bitrate").map_or(self.bitrate, |b| b as u32);
        self.dither = flag(p, "dither").unwrap_or(self.dither);
        self.master_fx = flag(p, "master_fx").unwrap_or(self.master_fx);
        if let Some(v) = p.get("normalize").filter(|v| !v.is_null()) {
            let peak = v.as_f64().filter(|db| (-60.0..=0.0).contains(db));
            self.normalize = Some(peak.ok_or_else(|| Error::BadParam(format!("'normalize' must be -60 to 0 dBFS, not {v}")))? as f32);
        }
        match (self.format, self.bits) {
            (Format::Midi, _) if self.mode == Range::Loop => Err(Error::BadParam("a MIDI file holds the whole song or one pattern".into())),
            (Format::Mp3, _) if !MP3_BITRATES.contains(&self.bitrate) => Err(Error::BadParam(format!("'bitrate' must be one of {MP3_BITRATES:?} kbit/s"))),
            (Format::Mp3, _) if !MP3_RATES.contains(&self.sample_rate) => {
                Err(Error::BadParam("an MP3 file holds 32000, 44100 or 48000 Hz: set 'sample_rate' to one of them".into()))
            }
            (Format::Ogg, _) if !(OGG_BITRATES.0..=OGG_BITRATES.1).contains(&self.bitrate) => {
                Err(Error::BadParam(format!("'bitrate' must be {} to {} kbit/s", OGG_BITRATES.0, OGG_BITRATES.1)))
            }
            (Format::Ogg, _) if cfg!(target_arch = "wasm32") => Err(Error::BadParam("Ogg Vorbis files are exported by the desktop app".into())),
            (Format::Midi | Format::Mp3 | Format::Ogg, _) | (_, 16 | 24) | (Format::Wav, 32) => Ok(self),
            (Format::Flac, _) => Err(Error::BadParam("'bits' must be 16 or 24".into())),
            (Format::Wav, _) => Err(Error::BadParam("'bits' must be 16, 24 or 32".into())),
        }
    }

    /// What plays and, for the loop region, from which tick to which.
    fn span(&self, s: &Session) -> Result<(PlayMode, Option<(u32, u32)>)> {
        match self.mode {
            Range::Song => Ok((PlayMode::Song, None)),
            Range::Auto if !s.project.clips.is_empty() => Ok((PlayMode::Song, None)),
            Range::Auto | Range::Pattern => Ok((PlayMode::Pattern(s.pattern), None)),
            Range::Loop => match s.loop_range.filter(|(start, end)| end > start) {
                Some(region) => Ok((PlayMode::Song, Some(region))),
                None => Err(Error::BadParam("there is no loop region to export: set one first (transport.loop)".into())),
            },
        }
    }

    /// How long the exported range is, in seconds, before any tail; an error when there is no
    /// such range.
    pub fn seconds(&self, s: &Session) -> Result<f64> {
        let song = |tick: u32| song_secs(&s.project, f64::from(tick));
        Ok(match self.span(s)? {
            (_, Some((start, end))) => song(end) - song(start),
            (PlayMode::Song, None) => song(s.project.song_len()),
            (PlayMode::Pattern(i), None) => ticks_to_secs(&s.project, s.project.pattern_len(i)),
        })
    }

    /// The longest tail a render under these options has, in seconds.
    fn tail_secs(&self) -> f32 {
        if self.tail_mode == Tail::Cut { 0.0 } else { self.tail }
    }

    /// A rendered range, of which `body` frames are the range itself, with the tail and level
    /// these options ask for.
    pub(crate) fn shape(&self, mut audio: AudioBuffer, body: usize) -> AudioBuffer {
        if self.tail_mode == Tail::Wrap && body > 0 {
            for channel in &mut audio.channels {
                let rest = channel.split_off(body.min(channel.len()));
                // A tail longer than the range laps it.
                for (i, sample) in rest.into_iter().enumerate() {
                    if let Some(first) = channel.get_mut(i % body) {
                        *first += sample;
                    }
                }
            }
        }
        let peak = audio.peak();
        if let Some(target) = self.normalize.filter(|_| peak > 1e-9) {
            let gain = db_to_gain(target) / peak;
            audio.channels.iter_mut().flatten().for_each(|sample| *sample *= gain);
        }
        audio
    }

    /// `audio` as a file in the format and depth of these options.
    pub(crate) fn encode(&self, mut audio: AudioBuffer) -> Result<Vec<u8>> {
        if self.dither && self.bits == 16 && !matches!(self.format, Format::Mp3 | Format::Ogg) {
            dither(&mut audio, 16);
        }
        Ok(match self.format {
            Format::Flac => encode_flac(&audio, u64::from(self.bits)),
            Format::Mp3 => encode_mp3(&audio, self.bitrate).map_err(Error::Io)?,
            Format::Ogg => encode_ogg(&audio, self.bitrate).map_err(Error::Io)?,
            _ => encode_wav(&audio, WavFormat::from_bits(u64::from(self.bits)).unwrap_or_default()),
        })
    }
}

/// Refuses a render of `secs` at `rate` that is longer than the session lets one be
/// ([`Session::render_limit`]): it would take hours and more memory than there may be.
pub(crate) fn check_length(s: &Session, secs: f64, rate: u32) -> Result<()> {
    let limit = s.render_limit as f64 / f64::from(rate.max(1));
    // (A length that is no number is refused too.)
    if secs <= limit {
        return Ok(());
    }
    Err(Error::BadParam(format!(
        "{:.0} minutes at {rate} Hz is more than is rendered at once ({:.0} minutes): render a shorter range or at a lower sample rate",
        secs / 60.0,
        limit / 60.0
    )))
}

/// Every export of sound or notes; `format` and `split` are what the command exports when its
/// parameters do not say. Split, `path` is a folder that gets one file per mixer insert or channel
/// that sounds: the whole mix with the others silent, so effects and levels are as heard.
pub(crate) fn export(s: &mut Session, p: &Value, format: Format, split: Split) -> Result<Value> {
    let path = path_of(p)?;
    let o = RenderOptions { format, split, ..RenderOptions::default() }.with(p)?;
    if o.format == Format::Midi {
        let mode = if o.mode == Range::Auto { Value::Null } else { json!(o.mode) };
        // (A file's `split` is of mixer tracks and channels; a MIDI file's own is `file.exportMidi`'s.)
        return crate::midiio::export_midi(s, &json!({"path": path, "mode": mode, "expand": p.get("expand")}));
    }
    let (mode, span) = o.span(s)?;
    let seconds = o.seconds(s)?;
    check_length(s, seconds, o.sample_rate)?;
    let label = format!("Export {}", Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path));
    let made = jobs::run(s, p, label, None, |s| {
        let mut project = (*s.project).clone();
        if !o.master_fx
            && let Some(master) = project.mixer.first_mut()
        {
            master.effects.clear();
        }
        let (parts, folder) = if o.split == Split::Single {
            (vec![Part { file: path.to_string(), solo: None }], None)
        } else {
            (stems(&project, &o, path), Some(path.to_string()))
        };
        let source = Source { project, bank: s.bank(), sample_rate: o.sample_rate, mode, span: Some(span), tail: o.tail_secs(), seconds };
        Ok(RenderJob::export(source, o, parts, folder))
    })?;
    Ok(made.value)
}

/// The files of a split export: one per channel, or per mixer insert, that sounds.
fn stems(project: &Project, o: &RenderOptions, path: &str) -> Vec<Part> {
    // (number in the file name, name, the channels it holds)
    let parts: Vec<(usize, String, Vec<usize>)> = if o.split == Split::Channels {
        project.channels.iter().enumerate().map(|(i, c)| (i + 1, c.name.clone(), vec![i])).collect()
    } else {
        let routed = |insert: usize| project.channels.iter().enumerate().filter(|(_, c)| c.insert == insert).map(|(i, _)| i).collect();
        let name = |i: usize, insert: &loopcraft_project::Insert| match (insert.name.is_empty(), i) {
            (false, _) => insert.name.clone(),
            (true, 0) => "Master".into(),
            (true, _) => format!("Insert {i}"),
        };
        project.mixer.iter().enumerate().map(|(i, insert)| (i, name(i, insert), routed(i))).collect()
    };
    let extension = match o.format {
        Format::Flac => "flac",
        Format::Mp3 => "mp3",
        Format::Ogg => "ogg",
        _ => "wav",
    };
    let part = |(number, name, channels): (usize, String, Vec<usize>)| {
        // Mute and solo as set: what is silent in the mix gets no file.
        let sounding: Vec<usize> = channels.into_iter().filter(|i| project.channel_audible(*i)).collect();
        // File names come from channel and insert names: keep only what every file system accepts.
        let name: String = name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' }).collect();
        (!sounding.is_empty()).then(|| Part { file: format!("{path}/{number:02} {}.{extension}", name.trim()), solo: Some(sounding) })
    };
    parts.into_iter().filter_map(part).collect()
}

/// The path of every file a plugin plays: a sampler's sample, a SoundFont, each pad of a kit, a
/// convolution reverb's impulse response.
fn samplers(project: &mut Project) -> impl Iterator<Item = &mut String> {
    project.plugins_mut().flat_map(Plugin::files_mut)
}

fn export_zip(s: &mut Session, p: &Value) -> Result<Value> {
    let mut path = path_of(p)?.to_string();
    if Path::new(&path).extension().is_none() {
        path += ".zip";
    }
    let mut project = (*s.project).clone();
    let mut entries: Vec<(String, Vec<u8>)> = vec![(PROJECT_ENTRY.to_string(), Vec::new())];
    // original path → packaged name: a sample several channels share is packed once.
    let mut packed = std::collections::HashMap::<String, String>::new();
    let mut warnings = Vec::new();
    for sample in samplers(&mut project) {
        if let Some(name) = packed.get(sample.as_str()) {
            sample.clone_from(name);
            continue;
        }
        // File names come from the user's disk: keep only what every file system and unzipper accepts.
        let mut file: String = Path::new(sample.as_str())
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("sample")
            .chars()
            .map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { '_' })
            .collect();
        // The file as it is on disk. A sample that only lives in memory (the web app), or whose
        // file has gone since it was loaded, is written as a float WAV, which loses nothing: the
        // markers it was loaded with go into it as cue points.
        let bytes = match (crate::read_file(sample.as_str()), s.sample(sample)) {
            (Ok(bytes), _) => bytes,
            (Err(_), Some(audio)) => {
                file += ".wav";
                let markers = s.bank.markers.get(sample.as_str()).map_or(&[][..], |at| &at[..]);
                match mark_wav(encode_wav(audio, WavFormat::Float32), markers) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        warnings.push(format!("{sample}: {e} (left out of the package)"));
                        continue;
                    }
                }
            }
            (Err(e), None) => {
                warnings.push(format!("{sample}: {e} (left out of the package)"));
                continue;
            }
        };
        let mut name = format!("{SAMPLES}{file}");
        let mut copy = 1;
        while entries.iter().any(|(used, _)| *used == name) {
            copy += 1;
            name = format!("{SAMPLES}{copy}_{file}");
        }
        entries.push((name.clone(), bytes));
        packed.insert(std::mem::replace(sample, name.clone()), name);
    }
    if let Some((_, json)) = entries.first_mut() {
        *json = serde_json::to_vec_pretty(&project).map_err(|e| Error::Io(e.to_string()))?;
    }
    let bytes = zip::write(&entries).map_err(|e| Error::Io(format!("{path}: {e}")))?;
    // Atomic: a failed export never truncates an existing package.
    craft_atomic::atomic_write(std::path::Path::new(&path), &bytes).map_err(|e| Error::Io(format!("{path}: {e}")))?;
    Ok(json!({"path": path, "samples": entries.len() - 1, "bytes": bytes.len(), "warnings": warnings}))
}

fn open_zip(s: &mut Session, p: &Value) -> Result<Value> {
    let path = path_of(p)?;
    let io = |e: &dyn std::fmt::Display| Error::Io(format!("{path}: {e}"));
    let bytes = crate::read_file(path).map_err(|e| io(&e))?;
    // The reader rejects archives with entry names that are not plain relative paths.
    let entries = zip::read(&bytes).map_err(|e| io(&e))?;
    let json = entries
        .iter()
        .find(|(name, _)| name == PROJECT_ENTRY)
        .ok_or_else(|| io(&format_args!("not a LoopCraft package (no {PROJECT_ENTRY} inside)")))?
        .1
        .clone();
    let mut project: Project = serde_json::from_slice(&json).map_err(|e| io(&format_args!("the packaged project is damaged: {e}")))?;
    let stem = Path::new(path).file_stem().and_then(|n| n.to_str()).unwrap_or("package");
    let folder = Path::new(path).with_file_name(format!("{stem}_unpacked"));
    let mut unpacked = 0;
    for (name, data) in entries.iter().filter(|(name, _)| name.starts_with(SAMPLES)) {
        // Nothing but samples the project uses is written, and only below `folder`.
        let target = folder.join(name);
        let mut users = samplers(&mut project).filter(|sample| *sample == name).peekable();
        if users.peek().is_none() {
            continue;
        }
        target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&target, data))
            .map_err(|e| io(&format_args!("cannot unpack {name}: {e}")))?;
        users.for_each(|sample| *sample = target.to_string_lossy().into_owned());
        unpacked += 1;
    }
    // Save asks for a place: the package itself is not a project file to overwrite.
    let warnings = s.replace_project(project, None);
    Ok(json!({"folder": folder.to_string_lossy(), "samples": unpacked, "warnings": warnings}))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use loopcraft_audio::render_span;
    use loopcraft_project::{Plugin, PluginKind};

    use super::*;
    use loopcraft_project::Channel;

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("loopcraft-package-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tone(hz: f32) -> AudioBuffer {
        AudioBuffer { sample_rate: 22050, channels: vec![(0..4000).map(|i| (i as f32 * hz * std::f32::consts::TAU / 22050.0).sin() * 0.5).collect()] }
    }

    fn sampler(s: &mut Session, sample: &str, step: u32) {
        let added = run(s, "channel.add", json!({"kind": "sampler", "sample": sample}));
        assert_eq!(added["warnings"], json!([]));
        run(s, "channel.step", json!({"channel": added["channel"], "step": step}));
    }

    fn render(s: &Session) -> AudioBuffer {
        render_span(s.project.clone(), s.bank(), 22050, PlayMode::Pattern(0), None, 0.5).0
    }

    #[test]
    fn a_package_round_trips_the_project_and_its_samples() {
        let dir = temp("round-trip");
        // Two different files with the same name, one of them used twice, and a sample that only lives in memory.
        for (folder, hz) in [("a", 220.0), ("b", 330.0)] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
            std::fs::write(dir.join(folder).join("tone.wav"), encode_wav(&tone(hz), WavFormat::Pcm16)).unwrap();
        }
        let (a, b) = (dir.join("a").join("tone.wav"), dir.join("b").join("tone.wav"));
        let mut s = Session::default();
        s.add_sample("memory: only?", tone(440.0));
        for (sample, step) in [(a.to_str().unwrap(), 0), (b.to_str().unwrap(), 4), (a.to_str().unwrap(), 8), ("memory: only?", 12)] {
            sampler(&mut s, sample, step);
        }
        run(&mut s, "channel.step", json!({"channel": 0, "step": 2}));
        let (before, revision) = (s.project.clone(), s.revision);

        let out = run(&mut s, "file.exportZip", json!({"path": dir.join("song").to_str().unwrap()}));
        let zip_path = out["path"].as_str().unwrap();
        assert!(zip_path.ends_with("song.zip") && out["samples"] == 3 && out["warnings"] == json!([]), "{out}");
        assert!(*s.project == *before && s.revision == revision, "exporting changes nothing");
        // The package is self-describing: relative sample names inside the packaged project.
        let bytes = std::fs::read(zip_path).unwrap();
        let entries = zip::read(&bytes).unwrap();
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["project.loopproj", "samples/tone.wav", "samples/2_tone.wav", "samples/memory_ only_.wav"]);
        let packaged: Project = serde_json::from_slice(&entries[0].1).unwrap();
        let paths = |p: &Project| p.channels.iter().map(|c| c.plugin.sample.clone()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        assert_eq!(paths(&packaged), ["samples/tone.wav", "samples/2_tone.wav", "samples/tone.wav", "samples/memory_ only_.wav"]);

        // Opening works without the original files.
        std::fs::remove_dir_all(dir.join("a")).unwrap();
        std::fs::remove_dir_all(dir.join("b")).unwrap();
        let mut t = Session::default();
        let opened = run(&mut t, "file.openZip", json!({"path": zip_path}));
        assert!(opened["samples"] == 3 && opened["warnings"] == json!([]), "{opened}");
        let folder = dir.join("song_unpacked");
        assert_eq!(opened["folder"], folder.to_str().unwrap());
        assert!(t.path.is_none() && !t.dirty && !t.can_undo());
        for path in paths(&t.project) {
            assert!(Path::new(&path).starts_with(folder.join("samples")) && Path::new(&path).is_file(), "{path}");
        }
        let without_paths = |p: &Project| {
            let mut p = p.clone();
            samplers(&mut p).for_each(String::clear);
            p
        };
        assert_eq!(without_paths(&t.project), without_paths(&before));
        let (original, reopened) = (render(&s), render(&t));
        assert!(original.peak() > 0.1 && original == reopened, "the audio is identical");

        // A sample that can't be found is reported and left out; the rest still exports.
        let missing = dir.join("missing.wav");
        assert_eq!(run(&mut t, "channel.add", json!({"kind": "sampler", "sample": missing.to_str().unwrap()}))["warnings"].as_array().unwrap().len(), 1);
        let out = run(&mut t, "file.exportZip", json!({"path": dir.join("again.zip").to_str().unwrap()}));
        assert!(out["samples"] == 3 && out["warnings"].as_array().unwrap().len() == 1, "{out}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_convolution_reverb_echoes_its_impulse_response_file_which_packages_carry() {
        let dir = temp("impulse");
        // The response is one echo a tenth of a second late, at a rate of its own.
        let mut echo = vec![0.0f32; 1600];
        echo[800] = 0.5;
        let file = dir.join("echo.wav");
        std::fs::write(&file, encode_wav(&AudioBuffer { sample_rate: 8000, channels: vec![echo] }, WavFormat::Float32)).unwrap();
        let mut s = Session::default();
        let mut click = vec![0.0f32; 64];
        click[0] = 0.5;
        s.add_sample("click", AudioBuffer { sample_rate: 22050, channels: vec![click] });
        sampler(&mut s, "click", 0);
        let dry = render(&s);
        run(&mut s, "mixer.addEffect", json!({"insert": 0, "kind": "convolution"}));
        let slot = s.project.mixer[0].effects.len() - 1;
        run(&mut s, "mixer.effect", json!({"insert": 0, "slot": slot, "param": "mix", "value": 1.0}));
        let hall = render(&s);
        let loaded = run(&mut s, "mixer.effect", json!({"insert": 0, "slot": slot, "sample": file.to_str().unwrap()}));
        assert_eq!(loaded["warnings"], json!([]));
        let wet = render(&s);
        let loudest =
            |audio: &AudioBuffer| audio.channels[0].iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).map(|(i, s)| (i, s.abs())).unwrap();
        let ((click_at, click_peak), (echo_at, echo_peak)) = (loudest(&dry), loudest(&wet));
        // Fully wet: nothing but the echo, 2205 frames after the click, about as loud.
        assert!(
            echo_at.abs_diff(click_at + 2205) <= 2 && echo_peak > click_peak * 0.4 && echo_peak < click_peak * 1.2,
            "{click_at} {click_peak} {echo_at} {echo_peak}"
        );
        assert!(wet.channels[0][..click_at + 2150].iter().all(|x| x.abs() < click_peak * 0.05) && wet != hall);

        // The package holds the response and the reverb points at it.
        let out = run(&mut s, "file.exportZip", json!({"path": dir.join("song.zip").to_str().unwrap()}));
        assert!(out["samples"] == 2 && out["warnings"] == json!([]), "{out}");
        let entries = zip::read(&std::fs::read(dir.join("song.zip")).unwrap()).unwrap();
        assert!(entries.iter().any(|(name, _)| name == "samples/echo.wav"));
        let packaged: Project = serde_json::from_slice(&entries[0].1).unwrap();
        assert_eq!(packaged.mixer[0].effects[slot].plugin.sample, "samples/echo.wav");
        std::fs::remove_file(&file).unwrap();
        let mut t = Session::default();
        let opened = run(&mut t, "file.openZip", json!({"path": dir.join("song.zip").to_str().unwrap()}));
        assert!(opened["samples"] == 2 && opened["warnings"] == json!([]), "{opened}");
        assert!(Path::new(&t.project.mixer[0].effects[slot].plugin.sample).is_file() && render(&t) == wet, "the same echo, from the unpacked file");

        // A response whose file is gone opens with a warning and plays the synthesised space.
        let mut u = Session::default();
        let warnings = u.replace_project((*s.project).clone(), None);
        assert!(warnings.iter().any(|w| w.contains("echo.wav")), "{warnings:?}");
        u.add_sample("click", s.sample("click").unwrap().as_ref().clone());
        assert!(render(&u) == hall, "the synthesised hall instead");
        // Only an effect that plays a file takes one.
        run(&mut s, "mixer.addEffect", json!({"insert": 0, "kind": "reverb"}));
        let other = json!({"insert": 0, "slot": slot + 1, "sample": file.to_str().unwrap()});
        assert!(matches!(s.execute("mixer.effect", &other), Err(Error::BadParam(_))));
        assert!(matches!(s.execute("mixer.effect", &json!({"insert": 0, "slot": slot, "sample": 3})), Err(Error::BadParam(_))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_sample_whose_file_has_gone_is_packaged_with_its_markers() {
        let dir = temp("cues");
        let file = dir.join("loop.wav");
        let audio = AudioBuffer { sample_rate: 8000, channels: vec![(0..16000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect()] };
        std::fs::write(&file, mark_wav(encode_wav(&audio, WavFormat::Pcm16), &[2000, 6000]).unwrap()).unwrap();
        let mut s = Session::default();
        run(&mut s, "channel.add", json!({"kind": "slicer", "sample": file.to_str().unwrap()}));
        run(&mut s, "channel.param", json!({"param": "mode", "value": 2}));
        let cuts = s.slice_frames(&s.project.channels[s.channel].plugin);
        assert_eq!(cuts, [(0, 2000), (2000, 6000), (6000, 16000)]);
        // The file goes: the package is written from the audio held in memory, markers and all.
        std::fs::remove_file(&file).unwrap();
        let out = run(&mut s, "file.exportZip", json!({"path": dir.join("song.zip").to_str().unwrap()}));
        assert!(out["warnings"] == json!([]), "{out}");
        let mut t = Session::default();
        run(&mut t, "file.openZip", json!({"path": dir.join("song.zip").to_str().unwrap()}));
        let slicer = t.project.channels.iter().find(|c| c.plugin.kind == PluginKind::Slicer).unwrap();
        assert_eq!(t.slice_frames(&slicer.plugin), cuts);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn malformed_and_hostile_packages_are_errors_and_write_nothing() {
        let dir = temp("hostile").join("inner");
        std::fs::create_dir_all(&dir).unwrap();
        let project = |sample: &str| {
            let mut p = Project::default();
            p.add_channel(Channel { plugin: Plugin { sample: sample.to_string(), ..Plugin::new(PluginKind::Sampler) }, ..Channel::default() }).unwrap();
            serde_json::to_vec(&p).unwrap()
        };
        let package = |sample: &str| zip::write(&[(PROJECT_ENTRY, project(sample)), (sample, encode_wav(&tone(220.0), WavFormat::Pcm16))]).unwrap();
        let open = |s: &mut Session, name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            s.execute("file.openZip", &json!({"path": path.to_str().unwrap()}))
        };
        let good = package("samples/a.wav");
        let mut corrupt = good.clone();
        let at = corrupt.windows(4).position(|w| w == b"RIFF").unwrap();
        corrupt[at + 60] ^= 1;
        let absolute = dir.join("evil.wav");
        let cases = [
            ("garbage", vec![0x42; 5000]),
            ("empty", Vec::new()),
            ("truncated", good[..good.len() / 2].to_vec()),
            ("cut short", good[..good.len() - 1].to_vec()),
            ("checksum", corrupt),
            ("no project", zip::write(&[("samples/a.wav", b"x")]).unwrap()),
            ("not json", zip::write(&[(PROJECT_ENTRY, b"{ not json")]).unwrap()),
            ("parent", package("../evil.wav")),
            ("nested parent", package("samples/../../evil.wav")),
            ("backslash", package("samples\\..\\..\\evil.wav")),
            ("drive", package("C:/evil.wav")),
            ("absolute", package(absolute.to_str().unwrap())),
            ("rooted", package("/evil.wav")),
        ];
        let mut s = Session::default();
        run(&mut s, "channel.step", json!({"step": 3}));
        let before = s.project.clone();
        for (name, bytes) in &cases {
            assert!(open(&mut s, &format!("{name}.zip"), bytes).is_err(), "{name}");
            assert!(*s.project == *before && s.can_undo(), "{name}: a failed open keeps the open project");
        }
        assert!(s.execute("file.openZip", &json!({"path": dir.join("nowhere.zip").to_str().unwrap()})).is_err());
        assert!(s.execute("file.openZip", &json!({})).is_err());
        // Nothing was unpacked, inside or outside the folder.
        let files = |d: &Path| std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(files(&dir).iter().all(|f| f.ends_with(".zip")), "{:?}", files(&dir));
        assert_eq!(files(dir.parent().unwrap()), ["inner"]);

        // Entries outside samples/ are never unpacked, even when the project asks for them.
        let odd = open(&mut s, "odd.zip", &package("other/a.wav")).unwrap();
        assert!(odd["samples"] == 0 && odd["warnings"].as_array().unwrap().len() == 1 && !dir.join("odd_unpacked").exists(), "{odd}");
        let fine = open(&mut s, "fine.zip", &good).unwrap();
        assert!(fine["samples"] == 1 && fine["warnings"] == json!([]) && dir.join("fine_unpacked").join("samples").join("a.wav").is_file(), "{fine}");
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn flac_export_matches_the_wav_export() {
        let dir = temp("flac");
        let mut s = Session::default();
        run(&mut s, "file.openDemo", json!({}));
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let params = |name: &str, bits: Option<u32>| json!({"path": at(name), "mode": "pattern", "bits": bits, "sample_rate": 22050, "tail": 0.5});
        let decode = |name: &str| loopcraft_audiofile::decode(std::fs::read(at(name)).unwrap(), name.rsplit('.').next()).unwrap();
        let wav = run(&mut s, "file.export", params("p.wav", Some(16)));
        let flac = run(&mut s, "file.exportFlac", params("p.flac", Some(16)));
        assert!(flac["peak"].as_f64().unwrap() > 0.05 && flac["frames"] == wav["frames"] && flac["seconds"] == wav["seconds"], "{flac}");
        let (w, f) = (decode("p.wav"), decode("p.flac"));
        assert_eq!((f.sample_rate, f.channels.len(), f.frames() as u64), (22050, 2, wav["frames"].as_u64().unwrap()));
        assert!(w == f, "lossless: the same samples as the 16-bit WAV");
        assert!(std::fs::metadata(at("p.flac")).unwrap().len() * 10 < std::fs::metadata(at("p.wav")).unwrap().len() * 8);
        // 24 bits by default; other depths are refused.
        run(&mut s, "file.exportFlac", params("deep.flac", None));
        let deep = std::fs::read(at("deep.flac")).unwrap();
        assert_eq!((decode("deep.flac").frames(), (deep[20] & 1) << 4 | deep[21] >> 4), (w.frames(), 23), "bits per sample, minus one, in STREAMINFO");
        for bits in [32, 12, 0] {
            assert!(s.execute("file.exportFlac", &params("bad.flac", Some(bits))).is_err());
        }
        assert!(s.execute("file.exportFlac", &json!({"path": at("bad.flac"), "mode": "sideways"})).is_err() && !Path::new(&at("bad.flac")).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ogg_export_decodes_to_the_song_and_refuses_a_bitrate_out_of_range() {
        let (mut s, dir) = demo();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let options = json!({"mode": "loop", "sample_rate": 44100, "tail_mode": "cut"});
        let wav = read(export(&mut s, "file.export", &dir.join("l.wav"), &[options.clone(), json!({"bits": 32})])["path"].as_str().unwrap());
        let name = at("l.ogg");
        // The depth and dither of the other formats are not Ogg Vorbis's: they are passed over, not refused.
        let out = export(&mut s, "file.exportOgg", Path::new(&name), &[options.clone(), json!({"bitrate": 160, "bits": 16, "dither": true})]);
        assert!(out["frames"] == wav.frames() && out["peak"].as_f64().unwrap() > 0.05, "{out}");
        let ogg = read(&name);
        assert_eq!((ogg.sample_rate, ogg.channels.len()), (44100, 2));
        assert!(ogg.frames() >= wav.frames() && ogg.frames() <= wav.frames() + 2048);
        // A lossy copy: about 160 kbit/s, far smaller than the 32-bit WAV.
        let (bytes, secs) = (std::fs::metadata(&name).unwrap().len() as f64, wav.frames() as f64 / 44100.0);
        assert!(bytes * 8.0 / secs / 1000.0 < 320.0, "{} kbit/s", bytes * 8.0 / secs / 1000.0);
        for bitrate in [32, 600] {
            assert!(s.execute("file.exportOgg", &json!({"path": at("bad.ogg"), "bitrate": bitrate})).is_err() && !Path::new(&at("bad.ogg")).exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mp3_export_decodes_to_the_song_at_every_bitrate() {
        let (mut s, dir) = demo();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let options = json!({"mode": "loop", "sample_rate": 32000, "tail_mode": "cut"});
        let wav = read(export(&mut s, "file.export", &dir.join("l.wav"), &[options.clone(), json!({"bits": 32})])["path"].as_str().unwrap());
        let delay = loopcraft_audiofile::MP3_DELAY;
        let (mut size, mut last) = (0, 0.0);
        // The depth and dither of the other formats are not MP3's: they are passed over, not refused.
        for (kbps, extra) in
            [(128, json!({"bitrate": 128, "bits": 16, "dither": true})), (192, json!({"bitrate": null})), (320, json!({"bitrate": 320, "bits": 12}))]
        {
            let name = at(&format!("{kbps}.mp3"));
            let out = export(&mut s, "file.exportMp3", Path::new(&name), &[options.clone(), extra]);
            assert!(out["frames"] == wav.frames() && out["peak"].as_f64().unwrap() > 0.05, "{out}");
            let (bytes, mp3) = (std::fs::metadata(&name).unwrap().len(), read(&name));
            // Whole frames of 1152 samples: as many as hold the song behind the decoder's delay.
            assert_eq!((mp3.sample_rate, mp3.channels.len(), mp3.frames()), (32000, 2, (wav.frames() + delay).div_ceil(1152) * 1152));
            assert_eq!(bytes, mp3.frames() as u64 / 1152 * 144 * kbps / 32, "the bitrate is the size of the file");
            let pairs = wav.channels.iter().zip(&mp3.channels).flat_map(|(w, m)| w.iter().zip(&m[delay..]));
            let (signal, error) = pairs.fold((0.0, 0.0), |(s, e), (w, m)| (s + w * w, e + (w - m) * (w - m)));
            let ratio = 10.0 * (signal / error).log10();
            println!("{kbps}: {ratio}");
            assert!(bytes > size && ratio > last && ratio > 15.0, "{kbps} kbit/s: {ratio} dB in {bytes} bytes");
            (size, last) = (bytes, ratio);
        }
        // Stems as MP3, through the one export command.
        let stems = export(&mut s, "file.export", &dir.join("stems"), &[options, json!({"format": "mp3", "split": "channels", "bitrate": 128})]);
        let files: Vec<&str> = stems["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
        assert!(!files.is_empty() && files.iter().all(|f| f.ends_with(".mp3") && read(f).frames() == read(&at("128.mp3")).frames()), "{stems}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The demo song at a low rate, with a loop region over its second bar.
    fn demo() -> (Session, std::path::PathBuf) {
        let mut s = Session::default();
        run(&mut s, "file.openDemo", json!({}));
        let bar = s.project.bar_ticks();
        run(&mut s, "transport.loop", json!({"start": bar, "end": bar * 2}));
        (s, temp(&format!("export-{:?}", std::thread::current().id())))
    }

    /// Runs export command `id` to `path` with every object of `options` as its parameters.
    fn export(s: &mut Session, id: &str, path: &Path, options: &[Value]) -> Value {
        let mut p = json!({"path": path.to_str().unwrap()});
        for o in options {
            p.as_object_mut().unwrap().extend(o.as_object().unwrap().clone());
        }
        run(s, id, p)
    }

    fn read(path: &str) -> AudioBuffer {
        loopcraft_audiofile::decode(std::fs::read(path).unwrap(), path.rsplit('.').next()).unwrap()
    }

    #[test]
    fn ranges_and_tail_modes_set_the_length() {
        let (mut s, dir) = demo();
        let rate = 8000.0;
        // A range is rendered to the frame that covers its end.
        let frames = |seconds: f64| (seconds * rate - 1e-6).ceil() as u64;
        let seconds = |mode: Range| RenderOptions { mode, ..RenderOptions::default() }.seconds(&s).unwrap();
        let (song, bar, pattern) = (seconds(Range::Auto), seconds(Range::Loop), seconds(Range::Pattern));
        assert!(song > bar * 3.0 && bar > 1.0, "{song} {bar}");
        let mut export = |name: &str, options: Value| {
            let out = export(&mut s, "file.export", &dir.join(name), &[json!({"sample_rate": rate, "bits": 16}), options]);
            (out["frames"].as_u64().unwrap(), read(out["path"].as_str().unwrap()))
        };
        // Cut ends on the range to the frame, whatever still rings.
        let (cut, cut_audio) = export("cut.wav", json!({"tail_mode": "cut"}));
        assert_eq!((cut, cut_audio.frames() as u64), (frames(song), frames(song)));
        // Leave runs on, for no longer than the tail allowed; the default is today's behaviour.
        let (left, _) = export("leave.wav", json!({"tail": 1.5}));
        assert!(left > cut && left <= cut + frames(1.5), "{left} after {cut}");
        assert_eq!(export("leave-named.wav", json!({"tail": 1.5, "tail_mode": "leave", "mode": "song", "split": "single", "format": "wav"})).0, left);
        assert_eq!(export("no-tail.wav", json!({"tail": 0})).0, cut);
        // Wrap is as long as cut, with the remainder mixed into the start.
        let (wrapped, wrapped_audio) = export("wrap.wav", json!({"tail_mode": "wrap", "tail": 0.5}));
        assert_eq!(wrapped, cut);
        // The tail is in the first half second.
        assert!(wrapped_audio.channels[0][..4000] != cut_audio.channels[0][..4000]);
        assert_eq!(wrapped_audio.channels[0][4000..], cut_audio.channels[0][4000..wrapped as usize], "and nowhere after it");
        // The loop region and the pattern are their own lengths.
        let (region, region_audio) = export("loop.wav", json!({"mode": "loop", "tail_mode": "cut"}));
        assert!(region == frames(bar) && region_audio.peak() > 0.05, "{region}");
        assert_eq!(export("pattern.wav", json!({"mode": "pattern", "tail_mode": "cut"})).0, frames(pattern));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn depths_round_trip_and_normalise_hits_its_peak() {
        let (mut s, dir) = demo();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let base = json!({"mode": "loop", "tail_mode": "cut", "sample_rate": 8000});
        let mut export = |id: &str, name: &str, options: Value| export(&mut s, id, &dir.join(name), &[base.clone(), options]);
        let float = export("file.export", "32.wav", json!({"bits": 32}));
        let exact = read(&at("32.wav"));
        assert!((f64::from(exact.peak()) - float["peak"].as_f64().unwrap()).abs() < 1e-6, "32-bit float is the mix itself");
        for (id, name, bits, step) in
            [("file.export", "16.wav", 16, 1.0 / 32767.0), ("file.export", "24.wav", 24, 1.0 / 8_388_607.0), ("file.exportFlac", "16.flac", 16, 1.0 / 32767.0)]
        {
            export(id, name, json!({"bits": bits}));
            let back = read(&at(name));
            let worst = exact.channels.iter().flatten().zip(back.channels.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            // Half a step of rounding, and the decoder's scale is a step in full scale off the encoder's.
            assert!(back.frames() == exact.frames() && worst <= step * 1.5, "{name}: {worst}");
        }
        // Dither is noise of a step at most, and only at 16 bits.
        export("file.export", "dithered.wav", json!({"bits": 16, "dither": true}));
        let (plain, dithered) = (read(&at("16.wav")), read(&at("dithered.wav")));
        let differ = plain.channels[0].iter().zip(&dithered.channels[0]).filter(|(a, b)| a != b).count();
        let worst = plain.channels[0].iter().zip(&dithered.channels[0]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(differ > plain.frames() / 10 && worst < 2.5 / 32768.0, "{differ} samples differ by up to {worst}");
        export("file.export", "24-dither.wav", json!({"bits": 24, "dither": true}));
        assert!(read(&at("24-dither.wav")) == read(&at("24.wav")));
        // Normalising brings the peak to the level asked for, up or down.
        for (name, target) in [("up.wav", 0.0f32), ("down.wav", -12.0)] {
            let out = export("file.export", name, json!({"bits": 32, "normalize": target}));
            let want = db_to_gain(target);
            assert!((read(&at(name)).peak() - want).abs() < 1e-4 && (out["peak"].as_f64().unwrap() as f32 - want).abs() < 1e-4, "{name}: {out}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stems_add_up_to_the_mix() {
        let (mut s, dir) = demo();
        // No effects, a master too quiet to clip, and two channels on one insert.
        run(&mut s, "channel.set", json!({"channel": 0, "insert": 1}));
        run(&mut s, "channel.set", json!({"channel": 1, "insert": 1}));
        let mut project = (*s.project).clone();
        for insert in &mut project.mixer {
            insert.effects.clear();
        }
        project.mixer[0].volume = 0.25;
        s.replace_project(project, None);
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let options = json!({"mode": "pattern", "tail_mode": "cut", "sample_rate": 8000, "bits": 32});
        let stems = |s: &mut Session, id: &str, name: &str, more: Value| export(s, id, &dir.join(name), &[options.clone(), more]);
        let sum = |out: &Value| {
            let files: Vec<AudioBuffer> = out["files"].as_array().unwrap().iter().map(|f| read(f.as_str().unwrap())).collect();
            let mut mix = vec![0.0f32; files[0].frames()];
            files.iter().for_each(|f| mix.iter_mut().zip(&f.channels[0]).for_each(|(m, x)| *m += x));
            (files.len(), mix)
        };
        stems(&mut s, "file.export", "mix.wav", json!({}));
        let mix = read(&at("mix.wav"));
        let sounding =
            (0..s.project.channels.len()).filter(|i| s.project.patterns[0].notes.get(&s.project.channels[*i].id).is_some_and(|n| !n.is_empty())).count();
        assert!(sounding >= 3 && mix.peak() > 0.05, "{sounding} channels play in the pattern");
        for (id, name, more) in [
            ("file.exportStems", "channels", json!({})),
            ("file.exportStems", "tracks", json!({"split": "tracks"})),
            ("file.export", "also-tracks", json!({"split": "tracks"})),
        ] {
            let out = stems(&mut s, id, name, more);
            let (files, total) = sum(&out);
            let worst = total.iter().zip(&mix.channels[0]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 1e-3, "{name}: the files differ from the mix by {worst}");
            assert!(if name == "channels" { files == sounding } else { files < sounding && files >= 2 }, "{name}: {out}");
        }
        let tracks: Vec<String> = std::fs::read_dir(at("tracks")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(tracks.iter().any(|f| f.starts_with("01 ")) && tracks.iter().all(|f| f.ends_with(".wav")), "{tracks:?}");
        // FLAC stems, and a muted channel gets no file.
        run(&mut s, "channel.set", json!({"channel": 0, "muted": true}));
        let out = stems(&mut s, "file.exportStems", "flac", json!({"format": "flac", "bits": 16}));
        let files = out["files"].as_array().unwrap();
        assert!(files.len() == sounding - 1 && files.iter().all(|f| f.as_str().unwrap().ends_with(".flac")), "{out}");
        assert!(!s.project.channels[1].muted && s.project.channels[0].muted, "the project itself is untouched");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_master_effects_can_be_left_out() {
        let (mut s, dir) = demo();
        run(&mut s, "mixer.addEffect", json!({"insert": 0, "kind": "reverb"}));
        let effects = s.project.mixer[0].effects.len();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let mut peak = |name: &str, master_fx: bool| {
            let p = json!({"path": at(name), "mode": "pattern", "sample_rate": 8000, "bits": 32, "master_fx": master_fx, "tail": 3});
            let out = run(&mut s, "file.export", p);
            (out["frames"].as_u64().unwrap(), read(&at(name)))
        };
        let ((wet_frames, wet), (dry_frames, dry)) = (peak("wet.wav", true), peak("dry.wav", false));
        assert!(wet != dry && wet_frames > dry_frames, "the reverb rings on: {wet_frames} against {dry_frames}");
        assert_eq!(s.project.mixer[0].effects.len(), effects, "the project keeps its effects");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bad_options_are_refused_and_write_nothing() {
        let (mut s, dir) = demo();
        let path = dir.join("bad").to_str().unwrap().to_string();
        let before = s.project.clone();
        for (id, options) in [
            ("file.export", json!({"bits": 12})),
            ("file.export", json!({"bits": 8})),
            ("file.exportFlac", json!({"bits": 32})),
            ("file.exportStems", json!({"bits": 20})),
            ("file.exportStems", json!({"format": "flac", "bits": 32})),
            ("file.export", json!({"mode": "sideways"})),
            ("file.export", json!({"mode": 3})),
            ("file.export", json!({"tail_mode": "fade"})),
            ("file.export", json!({"split": "stems"})),
            ("file.exportStems", json!({"split": "everything"})),
            ("file.exportMp3", json!({"bitrate": 100})),
            ("file.exportMp3", json!({"bitrate": 0})),
            ("file.export", json!({"format": "mp3", "bitrate": -192})),
            ("file.exportMp3", json!({"sample_rate": 96000})),
            ("file.exportStems", json!({"format": "mp3", "sample_rate": 22050})),
            ("file.export", json!({"format": "aiff"})),
            ("file.export", json!({"normalize": 3})),
            ("file.export", json!({"normalize": -200})),
            ("file.export", json!({"normalize": "loud"})),
            ("file.export", json!({"format": "midi", "mode": "loop"})),
        ] {
            let mut p = options.clone();
            p["path"] = json!(path);
            assert!(matches!(s.execute(id, &p), Err(Error::BadParam(_))), "{id} {options}");
        }
        // No loop region, no loop export.
        run(&mut s, "transport.clearLoop", json!({}));
        for split in ["single", "tracks"] {
            assert!(matches!(s.execute("file.export", &json!({"path": path, "mode": "loop", "split": split})), Err(Error::BadParam(_))));
        }
        assert!(RenderOptions { mode: Range::Loop, ..RenderOptions::default() }.seconds(&s).is_err());
        assert!(matches!(s.execute("file.export", &json!({"bits": 16})), Err(Error::BadParam(_))), "no path");
        assert!(!Path::new(&path).exists() && std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing was written");
        assert!(Arc::ptr_eq(&before, &s.project));
        // The options are the parameters: what the dialog and the CLI send is what a command reads.
        let o = RenderOptions {
            format: Format::Flac,
            mode: Range::Pattern,
            bits: 16,
            tail_mode: Tail::Wrap,
            normalize: Some(-1.0),
            split: Split::Tracks,
            ..RenderOptions::default()
        };
        assert_eq!(RenderOptions::default().with(&json!(o)), Ok(o));
        assert_eq!(RenderOptions::default().with(&json!({"bits": null, "mode": null, "normalize": null})), Ok(RenderOptions::default()));
        // Notes go through the same command.
        let mid = dir.join("song.mid").to_str().unwrap().to_string();
        run(&mut s, "file.export", json!({"path": mid, "format": "midi", "mode": "pattern"}));
        assert!(std::fs::read(&mid).unwrap().starts_with(b"MThd"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
