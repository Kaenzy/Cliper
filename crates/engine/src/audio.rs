//! System sound, microphone and optional per-app sound, captured with WASAPI and encoded to AAC.
//!
//! Every source is laid onto the same sample grid, derived from the shared clock. Silence fills
//! the gaps and tiny corrections absorb clock drift, so tracks stay in sync with each other and
//! with the video no matter how long the buffer runs.

use crate::clock::{Clock, MILLI, SECOND};
use crate::mp4::{AAC_FRAME, AUDIO_RATE};
use crate::{Context, Error, Result};
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use windows::core::{implement, Interface, GUID, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, BLOB, CLSCTX_ALL, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

const BLOCK: usize = AAC_FRAME as usize;
/// Audio arrives in bursts. Blocks are finished this long after the fact so nothing is cut off.
const LATENCY: i64 = 80 * MILLI;

#[derive(Clone, Debug, PartialEq)]
pub enum MicChoice {
    Off,
    Default,
    Device(String),
}

/// Which of the computer's sounds to record. A game is given by its process id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sound {
    Everything,
    /// The game and nothing else: no voice chat, no music, no notifications.
    Game(u32),
    /// The game and all other programs, each as its own track.
    Separate(u32),
}

/// Whether this Windows can record the sound of a single program (Windows 10 2004 or newer).
pub fn can_record_one_program() -> bool {
    crate::sysinfo::windows_build() >= 19041
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioSettings {
    pub sound: Sound,
    pub mic: MicChoice,
    /// 1.0 leaves the microphone volume unchanged.
    pub mic_gain: f32,
}

/// Track names in file order. The first is always the one players use by default. It is a mix of
/// the others when there is more than one source.
pub fn track_names(s: &AudioSettings) -> Vec<String> {
    let mut v = match s.sound {
        Sound::Everything => vec!["Computer sound"],
        Sound::Game(_) => vec!["Game"],
        Sound::Separate(_) => vec!["Game", "Other apps"],
    };
    if s.mic != MicChoice::Off {
        v.push("Microphone");
    }
    if v.len() > 1 {
        v.insert(0, "Everything");
    }
    v.into_iter().map(String::from).collect()
}

// ---------------------------------------------------------------------------------------------
// Sample grid

/// Interleaved stereo samples placed on the shared timeline.
struct Timeline {
    data: VecDeque<i16>,
    /// Grid position (in frames) of the end of `data`.
    end: i64,
    drift: f64,
    /// Whether `data` ends in filled-in silence rather than sound.
    silent: bool,
}

/// Differences up to this are jitter or drift; beyond it, sound is really missing.
const TOLERANCE: i64 = AUDIO_RATE * 30 / 1000;

impl Timeline {
    fn new(start: i64) -> Timeline {
        Timeline { data: VecDeque::new(), end: start, drift: 0.0, silent: true }
    }

    /// Adds a packet whose first frame belongs at grid position `at`.
    fn push(&mut self, mut samples: &[i16], at: i64) {
        let off = at - self.end;
        if self.silent || off.abs() > TOLERANCE {
            // Sound begins or jumped: place it exactly, dropping what silence already covered.
            self.fill_to(at);
            samples = &samples[((self.end - at) as usize * 2).min(samples.len())..];
            self.drift = 0.0;
        } else {
            // Repeating or leaving out a frame now and then is inaudible and cancels clock drift.
            self.drift += (off as f64 - self.drift) * 0.05;
            let n = (self.drift.abs() / 96.0).min(5.0) as usize * 2;
            if n > 0 && samples.len() > n {
                if self.drift > 0.0 {
                    self.append(&samples[..n]);
                } else {
                    samples = &samples[n..];
                }
            }
        }
        self.append(samples);
        self.silent &= samples.is_empty();
    }

    fn append(&mut self, samples: &[i16]) {
        self.data.extend(samples);
        self.end += samples.len() as i64 / 2;
    }

    fn fill_to(&mut self, at: i64) {
        if at > self.end {
            self.data.resize(self.data.len() + (at - self.end) as usize * 2, 0);
            self.end = at;
            self.silent = true;
        }
    }

    /// Takes the block starting at grid position `at`, padding with silence if it is not complete.
    fn take(&mut self, at: i64, out: &mut Vec<i16>) {
        self.fill_to(at + BLOCK as i64);
        let start = self.end - self.data.len() as i64 / 2;
        if at > start {
            self.data.drain(..(at - start) as usize * 2);
        }
        out.clear();
        out.extend(self.data.drain(..BLOCK * 2));
    }
}

// ---------------------------------------------------------------------------------------------
// Capture

enum Input {
    Speakers,
    Mic(MicChoice),
    /// Sound of one process and its children, or everything except it.
    Process { pid: u32, only: bool },
}

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    device: String,
    /// How far this stream's timestamps lie in the future (as a negative number).
    ahead: i64,
}

