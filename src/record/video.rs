//! Turns one screen into an MP4 stream: Windows.Graphics.Capture -> NV12 on the GPU -> hardware encoder.
//! Frames never leave the graphics card, and nothing is composed or previewed.
use crate::config::{Codec, Config};
use crate::record::audio::{self, Block, RATE, now};
use crate::record::card::{self, Card};
use crate::record::codec::Receiver;
use crate::record::hdr::{self, Light, Tone};
use crate::record::screens::{CHANGES, compositor, screens, used};
use crate::record::store::Cmd;
use crate::studio::{self, hide::Watcher, paint::Stage, tape};
use crate::ui::gfx::Rect;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_IGNORE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::*;
use windows::core::*;

const SECOND: i64 = 10_000_000;
const PUSH: u32 = 8;
/// Pictures Windows may prepare at once. One of them is always the newest that we keep.
const BUFFERS: i32 = 4;
/// How often a still picture is sent again. Windows' MP4 writer lets only about a third of a second
/// of sound pass per picture; with fewer pictures the sound falls behind and piles up in memory.
const REPEAT: i64 = SECOND / 10;

/// What to capture, and how it is controlled from outside.
pub struct Job {
    pub monitor: isize,
    /// Counted from 1.
    pub screen: u32,
    pub rect: RECT,
    pub refresh: u32,
    pub fps: u32,
    pub codec: Codec,
    pub cfg: Config,
    pub stop: Arc<AtomicBool>,
    /// Asks for a key frame as soon as possible, so that a recording can begin there.
    pub key: Arc<AtomicBool>,
    pub out: mpsc::Sender<Cmd>,
    /// What the layers react to. It must outlive the capture, as clips are finished after it.
    pub tape: Mutex<Option<Arc<tape::Live>>>,
}

/// Converts captured BGRA frames to the encoder's NV12 (BT.709, limited range).
struct Converter {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    ranges: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Converter {
    fn new(d: &ID3D11Device, c: &ID3D11DeviceContext, input: SizeInt32, out: (u32, u32), fps: u32) -> Result<Converter> {
        let (device, context): (ID3D11VideoDevice, ID3D11VideoContext1) = (d.cast()?, c.cast()?);
        let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.Width as u32,
            InputHeight: input.Height as u32,
            OutputFrameRate: rate,
            OutputWidth: out.0,
            OutputHeight: out.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        unsafe {
            let ranges = device.CreateVideoProcessorEnumerator(&desc)?;
            let processor = device.CreateVideoProcessor(&ranges, 0)?;
            context.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            Ok(Converter { device, context, ranges, processor })
        }
    }

    fn convert(&self, from: &ID3D11Texture2D, to: &ID3D11Texture2D, slice: u32) -> Result<()> {
        unsafe {
            let (mut input, mut output) = (None, None);
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            self.device.CreateVideoProcessorInputView(from, &self.ranges, &desc, Some(&mut input))?;
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2DArray: D3D11_TEX2D_ARRAY_VPOV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 },
                },
            };
            self.device.CreateVideoProcessorOutputView(to, &self.ranges, &desc, Some(&mut output))?;
            let mut stream =
                D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(input), ..Default::default() };
            let done = self.context.VideoProcessorBlt(&self.processor, &output.unwrap(), 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            done
        }
    }
}

fn ratio(hi: u32, lo: u32) -> u64 {
    (hi as u64) << 32 | lo as u64
}

struct Writer {
    /// Takes the sounds, and the pictures if it can.
    sink: IMFSinkWriter,
    /// Takes the pictures otherwise.
    apart: Option<IMFSinkWriter>,
    encoder: Option<ICodecAPI>,
    frames: IMFVideoSampleAllocatorEx,
    _manager: IMFDXGIDeviceManager,
}

