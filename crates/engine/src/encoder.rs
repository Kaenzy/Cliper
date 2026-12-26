//! H.264 encoding through Media Foundation, which reaches the hardware encoders of Intel, NVIDIA
//! and AMD with one API. Windows' own software encoder is the last resort.

use crate::gpu::Gpu;
use crate::{Context, Error, Result};
use std::mem::ManuallyDrop;
use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_UI4};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Average and peak bits per second. The peak is what keeps fast camera movement clean.
    pub mean: u32,
    pub peak: u32,
}

const INTEL: u32 = 0x8086;

/// An encoder Windows offers for one graphics adapter.
pub struct Choice {
    activate: IMFActivate,
    pub name: String,
    pub hardware: bool,
}

/// Lists H.264 encoders for this adapter, best first.
pub fn choices(gpu: &Gpu, software: bool) -> Vec<Choice> {
    let mut out = Vec::new();
    unsafe {
        let mut attrs = None;
        if MFCreateAttributes(&mut attrs, 1).is_err() {
            return out;
        }
        let attrs = attrs.unwrap();
        let luid = std::slice::from_raw_parts((&raw const gpu.adapter.luid).cast::<u8>(), 8);
        let _ = attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, luid);
        let vendor = format!("VEN_{:04X}", gpu.adapter.vendor);
        for a in enumerate(MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(&attrs)) {
            // Some systems ignore the adapter filter and list every encoder in the machine.
            let v = text(&a, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute);
            if v.is_empty() || v.eq_ignore_ascii_case(&vendor) {
                out.push(Choice { name: text(&a, &MFT_FRIENDLY_NAME_Attribute), activate: a, hardware: true });
            }
        }
        if software {
            for a in enumerate(MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, None) {
                out.push(Choice { name: format!("{} (software)", text(&a, &MFT_FRIENDLY_NAME_Attribute)), activate: a, hardware: false });
            }
        }
    }
    out
}

unsafe fn enumerate(flags: MFT_ENUM_FLAG, attrs: Option<&IMFAttributes>) -> Vec<IMFActivate> {
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
    let (mut list, mut n) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0);
    if MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, Some(&input), Some(&output), attrs, &mut list, &mut n).is_err() || list.is_null() {
        return Vec::new();
    }
    let out = (0..n as usize).filter_map(|i| list.add(i).read()).collect();
    CoTaskMemFree(Some(list.cast()));
    out
}

unsafe fn text(a: &IMFActivate, key: &GUID) -> String {
    let (mut p, mut n) = (PWSTR::null(), 0);
    if a.GetAllocatedString(key, &mut p, &mut n).is_err() {
        return String::new();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0.cast()));
    s
}

fn variant(vt: windows::Win32::System::Variant::VARENUM, set: impl FnOnce(&mut windows::Win32::System::Variant::VARIANT_0_0_0)) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = vt;
        set(&mut inner.Anonymous);
    }
    v
}

fn number(n: u32) -> VARIANT {
    variant(VT_UI4, |v| v.ulVal = n)
}

fn flag(on: bool) -> VARIANT {
    variant(VT_BOOL, |v| v.boolVal = VARIANT_BOOL::from(on))
}

fn pack(hi: u32, lo: u32) -> u64 {
    (hi as u64) << 32 | lo as u64
}

/// A finished video packet: NAL units with 4-byte lengths, as MP4 stores them.
pub struct Packet<'a> {
    pub data: &'a [u8],
    pub pts: i64,
    pub key: bool,
}

/// A frame the encoder is ready to receive.
pub struct Frame {
    pub sample: IMFSample,
    pub texture: ID3D11Texture2D,
    pub slice: u32,
}

pub struct VideoEncoder {
    mft: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    codec: Option<ICodecAPI>,
    pool: IMFVideoSampleAllocatorEx,
    activate: IMFActivate,
    wanted: u32,
    can_force_key: bool,
    pub name: String,
    pub hardware: bool,
    pub settings: Settings,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    buf: Vec<u8>,
}