struct Source {
    input: Input,
    stream: Option<Stream>,
    line: Timeline,
    next_check: i64,
    scratch: Vec<i16>,
}

const FORMAT: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: WAVE_FORMAT_PCM as u16,
    nChannels: 2,
    nSamplesPerSec: AUDIO_RATE as u32,
    nAvgBytesPerSec: AUDIO_RATE as u32 * 4,
    nBlockAlign: 4,
    wBitsPerSample: 16,
    cbSize: 0,
};

impl Source {
    fn new(input: Input, start: i64) -> Source {
        Source { input, stream: None, line: Timeline::new(start), next_check: 0, scratch: Vec::new() }
    }

    /// Opens the device, and follows Windows when the user plugs in a headset or switches output.
    fn check_device(&mut self, enumerator: &IMMDeviceEnumerator) {
        let now = crate::clock::now();
        if now < self.next_check {
            return;
        }
        self.next_check = now + 2 * SECOND;
        let opened = match &self.input {
            Input::Process { pid, only } => {
                if self.stream.is_some() {
                    return;
                }
                open_process(*pid, *only)
            }
            Input::Speakers | Input::Mic(_) => {
                let Ok(device) = self.find(enumerator) else {
                    self.stream = None;
                    return;
                };
                let id = device_id(&device);
                if self.stream.as_ref().is_some_and(|s| s.device == id) {
                    return;
                }
                open_device(&device, matches!(self.input, Input::Speakers), id)
            }
        };
        self.stream = opened.ok();
    }

    fn find(&self, e: &IMMDeviceEnumerator) -> Result<IMMDevice> {
        unsafe {
            Ok(match &self.input {
                Input::Mic(MicChoice::Device(id)) => {
                    let id: Vec<u16> = id.encode_utf16().chain([0]).collect();
                    let d = e.GetDevice(PCWSTR(id.as_ptr()))?;
                    match d.GetState()? {
                        DEVICE_STATE_ACTIVE => d,
                        _ => e.GetDefaultAudioEndpoint(eCapture, eConsole)?,
                    }
                }
                Input::Mic(_) => e.GetDefaultAudioEndpoint(eCapture, eConsole)?,
                _ => e.GetDefaultAudioEndpoint(eRender, eConsole)?,
            })
        }
    }