impl Writer {
    fn new(
        out: mpsc::Sender<Cmd>,
        device: &ID3D11Device,
        (w, h): (u32, u32),
        fps: u32,
        (codec, quality): (Codec, u32),
        audio_tracks: usize,
    ) -> Result<Writer> {
        unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(device, token)?;

            let mut a = None;
            MFCreateAttributes(&mut a, 6)?;
            let a = a.unwrap();
            // Fragmented MP4 arrives piece by piece, while the recording goes on.
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_FMPEG4)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            a.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &manager)?;
            let sink = MFCreateSinkWriterFromURL(None, &crate::record::pipe::Pipe::create(out.clone()), &a)?;

            let video = |format: &GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, format)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, ratio(w, h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, ratio(fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, ratio(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
                Ok(t)
            };
            let made = video(&codec.format())?;
            if codec == Codec::H264 {
                made.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            // Required by the encoder; quality mode below decides the real size.
            made.SetUINT32(&MF_MT_AVG_BITRATE, 40_000_000)?;
            let mut apart = None;
            if codec != Codec::H264 {
                let receiver = Receiver { out, codec, size: (w, h), scale: fps * 1000, told: Default::default() };
                let receiver: IMFSampleGrabberSinkCallback2 = receiver.into();
                let activate = MFCreateSampleGrabberSinkActivate(&made, &receiver)?;
                activate.SetUINT32(&MF_SAMPLEGRABBERSINK_IGNORE_CLOCK, 1)?;
                apart = Some(MFCreateSinkWriterFromMediaSink(&activate.ActivateObject::<IMFMediaSink>()?, &a)?);
            }
            let pictures = apart.as_ref().unwrap_or(&sink);
            let v = if apart.is_some() { 0 } else { sink.AddStream(&made)? };
            let input = video(&MFVideoFormat_NV12)?;
            let mut enc = None;
            MFCreateAttributes(&mut enc, 4)?;
            let enc = enc.unwrap();
            enc.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32)?;
            enc.SetUINT32(&CODECAPI_AVEncCommonQuality, quality)?;
            // Only a fallback: `force_key` asks for them much sooner.
            enc.SetUINT32(&CODECAPI_AVEncMPVGOPSize, fps * 10)?;
            enc.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            pictures.SetInputMediaType(v, &input, &enc)?;

            for _ in 0..audio_tracks {
                let sound = |format: &GUID, bytes: u32| -> Result<IMFMediaType> {
                    let t = MFCreateMediaType()?;
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    t.SetGUID(&MF_MT_SUBTYPE, format)?;
                    t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
                    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                    Ok(t)
                };
                let i = sink.AddStream(&sound(&MFAudioFormat_AAC, 24_000)?)?;
                let pcm = sound(&MFAudioFormat_PCM, RATE as u32 * 4)?;
                pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                sink.SetInputMediaType(i, &pcm, None)?;
            }

            // Textures come back to this pool when the encoder is done with them.
            let mut p = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut p)?;
            let frames = IMFVideoSampleAllocatorEx::from_raw(p);
            frames.SetDirectXManager(&manager)?;
            let mut s = None;
            MFCreateAttributes(&mut s, 2)?;
            let s = s.unwrap();
            s.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32)?;
            s.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0 as u32)?;
            frames.InitializeSampleAllocatorEx(4, 16, &s, &input)?;
            sink.BeginWriting()?;
            if let Some(p) = &apart {
                p.BeginWriting()?;
            }
            let mut p = std::ptr::null_mut();
            let found = pictures.GetServiceForStream(v, &GUID::zeroed(), &ICodecAPI::IID, &mut p);
            let encoder = found.is_ok().then(|| ICodecAPI::from_raw(p));
            Ok(Writer { sink, apart, encoder, frames, _manager: manager })
        }
    }

    /// What the encoder calls itself, for the log.
    fn name(&self) -> String {
        let ask = || -> Result<String> {
            unsafe {
                let writer: IMFSinkWriterEx = self.apart.as_ref().unwrap_or(&self.sink).cast()?;
                for i in 0.. {
                    let (mut kind, mut found) = (GUID::zeroed(), None);
                    writer.GetTransformForStream(0, i, Some(&mut kind), &mut found)?;
                    if let (MFT_CATEGORY_VIDEO_ENCODER, Some(t)) = (kind, found) {
                        let (mut text, mut n) = (PWSTR::null(), 0);
                        t.GetAttributes()?.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut n)?;
                        let name = text.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(text.0 as _));
                        return Ok(name);
                    }
                }
            }
            Ok(String::new())
        };
        ask().unwrap_or_else(|_| "an encoder without a name".into())
    }

    /// Makes the next frame a key frame. Without support for this they come every ten seconds.
    fn force_key(&self) {
        if let Some(e) = &self.encoder {
            let _ = unsafe { e.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) };
        }
    }

    fn video(&self, s: &IMFSample, time: i64, duration: i64) -> Result<()> {
        unsafe {
            s.SetSampleTime(time)?;
            s.SetSampleDuration(duration)?;
            self.apart.as_ref().unwrap_or(&self.sink).WriteSample(0, s)
        }
    }

    fn audio(&self, b: &Block) -> Result<()> {
        for (i, pcm) in b.tracks.iter().enumerate() {
            unsafe {
                let len = pcm.len() * 2;
                let buf = MFCreateMemoryBuffer(len as u32)?;
                let mut p = std::ptr::null_mut();
                buf.Lock(&mut p, None, None)?;
                std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, p, len);
                buf.Unlock()?;
                buf.SetCurrentLength(len as u32)?;
                let s = MFCreateSample()?;
                s.AddBuffer(&buf)?;
                s.SetSampleTime(b.start * SECOND / RATE)?;
                s.SetSampleDuration(pcm.len() as i64 / 2 * SECOND / RATE)?;
                self.sink.WriteSample(i as u32 + self.apart.is_none() as u32, &s)?;
            }
        }
        Ok(())
    }
}

