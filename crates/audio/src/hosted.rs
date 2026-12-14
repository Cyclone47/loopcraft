//! Plugins of other makers in the render: an installed instrument plays the notes of its channel,
//! an installed effect works on its mixer track like any other. What loads them and talks to
//! their code is the host's ([`Loader`], set once with [`set_loader`]: the desktop app's plugin
//! host); this crate only plays what it is handed, so a build without a loader (the web, a test)
//! plays silence for an instrument and passes the sound through an effect.
//!
//! The loaded copies of a project's plugins are its [`Hosts`]: made off the audio thread
//! ([`Hosts::build`], which keeps the copies an earlier build already loaded) and handed to the
//! renderer with what they need staged ([`crate::Basis::stage_hosted`], [`crate::Renderer::install`]),
//! which only ever tries their locks: a copy that the interface holds (its editor saving its
//! state, say) sits out that block.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use loopcraft_project::{Format, Hosted as Entry, Project};

/// A note for a hosted instrument, `at` frames into the block. A velocity of 0 ends the note.
/// Played live, it may instead be a touch on a held key or the wheel ([`Touch`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub at: u32,
    pub key: u8,
    pub vel: f32,
    pub touch: Touch,
}

/// What a [`Note`] is, and what its `vel` means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Touch {
    /// The key goes down at `vel`, or comes up at 0.
    #[default]
    Key,
    /// How hard the held `key` is pressed, 0–1 (poly pressure).
    Pressure,
    /// How hard every held key is pressed, 0–1 (channel pressure); `key` is not used.
    ChannelPressure,
    /// The pitch wheel, -1 (down) to 1 (up); `key` is not used.
    Bend,
}

/// Where the song is as a block starts, for a hosted plugin that keeps time with it (a synced
/// delay or LFO, a ducker, an arpeggiator, a bar display): what VST3 calls the process context and
/// CLAP the transport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transport {
    /// Whether the song moves: playing, and past any count-in.
    pub playing: bool,
    /// Quarter notes a minute.
    pub tempo: f64,
    /// The time signature in force: `beats` beats of the note value `unit` (4, a quarter note).
    pub beats: u32,
    pub unit: u32,
    /// The playhead in quarter notes from the start of the song (of the pattern, one played on its own).
    pub quarters: f64,
    /// Where the bar the playhead is in starts, in quarter notes, and its number counted from 0.
    pub bar_start: f64,
    pub bar: u32,
    /// The playhead in seconds from the start, through every tempo change on the way.
    pub seconds: f64,
    /// The same in frames at the render's rate: whole frames, moved on by the frames played.
    pub samples: i64,
}

impl Default for Transport {
    /// Standing still at the start, at 120 BPM in 4/4.
    fn default() -> Self {
        Transport { playing: false, tempo: 120.0, beats: 4, unit: 4, quarters: 0.0, bar_start: 0.0, bar: 0, seconds: 0.0, samples: 0 }
    }
}

/// One loaded copy of an installed plugin, as the render plays it.
pub trait Plugin: Send {
    /// One block. An instrument plays `notes` into `l` and `r`, which come in as silence; an
    /// effect works on `l` and `r` in place and is handed no notes. `transport` is where the song
    /// is at the block's first frame.
    fn process(&mut self, notes: &[Note], transport: &Transport, l: &mut [f32], r: &mut [f32]);
    /// Every note it holds ends at once (the transport stopped).
    fn silence(&mut self) {}
    /// How many frames late what comes out is.
    fn latency(&self) -> usize {
        0
    }
    /// Its state as the plugin saves it, to be kept with the project; `None` when it would not give one.
    fn save(&mut self) -> Option<Vec<u8>> {
        None
    }
    /// What reads its state as [`Plugin::save`] does without holding the copy's lock: a plugin's
    /// own state call waits for the main thread, which takes the lock to save the project, so a
    /// worker that holds it waiting would hold that up. `None`: it is read with the lock held.
    fn saver(&self) -> Option<Saver> {
        None
    }
    /// What the host names this copy by, for the interface to show its editor; 0 for none.
    fn handle(&self) -> u64 {
        0
    }
}

