//! Synchronous libavcodec H.264 decode (Windows, Linux), loaded at run time: the counterpart of `decode::videotoolbox`.
//!
//! Contract: one access unit in, its picture out before the call returns, or the decoder retires itself and the pipeline falls back to openh264. Static dispatch, no boxing. Compiled on macOS too so `decode_bench` can compare: 2.5 ms per P-frame vs VideoToolbox 1.0 ms and openh264 5.2 ms on an Apple M5.
//!
//! Why libavcodec: Windows has no usable hardware path (3-4x slower than software), and `h264` is the fastest CPU decoder: 2.86 ms per frame vs openh264's 9.04 ms on the recorded Neon session, single-threaded.
//!
//! Why run-time loading: a build-time link needs FFmpeg development files on every machine that builds GazeDeck and binds to one FFmpeg major. Search order: `GAZEDECK_FFMPEG_DIR`, beside the executable, the loader path. Absent: the stream stays on openh264. Present: the footer's `scene_decoder_detail` records it. Only the fifteen entry points and the leading `AVPacket`/`AVFrame` fields are declared by hand (ABI-stable across `VERIFIED_LAVC_MAJORS`); the rest goes through `av_opt_set`.
//!
//! Zero delay: `threads = 1` (frame threading adds `threads - 1` frames of delay; slice threading does nothing on single-slice frames, measured). A picture-bearing unit yielding `EAGAIN` means reordering: the decoder retires ([`AuOutcome::Withheld`]) as VideoToolbox does.
//!
//! Grayscale: `AV_CODEC_FLAG_GRAY` skips chroma work without changing a luma byte, but only in a `--enable-gray` build (read from `avcodec_configuration()`, reported by [`AvDecoder::describe`]; `tools/ffmpeg-min/build.sh` builds one).
//!
//! `err_detect = explode` turns concealment of damaged slices into `AVERROR_INVALIDDATA`, handled like an openh264 error (re-arm the keyframe gate) instead of publishing a concealed frame.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::decode::backend::{AuError, AuOutcome};
use crate::rtsp::h264::START_CODE;
use crate::decode::{gray_rows_into_pool, FramePool};


/// libavcodec majors whose `AVPacket`/`AVFrame` leading fields match [`AVPacketHead`] and [`AVFrameHead`] (FFmpeg 4.x (58) to 9.x (63)), tried newest first. A newer major is refused: extend after reading its headers.
const VERIFIED_LAVC_MAJORS: [u32; 6] = [63, 62, 61, 60, 59, 58];
const LAVU_MAJOR_BEHIND: u32 = 2;

pub const FFMPEG_DIR_ENV: &str = "GAZEDECK_FFMPEG_DIR";
/// Legacy variable name. TODO: remove before release.
pub const LEGACY_FFMPEG_DIR_ENV: &str = "GAZEDECK_FFMPEG_DIR";

#[repr(C)]
struct AVCodec {
    _opaque: [u8; 0],
}
#[repr(C)]
struct AVCodecContext {
    _opaque: [u8; 0],
}

/// Leading fields of `AVPacket`; a view for writing `data`/`size`, never instantiated.
#[repr(C)]
struct AVPacketHead {
    buf: *mut c_void,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
    stream_index: c_int,
    flags: c_int,
}

/// Leading fields of `AVFrame`, a view over `av_frame_alloc`'s allocation.
#[repr(C)]
struct AVFrameHead {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *mut u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
}

const fn fferrtag(a: u8, b: u8, c: u8, d: u8) -> c_int {
    -((a as c_int) | ((b as c_int) << 8) | ((c as c_int) << 16) | ((d as c_int) << 24))
}
/// Damaged or reference-less slice data: the one code about the bytes, not the decoder.
const AVERROR_INVALIDDATA: c_int = fferrtag(b'I', b'N', b'D', b'A');
const AVERROR_PATCHWELCOME: c_int = fferrtag(b'P', b'A', b'W', b'E');
/// `AVERROR(EAGAIN)`: the C runtime's `EAGAIN` negated (11 on Windows CRTs and Linux, 35 on BSD).
#[cfg(any(windows, target_os = "linux"))]
const AVERROR_EAGAIN: c_int = -11;
#[cfg(not(any(windows, target_os = "linux")))]
const AVERROR_EAGAIN: c_int = -35;