    /// Moves everything the device has into the timeline.
    fn pump(&mut self, clock: &Clock, origin: i64) {
        let Some(s) = &mut self.stream else { return };
        let paused = clock.is_paused();
        let mut lost = false;
        unsafe {
            loop {
                match s.capture.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(_) => {
                        lost = true;
                        break;
                    }
                }
                let (mut p, mut frames, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0);
                if s.capture.GetBuffer(&mut p, &mut frames, &mut flags, None, Some(&mut time)).is_err() {
                    lost = true;
                    break;
                }
                if !paused && frames > 0 {
                    let n = frames as usize * 2;
                    self.scratch.clear();
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() {
                        self.scratch.resize(n, 0);
                    } else {
                        self.scratch.extend_from_slice(std::slice::from_raw_parts(p.cast::<i16>(), n));
                    }
                    let unreliable = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || time == 0;
                    let at = if unreliable {
                        self.line.end
                    } else {
                        // Speaker sound is stamped with the time it will be heard, which may be 200 ms
                        // away on a Bluetooth headset. It belongs to the picture at the moment it was
                        // mixed, and that is never in the future.
                        let time = time as i64;
                        let creep = frames as i64 / 100; // lets the estimate recover, 0.05 ms per second
                        s.ahead = (s.ahead + creep).min(crate::clock::now() - time).min(0);
                        grid(clock.map(time + s.ahead), origin)
                    };
                    self.line.push(&self.scratch, at);
                }
                let _ = s.capture.ReleaseBuffer(frames);
            }
        }
        if lost {
            self.stream = None;
            self.next_check = 0;
        }
    }
}

/// Timeline position in 48 kHz frames.
fn grid(t: i64, origin: i64) -> i64 {
    (t - origin) * AUDIO_RATE / SECOND
}

fn device_id(d: &IMMDevice) -> String {
    unsafe {
        d.GetId().map_or(String::new(), |p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0.cast()));
            s
        })
    }
}

fn open_device(device: &IMMDevice, loopback: bool, id: String) -> Result<Stream> {
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ctx("opening the audio device")?;
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if loopback {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        start(client, flags, id)
    }
}

unsafe fn start(client: IAudioClient, flags: u32, device: String) -> Result<Stream> {
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 300 * MILLI, 0, &FORMAT, None).ctx("opening the audio device")?;
    let capture: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    Ok(Stream { client, capture, device, ahead: 0 })
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(HANDLE);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        unsafe { SetEvent(self.0) }
    }
}

/// Per-process sound. Needs Windows 10 2004 or newer; older versions return an error here.
fn open_process(pid: u32, only: bool) -> Result<Stream> {
    unsafe {
        let mode = if only { PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE } else { PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE };
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: mode },
            },
        };
        // The blob points at our own memory, so Windows must not free it.
        let mut prop = ManuallyDrop::new(PROPVARIANT::default());
        let inner = &mut *prop.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB { cbSize: size_of_val(&params) as u32, pBlobData: (&raw mut params).cast() };

        let done = CreateEventW(None, false, false, None)?;
        let handler: IActivateAudioInterfaceCompletionHandler = Activated(done).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*prop), &handler);
        let waited = op.is_ok() && WaitForSingleObject(done, 2000).0 == 0;
        let op = op.ctx("recording one app's sound")?;
        if !waited {
            return Err(Error::new("Recording one app's sound took too long to start"));
        }
        let _ = CloseHandle(done);
        let (mut hr, mut unk) = (windows::core::HRESULT(0), None);
        op.GetActivateResult(&mut hr, &mut unk)?;
        hr.ok().ctx("recording one app's sound")?;
        let client: IAudioClient = unk.ok_or_else(|| Error::new("No audio client"))?.cast()?;
        start(client, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, String::new())
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ctx("looking for audio devices") }
}