impl VideoEncoder {
    /// Opens the first encoder that accepts these settings, passing over the names in `skip`.
    pub fn open(gpu: &Gpu, s: Settings, software: bool, skip: &[String]) -> Result<VideoEncoder> {
        let mut first = None;
        // Drivers differ in what they accept. If one refuses the tuning, its defaults still work.
        for tuned in [true, false] {
            for c in choices(gpu, software) {
                if (software && c.hardware) || skip.contains(&c.name) {
                    continue;
                }
                match Self::start(gpu, s, c, tuned) {
                    Ok(e) => return Ok(e),
                    Err(e) => first = first.or(Some(e)),
                }
            }
        }
        Err(first.unwrap_or_else(|| Error::new("no video encoder found on this graphics chip")))
    }

    fn start(gpu: &Gpu, s: Settings, c: Choice, tuned: bool) -> Result<VideoEncoder> {
        unsafe {
            let step = |what: &str| format!("{} ({what})", c.name);
            let mft: IMFTransform = c.activate.ActivateObject().ctx(&step("start"))?;
            if let Ok(a) = mft.GetAttributes() {
                let _ = a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
                let _ = a.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            if c.hardware {
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager.as_raw() as usize).ctx(&step("graphics device"))?;
            }
            let codec = mft.cast::<ICodecAPI>().ok();
            let set = |key: &GUID, v: VARIANT| codec.as_ref().is_some_and(|c| c.SetValue(key, &v).is_ok());
            let can_force_key = codec.as_ref().is_some_and(|c| c.IsSupported(&CODECAPI_AVEncVideoForceKeyFrame).is_ok());
            let configure = || {
                // The average keeps files reasonable; the peak lets fast scenes use what they need.
                if !set(&CODECAPI_AVEncCommonRateControlMode, number(eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32)) {
                    set(&CODECAPI_AVEncCommonRateControlMode, number(eAVEncCommonRateControlMode_CBR.0 as u32));
                }
                set(&CODECAPI_AVEncCommonMeanBitRate, number(s.mean));
                set(&CODECAPI_AVEncCommonMaxBitRate, number(s.peak));
                // One second of data. AMD encoders fall apart with buffers of about 50 Mbit and up,
                // hence the limit.
                set(&CODECAPI_AVEncCommonBufferSize, number(s.mean.min(40_000_000)));
                // Keyframes are requested once per second of real time. The fixed distance is only a
                // safety net then, because skipped frames would otherwise stretch it.
                set(&CODECAPI_AVEncMPVGOPSize, number(if can_force_key { s.fps * 2 } else { s.fps }));
                if !tuned {
                    return;
                }
                // Fastest mode. With these bitrates, the slowest one gains under 0.5 of 100 VMAF
                // points but keeps the encoder two to four times as busy.
                set(&CODECAPI_AVEncCommonQualityVsSpeed, number(0));
                set(&CODECAPI_AVEncMPVDefaultBPictureCount, number(0));
                set(&CODECAPI_AVEncH264CABACEnable, flag(true));
                set(&CODECAPI_AVLowLatencyMode, flag(true));
                if gpu.adapter.vendor == INTEL && c.hardware {
                    // Intel wants to be told that there is just one layer. NVIDIA refuses to start
                    // when told the same.
                    set(&CODECAPI_AVEncVideoTemporalLayerCount, number(1));
                }
            };
            configure();
            let mut result = Ok(());
            // Phones and TVs accept level 4.2 more widely than what drivers pick by themselves. The
            // other attempts are for larger screens and for very old chips.
            let level = tuned && s.width * s.height * s.fps <= 1920 * 1088 * 60 && s.peak <= 62_500_000;
            let attempts = [(eAVEncH264VProfile_High, level), (eAVEncH264VProfile_High, false), (eAVEncH264VProfile_Main, false)];
            for (profile, level) in attempts {
                let out = media_type(s, &MFVideoFormat_H264)?;
                out.SetUINT32(&MF_MT_AVG_BITRATE, s.mean)?;
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, profile.0 as u32)?;
                if level {
                    out.SetUINT32(&MF_MT_MPEG2_LEVEL, eAVEncH264VLevel4_2.0 as u32)?;
                }
                result = mft.SetOutputType(0, &out, 0);
                if result.is_ok() {
                    break;
                }
            }
            result.ctx(&step("output format"))?;
            let input = media_type(s, &MFVideoFormat_NV12)?;
            mft.SetInputType(0, &input, 0).ctx(&step("input format"))?;
            // Some drivers reset their options when the format is set.
            configure();

            let pool = frame_pool(gpu, &input)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).ctx(&step("begin"))?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).ctx(&step("begin"))?;
            Ok(VideoEncoder {
                events: if c.hardware { Some(mft.cast().ctx(&step("events"))?) } else { None },
                mft,
                codec,
                pool,
                activate: c.activate,
                wanted: if c.hardware { 0 } else { 1 },
                can_force_key,
                name: c.name,
                hardware: c.hardware,
                settings: s,
                sps: Vec::new(),
                pps: Vec::new(),
                buf: Vec::new(),
            })
        }
    }

    /// Collects finished packets. Never waits.
    pub fn poll(&mut self, mut sink: impl FnMut(&[u8], &[u8], Packet)) -> Result<()> {
        let Some(events) = self.events.clone() else { return Ok(()) };
        loop {
            let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                r => r.ctx("the video encoder stopped")?,
            };
            unsafe { event.GetStatus()?.ok().ctx("the video encoder stopped")? };
            let kind = unsafe { event.GetType()? } as i32;
            if kind == METransformNeedInput.0 {
                self.wanted += 1;
            } else if kind == METransformHaveOutput.0 {
                self.take_output(&mut sink)?;
            }
        }
    }

    /// A free frame to draw into, or `None` if the encoder is still busy. A busy encoder means a
    /// skipped frame in the clip, never a wait for the game.
    pub fn frame(&self) -> Result<Option<Frame>> {
        if self.wanted == 0 {
            return Ok(None);
        }
        unsafe {
            let sample = match self.pool.AllocateSample() {
                Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(None),
                r => r.ctx("getting a video frame")?,
            };
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut texture: Option<ID3D11Texture2D> = None;
            buffer.GetResource(&ID3D11Texture2D::IID, (&raw mut texture).cast())?;
            Ok(Some(Frame { sample, texture: texture.unwrap(), slice: buffer.GetSubresourceIndex()? }))
        }
    }

    pub fn submit(&mut self, f: &Frame, pts: i64, key: bool, mut sink: impl FnMut(&[u8], &[u8], Packet)) -> Result<()> {
        unsafe {
            f.sample.SetSampleTime(pts)?;
            f.sample.SetSampleDuration(crate::clock::SECOND / self.settings.fps as i64)?;
            if key && self.can_force_key {
                if let Some(c) = &self.codec {
                    let _ = c.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &number(1));
                }
            }
            self.mft.ProcessInput(0, &f.sample, 0).ctx("sending a frame to the video encoder")?;
        }
        if self.events.is_some() {
            self.wanted -= 1;
        } else {
            while self.take_output(&mut sink)? {}
        }
        Ok(())
    }

    fn take_output(&mut self, sink: &mut impl FnMut(&[u8], &[u8], Packet)) -> Result<bool> {
        unsafe {
            let info = self.mft.GetOutputStreamInfo(0)?;
            let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
            let mut out = [MFT_OUTPUT_DATA_BUFFER::default()];
            if !provides {
                let s = MFCreateSample()?;
                s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 20))?)?;
                out[0].pSample = ManuallyDrop::new(Some(s));
            }
            let mut status = 0;
            let r = self.mft.ProcessOutput(0, &mut out, &mut status);
            let [o] = out;
            let sample = ManuallyDrop::into_inner(o.pSample);
            drop(ManuallyDrop::into_inner(o.pEvents));
            match r {
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let t = self.mft.GetOutputAvailableType(0, 0)?;
                    self.mft.SetOutputType(0, &t, 0)?;
                    return Ok(true);
                }
                r => r.ctx("the video encoder failed")?,
            }
            // Intel's encoder sometimes announces output and then has none.
            let Some(sample) = sample else { return Ok(false) };
            let pts = sample.GetSampleTime()?;
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut p, None, Some(&mut n))?;
            let key = split(std::slice::from_raw_parts(p, n as usize), &mut self.buf, &mut self.sps, &mut self.pps);
            buffer.Unlock()?;
            if key && self.sps.is_empty() {
                self.read_header()?;
            }
            if !self.buf.is_empty() {
                sink(&self.sps, &self.pps, Packet { data: &self.buf, pts, key });
            }
            Ok(true)
        }
    }

    /// For encoders that announce their parameters in the format instead of the stream.
    unsafe fn read_header(&mut self) -> Result<()> {
        let t = self.mft.GetOutputCurrentType(0)?;
        let n = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ctx("the video encoder sent no header")?;
        let mut blob = vec![0; n as usize];
        t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None)?;
        split(&blob, &mut Vec::new(), &mut self.sps, &mut self.pps);
        Ok(())
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.pool.UninitializeSampleAllocator();
            let _ = self.activate.ShutdownObject();
        }
    }
}