const AV_LOG_QUIET: c_int = -8;

/// 8-bit formats with a `width x height` luma plane 0 at `linesize[0]`.
const LUMA_PLANE_FORMATS: [c_int; 7] = [0, 4, 5, 8, 12, 13, 14];


#[cfg(windows)]
mod dl {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn GetLastError() -> u32;
    }
    /// Resolve the library's own imports from its directory first (the default loader looks beside the executable and on `PATH` only).
    const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;

    pub fn file_name(stem: &str, major: u32) -> String {
        format!("{stem}-{major}.dll")
    }

    pub fn open(path: &Path, by_full_path: bool) -> Result<*mut c_void, String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let flags = if by_full_path { LOAD_WITH_ALTERED_SEARCH_PATH } else { 0 };
        // SAFETY: NUL-terminated wide string; null reserved handle.
        let h = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), flags) };
        if h.is_null() {
            // SAFETY: plain thread-local read.
            Err(format!("{} (Win32 error {})", path.display(), unsafe { GetLastError() }))
        } else {
            Ok(h)
        }
    }

    /// `name` carries its own trailing NUL.
    pub unsafe fn sym(handle: *mut c_void, name: &str) -> *mut c_void {
        GetProcAddress(handle, name.as_ptr())
    }
}

#[cfg(unix)]
mod dl {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[cfg_attr(target_os = "linux", link(name = "dl"))]
    extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }
    const RTLD_NOW: c_int = 2;

    pub fn file_name(stem: &str, major: u32) -> String {
        if cfg!(target_os = "macos") {
            format!("lib{stem}.{major}.dylib")
        } else {
            format!("lib{stem}.so.{major}")
        }
    }

    pub fn open(path: &Path, _by_full_path: bool) -> Result<*mut c_void, String> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        // SAFETY: NUL-terminated path.
        let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW) };
        if h.is_null() {
            // SAFETY: dlerror returns a static or thread-local string, or null.
            let why = unsafe {
                let e = dlerror();
                if e.is_null() { String::new() } else { CStr::from_ptr(e).to_string_lossy().into_owned() }
            };
            Err(format!("{}: {why}", path.display()))
        } else {
            Ok(h)
        }
    }

    pub unsafe fn sym(handle: *mut c_void, name: &str) -> *mut c_void {
        dlsym(handle, name.as_ptr().cast())
    }
}

struct Api {
    av_frame_alloc: unsafe extern "C" fn() -> *mut AVFrameHead,
    av_frame_free: unsafe extern "C" fn(*mut *mut AVFrameHead),
    av_frame_unref: unsafe extern "C" fn(*mut AVFrameHead),
    av_opt_set: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int) -> c_int,
    av_strerror: unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int,
    avcodec_find_decoder_by_name: unsafe extern "C" fn(*const c_char) -> *const AVCodec,
    avcodec_alloc_context3: unsafe extern "C" fn(*const AVCodec) -> *mut AVCodecContext,
    avcodec_free_context: unsafe extern "C" fn(*mut *mut AVCodecContext),
    avcodec_open2: unsafe extern "C" fn(*mut AVCodecContext, *const AVCodec, *mut *mut c_void) -> c_int,
    avcodec_send_packet: unsafe extern "C" fn(*mut AVCodecContext, *const AVPacketHead) -> c_int,
    avcodec_receive_frame: unsafe extern "C" fn(*mut AVCodecContext, *mut AVFrameHead) -> c_int,
    avcodec_flush_buffers: unsafe extern "C" fn(*mut AVCodecContext),
    av_packet_alloc: unsafe extern "C" fn() -> *mut AVPacketHead,
    av_packet_free: unsafe extern "C" fn(*mut *mut AVPacketHead),
    version: String,
    location: String,
    /// Built with `--enable-gray`, so `AV_CODEC_FLAG_GRAY` takes effect.
    gray_built: bool,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

fn api() -> Result<&'static Api, String> {
    API.get_or_init(Api::load).as_ref().map_err(Clone::clone)
}