/// A second sample with the same picture as `s`.
fn repeat(s: &IMFSample) -> Result<IMFSample> {
    unsafe {
        let n = MFCreateSample()?;
        n.AddBuffer(&s.GetBufferByIndex(0)?)?;
        // Holding the original stops the pool from reusing its texture too early.
        n.SetUnknown(&GUID::from_u128(0x5b0c1f6e_2f0f_4f0e_9d6a_8c1d3f7a9b21), s)?;
        Ok(n)
    }
}

/// A box of the desktop as part of the picture of the screen at `screen`, if it is on it.
fn on_picture([left, top, right, bottom]: [i32; 4], screen: RECT, size: SizeInt32) -> Option<Rect> {
    let (w, h) = ((screen.right - screen.left).max(1) as f32, (screen.bottom - screen.top).max(1) as f32);
    let (sx, sy) = (size.Width as f32 / w, size.Height as f32 / h);
    let r =
        Rect::new((left - screen.left) as f32 * sx, (top - screen.top) as f32 * sy, (right - left) as f32 * sx, (bottom - top) as f32 * sy);
    let r = r.both(Rect::new(0.0, 0.0, size.Width as f32, size.Height as f32));
    (r.w > 0.0 && r.h > 0.0).then_some(r)
}

/// The screen to capture. `stop` is set when it goes away.
fn item(monitor: isize, stop: &Arc<AtomicBool>) -> Result<GraphicsCaptureItem> {
    let make = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = unsafe { make.CreateForMonitor(HMONITOR(monitor as _))? };
    let gone = stop.clone();
    item.Closed(&TypedEventHandler::new(move |_, _| {
        gone.store(true, Relaxed);
        Ok(())
    }))?;
    Ok(item)
}

/// Notices when no pictures come although the user does something on the screen, whatever the reason.
struct Quiet {
    /// Seconds in which the user did something, since the last picture.
    busy: u32,
    /// How many of them are too many. Doubles each time, as the picture may really stand still.
    patience: u32,
    /// The next picture only comes because the capture is new.
    anew: bool,
}

