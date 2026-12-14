//! The VST3 host against stand-in plugins compiled into the tests: an instrument that holds each
//! note's velocity as a level and keeps a gain as its state, and an effect that halves its input
//! and reports a delay. Each is a component and processor in one, with no controller of its own.
//! A third is the effect again with its processor apart from its component, to show the order the
//! two go in.

use std::cell::Cell;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use loopcraft_audio::hosted::{Note, Plugin as Played, Touch, Transport};
use vst3::Steinberg::Vst::{
    AudioBusBuffers, BusDirection, BusDirections, BusDirections_, BusInfo, Event, Event_, IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentTrait,
    IComponentVtbl, IEventListTrait, IParamValueQueue, IParamValueQueueTrait, IParameterChanges, IParameterChangesTrait, IoMode, MediaType, MediaTypes,
    MediaTypes_, ParamID, ProcessContext, ProcessContext_, ProcessData, ProcessSetup, RoutingInfo, SpeakerArr, SpeakerArrangement,
};
use vst3::Steinberg::{
    FIDString, FUnknown, FUnknownVtbl, IBStream, IBStreamTrait, IPluginBase, IPluginBaseTrait, IPluginBaseVtbl, IPluginFactory, IPluginFactoryTrait,
    PClassInfo, PFactoryInfo, TBool, TUID, int32, kInvalidArgument, kNoInterface, kResultFalse, kResultOk, tresult, uint32,
};
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};

use crate::vst3::{Module, byte, hex, load, remember};

const SYNTH: TUID = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
const HALF: TUID = [16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1];
const SPLIT: TUID = [9; 16];
const LATE: u32 = 64;

thread_local! {
    /// The process context the last block played on this thread was handed, `None` for none.
    static TOLD: Cell<Option<ProcessContext>> = const { Cell::new(None) };
}

struct Stand {
    instrument: bool,
    held: std::cell::RefCell<Vec<(i16, f32)>>,
    gain: Cell<f32>,
    /// It notes in [`RELEASED`] when it goes: the split stand-in's processor.
    noted: bool,
}

impl Stand {
    fn new(instrument: bool, noted: bool) -> Stand {
        Stand { instrument, held: Default::default(), gain: Cell::new(0.5), noted }
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        if self.noted {
            RELEASED.lock().unwrap().push("processor");
        }
    }
}

impl Class for Stand {
    type Interfaces = (IComponent, IAudioProcessor);
}

impl IPluginBaseTrait for Stand {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IComponentTrait for Stand {
    unsafe fn getControllerClassId(&self, _class_id: *mut TUID) -> tresult {
        kResultFalse
    }
    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }
    unsafe fn getBusCount(&self, kind: MediaType, dir: BusDirection) -> int32 {
        // The C enums are u32 on Unix and i32 on Windows MSVC: widened to i64, both sides compare
        // alike everywhere, with no cast that one platform needs and the other finds redundant.
        let is = |media: MediaTypes, direction: BusDirections| i64::from(kind) == i64::from(media) && i64::from(dir) == i64::from(direction);
        if is(MediaTypes_::kAudio, BusDirections_::kOutput) {
            1
        } else if is(MediaTypes_::kAudio, BusDirections_::kInput) {
            i32::from(!self.instrument)
        } else if is(MediaTypes_::kEvent, BusDirections_::kInput) {
            i32::from(self.instrument)
        } else {
            0
        }
    }
    unsafe fn getBusInfo(&self, kind: MediaType, dir: BusDirection, _index: int32, bus: *mut BusInfo) -> tresult {
        let Some(bus) = (unsafe { bus.as_mut() }) else { return kInvalidArgument };
        bus.mediaType = kind;
        bus.direction = dir;
        bus.channelCount = if i64::from(kind) == MediaTypes_::kAudio as i64 { 2 } else { 16 };
        kResultOk
    }
    unsafe fn getRoutingInfo(&self, _in: *mut RoutingInfo, _out: *mut RoutingInfo) -> tresult {
        kResultFalse
    }
    unsafe fn activateBus(&self, _kind: MediaType, _dir: BusDirection, _index: int32, _state: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setActive(&self, _state: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        let Some(stream) = (unsafe { ComRef::from_raw(state) }) else { return kInvalidArgument };
        let mut bytes = [0u8; 4];
        let mut read = 0;
        unsafe { stream.read(bytes.as_mut_ptr().cast(), 4, &mut read) };
        self.gain.set(f32::from_le_bytes(bytes));
        if read == 4 { kResultOk } else { kResultFalse }
    }
    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        let Some(stream) = (unsafe { ComRef::from_raw(state) }) else { return kInvalidArgument };
        let mut bytes = self.gain.get().to_le_bytes();
        let mut written = 0;
        unsafe { stream.write(bytes.as_mut_ptr().cast(), 4, &mut written) };
        kResultOk
    }
}