/// Resolve one symbol into a function pointer of the field's type.
///
/// # Safety
/// `T` must be the `extern "C"` signature the library exports under `name`.
unsafe fn sym<T: Copy>(handle: *mut c_void, name: &str) -> Result<T, String> {
    debug_assert!(name.ends_with('\0'));
    assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<*mut c_void>());
    let p = dl::sym(handle, name);
    if p.is_null() {
        return Err(format!("symbol {} missing", name.trim_end_matches('\0')));
    }
    Ok(std::mem::transmute_copy::<*mut c_void, T>(&p))
}

impl Api {
    fn search_dirs() -> Vec<Option<PathBuf>> {
        let mut dirs: Vec<Option<PathBuf>> = Vec::with_capacity(3);
        let ffmpeg_env = std::env::var_os(FFMPEG_DIR_ENV)
            .or_else(|| {
                // TODO: remove with the legacy name.
                std::env::var_os(LEGACY_FFMPEG_DIR_ENV)
            })
            .filter(|d| !d.is_empty());
        if let Some(d) = ffmpeg_env {
            dirs.push(Some(PathBuf::from(d)));
        }
        if let Some(exe_dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
            if !dirs.iter().any(|d| d.as_deref() == Some(exe_dir.as_path())) {
                dirs.push(Some(exe_dir));
            }
        }
        dirs.push(None);
        dirs
    }

    fn load() -> Result<Api, String> {
        let mut tried: Vec<String> = Vec::new();
        for dir in Self::search_dirs() {
            for &major in &VERIFIED_LAVC_MAJORS {
                let lavu = dl::file_name("avutil", major - LAVU_MAJOR_BEHIND);
                let lavc = dl::file_name("avcodec", major);
                let (lavu_path, lavc_path, by_full_path) = match &dir {
                    Some(d) => (d.join(&lavu), d.join(&lavc), true),
                    None => (PathBuf::from(&lavu), PathBuf::from(&lavc), false),
                };
                if let Some(d) = &dir {
                    if !lavc_path.is_file() {
                        continue;
                    }
                    tried.push(lavc_path.display().to_string());
                    let _ = d;
                }
                // libavutil first: libavcodec imports it; a full-path load pins the pair to one directory.
                let lavu_h = match dl::open(&lavu_path, by_full_path) {
                    Ok(h) => h,
                    Err(e) => {
                        if dir.is_some() {
                            tried.push(e);
                        }
                        continue;
                    }
                };
                let lavc_h = match dl::open(&lavc_path, by_full_path) {
                    Ok(h) => h,
                    Err(e) => {
                        if dir.is_some() {
                            tried.push(e);
                        }
                        continue;
                    }
                };
                // SAFETY: the libraries are loaded; every signature below is the one FFmpeg has exported since 4.0.
                let api = unsafe { Self::bind(lavu_h, lavc_h, major, &dir) }?;
                return Ok(api);
            }
        }
        let looked = if tried.is_empty() {
            format!(
                "looked for {} in {FFMPEG_DIR_ENV}, beside the executable and on the loader path",
                dl::file_name("avcodec", VERIFIED_LAVC_MAJORS[0])
            )
        } else {
            format!("tried: {}", tried.join("; "))
        };
        Err(format!("no libavcodec ({}); {looked}", version_list()))
    }