impl Quiet {
    const NEW: Quiet = Quiet { busy: 0, patience: 10, anew: false };

    /// Asked once a second. True when the capture should begin anew.
    fn look(&mut self, pictures: bool, used: bool) -> bool {
        if pictures && !std::mem::take(&mut self.anew) {
            *self = Quiet::NEW;
            return false;
        }
        self.busy += used as u32;
        let stuck = self.busy >= self.patience;
        if stuck {
            *self = Quiet { busy: 0, patience: (self.patience * 2).min(640), anew: true };
        }
        stuck
    }
}

/// Begins to take its pictures, `every` so often at most.
fn begin(
    dev: &IDirect3DDevice,
    item: &GraphicsCaptureItem,
    size: SizeInt32,
    format: DirectXPixelFormat,
    cursor: bool,
    every: i64,
) -> Result<(Direct3D11CaptureFramePool, GraphicsCaptureSession)> {
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(dev, format, BUFFERS, size)?;
    let session = pool.CreateCaptureSession(item)?;
    session.SetIsBorderRequired(false)?;
    session.SetIsCursorCaptureEnabled(cursor)?;
    session.SetMinUpdateInterval(TimeSpan { Duration: every })?;
    session.StartCapture()?;
    Ok((pool, session))
}

/// Captures until `stop` is set or the screen goes away.
pub fn run(job: &Job) -> Result<()> {
    let _ = wasapi::initialize_mta().ok();
    let audio_stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready) = mpsc::channel();
    let (t0_tx, t0_rx) = mpsc::channel();
    let (block_tx, blocks) = mpsc::channel();
    let sound = std::thread::spawn({
        let (cfg, stop) = (job.cfg.clone(), audio_stop.clone());
        move || audio::run(&cfg, stop, ready_tx, t0_rx, block_tx)
    });
    let result = capture(job, &audio_stop, ready, t0_tx, blocks);
    audio_stop.store(true, Relaxed);
    let _ = sound.join();
    result
}