impl IAudioProcessorTrait for Stand {
    unsafe fn setBusArrangements(&self, _inputs: *mut SpeakerArrangement, _ins: int32, _outputs: *mut SpeakerArrangement, _outs: int32) -> tresult {
        kResultOk
    }
    unsafe fn getBusArrangement(&self, _dir: BusDirection, _index: int32, arr: *mut SpeakerArrangement) -> tresult {
        if let Some(arr) = unsafe { arr.as_mut() } {
            *arr = SpeakerArr::kStereo;
        }
        kResultOk
    }
    unsafe fn canProcessSampleSize(&self, _size: int32) -> tresult {
        kResultOk
    }
    unsafe fn getLatencySamples(&self) -> uint32 {
        if self.instrument { 0 } else { LATE }
    }
    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        kResultOk
    }
    unsafe fn setProcessing(&self, _state: TBool) -> tresult {
        kResultOk
    }
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        unsafe {
            let data = &*data;
            TOLD.with(|told| told.set(data.processContext.as_ref().copied()));
            let frames = data.numSamples as usize;
            let out: &AudioBusBuffers = &*data.outputs;
            let (l, r) = (*out.__field0.channelBuffers32, *out.__field0.channelBuffers32.add(1));
            if !self.instrument {
                let input: &AudioBusBuffers = &*data.inputs;
                let (a, b) = (*input.__field0.channelBuffers32, *input.__field0.channelBuffers32.add(1));
                // It reports its level as an output parameter, as a meter does; with nowhere to
                // report it, it plays nothing.
                let level = f64::from((*a).abs() * 0.5);
                let reported = report(data.outputParameterChanges, level, frames as int32 - 1);
                for i in 0..frames {
                    *l.add(i) = if reported { *a.add(i) * 0.5 } else { 0.0 };
                    *r.add(i) = if reported { *b.add(i) * 0.5 } else { 0.0 };
                }
                return kResultOk;
            }
            let events = ComRef::from_raw(data.inputEvents);
            let count = events.as_ref().map_or(0, |e| e.getEventCount());
            let mut next = 0;
            for i in 0..frames {
                while next < count {
                    let mut e: Event = std::mem::zeroed();
                    if events.as_ref().map_or(kResultFalse, |list| list.getEvent(next, &mut e)) != kResultOk || e.sampleOffset as usize > i {
                        break;
                    }
                    let mut held = self.held.borrow_mut();
                    #[allow(clippy::unnecessary_cast)] // C enum is u32 on Unix, i32 on Windows MSVC.
                    if u32::from(e.r#type) == Event_::EventTypes_::kNoteOnEvent as u32 {
                        held.retain(|(k, _)| *k != e.__field0.noteOn.pitch);
                        held.push((e.__field0.noteOn.pitch, e.__field0.noteOn.velocity));
                    } else {
                        held.retain(|(k, _)| *k != e.__field0.noteOff.pitch);
                    }
                    next += 1;
                }
                let level: f32 = self.held.borrow().iter().map(|(_, v)| v * self.gain.get()).sum();
                *l.add(i) = level;
                *r.add(i) = level;
            }
            kResultOk
        }
    }
    unsafe fn getTailSamples(&self) -> uint32 {
        0
    }
}

/// The stand-in effect's meter, as a parameter it reports.
const METER: ParamID = 7;