    unsafe fn bind(lavu: *mut c_void, lavc: *mut c_void, major: u32, dir: &Option<PathBuf>) -> Result<Api, String> {
        let avcodec_version: unsafe extern "C" fn() -> c_uint = sym(lavc, "avcodec_version\0")?;
        let avutil_version: unsafe extern "C" fn() -> c_uint = sym(lavu, "avutil_version\0")?;
        let avcodec_configuration: unsafe extern "C" fn() -> *const c_char = sym(lavc, "avcodec_configuration\0")?;
        let av_log_set_level: unsafe extern "C" fn(c_int) = sym(lavu, "av_log_set_level\0")?;

        let v = avcodec_version();
        let (maj, min, mic) = (v >> 16, (v >> 8) & 0xFF, v & 0xFF);
        if maj != major {
            return Err(format!("{} reports libavcodec {maj}, not {major}", dl::file_name("avcodec", major)));
        }
        let u = avutil_version() >> 16;
        if u != major - LAVU_MAJOR_BEHIND {
            return Err(format!("libavcodec {maj} loaded beside libavutil {u}; expected {}", major - LAVU_MAJOR_BEHIND));
        }
        let configuration = {
            let p = avcodec_configuration();
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        // Quiet: libav's default log callback is a synchronous `fprintf(stderr)` on the decode thread; behind an unread stderr pipe it stalls decoding. `explode` already reports errors as return codes.
        av_log_set_level(AV_LOG_QUIET);

        Ok(Api {
            av_frame_alloc: sym(lavu, "av_frame_alloc\0")?,
            av_frame_free: sym(lavu, "av_frame_free\0")?,
            av_frame_unref: sym(lavu, "av_frame_unref\0")?,
            av_opt_set: sym(lavu, "av_opt_set\0")?,
            av_strerror: sym(lavu, "av_strerror\0")?,
            avcodec_find_decoder_by_name: sym(lavc, "avcodec_find_decoder_by_name\0")?,
            avcodec_alloc_context3: sym(lavc, "avcodec_alloc_context3\0")?,
            avcodec_free_context: sym(lavc, "avcodec_free_context\0")?,
            avcodec_open2: sym(lavc, "avcodec_open2\0")?,
            avcodec_send_packet: sym(lavc, "avcodec_send_packet\0")?,
            avcodec_receive_frame: sym(lavc, "avcodec_receive_frame\0")?,
            avcodec_flush_buffers: sym(lavc, "avcodec_flush_buffers\0")?,
            av_packet_alloc: sym(lavc, "av_packet_alloc\0")?,
            av_packet_free: sym(lavc, "av_packet_free\0")?,
            version: format!("{maj}.{min}.{mic}"),
            location: dir.as_ref().map_or_else(
                || "the loader's search path".to_owned(),
                |d| d.display().to_string(),
            ),
            gray_built: configuration.contains("--enable-gray"),
        })
    }

    fn strerror(&self, code: c_int) -> String {
        let mut buf = [0 as c_char; 128];
        // SAFETY: buffer of the stated size; av_strerror NUL-terminates.
        unsafe {
            if (self.av_strerror)(code, buf.as_mut_ptr(), buf.len()) == 0 {
                return CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
            }
        }
        format!("error {code}")
    }
}

fn version_list() -> String {
    let names: Vec<String> = VERIFIED_LAVC_MAJORS.iter().map(|m| dl::file_name("avcodec", *m)).collect();
    names.join(", ")
}

/// Whether a usable libavcodec is loadable (version and location on success). Cached for the process.
pub fn library() -> Result<String, String> {
    api().map(|a| format!("libavcodec {} from {}", a.version, a.location))
}


enum Raw {
    Picture(crate::decode::PooledBuffer, u32, u32),
    Nothing,
    /// Two pictures: the decoder released a unit it had kept (stream reordered).
    Extra,
}

pub struct AvDecoder {
    api: &'static Api,
    ctx: *mut AVCodecContext,
    frame: *mut AVFrameHead,
    pkt: *mut AVPacketHead,
    pool: FramePool,
    /// The access unit under construction, Annex B framed, reused. libavcodec copies the non-refcounted packet (~100 KB, a few µs against ms of decode).
    au: Vec<u8>,
    /// SPS then PPS, Annex B. Sent before the first access unit (and the first after a data error): `h264` refuses a slice-less packet, and in-band is the only ABI-stable alternative to `extradata`.
    params: Vec<u8>,
    primed: bool,
    /// Set after a withheld frame or session-level error; the pipeline replaces the decoder.
    retired: bool,
}

// Context, frame and packet belong to this value alone; it migrates between tokio workers between calls.
unsafe impl Send for AvDecoder {}

impl AvDecoder {
    /// Open a decoder for `sps`/`pps` (NAL bodies, no start codes). Fails when no libavcodec is loadable, it lacks `h264`, or it refuses the options.
    pub fn new(sps: &[u8], pps: &[u8], pool: FramePool) -> Result<Self, String> {
        if sps.is_empty() || pps.is_empty() {
            return Err("empty parameter set".into());
        }
        let api = api()?;
        // SAFETY: every call is on objects this function just created and
        // owns; failure paths free what was allocated.
        unsafe {
            let codec = (api.avcodec_find_decoder_by_name)(c"h264".as_ptr());
            if codec.is_null() {
                return Err(format!("libavcodec {} has no h264 decoder", api.version));
            }
            let mut ctx = (api.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 failed".into());
            }
            // One thread: frame threading adds delay, slice threading has nothing to do on single-slice frames.
            // `gray`: skip chroma (`--enable-gray` builds only). `explode`: report damaged slices.
            for (k, v) in [(c"threads", c"1"), (c"flags", c"+gray"), (c"err_detect", c"explode")] {
                let r = (api.av_opt_set)(ctx.cast(), k.as_ptr(), v.as_ptr(), 0);
                if r < 0 {
                    (api.avcodec_free_context)(&mut ctx);
                    return Err(format!(
                        "libavcodec refused {}={}: {}",
                        k.to_string_lossy(),
                        v.to_string_lossy(),
                        api.strerror(r)
                    ));
                }
            }
            let r = (api.avcodec_open2)(ctx, codec, std::ptr::null_mut());
            if r < 0 {
                (api.avcodec_free_context)(&mut ctx);
                return Err(format!("avcodec_open2: {}", api.strerror(r)));
            }
            let frame = (api.av_frame_alloc)();
            let pkt = (api.av_packet_alloc)();
            if frame.is_null() || pkt.is_null() {
                let mut f = frame;
                let mut p = pkt;
                (api.av_frame_free)(&mut f);
                (api.av_packet_free)(&mut p);
                (api.avcodec_free_context)(&mut ctx);
                return Err("av_frame_alloc/av_packet_alloc failed".into());
            }
            let mut params = Vec::with_capacity(2 * START_CODE.len() + sps.len() + pps.len());
            for ps in [sps, pps] {
                params.extend_from_slice(&START_CODE);
                params.extend_from_slice(ps);
            }
            Ok(Self {
                api,
                ctx,
                frame,
                pkt,
                pool,
                au: Vec::with_capacity(512 * 1024),
                params,
                primed: false,
                retired: false,
            })
        }
    }

    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "libavcodec {} from {}: h264, threads 1, gray {}, synchronous",
            self.api.version,
            self.api.location,
            if self.api.gray_built {
                "on"
            } else {
                "off (library built without --enable-gray; chroma still decoded)"
            }
        )
    }

    /// Append one VCL NAL (body, no start code); parameter sets and SEI do not belong here.
    #[inline]
    pub fn push_nal(&mut self, nal_body: &[u8]) {
        if self.retired {
            return;
        }
        if !self.primed && self.au.is_empty() {
            self.au.extend_from_slice(&self.params);
        }
        self.au.extend_from_slice(&START_CODE);
        self.au.extend_from_slice(nal_body);
    }

    #[inline]
    #[must_use]
    pub fn pending(&self) -> bool {
        !self.au.is_empty()
    }

    /// Drop the access unit under construction (upstream discontinuity).
    #[inline]
    pub fn discard_pending(&mut self) {
        self.au.clear();
    }

    /// Decode the accumulated access unit synchronously: the picture, or the news that the decoder kept it.
    pub fn decode_pending(&mut self) -> Result<AuOutcome, AuError> {
        if self.retired {
            return Err(AuError::Retired);
        }
        if self.au.is_empty() {
            return Ok(AuOutcome::NoFrame);
        }
        // SAFETY: `au` is non-empty and owned; see `decode_au`.
        let result = unsafe { self.decode_au() };
        self.au.clear();
        match result {
            Ok(Raw::Picture(buf, w, h)) => {
                self.primed = true;
                Ok(AuOutcome::Frame(buf, w, h))
            }
            // Only VCL NALs accumulate, so a unit with no picture is one the decoder is holding (reordering).
            Ok(Raw::Nothing | Raw::Extra) => {
                self.retired = true;
                Ok(AuOutcome::Withheld)
            }
            Err(e @ AuError::Data(_)) => {
                // As openh264: the caller re-arms the keyframe gate; the decoder restarts at the IDR with parameter sets in front, in case the damaged unit carried them.
                unsafe { (self.api.avcodec_flush_buffers)(self.ctx) };
                self.primed = false;
                Err(e)
            }
            Err(e) => {
                self.retired = true;
                Err(e)
            }
        }
    }

    /// Submit `au` and collect what comes back.
    ///
    /// # Safety
    /// `ctx`, `frame`, `pkt` are live allocations of the loaded library.
    unsafe fn decode_au(&mut self) -> Result<Raw, AuError> {
        let api = self.api;
        let pkt = self.pkt;
        (*pkt).data = self.au.as_mut_ptr();
        (*pkt).size = c_int::try_from(self.au.len()).map_err(|_| AuError::Session(AVERROR_INVALIDDATA))?;
        let sent = (api.avcodec_send_packet)(self.ctx, pkt);
        // Detach first: the packet must never outlive the call with a pointer into `au`.
        (*pkt).data = std::ptr::null_mut();
        (*pkt).size = 0;
        if sent < 0 {
            return Err(classify(sent));
        }

        let got = (api.avcodec_receive_frame)(self.ctx, self.frame);
        if got == AVERROR_EAGAIN {
            return Ok(Raw::Nothing);
        }
        if got < 0 {
            return Err(classify(got));
        }
        let picture = self.take_luma();
        (api.av_frame_unref)(self.frame);
        let picture = picture?;

        // One picture per unit; a second is a frame kept from an earlier call.
        let again = (api.avcodec_receive_frame)(self.ctx, self.frame);
        if again == 0 {
            (api.av_frame_unref)(self.frame);
            return Ok(Raw::Extra);
        }
        if again != AVERROR_EAGAIN {
            return Err(classify(again));
        }
        Ok(picture)
    }

    unsafe fn take_luma(&self) -> Result<Raw, AuError> {
        let f = &*self.frame;
        if !LUMA_PLANE_FORMATS.contains(&f.format) {
            return Err(AuError::Session(AVERROR_PATCHWELCOME));
        }
        let (Ok(w), Ok(h), Ok(stride)) = (
            usize::try_from(f.width),
            usize::try_from(f.height),
            usize::try_from(f.linesize[0]),
        ) else {
            return Err(AuError::Session(AVERROR_INVALIDDATA));
        };
        let base = f.data[0].cast_const();
        if w == 0 || h == 0 || stride < w || base.is_null() {
            return Err(AuError::Session(AVERROR_INVALIDDATA));
        }
        let plane = std::slice::from_raw_parts(base, stride * (h - 1) + w);
        let (buf, w, h) = gray_rows_into_pool(plane, w, h, stride, &self.pool);
        Ok(Raw::Picture(buf, w, h))
    }
}