unsafe fn media_type(s: Settings, format: &GUID) -> Result<IMFMediaType> {
    let t = MFCreateMediaType()?;
    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    t.SetGUID(&MF_MT_SUBTYPE, format)?;
    t.SetUINT64(&MF_MT_FRAME_SIZE, pack(s.width, s.height))?;
    t.SetUINT64(&MF_MT_FRAME_RATE, pack(s.fps, 1))?;
    t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
    t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
    t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
    t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    Ok(t)
}

/// Reusable GPU frames. A frame returns to the pool by itself when the encoder releases it.
unsafe fn frame_pool(gpu: &Gpu, format: &IMFMediaType) -> Result<IMFVideoSampleAllocatorEx> {
    let mut last = Error::new("Could not create video frames");
    // Encoders prefer textures marked for them, but not every driver can also draw into those.
    for bind in [D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0, D3D11_BIND_RENDER_TARGET.0] {
        let mut pool: Option<IMFVideoSampleAllocatorEx> = None;
        MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, (&raw mut pool).cast())?;
        let pool = pool.unwrap();
        pool.SetDirectXManager(&gpu.manager)?;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 2)?;
        let attrs = attrs.unwrap();
        attrs.SetUINT32(&MF_SA_D3D11_BINDFLAGS, bind as u32)?;
        attrs.SetUINT32(&MF_SA_D3D11_USAGE, 0)?;
        match pool.InitializeSampleAllocatorEx(4, 10, &attrs, format) {
            Ok(()) => return Ok(pool),
            Err(e) => last = Error::from(e),
        }
    }
    Err(last).ctx("creating video frames")
}