/// Reports `level` for [`METER`] at frame `at` into a block's output changes, as a plugin does:
/// the list starts empty, a second ask for the same parameter finds its queue again, and the
/// points read back as written. False when any of it fails.
unsafe fn report(changes: *mut IParameterChanges, level: f64, at: int32) -> bool {
    let Some(changes) = (unsafe { ComRef::from_raw(changes) }) else { return false };
    unsafe {
        if changes.getParameterCount() != 0 {
            return false;
        }
        let (mut first, mut again) = (-1, -1);
        let queue = changes.addParameterData(&METER, &mut first);
        let same = changes.addParameterData(&METER, &mut again);
        let Some(queue) = ComRef::<IParamValueQueue>::from_raw(queue) else { return false };
        if same != queue.as_ptr() || first != 0 || again != 0 || changes.getParameterCount() != 1 {
            return false;
        }
        let add = |offset: int32, value: f64| {
            let mut index = -1;
            (queue.addPoint(offset, value, &mut index) == kResultOk).then_some(index)
        };
        let point = |index: int32| {
            let (mut offset, mut value) = (0, 0.0);
            (queue.getPoint(index, &mut offset, &mut value) == kResultOk).then_some((offset, value))
        };
        // The level, then an earlier point that goes before it, then that point again, replaced.
        let added = add(at, level) == Some(0) && add(0, 0.0) == Some(0) && add(0, 1.0) == Some(0);
        added && queue.getParameterId() == METER && queue.getPointCount() == 2 && point(0) == Some((0, 1.0)) && point(1) == Some((at, level))
    }
}

/// What the split stand-in let go, in the order it went.
static RELEASED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// The split stand-in's component, written out by hand so that, asked for its processor, it hands
/// out an object of its own (the half effect, noted when it goes), and notes when it goes itself.
/// Its component calls are the half effect's.
#[repr(C)]
struct Component {
    vtbl: *const IComponentVtbl,
    refs: AtomicU32,
    stand: Stand,
}

impl Component {
    fn make() -> *mut c_void {
        Box::into_raw(Box::new(Component { vtbl: &COMPONENT, refs: AtomicU32::new(1), stand: Stand::new(false, false) })).cast()
    }
}

/// The stand-in behind a split component's interface pointer.
unsafe fn stand<'a, T>(this: *mut T) -> &'a Stand {
    unsafe { &(*this.cast::<Component>()).stand }
}

static COMPONENT: IComponentVtbl = IComponentVtbl {
    base: IPluginBaseVtbl { base: FUnknownVtbl { queryInterface: query, addRef: add_ref, release }, initialize, terminate },
    getControllerClassId: no_controller,
    setIoMode: io_mode,
    getBusCount: bus_count,
    getBusInfo: bus_info,
    getRoutingInfo: routing_info,
    activateBus: activate_bus,
    setActive: set_active,
    setState: set_state,
    getState: get_state,
};

unsafe extern "system" fn query(this: *mut FUnknown, iid: *const TUID, obj: *mut *mut c_void) -> tresult {
    let (Some(iid), Some(obj)) = (unsafe { iid.as_ref() }, unsafe { obj.as_mut() }) else { return kInvalidArgument };
    let iid = iid.map(byte);
    if [FUnknown::IID, IPluginBase::IID, IComponent::IID].contains(&iid) {
        unsafe { add_ref(this) };
        *obj = this.cast();
        kResultOk
    } else if iid == IAudioProcessor::IID {
        *obj = ComWrapper::new(Stand::new(false, true)).to_com_ptr::<IAudioProcessor>().map_or(std::ptr::null_mut(), |p| p.into_raw().cast());
        kResultOk
    } else {
        *obj = std::ptr::null_mut();
        kNoInterface
    }
}

unsafe extern "system" fn add_ref(this: *mut FUnknown) -> uint32 {
    unsafe { &*this.cast::<Component>() }.refs.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn release(this: *mut FUnknown) -> uint32 {
    let left = unsafe { &*this.cast::<Component>() }.refs.fetch_sub(1, Ordering::SeqCst) - 1;
    if left == 0 {
        RELEASED.lock().unwrap().push("component");
        drop(unsafe { Box::from_raw(this.cast::<Component>()) });
    }
    left
}

unsafe extern "system" fn initialize(this: *mut IPluginBase, context: *mut FUnknown) -> tresult {
    unsafe { stand(this).initialize(context) }
}
unsafe extern "system" fn terminate(this: *mut IPluginBase) -> tresult {
    unsafe { stand(this).terminate() }
}
unsafe extern "system" fn no_controller(this: *mut IComponent, class_id: *mut TUID) -> tresult {
    unsafe { stand(this).getControllerClassId(class_id) }
}
unsafe extern "system" fn io_mode(this: *mut IComponent, mode: IoMode) -> tresult {
    unsafe { stand(this).setIoMode(mode) }
}
unsafe extern "system" fn bus_count(this: *mut IComponent, kind: MediaType, dir: BusDirection) -> int32 {
    unsafe { stand(this).getBusCount(kind, dir) }
}
unsafe extern "system" fn bus_info(this: *mut IComponent, kind: MediaType, dir: BusDirection, index: int32, bus: *mut BusInfo) -> tresult {
    unsafe { stand(this).getBusInfo(kind, dir, index, bus) }
}
unsafe extern "system" fn routing_info(this: *mut IComponent, input: *mut RoutingInfo, output: *mut RoutingInfo) -> tresult {
    unsafe { stand(this).getRoutingInfo(input, output) }
}
unsafe extern "system" fn activate_bus(this: *mut IComponent, kind: MediaType, dir: BusDirection, index: int32, on: TBool) -> tresult {
    unsafe { stand(this).activateBus(kind, dir, index, on) }
}
unsafe extern "system" fn set_active(this: *mut IComponent, on: TBool) -> tresult {
    unsafe { stand(this).setActive(on) }
}
unsafe extern "system" fn set_state(this: *mut IComponent, state: *mut IBStream) -> tresult {
    unsafe { stand(this).setState(state) }
}
unsafe extern "system" fn get_state(this: *mut IComponent, state: *mut IBStream) -> tresult {
    unsafe { stand(this).getState(state) }
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory,);
}