impl Drop for AvDecoder {
    fn drop(&mut self) {
        // SAFETY: each pointer is either null or the live allocation `new`
        // made; the free functions accept both.
        unsafe {
            (self.api.av_packet_free)(&mut self.pkt);
            (self.api.av_frame_free)(&mut self.frame);
            (self.api.avcodec_free_context)(&mut self.ctx);
        }
    }
}

fn classify(code: c_int) -> AuError {
    if code == AVERROR_INVALIDDATA {
        AuError::Data(code)
    } else {
        AuError::Session(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::annex_b_nal_bodies;
    use openh264::encoder::{Encoder, EncoderConfig};
    use openh264::formats::{YUVBuffer, YUVSource};

    fn textured_frame(i: usize, w: usize, h: usize) -> YUVBuffer {
        let mut y = vec![0u8; w * h];
        let mut s: u32 = 0x9E37_79B9 ^ i as u32;
        let shift = (i * 6) % 512;
        for r in 0..h {
            for c in 0..w {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                let checker = (((r + shift) / 64) + ((c + shift) / 64)).is_multiple_of(2);
                let base = if checker { 170u8 } else { 70u8 };
                y[r * w + c] = base.wrapping_add((s & 31) as u8);
            }
        }
        // Smooth chroma: catches a decoder that bled chroma into luma, yet is cheap to encode (noisy chroma blew the bitrate budget and openh264 skipped half the frames).
        let mut buf = y;
        let (cw, ch) = (w / 2, h / 2);
        for plane in 0..2 {
            for r in 0..ch {
                for c in 0..cw {
                    let v = if plane == 0 { c * 160 / cw + 48 } else { r * 160 / ch + 48 };
                    buf.push((v + i) as u8);
                }
            }
        }
        YUVBuffer::from_vec(buf, w, h)
    }

    fn luma(yuv: &impl YUVSource) -> Vec<u8> {
        let (w, h) = yuv.dimensions();
        let (stride, _, _) = yuv.strides();
        let src = yuv.y();
        (0..h).flat_map(|r| src[r * stride..r * stride + w].iter().copied()).collect()
    }

    /// Same luma as openh264, every frame delivered inside its own call, none withheld, gray flag on. Skips loudly without libavcodec.
    #[test]
    fn matches_openh264_bit_exactly_with_no_output_delay() {
        const W: usize = 640;
        const H: usize = 480;
        let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(4_000_000);
        let mut encoder =
            Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
        let aus: Vec<Vec<u8>> = (0..30)
            .map(|i| encoder.encode(&textured_frame(i, W, H)).expect("encode").to_vec())
            .collect();
        let first = annex_b_nal_bodies(&aus[0]);
        let sps = first.iter().find(|n| n[0] & 0x1F == 7).expect("SPS");
        let pps = first.iter().find(|n| n[0] & 0x1F == 8).expect("PPS");

        let mut av = match AvDecoder::new(sps, pps, FramePool::new(4)) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        eprintln!("{}", av.describe());
        let mut reference = openh264::decoder::Decoder::new().expect("decoder");

        let mut compared = 0;
        for au in &aus {
            let expected = reference.decode(au).expect("openh264 decode").map(|p| luma(&p));
            for body in annex_b_nal_bodies(au) {
                if matches!(body[0] & 0x1F, 1..=5) {
                    av.push_nal(body);
                }
            }
            if !av.pending() {
                assert!(expected.is_none());
                continue;
            }
            match av.decode_pending().expect("libavcodec decode") {
                AuOutcome::Frame(buf, w, h) => {
                    assert_eq!((w as usize, h as usize), (W, H));
                    let expected = expected.expect("openh264 produced a picture for this AU");
                    assert_eq!(buf.as_slice(), expected.as_slice(), "luma differs from openh264");
                    compared += 1;
                }
                AuOutcome::NoFrame => panic!("libavcodec returned no frame for a picture-bearing unit"),
                AuOutcome::Withheld => panic!("libavcodec withheld a frame of a reorder-free stream"),
            }
        }
        assert!(compared >= 20, "only {compared} frames compared");
    }

    #[test]
    fn corrupt_slice_is_reported_and_the_decoder_recovers_at_the_next_idr() {
        const W: usize = 320;
        const H: usize = 240;
        let cfg = EncoderConfig::new().max_frame_rate(30.0).set_bitrate_bps(2_000_000);
        let mut encoder =
            Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).expect("encoder");
        let aus: Vec<Vec<u8>> =
            (0..8).map(|i| encoder.encode(&textured_frame(i, W, H)).expect("encode").to_vec()).collect();
        let first = annex_b_nal_bodies(&aus[0]);
        let sps = first.iter().find(|n| n[0] & 0x1F == 7).expect("SPS");
        let pps = first.iter().find(|n| n[0] & 0x1F == 8).expect("PPS");
        let mut av = match AvDecoder::new(sps, pps, FramePool::new(4)) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let feed = |av: &mut AvDecoder, au: &[u8], truncate_to: Option<usize>| {
            for body in annex_b_nal_bodies(au) {
                if matches!(body[0] & 0x1F, 1..=5) {
                    match truncate_to {
                        Some(n) => av.push_nal(&body[..n.min(body.len())]),
                        None => av.push_nal(body),
                    }
                }
            }
            av.decode_pending()
        };
        assert!(matches!(feed(&mut av, &aus[0], None), Ok(AuOutcome::Frame(..))));
        // A P-slice cut to 40 bytes: the entropy decoder runs off the end mid-macroblock (`explode` makes that `AVERROR_INVALIDDATA`).
        let damaged = feed(&mut av, &aus[1], Some(40));
        assert!(matches!(damaged, Err(AuError::Data(_))), "got {damaged:?}");
        let idr = encoder.encode(&textured_frame(99, W, H)).expect("encode").to_vec();
        let mut bodies = annex_b_nal_bodies(&idr);
        bodies.retain(|b| b[0] & 0x1F == 5);
        if bodies.is_empty() {
            // openh264 does not force an IDR here; the recovery half needs one.
            return;
        }
        for b in bodies {
            av.push_nal(b);
        }
        assert!(matches!(av.decode_pending(), Ok(AuOutcome::Frame(..))));
    }
}