pub type Shared = Arc<Mutex<Box<dyn Plugin>>>;

/// Reads a copy's state off its lock ([`Plugin::saver`]).
pub type Saver = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;

/// What loads installed plugins: the host's.
pub trait Loader: Send + Sync {
    /// A copy of `entry`, running at `sample_rate` in blocks of at most `max_block` frames, its
    /// state set to `state` (its defaults for none).
    fn load(&self, entry: &Entry, state: &[u8], sample_rate: f32, max_block: usize) -> Result<Box<dyn Plugin>, String>;
}

static LOADER: OnceLock<Box<dyn Loader>> = OnceLock::new();

/// The copies the real-time render plays, as it last took them over ([`set_live`]): a fresh copy
/// (an offline render's) starts in the state its live copy has now, not in the one the project
/// kept when it was last saved.
static LIVE: Mutex<Option<Arc<Hosts>>> = Mutex::new(None);

/// Names the copies the real-time render plays ([`LIVE`]), as it takes them over
/// ([`crate::Renderer::install`]): copies loaded and never played (for a device open that was
/// called off, say) are never named. Answers with those named before, for the caller to drop
/// after it has let go of the renderer.
pub fn set_live(hosts: &Arc<Hosts>) -> Option<Arc<Hosts>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner).replace(hosts.clone())
}

/// Sets what loads installed plugins, once for the process; `false` when one was set before.
pub fn set_loader(loader: Box<dyn Loader>) -> bool {
    LOADER.set(loader).is_ok()
}

/// The longest block the render asks of a plugin: the real-time callback's blocks are cut to it.
pub const MAX_BLOCK: usize = 4096;

/// The parts a block of `frames` is handed to a plugin in, each as its first and past-last frame
/// and where the song is at its start: `transports` notes that, each where its part starts (in
/// order; a part ends where the next starts, [`MAX_BLOCK`] frames on at most). Before the first
/// one noted, or none noted at all, the song stands `still`.
pub fn parts<'a>(transports: &'a [(usize, Transport)], frames: usize, still: &'a Transport) -> impl Iterator<Item = (usize, usize, &'a Transport)> {
    let (mut start, mut next) = (0, 0);
    std::iter::from_fn(move || {
        if start >= frames {
            return None;
        }
        while transports.get(next).is_some_and(|(at, _)| *at <= start) {
            next += 1;
        }
        let transport = next.checked_sub(1).and_then(|last| transports.get(last)).map_or(still, |(_, t)| t);
        let end = transports.get(next).map_or(frames, |(at, _)| *at).min(start.saturating_add(MAX_BLOCK)).min(frames);
        let part = (start, end, transport);
        start = end;
        Some(part)
    })
}
/// The longest delay a plugin is believed to report, in frames (two seconds at 96 kHz): past it a
/// report is taken for a bug and capped.
const MAX_DELAY: usize = 192_000;

/// Which plugin a loaded copy is a copy of: one of another file or id is loaded again.
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    format: Format,
    path: String,
    id: String,
}

impl Identity {
    fn of(entry: &Entry) -> Self {
        Identity { format: entry.format, path: entry.path.clone(), id: entry.id.clone() }
    }
}

/// The loaded copies of a project's hosted plugins, by [`Entry::uid`], and why those that did not
/// load did not.
#[derive(Clone, Default)]
pub struct Hosts {
    live: HashMap<u64, (Identity, Shared)>,
    failed: HashMap<u64, (Identity, String)>,
    rate: f32,
    /// The frames each loaded copy delays what passes through it, as it said when it was loaded.
    delays: Vec<(u64, usize)>,
}