fn name(text: &str, into: &mut [std::ffi::c_char]) {
    for (slot, b) in into.iter_mut().zip(text.bytes().chain(std::iter::once(0))) {
        *slot = b as std::ffi::c_char;
    }
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, _info: *mut PFactoryInfo) -> tresult {
        kResultFalse
    }
    unsafe fn countClasses(&self) -> int32 {
        3
    }
    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        let Some(info) = (unsafe { info.as_mut() }) else { return kInvalidArgument };
        let (cid, title) = match index {
            0 => (SYNTH, "Synth"),
            1 => (HALF, "Half"),
            2 => (SPLIT, "Split"),
            _ => return kInvalidArgument,
        };
        info.cid = cid.map(|b| b as std::ffi::c_char);
        name("Audio Module Class", &mut info.category);
        name(title, &mut info.name);
        kResultOk
    }
    unsafe fn createInstance(&self, cid: FIDString, iid: FIDString, obj: *mut *mut c_void) -> tresult {
        let wanted = unsafe { std::slice::from_raw_parts(cid.cast::<u8>(), 16) };
        let iid = unsafe { std::slice::from_raw_parts(iid.cast::<u8>(), 16) };
        if wanted == SPLIT.map(byte) {
            if iid != IComponent::IID {
                return kResultFalse;
            }
            unsafe { *obj = Component::make() };
            return kResultOk;
        }
        let instrument = match wanted {
            w if w == SYNTH.map(byte) => true,
            w if w == HALF.map(byte) => false,
            _ => return kInvalidArgument,
        };
        let stand = ComWrapper::new(Stand::new(instrument, false));
        let made: Option<*mut c_void> = if iid == IComponent::IID {
            stand.to_com_ptr::<IComponent>().map(|p| p.into_raw().cast())
        } else if iid == IPluginBase::IID {
            stand.to_com_ptr::<IPluginBase>().map(|p| p.into_raw().cast())
        } else {
            None
        };
        match made {
            Some(made) => {
                unsafe { *obj = made };
                kResultOk
            }
            None => kResultFalse,
        }
    }
}

/// The stand-ins as the bundle `stand.vst3`, kept loaded by the returned handle.
fn module() -> Arc<Module> {
    let factory: ComPtr<IPluginFactory> = ComWrapper::new(Factory).to_com_ptr().unwrap();
    let module = Module::with_factory(factory, Path::new("stand.vst3"), None).unwrap();
    remember(&module);
    module
}

fn copy(cid: &TUID, state: &[u8]) -> Box<dyn Played> {
    load(Path::new("stand.vst3"), &hex(&cid.map(|b| b as std::ffi::c_char)), state, 48000.0, 512).unwrap()
}

#[test]
fn the_audio_classes_are_listed_by_their_ids() {
    let module = module();
    let ids: Vec<&str> = module.plugins.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["0102030405060708090A0B0C0D0E0F10", "100F0E0D0C0B0A090807060504030201", "09090909090909090909090909090909"]);
}

#[test]
fn a_copy_that_goes_lets_its_processor_go_before_its_component() {
    let _module = module();
    RELEASED.lock().unwrap().clear();
    let mut split = copy(&SPLIT, &[]);
    let (mut l, mut r) = (vec![0.5f32; 32], vec![0.5f32; 32]);
    split.process(&[], &Transport::default(), &mut l, &mut r);
    assert!(l.iter().chain(&r).all(|x| (*x - 0.25).abs() < 1e-6));
    assert!(RELEASED.lock().unwrap().is_empty());
    drop(split);
    assert_eq!(*RELEASED.lock().unwrap(), ["processor", "component"]);
}

