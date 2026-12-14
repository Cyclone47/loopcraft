//! The host against stand-in CLAP plugins compiled into the tests: an instrument that holds each
//! note's velocity as a level and keeps a gain as its state, an effect that halves its input, and
//! an effect that crashes the first time it is played.

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::{
    CLAP_EVENT_NOTE_ON, CLAP_EVENT_TRANSPORT, CLAP_TRANSPORT_HAS_BEATS_TIMELINE, CLAP_TRANSPORT_HAS_SECONDS_TIMELINE, CLAP_TRANSPORT_HAS_TEMPO,
    CLAP_TRANSPORT_HAS_TIME_SIGNATURE, CLAP_TRANSPORT_IS_PLAYING, clap_event_note, clap_event_transport,
};
use clap_sys::ext::state::{CLAP_EXT_STATE, clap_plugin_state};
use clap_sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use clap_sys::fixedpoint::{CLAP_BEATTIME_FACTOR, CLAP_SECTIME_FACTOR};
use clap_sys::host::clap_host;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::{CLAP_PROCESS_CONTINUE, clap_process, clap_process_status};
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::CLAP_VERSION;
use loopcraft_audio::hosted::{Note, Plugin as Played, Touch, Transport};

use crate::clap;

struct Sync<T>(T);
// SAFETY: the stand-ins' tables are never changed after they are made.
unsafe impl<T> std::marker::Sync for Sync<T> {}

const INSTRUMENT: &[*const c_char; 2] = &[c"instrument".as_ptr(), ptr::null()];
const EFFECT: &[*const c_char; 2] = &[c"audio-effect".as_ptr(), ptr::null()];

const fn descriptor(id: &'static CStr, name: &'static CStr, features: &'static [*const c_char; 2]) -> clap_plugin_descriptor {
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: id.as_ptr(),
        name: name.as_ptr(),
        vendor: c"Stand-ins".as_ptr(),
        url: c"".as_ptr(),
        manual_url: c"".as_ptr(),
        support_url: c"".as_ptr(),
        version: c"1".as_ptr(),
        description: c"".as_ptr(),
        features: features.as_ptr(),
    }
}

static DESCRIPTORS: Sync<[clap_plugin_descriptor; 3]> =
    Sync([descriptor(c"test.synth", c"Synth", INSTRUMENT), descriptor(c"test.half", c"Half", EFFECT), descriptor(c"test.crash", c"Crash", EFFECT)]);

/// A stand-in's own memory: which it is, the keys it holds and its gain.
struct Stand {
    plugin: clap_plugin,
    which: usize,
    held: Vec<(i16, f32)>,
    gain: f32,
}

static DESTROYED: AtomicU32 = AtomicU32::new(0);

unsafe fn stand<'a>(plugin: *const clap_plugin) -> &'a mut Stand {
    unsafe { &mut *(*plugin).plugin_data.cast::<Stand>() }
}

unsafe extern "C" fn yes(_: *const clap_plugin) -> bool {
    true
}
unsafe extern "C" fn nothing(_: *const clap_plugin) {}
unsafe extern "C" fn activate(_: *const clap_plugin, _: f64, _: u32, _: u32) -> bool {
    true
}
unsafe extern "C" fn destroy(plugin: *const clap_plugin) {
    DESTROYED.fetch_add(1, Ordering::SeqCst);
    drop(unsafe { Box::from_raw((*plugin).plugin_data.cast::<Stand>()) });
}

thread_local! {
    /// The transport the last block played on this thread was handed, `None` for none.
    static TOLD: Cell<Option<clap_event_transport>> = const { Cell::new(None) };
}

unsafe extern "C" fn process(plugin: *const clap_plugin, p: *const clap_process) -> clap_process_status {
    unsafe {
        let s = stand(plugin);
        let p = &*p;
        TOLD.with(|told| told.set(p.transport.as_ref().copied()));
        let frames = p.frames_count as usize;
        let out = &*p.audio_outputs;
        let (l, r) = (*out.data32, *out.data32.add(1));
        if s.which == 2 {
            // An access violation, as a plugin with a bug makes one.
            (16 as *mut u8).write_volatile(1);
        }
        if s.which == 1 {
            let input = &*p.audio_inputs;
            let (a, b) = (*input.data32, *input.data32.add(1));
            for i in 0..frames {
                *l.add(i) = *a.add(i) * 0.5;
                *r.add(i) = *b.add(i) * 0.5;
            }
            return CLAP_PROCESS_CONTINUE;
        }
        let events = &*p.in_events;
        let count = events.size.map_or(0, |size| size(events));
        let mut next = 0;
        for i in 0..frames {
            while next < count {
                let e = events.get.map_or(ptr::null(), |get| get(events, next));
                if e.is_null() || (*e).time as usize > i {
                    break;
                }
                let note = &*e.cast::<clap_event_note>();
                s.held.retain(|(key, _)| *key != note.key);
                if (*e).type_ == CLAP_EVENT_NOTE_ON {
                    s.held.push((note.key, note.velocity as f32));
                }
                next += 1;
            }
            let level: f32 = s.held.iter().map(|(_, v)| v * s.gain).sum();
            *l.add(i) = level;
            *r.add(i) = level;
        }
        CLAP_PROCESS_CONTINUE
    }
}