fn capture(
    job: &Job,
    audio_stop: &AtomicBool,
    ready: mpsc::Receiver<usize>,
    t0_tx: mpsc::Sender<i64>,
    blocks: mpsc::Receiver<Block>,
) -> Result<()> {
    let Job { mut monitor, screen, mut rect, refresh, fps, codec, ref cfg, ref stop, ref key, ref out, .. } = *job;
    let pressed = now();
    unsafe {
        crate::record::screens::raise_gpu_priority();

        let mut drawn_by = (compositor(), CHANGES.load(Relaxed));
        let mut shown = item(monitor, stop)?;
        let mut size = shown.Size()?;
        let (w, h) = (size.Width as u32, size.Height as u32);
        let picture_size = if (1..h).contains(&cfg.height) { ((w * cfg.height / h) & !1, cfg.height & !1) } else { (w & !1, h & !1) };

        let tracks = ready.recv().unwrap_or(0);
        let make = |card: Option<&Card>| -> Result<_> {
            let (d, c) = card::device(card)?;
            // The encoder uses the device from its own threads.
            let _ = c.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let converter = Converter::new(&d, &c, size, picture_size, fps)?;
            let writer = Writer::new(out.clone(), &d, picture_size, fps, (codec, cfg.quality), tracks)?;
            Ok((d, c, converter, writer))
        };
        let chosen = card::find(&cfg.card);
        if chosen.is_none() && !cfg.card.is_empty() {
            crate::log(&format!("screen {screen}: no graphics card {}, taking any", cfg.card));
        }
        // A card that cannot do it must not cost the user the recording.
        let (d, c, mut converter, writer) = match make(chosen.as_ref()) {
            Err(e) if chosen.is_some() => {
                crate::log(&format!("screen {screen}: {} cannot record ({e}), taking any", cfg.card));
                make(None)?
            }
            made => made?,
        };
        let on = d.cast::<IDXGIDevice>()?;
        let card = String::from_utf16_lossy(&on.GetAdapter()?.GetDesc()?.Description);
        crate::log(&format!("screen {screen}: on {} with {}", card.trim_end_matches('\0'), writer.name()));
        let dev: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&on)?.cast()?;

        // Skipping refreshes we would not record is what keeps the game fast. One refresh of
        // slack makes sure every tick below still finds a new frame.
        let step = SECOND / fps as i64;
        let every = (step - SECOND / refresh.max(1) as i64 - 5000).max(10_000);
        let mut light = hdr::light(monitor);
        let toned = |light: Option<Light>, size: SizeInt32| {
            if let Some(l) = light {
                crate::log(&format!("screen {screen}: in HDR, white at {:.0} of {:.0} nits", l.white * 80.0, l.peak * 80.0));
            }
            light.map(|l| Tone::new(&d, (size.Width as u32, size.Height as u32), l)).transpose()
        };
        let mut tone = toned(light, size)?;
        let (mut pool, mut session) = begin(&dev, &shown, size, hdr::format(light), cfg.cursor, every)?;
        let mut next_check = 0;
        let (mut came, mut quiet, mut failing) = (false, Quiet::NEW, false);

        let mut t0 = None;
        // The stream stores durations, not times, so a frame is only written once the next one shows
        // how long it lasted. A guessed duration would slowly pull picture and sound apart. So would
        // durations that are not whole ticks of the stream's clock.
        let clock = |t: i64| {
            let rate = fps as i64 * 1000;
            ((t * rate + SECOND / 2) / SECOND * SECOND + rate / 2) / rate
        };
        // When the last key frame was, and whether the picture has changed since.
        let (mut last_key, mut changed) = (0, false);
        // Frames still to come after a key frame that somebody waits for. The encoder holds the
        // newest ones back, and a still screen would send no others to push them out.
        let mut push = 0;
        let mut pending: Option<(IMFSample, i64)> = None;
        let mut picture = None;
        let (mut written, mut dropped) = (0u64, 0u64);
        // For the log: when it last said how things go, what there was then, and the slowest round since.
        let (mut said, mut had, mut slowest) = (now(), (0, 0), 0);
        let origin = now();
        let mut tick = 0;
        // What is laid over the picture. As long as that is nothing, there is no stage.
        let mut set = studio::now();
        let mut changes = studio::changes();
        let mut watcher = (!set.hidden.is_empty()).then(|| Watcher::new(&set.hidden));
        let mut stage: Option<Stage> = None;
        let life = |set: &studio::Set| {
            let mine = set.apart && set.layers.iter().any(|l| l.on && l.apart() && l.screen == screen);
            mine.then(|| tape::open(&cfg.folder, cfg.replay_ram))
        };
        *job.tape.lock().unwrap() = life(&set);
        let mut covers = vec![];
        // The newest picture without anything on it.
        let mut plain: Option<Direct3D11CaptureFrame> = None;
        while !stop.load(Relaxed) {
            tick = tick.max((now() - origin) / step) + 1;
            std::thread::sleep(Duration::from_nanos((origin + tick * step - now()).max(0) as u64 * 100));

            let mut fresh = false;
            // Dark screens come and go, and show nothing.
            if now() > next_check && !crate::DARK.load(Relaxed) {
                next_check = now() + SECOND;
                let by = (compositor(), CHANGES.load(Relaxed));
                let stuck = quiet.look(std::mem::take(&mut came), used(&rect));
                let relit = hdr::light(monitor) != light;
                if stuck || relit || by.0.is_some() && by != drawn_by {
                    // Only the source of the pictures is new: the last minutes and the recording go on.
                    let anew = || -> Result<_> {
                        // Windows may know the same screen under another number by now.
                        let s = screens().into_iter().nth(screen as usize - 1).ok_or(Error::new(E_FAIL, "no such screen"))?;
                        let (light, i) = (hdr::light(s.monitor), item(s.monitor, stop)?);
                        Ok((
                            begin(&dev, &i, size, hdr::format(light), cfg.cursor, every)?,
                            i,
                            (s.monitor, s.rect),
                            light,
                            toned(light, size)?,
                        ))
                    };
                    match anew() {
                        Ok(new) => {
                            let _ = (plain.take().map(|f| f.Close()), session.Close(), pool.Close());
                            ((pool, session), shown, (monitor, rect), light, tone) = new;
                            let why = match stuck {
                                true => "no pictures came although the screen is used",
                                false if by.0 != drawn_by.0 => "Windows began to draw the desktop anew",
                                false if by != drawn_by => "the screens changed or were off",
                                false => "its HDR or brightness changed",
                            };
                            (drawn_by, failing) = (by, false);
                            crate::log(&format!("screen {screen}: captured anew, as {why}"));
                        }
                        // Tried every second, but told once.
                        Err(e) => {
                            if !std::mem::replace(&mut failing, true) {
                                crate::log(&format!("screen {screen}: not captured anew yet: {}", e.message()));
                            }
                        }
                    }
                }
            }
            let mut frame: Option<Direct3D11CaptureFrame> = None;
            while let Ok(f) = pool.TryGetNextFrame() {
                came = true;
                if let Some(old) = frame.replace(f) {
                    old.Close()?;
                }
            }
            if studio::changes() != changes {
                (changes, set) = (studio::changes(), studio::now());
                *job.tape.lock().unwrap() = life(&set);
                watcher = (!set.hidden.is_empty()).then(|| Watcher::new(&set.hidden));
                fresh = true;
            }
            let layers: Vec<&studio::Layer> =
                set.layers.iter().filter(|l| l.on && l.screen == screen && !(set.apart && l.apart())).collect();
            let time = origin + tick * step;
            if let Some(f) = frame {
                if let Some(old) = plain.take() {
                    old.Close()?;
                }
                let now_size = f.ContentSize()?;
                if now_size != size {
                    // shortcut: a game that changes resolution is stretched to the original size;
                    // add black bars if a different aspect ratio ever matters.
                    size = now_size;
                    f.Close()?;
                    pool.Recreate(&dev, hdr::format(light), BUFFERS, size)?;
                    tone = toned(light, size)?;
                    converter = Converter::new(&d, &c, size, picture_size, fps)?;
                    stage = None;
                } else {
                    plain = Some(f);
                    fresh = true;
                }
            }
            // After the picture was taken, so whatever it shows is known by now.
            let hidden: Vec<Rect> = watcher.iter_mut().flat_map(Watcher::look).filter_map(|b| on_picture(b, rect, size)).collect();
            fresh |= hidden != covers;
            covers = hidden;
            let mut next = None;
            if let Some(f) = plain.as_ref().filter(|_| fresh || layers.iter().any(|l| l.moves())) {
                if let Ok(sample) = writer.frames.AllocateSample() {
                    let mut from: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
                    if let Some(t) = &tone {
                        from = t.ordinary(&from)?;
                    }
                    if layers.is_empty() && covers.is_empty() {
                        stage = None;
                    } else {
                        let s = match &mut stage {
                            Some(s) => s,
                            None => stage.insert(Stage::new(&d, (size.Width as u32, size.Height as u32), D2D1_ALPHA_MODE_IGNORE)?),
                        };
                        s.compose(&from, &covers, &layers)?;
                        from = s.texture.clone();
                    }
                    let media = sample.GetBufferByIndex(0)?;
                    // The writer rejects buffers that claim to be empty, as pool textures do.
                    media.SetCurrentLength(media.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
                    let buffer: IMFDXGIBuffer = media.cast()?;
                    let mut p = std::ptr::null_mut();
                    buffer.GetResource(&ID3D11Texture2D::IID, &mut p)?;
                    let to = ID3D11Texture2D::from_raw(p);
                    converter.convert(&from, &to, buffer.GetSubresourceIndex()?)?;
                    picture = Some(sample.clone());
                    next = Some(sample);
                    written += 1;
                } else {
                    // Every texture is waiting in the encoder.
                    dropped += 1;
                }
            }
            let new = next.is_some();
            // A still screen costs nothing except this repeat, which keeps the stream going.
            if let (None, Some(p), Some((_, t))) = (&next, &picture, &pending)
                && (time - t >= REPEAT || push > 0 || key.load(Relaxed))
            {
                next = Some(repeat(p)?);
            }
            if let Some(n) = next {
                if let Some((s, t)) = pending.replace((n, time)) {
                    let start = t - t0.unwrap_or(t);
                    // Clips can only begin at key frames, but a still picture does not need many.
                    let due = start - last_key >= if changed { 2 * SECOND } else { 10 * SECOND };
                    let asked = key.swap(false, Relaxed);
                    if asked {
                        push = PUSH;
                    }
                    push = push.max(1) - 1;
                    if asked || due || push == 1 {
                        writer.force_key();
                        (last_key, changed) = (start, false);
                    }
                    writer.video(&s, clock(start), clock(start + time - t) - clock(start))?;
                } else {
                    t0 = Some(time);
                    crate::log(&format!(
                        "screen {screen}: started after {} ms, {}x{} at {fps} fps, {codec:?}, quality {}",
                        (time - pressed) / 10_000,
                        picture_size.0,
                        picture_size.1,
                        cfg.quality
                    ));
                    let _ = out.send(Cmd::Origin(time));
                    let _ = t0_tx.send(time);
                }
                changed |= new;
            }
            for b in blocks.try_iter() {
                writer.audio(&b)?;
            }
            slowest = slowest.max(now() - time);
            // Trouble is told within a minute. Otherwise a line now and then shows that pictures still come.
            let bad = dropped > had.1 || slowest > SECOND / 10;
            if now() - said > if bad { 60 } else { 600 } * SECOND {
                crate::log(&format!(
                    "screen {screen}: {} new pictures and {} lost in {} s, slowest round {} ms",
                    written - had.0,
                    dropped - had.1,
                    (now() - said) / SECOND,
                    slowest / 10_000
                ));
                (said, had, slowest) = (now(), (written, dropped), 0);
            }
        }
        if let (Some((s, t)), Some(start)) = (&pending, t0) {
            let t = t - start;
            writer.video(s, clock(t), clock((now() - start).max(t + step)) - clock(t))?;
        }
        audio_stop.store(true, Relaxed);
        drop(t0_tx);
        for b in blocks {
            writer.audio(&b)?;
        }
        session.Close()?;
        pool.Close()?;
        // Held until here: it is what tells that the screen went away.
        drop(shown);
        if t0.is_none() {
            // Stopped before the first picture: finishing an empty stream is an error.
            return Ok(());
        }
        crate::log(&format!("screen {screen}: stopped, {written} pictures, {dropped} lost"));
        if let Some(p) = &writer.apart {
            p.Finalize()?;
        }
        writer.sink.Finalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_that_pictures_stopped() {
        let mut q = Quiet::NEW;
        let mut seconds = |pictures: bool, used: bool, n: u32| (1..=n).filter(|_| q.look(pictures, used)).count();
        // A still screen that nobody touches, and one that shows what the user does.
        assert_eq!((seconds(false, false, 5000), seconds(true, true, 5000)), (0, 0));
        assert_eq!((seconds(false, true, 9), seconds(false, true, 1)), (0, 1));
        // The one picture of the new capture does not mean that it helped: 20, 40 and 80 seconds.
        assert_eq!((seconds(true, true, 1), seconds(false, true, 19), seconds(false, true, 120)), (0, 1, 2));
        // It works again, so the next time is noticed as soon as the first.
        assert_eq!((seconds(true, true, 2), seconds(false, true, 10)), (0, 1));
        // A picture that really stands still costs only a few new captures an hour.
        assert!(seconds(false, true, 100_000) < 170);
    }
}