/// Turns an encoder packet (start codes) into MP4 form (lengths). Headers are kept aside, padding
/// is dropped. Returns whether the packet is a clean starting point.
fn split(src: &[u8], out: &mut Vec<u8>, sps: &mut Vec<u8>, pps: &mut Vec<u8>) -> bool {
    out.clear();
    out.reserve(src.len() + 16);
    let mut key = false;
    let mut at = next_start(src, 0);
    while let Some((_, body)) = at {
        let next = next_start(src, body);
        let mut nal = &src[body..next.map_or(src.len(), |(code, _)| code)];
        while let [rest @ .., 0] = nal {
            nal = rest;
        }
        if let Some(first) = nal.first() {
            match first & 0x1F {
                7 => nal.clone_into(sps),
                8 => nal.clone_into(pps),
                9 | 12 => {}
                kind => {
                    key |= kind == 5;
                    out.extend((nal.len() as u32).to_be_bytes());
                    out.extend_from_slice(nal);
                }
            }
        }
        at = next;
    }
    key
}

/// Position of the next start code and of the data behind it.
fn next_start(d: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 <= d.len() {
        if d[i + 2] > 1 {
            i += 3;
        } else if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            return Some((i, i + 3));
        } else {
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_start_codes_to_lengths() {
        let src = [
            0, 0, 0, 1, 9, 0x10, // delimiter
            0, 0, 0, 1, 0x67, 100, 0, 32, // SPS
            0, 0, 0, 1, 0x68, 0xEE, // PPS
            0, 0, 1, 0x65, 1, 2, 0, 3, // keyframe slice
            0, 0, 1, 0x65, 9, // second slice
            0, 0, 0, 1, 12, 0xFF, 0xFF, // padding
        ];
        let (mut out, mut sps, mut pps) = (Vec::new(), Vec::new(), Vec::new());
        assert!(split(&src, &mut out, &mut sps, &mut pps));
        assert_eq!(sps, [0x67, 100, 0, 32]);
        assert_eq!(pps, [0x68, 0xEE]);
        assert_eq!(out, [0, 0, 0, 5, 0x65, 1, 2, 0, 3, 0, 0, 0, 2, 0x65, 9]);
    }

    #[test]
    fn ordinary_frames_are_not_keyframes() {
        let mut out = Vec::new();
        assert!(!split(&[0, 0, 0, 1, 0x41, 7], &mut out, &mut Vec::new(), &mut Vec::new()));
        assert_eq!(out, [0, 0, 0, 2, 0x41, 7]);
    }
}