unsafe extern "C" fn save(plugin: *const clap_plugin, stream: *const clap_ostream) -> bool {
    unsafe {
        let bytes = stand(plugin).gain.to_le_bytes();
        (*stream).write.is_some_and(|write| write(stream, bytes.as_ptr().cast(), 4) == 4)
    }
}

unsafe extern "C" fn restore(plugin: *const clap_plugin, stream: *const clap_istream) -> bool {
    unsafe {
        let mut bytes = [0u8; 4];
        let read = (*stream).read.map_or(0, |read| read(stream, bytes.as_mut_ptr().cast(), 4));
        stand(plugin).gain = f32::from_le_bytes(bytes);
        read == 4
    }
}

static STATE: clap_plugin_state = clap_plugin_state { save: Some(save), load: Some(restore) };

unsafe extern "C" fn extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
    if unsafe { CStr::from_ptr(id) } == CLAP_EXT_STATE { (&raw const STATE).cast() } else { ptr::null() }
}

unsafe extern "C" fn count(_: *const clap_plugin_factory) -> u32 {
    3
}
unsafe extern "C" fn get(_: *const clap_plugin_factory, i: u32) -> *const clap_plugin_descriptor {
    DESCRIPTORS.0.get(i as usize).map_or(ptr::null(), |d| d as *const _)
}
unsafe extern "C" fn create(_: *const clap_plugin_factory, _: *const clap_host, id: *const c_char) -> *const clap_plugin {
    let id = unsafe { CStr::from_ptr(id) };
    let Some(which) = DESCRIPTORS.0.iter().position(|d| unsafe { CStr::from_ptr(d.id) } == id) else { return ptr::null() };
    let stand = Box::into_raw(Box::new(Stand {
        plugin: clap_plugin {
            desc: &DESCRIPTORS.0[which],
            plugin_data: ptr::null_mut(),
            init: Some(yes),
            destroy: Some(destroy),
            activate: Some(activate),
            deactivate: Some(nothing),
            start_processing: Some(yes),
            stop_processing: Some(nothing),
            reset: Some(nothing),
            process: Some(process),
            get_extension: Some(extension),
            on_main_thread: Some(nothing),
        },
        which,
        held: Vec::new(),
        gain: 0.5,
    }));
    unsafe {
        (*stand).plugin.plugin_data = stand.cast();
        &(*stand).plugin
    }
}

static FACTORY: clap_plugin_factory = clap_plugin_factory { get_plugin_count: Some(count), get_plugin_descriptor: Some(get), create_plugin: Some(create) };

unsafe extern "C" fn init(_: *const c_char) -> bool {
    true
}
unsafe extern "C" fn deinit() {}
unsafe extern "C" fn factory(id: *const c_char) -> *const c_void {
    if unsafe { CStr::from_ptr(id) } == CLAP_PLUGIN_FACTORY_ID { (&raw const FACTORY).cast() } else { ptr::null() }
}

static ENTRY: clap_plugin_entry = clap_plugin_entry { clap_version: CLAP_VERSION, init: Some(init), deinit: Some(deinit), get_factory: Some(factory) };

/// The stand-ins as the file `stand.clap`, kept loaded by the returned handle.
fn library() -> Arc<clap::Library> {
    let lib = unsafe { clap::Library::with_entry(&ENTRY, Path::new("stand.clap"), None) }.unwrap();
    clap::remember(&lib);
    lib
}

fn load(id: &str, state: &[u8]) -> Box<dyn Played> {
    clap::load(Path::new("stand.clap"), id, state, 48000.0, 512).unwrap()
}

#[test]
fn the_stand_ins_are_listed_with_what_they_are() {
    let lib = library();
    let listed: Vec<(&str, bool)> = lib.plugins.iter().map(|d| (d.id.as_str(), d.instrument)).collect();
    assert_eq!(listed, vec![("test.synth", true), ("test.half", false), ("test.crash", false)]);
}

#[test]
fn an_instrument_plays_its_notes_at_their_frames_and_keeps_its_state() {
    let _lib = library();
    let mut synth = load("test.synth", &0.25f32.to_le_bytes());
    let (mut l, mut r) = (vec![1.0; 64], vec![1.0; 64]);
    let notes = [Note { at: 10, key: 60, vel: 1.0, touch: Touch::Key }, Note { at: 30, key: 60, vel: 0.0, touch: Touch::Key }];
    synth.process(&notes, &Transport::default(), &mut l, &mut r);
    assert_eq!((l[9], l[10], l[29], l[30]), (0.0, 0.25, 0.25, 0.0), "an instrument's output starts as silence");
    assert_eq!(l, r);
    assert_eq!(synth.save(), Some(0.25f32.to_le_bytes().to_vec()));
    assert!(synth.handle() > 0);
}