/// Microphones as (id, name).
pub fn microphones() -> Result<Vec<(String, String)>> {
    unsafe {
        let list = enumerator()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..list.GetCount()? {
            let d = list.Item(i)?;
            let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
            out.push((device_id(&d), name));
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------------------------
// AAC

const CLSID_AAC_ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);

pub struct AacEncoder {
    mft: IMFTransform,
    out_size: u32,
}

impl AacEncoder {
    pub fn new(kbps: u32) -> Result<AacEncoder> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&CLSID_AAC_ENCODER, None, CLSCTX_INPROC_SERVER)
                .ctx("Windows' audio encoder is missing. On Windows N editions, install the Media Feature Pack")?;
            let make = |format: &GUID, bytes: u32| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, format)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Ok(t)
            };
            mft.SetOutputType(0, &make(&MFAudioFormat_AAC, kbps * 125)?, 0).ctx("setting up audio encoding")?;
            let input = make(&MFAudioFormat_PCM, AUDIO_RATE as u32 * 4)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            mft.SetInputType(0, &input, 0).ctx("setting up audio encoding")?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            let out_size = mft.GetOutputStreamInfo(0)?.cbSize.max(8192);
            Ok(AacEncoder { mft, out_size })
        }
    }

    /// Encodes one block of 1024 stereo frames. `sink` receives each finished packet.
    pub fn encode(&mut self, pcm: &[i16], pts: i64, mut sink: impl FnMut(&[u8], i64)) -> Result<()> {
        unsafe {
            let bytes = size_of_val(pcm);
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut p = std::ptr::null_mut();
            buffer.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr().cast(), p, bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(AAC_FRAME * SECOND / AUDIO_RATE)?;
            self.mft.ProcessInput(0, &sample, 0).ctx("encoding audio")?;
            loop {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(self.out_size)?)?;
                let mut out = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(s)), ..Default::default() }];
                let mut status = 0;
                let r = self.mft.ProcessOutput(0, &mut out, &mut status);
                let [o] = out;
                let s = ManuallyDrop::into_inner(o.pSample).unwrap();
                drop(ManuallyDrop::into_inner(o.pEvents));
                match r {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    r => r.ctx("encoding audio")?,
                }
                let b = s.ConvertToContiguousBuffer()?;
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n))?;
                sink(std::slice::from_raw_parts(p, n as usize), s.GetSampleTime()?);
                b.Unlock()?;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Mixing

fn mix(into: &mut [i16], add: &[i16]) {
    for (a, b) in into.iter_mut().zip(add) {
        *a = a.saturating_add(*b);
    }
}

fn amplify(pcm: &mut [i16], gain: f32) {
    if gain != 1.0 {
        pcm.iter_mut().for_each(|s| *s = (*s as f32 * gain).clamp(-32768.0, 32767.0) as i16);
    }
}

/// Controls the running audio thread.
#[derive(Default)]
pub struct AudioControl {
    pub mic_muted: AtomicBool,
    /// Audio is complete up to this time.
    pub done: AtomicI64,
}