#[test]
fn class_id_bytes_with_the_high_bit_set_read_as_themselves() {
    let cid: TUID = [0xFF, 0x80, 0x7F, 0, 1, 0xFE, 0xAB, 0xCD, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x81_u8].map(|b| b as std::ffi::c_char);
    assert_eq!(hex(&cid), "FF807F0001FEABCD1020304050607081");
    assert_eq!(cid.map(byte)[..2], [0xFF, 0x80]);
}

#[test]
fn an_instrument_plays_its_notes_at_their_frames_and_keeps_its_state() {
    let _module = module();
    let mut gain = vec![b'L', b'C', b'V', b'3', 4, 0, 0, 0];
    gain.extend(0.25f32.to_le_bytes());
    let mut synth = copy(&SYNTH, &gain);
    let (mut l, mut r) = (vec![1.0; 64], vec![1.0; 64]);
    let notes = [Note { at: 10, key: 60, vel: 1.0, touch: Touch::Key }, Note { at: 30, key: 60, vel: 0.0, touch: Touch::Key }];
    synth.process(&notes, &Transport::default(), &mut l, &mut r);
    assert_eq!((l[9], l[10], l[29], l[30]), (0.0, 0.25, 0.25, 0.0));
    assert_eq!(l, r);
    assert_eq!(synth.save(), Some(gain));
    assert!(synth.handle() >= 1 << 62);
}

#[test]
fn an_effect_works_on_what_it_is_handed_and_says_how_late_it_is() {
    let _module = module();
    let mut half = copy(&HALF, &[]);
    // Twice: each block hands it the changes it reports anew, empty.
    for _ in 0..2 {
        let (mut l, mut r) = (vec![0.8f32; 32], vec![-0.4f32; 32]);
        half.process(&[], &Transport::default(), &mut l, &mut r);
        assert!(l.iter().all(|x| (*x - 0.4).abs() < 1e-6) && r.iter().all(|x| (*x + 0.2).abs() < 1e-6));
    }
    assert_eq!(half.latency(), LATE as usize);
}

#[test]
#[allow(clippy::unnecessary_cast)] // C enum is u32 on Unix, i32 on Windows MSVC.
fn a_plugin_is_told_where_the_song_is() {
    use ProcessContext_::StatesAndFlags_ as flag;
    let _module = module();
    let mut half = copy(&HALF, &[]);
    let (mut l, mut r) = (vec![0.0f32; 32], vec![0.0f32; 32]);
    // Playing at 90 BPM in 3/4, a quarter note into the fourth bar (its first beat at 9 quarters).
    let at = Transport { playing: true, tempo: 90.0, beats: 3, unit: 4, quarters: 10.0, bar_start: 9.0, bar: 3, seconds: 10.0 * 60.0 / 90.0, samples: 320_000 };
    half.process(&[], &at, &mut l, &mut r);
    let Some(told) = TOLD.with(Cell::get) else { panic!("a process context is handed over") };
    let known = (flag::kTempoValid | flag::kTimeSigValid | flag::kProjectTimeMusicValid | flag::kBarPositionValid) as u32;
    assert_eq!(told.state, known | flag::kPlaying as u32);
    assert_eq!((told.sampleRate, told.tempo, told.timeSigNumerator, told.timeSigDenominator), (48000.0, 90.0, 3, 4));
    assert_eq!((told.projectTimeMusic, told.barPositionMusic, told.projectTimeSamples), (10.0, 9.0, 320_000));
    assert_eq!(told.state & flag::kContTimeValid as u32, 0, "no clock but the song's is told");

    // Stopped, and with what makes no sense in it: told as standing still, never as a nonsense time.
    let broken = Transport { tempo: f64::NAN, quarters: f64::INFINITY, seconds: f64::NAN, samples: -5, beats: 0, unit: 0, ..Transport::default() };
    half.process(&[], &broken, &mut l, &mut r);
    let Some(told) = TOLD.with(Cell::get) else { panic!("a process context is handed over") };
    assert_eq!(told.state, known, "not playing");
    assert_eq!((told.tempo, told.projectTimeMusic, told.projectTimeSamples, told.timeSigNumerator, told.timeSigDenominator), (120.0, 0.0, 0, 1, 1));
}