#[test]
fn an_effect_works_on_what_it_is_handed() {
    let _lib = library();
    let mut half = load("test.half", &[]);
    let (mut l, mut r) = (vec![0.8f32; 32], vec![-0.4f32; 32]);
    half.process(&[], &Transport::default(), &mut l, &mut r);
    assert!(l.iter().all(|x| (*x - 0.4).abs() < 1e-6) && r.iter().all(|x| (*x + 0.2).abs() < 1e-6));
}

#[test]
fn a_plugin_is_told_where_the_song_is() {
    let _lib = library();
    let mut half = load("test.half", &[]);
    let (mut l, mut r) = (vec![0.0f32; 32], vec![0.0f32; 32]);
    // Playing at 90 BPM in 3/4, a quarter note into the fourth bar (its first beat at 9 quarters).
    let at = Transport { playing: true, tempo: 90.0, beats: 3, unit: 4, quarters: 10.0, bar_start: 9.0, bar: 3, seconds: 10.0 * 60.0 / 90.0, samples: 320_000 };
    half.process(&[], &at, &mut l, &mut r);
    let Some(told) = TOLD.with(Cell::get) else { panic!("a transport is handed over") };
    assert_eq!((told.header.type_, told.header.size as usize), (CLAP_EVENT_TRANSPORT, size_of::<clap_event_transport>()));
    let all = CLAP_TRANSPORT_HAS_TEMPO | CLAP_TRANSPORT_HAS_BEATS_TIMELINE | CLAP_TRANSPORT_HAS_SECONDS_TIMELINE | CLAP_TRANSPORT_HAS_TIME_SIGNATURE;
    assert_eq!(told.flags, all | CLAP_TRANSPORT_IS_PLAYING);
    assert_eq!((told.tempo, told.tsig_num, told.tsig_denom, told.bar_number), (90.0, 3, 4, 3));
    assert_eq!((told.song_pos_beats, told.bar_start), (10 * CLAP_BEATTIME_FACTOR, 9 * CLAP_BEATTIME_FACTOR));
    assert_eq!(told.song_pos_seconds, (10.0 * 60.0 / 90.0 * CLAP_SECTIME_FACTOR as f64).round() as i64);

    // Stopped, and with what makes no sense in it: told as standing still, never as a nonsense time.
    let broken = Transport { tempo: f64::NAN, quarters: f64::INFINITY, seconds: f64::NAN, beats: 0, unit: 0, ..Transport::default() };
    half.process(&[], &broken, &mut l, &mut r);
    let Some(told) = TOLD.with(Cell::get) else { panic!("a transport is handed over") };
    assert_eq!(told.flags, all, "not playing");
    assert_eq!((told.tempo, told.song_pos_beats, told.song_pos_seconds, told.tsig_num, told.tsig_denom), (120.0, 0, 0, 1, 1));
}

#[test]
#[cfg(guarded)]
fn a_plugin_that_crashes_is_stopped_and_passes_its_sound_on() {
    let _lib = library();
    let mut crash = load("test.crash", &[]);
    let handle = crash.handle();
    let (mut l, mut r) = (vec![0.3; 32], vec![0.3; 32]);
    crash.process(&[], &Transport::default(), &mut l, &mut r);
    assert!(crate::stopped(handle).is_some_and(|why| why.contains("access violation")));
    assert!(l.iter().chain(&r).all(|x| *x == 0.3), "what it was handed passes through");
    crash.process(&[], &Transport::default(), &mut l, &mut r);
    assert_eq!(l[0], 0.3, "and it is never called again");
}

#[test]
fn a_copy_that_goes_is_destroyed() {
    let _lib = library();
    let before = DESTROYED.load(Ordering::SeqCst);
    drop(load("test.half", &[]));
    assert!(DESTROYED.load(Ordering::SeqCst) > before);
}

#[test]
fn the_render_plays_an_installed_instrument_through_the_host() {
    use loopcraft_audio::{PlayMode, SampleBank, render_offline};
    use loopcraft_project::{Hosted, Note as Placed, Plugin, Project, STEP};
    let _lib = library();
    crate::install();
    let mut p = Project::default();
    let entry = Hosted { path: "stand.clap".into(), id: "test.synth".into(), name: "Synth".into(), uid: 1, ..Hosted::default() };
    p.channels[0].plugin = Plugin::of_hosted(entry, true);
    p.channels[0].volume = 1.0;
    let id = p.channels[0].id;
    p.patterns[0].notes.insert(id, vec![Placed { start: 0, len: STEP, vel: 1.0, ..Placed::default() }]);
    let out = render_offline(Arc::new(p), Arc::new(SampleBank::new()), 8000, PlayMode::Pattern(0), 0.0);
    assert!((out.channels[0][10] - 0.5).abs() < 1e-6, "{}", out.channels[0][10]);
}