impl Hosts {
    /// The copies `project` plays at `rate`: those of `old` that are copies of the same plugins at
    /// the same rate are kept as they are; the rest are loaded, in the state they had in `old` (a
    /// new rate) or else in the state the project keeps. Never call it from the audio callback.
    pub fn build(project: &Project, rate: f32, old: &Hosts) -> Hosts {
        let mut hosts = Hosts { rate, ..Hosts::default() };
        for entry in project.hosted() {
            let identity = Identity::of(entry);
            let kept = old.live.get(&entry.uid).filter(|(was, _)| *was == identity);
            if let Some((_, shared)) = kept.filter(|_| old.rate == rate) {
                hosts.live.insert(entry.uid, (identity, shared.clone()));
                hosts.delays.push((entry.uid, old.delay(entry.uid)));
                continue;
            }
            // One that would not load is not tried again until it names another plugin.
            if let Some(failed) = old.failed.get(&entry.uid).filter(|(was, _)| *was == identity) {
                hosts.failed.insert(entry.uid, failed.clone());
                continue;
            }
            let live = || {
                LIVE.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref()
                    .and_then(|live| live.live.get(&entry.uid).filter(|(was, _)| *was == identity).map(|(_, shared)| shared.clone()))
            };
            let state = kept.map(|(_, shared)| shared.clone()).or_else(live).and_then(|shared| state_of(&shared)).unwrap_or_else(|| entry.state_bytes());
            let loaded = LOADER.get().ok_or_else(|| "this build of LoopCraft does not load installed plugins".to_string());
            match loaded.and_then(|loader| loader.load(entry, &state, rate, MAX_BLOCK)) {
                Ok(plugin) => {
                    hosts.delays.push((entry.uid, plugin.latency().min(MAX_DELAY)));
                    hosts.live.insert(entry.uid, (identity, Arc::new(Mutex::new(plugin)))).map(drop)
                }
                Err(reason) => hosts.failed.insert(entry.uid, (identity, reason)).map(drop),
            };
        }
        hosts
    }

    /// Whether these are the copies `project` plays at `rate`: one for each of its hosted plugins
    /// (or the reason it did not load), and none for a plugin it no longer has.
    pub fn fits(&self, project: &Project, rate: f32) -> bool {
        let tried = |entry: &Entry| {
            let identity = Identity::of(entry);
            self.live.get(&entry.uid).map(|(was, _)| was).or_else(|| self.failed.get(&entry.uid).map(|(was, _)| was)) == Some(&identity)
        };
        self.rate == rate && project.hosted().all(tried) && project.hosted().count() == self.live.len() + self.failed.len()
    }

    /// The sample rate the copies were loaded at.
    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// The frames the copy of the hosted plugin `uid` delays what passes through it, as it said
    /// when it was loaded (0 for none): what delay compensation makes up for on the paths beside
    /// it ([`crate::pdc`], which plans with the copies it plans for, and never holds a copy's lock).
    pub fn delay(&self, uid: u64) -> usize {
        self.delays.iter().find(|(u, _)| *u == uid).map_or(0, |(_, frames)| *frames)
    }

    /// The loaded copy of the hosted plugin `uid`.
    pub fn get(&self, uid: u64) -> Option<&Shared> {
        self.live.get(&uid).map(|(_, shared)| shared)
    }

    /// Why the hosted plugin `uid` is not loaded, when it was tried and is not.
    pub fn failure(&self, uid: u64) -> Option<&str> {
        self.failed.get(&uid).map(|(_, reason)| reason.as_str())
    }

    /// Writes each loaded copy's state into the entry of `project` it plays, for the project to
    /// keep (before it is saved, or rendered offline by fresh copies). Answers how many changed.
    pub fn store(&self, project: &mut Project) -> usize {
        let mut changed = 0;
        for entry in project.hosted_mut() {
            let Some((_, shared)) = self.live.get(&entry.uid) else { continue };
            let Some(state) = lock(shared).save() else { continue };
            let before = std::mem::take(&mut entry.state);
            if entry.set_state(&state) {
                changed += usize::from(entry.state != before);
            } else {
                entry.state = before;
            }
        }
        changed
    }
}

fn lock(shared: &Shared) -> std::sync::MutexGuard<'_, Box<dyn Plugin>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The state of `shared` as it saves it, read off its lock where it can be ([`Plugin::saver`]).
fn state_of(shared: &Shared) -> Option<Vec<u8>> {
    let saver = lock(shared).saver();
    match saver {
        Some(read) => read(),
        None => lock(shared).save(),
    }
}