/// Captures and encodes until `stop`. `sink` receives (container track, packet, time).
pub fn run(s: &AudioSettings, clock: &Clock, ctl: &AudioControl, stop: &AtomicBool, mut sink: impl FnMut(u8, &[u8], i64)) -> Result<()> {
    let devices = enumerator()?;
    let origin = clock.now();
    // The first source and the microphone make up the mixed track.
    let inputs = match s.sound {
        Sound::Everything => vec![Input::Speakers],
        Sound::Game(pid) => vec![Input::Process { pid, only: true }],
        Sound::Separate(pid) => vec![Input::Speakers, Input::Process { pid, only: true }, Input::Process { pid, only: false }],
    };
    let mut sources: Vec<Source> = inputs.into_iter().map(|i| Source::new(i, 0)).collect();
    let mic = (s.mic != MicChoice::Off).then(|| {
        sources.push(Source::new(Input::Mic(s.mic.clone()), 0));
        sources.len() - 1
    });
    let tracks = track_names(s).len();
    let mut encoders = (0..tracks).map(|_| AacEncoder::new(160)).collect::<Result<Vec<_>>>()?;
    let mut blocks: Vec<Vec<i16>> = vec![Vec::new(); sources.len()];
    let mut mixed = Vec::new();
    let mut next = 0i64;

    while !stop.load(Relaxed) {
        clock.beat();
        for src in &mut sources {
            src.check_device(&devices);
            src.pump(clock, origin);
        }
        let ready = grid(clock.now() - LATENCY, origin);
        while next + BLOCK as i64 <= ready {
            for (src, block) in sources.iter_mut().zip(&mut blocks) {
                src.line.take(next, block);
            }
            if let Some(m) = mic {
                if ctl.mic_muted.load(Relaxed) {
                    blocks[m].fill(0);
                }
                amplify(&mut blocks[m], s.mic_gain);
            }
            let pts = origin + next * SECOND / AUDIO_RATE;
            mixed.clone_from(&blocks[0]);
            if let Some(m) = mic {
                mix(&mut mixed, &blocks[m]);
            }
            let parts = if matches!(s.sound, Sound::Separate(_)) { &blocks[1..] } else { &blocks[..] };
            let all = std::iter::once(&mixed).chain(parts);
            for (t, (enc, pcm)) in encoders.iter_mut().zip(all).enumerate() {
                enc.encode(pcm, pts, |data, pts| sink(t as u8 + 1, data, pts))?;
            }
            next += BLOCK as i64;
            ctl.done.store(origin + next * SECOND / AUDIO_RATE, Relaxed);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(n: usize, v: i16) -> Vec<i16> {
        vec![v; n * 2]
    }

    #[test]
    fn missing_sound_becomes_silence_of_the_right_length() {
        let mut t = Timeline::new(0);
        t.push(&frames(1000, 1), 0);
        t.push(&frames(3000, 2), 10_000);
        assert_eq!(t.end, 13_000);
        assert_eq!(t.data[999 * 2], 1);
        assert_eq!(t.data[5000 * 2], 0);
        assert_eq!(t.data[10_000 * 2], 2);
    }

    #[test]
    fn late_sound_does_not_push_the_rest_back() {
        let mut t = Timeline::new(0);
        let mut block = Vec::new();
        for i in 0..4 {
            t.take(i * BLOCK as i64, &mut block); // 4096 frames of silence were already used
        }
        t.push(&frames(5000, 3), 0);
        assert_eq!(t.end, 5000, "only the part that is still useful is kept");
    }

    #[test]
    fn sound_after_silence_is_placed_exactly() {
        let mut t = Timeline::new(0);
        let mut block = Vec::new();
        t.take(0, &mut block);
        t.push(&frames(100, 5), 1024 + 700); // 15 ms later, less than the jitter allowance
        assert_eq!(t.data[699 * 2], 0);
        assert_eq!(t.data[700 * 2], 5);
    }

    #[test]
    fn small_jitter_is_ignored_but_drift_is_corrected() {
        let mut t = Timeline::new(0);
        // A device clock that runs 0.01 % slow delivers its packets later and later.
        let mut sent = 0i64;
        for _ in 0..60_000 {
            t.push(&frames(480, 1), sent + sent / 10_000);
            sent += 480;
        }
        let ideal = sent + sent / 10_000;
        assert!((t.end - ideal).abs() < AUDIO_RATE / 200, "10 minutes later still within 5 ms: {}", t.end - ideal);
    }

    #[test]
    fn mixing_never_wraps_around() {
        let mut a = [30_000, -30_000];
        mix(&mut a, &[10_000, -10_000]);
        assert_eq!(a, [i16::MAX, i16::MIN]);
    }

    #[test]
    fn track_layout() {
        let names = |sound, mic| track_names(&AudioSettings { sound, mic, mic_gain: 1.0 });
        assert_eq!(names(Sound::Everything, MicChoice::Off), ["Computer sound"]);
        assert_eq!(names(Sound::Everything, MicChoice::Default), ["Everything", "Computer sound", "Microphone"]);
        assert_eq!(names(Sound::Game(1), MicChoice::Off), ["Game"]);
        assert_eq!(names(Sound::Game(1), MicChoice::Default), ["Everything", "Game", "Microphone"]);
        assert_eq!(names(Sound::Separate(1), MicChoice::Off), ["Everything", "Game", "Other apps"]);
        assert_eq!(names(Sound::Separate(1), MicChoice::Default), ["Everything", "Game", "Other apps", "Microphone"]);
    }
}
