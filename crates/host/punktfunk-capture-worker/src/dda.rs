//! DXGI Desktop Duplication capture for SYSTEM capture workers.
//!
//! Runs on a dedicated thread that never creates windows, hooks, or WinRT objects, so
//! `SetThreadDesktop` can follow `Default ↔ Winlogon` across UAC prompts and the lock screen.
//! Hardware cursors are composited onto a tiny staging patch via [`crate::cursor_blend`].

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pf_driver_proto::worker as proto;
use pf_encode_session::lock;
use pf_encode_session::open::AdapterId;
use pf_encode_session::section::EncodeSession;
use pf_encode_win::convert::CursorBlendPass;
use pf_frame::CursorOverlay;
use windows::core::Interface;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutput5, IDXGIOutputDuplication, IDXGIResource,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_INVALID_CALL, DXGI_ERROR_SESSION_DISCONNECTED,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetThreadDesktop, OpenInputDesktop, SetThreadDesktop, DESKTOP_ACCESS_FLAGS,
    DESKTOP_CONTROL_FLAGS, HDESK,
};
use windows::Win32::System::Threading::GetCurrentThreadId;

use crate::cursor_blend::{
    blend_bgra8, blend_fp16, clip_cursor, shape_to_rgba, ClippedCursor, CursorShape, PointerKind,
};
use crate::pool::Pool;
use crate::source::{failed, find_output, make_device, offer_frame, refresh_hz, Refusal};

/// `GENERIC_ALL` for `OpenInputDesktop`.
const GENERIC_ALL: u32 = 0x1000_0000;
/// `AcquireNextFrame` timeout: short enough to notice `stop` quickly without busy-waiting.
const ACQUIRE_TIMEOUT_MS: u32 = 25;
/// Re-open budget across a desktop switch or mode change (80 × 50 ms = 4 s).
const REOPEN_ATTEMPTS: usize = 80;
const REOPEN_SLEEP: Duration = Duration::from_millis(50);
/// Interval between monitor-presence checks while idle.
const PRESENCE_EVERY: Duration = Duration::from_millis(250);
/// Sanity ceiling for hardware cursor bitmaps.
const MAX_CURSOR_SIDE: u32 = 512;

/// Feed shared between the capture thread and control/encode threads.
#[derive(Default)]
struct DdaFeed {
    sink: Option<(Arc<Pool>, Arc<EncodeSession>)>,
    last: Option<ID3D11Texture2D>,
    size: (u32, u32),
}

struct Shared {
    feed: Mutex<DdaFeed>,
    stop: AtomicBool,
    on_resize: Box<dyn Fn(u32, u32) + Send + Sync>,
    on_gone: Box<dyn Fn() + Send + Sync>,
    gone: AtomicBool,
}

impl Shared {
    fn mark_gone(&self) {
        if !self.gone.swap(true, Ordering::AcqRel) {
            let mut feed = lock(&self.feed);
            feed.sink = None;
            feed.last = None;
            drop(feed);
            (self.on_gone)();
        }
    }
}

/// Active DXGI Desktop Duplication source. Dropping joins the capture thread cleanly.
pub(crate) struct DdaSource {
    pub(crate) device: ID3D11Device,
    pub(crate) context: ID3D11DeviceContext,
    pub(crate) adapter: AdapterId,
    pub(crate) format: DXGI_FORMAT,
    pub(crate) refresh_hz: u32,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for DdaSource {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(join) = self.thread.take() {
            let _ = join.join();
        }
        let mut feed = lock(&self.shared.feed);
        feed.sink = None;
        feed.last = None;
    }
}

impl DdaSource {
    pub(crate) fn open(
        req: &proto::OpenSource,
        on_resize: Box<dyn Fn(u32, u32) + Send + Sync>,
        on_gone: Box<dyn Fn() + Send + Sync>,
    ) -> Result<Self, Refusal> {
        let gdi = proto::gdi_name_text(&req.gdi_name);
        let fp16 = req.flags & proto::OPEN_FP16 != 0;
        let want_cursor = req.flags & proto::OPEN_CURSOR != 0;
        let dxgi_format = if fp16 {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            DXGI_FORMAT_B8G8R8A8_UNORM
        };

        let (adapter_obj, _monitor) = find_output(&gdi)?;
        let (device, context) = make_device(&adapter_obj).map_err(failed("device"))?;
        let adapter = AdapterId::of(&device).ok_or((proto::SOURCE_OPEN_FAILED, 0, "adapter"))?;
        let refresh = refresh_hz(&req.gdi_name);

        let shared = Arc::new(Shared {
            feed: Mutex::new(DdaFeed::default()),
            stop: AtomicBool::new(false),
            on_resize,
            on_gone,
            gone: AtomicBool::new(false),
        });

        let (tx, rx) = mpsc::sync_channel::<Result<(u32, u32), Refusal>>(1);
        let thread_device = device.clone();
        let thread_context = context.clone();
        let thread_shared = shared.clone();
        let gdi_owned = gdi.clone();

        let thread = std::thread::Builder::new()
            .name("pf-cw-dda".into())
            .spawn(move || {
                capture_thread(
                    thread_device,
                    thread_context,
                    gdi_owned,
                    dxgi_format,
                    fp16,
                    want_cursor,
                    thread_shared,
                    tx,
                );
            })
            .map_err(|_| (proto::SOURCE_OPEN_FAILED, 0, "thread"))?;

        let (width, height) = match rx.recv() {
            Ok(Ok(size)) => size,
            Ok(Err(refusal)) => {
                shared.stop.store(true, Ordering::Release);
                let _ = thread.join();
                return Err(refusal);
            }
            Err(_) => {
                shared.stop.store(true, Ordering::Release);
                let _ = thread.join();
                return Err((proto::SOURCE_OPEN_FAILED, 0, "init"));
            }
        };

        tracing::info!(
            gdi = %gdi,
            width,
            height,
            fp16,
            refresh_hz = refresh,
            "DDA capture source open"
        );

        Ok(Self {
            device,
            context,
            adapter,
            format: dxgi_format,
            refresh_hz: refresh,
            shared,
            thread: Some(thread),
        })
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        lock(&self.shared.feed).size
    }

    pub(crate) fn has_picture(&self) -> bool {
        lock(&self.shared.feed).last.is_some()
    }

    pub(crate) fn attach(&self, pool: Arc<Pool>, session: Arc<EncodeSession>) {
        let mut feed = lock(&self.shared.feed);
        feed.sink = Some((pool, session));
        if let Some(tex) = &feed.last {
            offer_frame(feed.sink.as_ref(), tex, 0);
        }
    }

    pub(crate) fn detach(&self, pool: &Arc<Pool>) {
        let mut feed = lock(&self.shared.feed);
        if feed
            .sink
            .as_ref()
            .is_some_and(|(p, _)| Arc::ptr_eq(p, pool))
        {
            feed.sink = None;
        }
    }

    pub(crate) fn wake(&self) {
        if let Some((pool, _)) = &lock(&self.shared.feed).sink {
            pool.wake();
        }
    }
}

/// Bind this thread to the current interactive input desktop (`Default` or `Winlogon`).
fn bind_input_desktop(current: &mut Option<HDESK>) -> bool {
    // SAFETY: `OpenInputDesktop` returns an owned `HDESK`; on `SetThreadDesktop` success it
    // replaces `current` and the previous handle is closed once.
    unsafe {
        let Ok(next) = OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(GENERIC_ALL),
        ) else {
            return false;
        };
        if SetThreadDesktop(next).is_err() {
            let _ = CloseDesktop(next);
            return false;
        }
        if let Some(prev) = current.replace(next) {
            let _ = CloseDesktop(prev);
        }
        true
    }
}

/// Restore the thread's original desktop and close our owned `HDESK` before exiting.
fn release_desktop(original: Option<HDESK>, current: &mut Option<HDESK>) {
    if let Some(desk) = current.take() {
        // SAFETY: `original` is the borrowed handle from thread start; switching back frees
        // `desk` to be closed cleanly.
        unsafe {
            if let Some(orig) = original {
                let _ = SetThreadDesktop(orig);
            }
            let _ = CloseDesktop(desk);
        }
    }
}

fn find_adapter_output(
    device: &ID3D11Device,
    gdi: &str,
) -> Result<windows::Win32::Graphics::Dxgi::IDXGIOutput, Refusal> {
    let dxgi_dev: IDXGIDevice = device.cast().map_err(failed("dxgi"))?;
    // SAFETY: plain DXGI enumeration on the adapter that created `device`.
    unsafe {
        let adapter = dxgi_dev.GetAdapter().map_err(failed("adapter"))?;
        let mut o = 0;
        while let Ok(output) = adapter.EnumOutputs(o) {
            o += 1;
            let Ok(desc) = output.GetDesc() else {
                continue;
            };
            if proto::gdi_name_text(&desc.DeviceName).eq_ignore_ascii_case(gdi) {
                return Ok(output);
            }
        }
    }
    Err((proto::SOURCE_NOT_FOUND, 0, "output"))
}

fn output_present(device: &ID3D11Device, gdi: &str) -> bool {
    find_adapter_output(device, gdi).is_ok()
}

fn open_duplication(
    device: &ID3D11Device,
    gdi: &str,
    fp16: bool,
) -> Result<(IDXGIOutputDuplication, u32, u32), Refusal> {
    let output = find_adapter_output(device, gdi)?;
    // SAFETY: `device` and `output` are live on the same adapter; checked COM calls.
    let dupl = unsafe {
        if fp16 {
            let o5: IDXGIOutput5 = output.cast().map_err(failed("output5"))?;
            o5.DuplicateOutput1(device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT])
                .map_err(failed("dup1_fp16"))?
        } else {
            let try_o5 = output.cast::<IDXGIOutput5>().and_then(|o5| {
                o5.DuplicateOutput1(device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])
            });
            match try_o5 {
                Ok(d) => d,
                Err(_) => {
                    let o1: IDXGIOutput1 = output.cast().map_err(failed("output1"))?;
                    o1.DuplicateOutput(device).map_err(failed("dup"))?
                }
            }
        }
    };
    // SAFETY: `dupl` is a live interface.
    let desc = unsafe { dupl.GetDesc() };
    if desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED
        && desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
    {
        tracing::info!(
            gdi = %gdi,
            rotation = desc.Rotation.0,
            "DDA refusing rotated monitor (WGC fallback)"
        );
        return Err((proto::SOURCE_OPEN_FAILED, 0, "rotation"));
    }
    let (w, h) = (desc.ModeDesc.Width, desc.ModeDesc.Height);
    if w == 0 || h == 0 {
        return Err((proto::SOURCE_OPEN_FAILED, 0, "size"));
    }
    Ok((dupl, w, h))
}

fn make_gpu_tex(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    bind_flags: u32,
) -> windows::core::Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind_flags,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    // SAFETY: `desc` and `tex` are valid locals for `CreateTexture2D`.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex))? };
    tex.ok_or_else(windows::core::Error::empty)
}

fn make_staging_tex(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> windows::core::Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut tex = None;
    // SAFETY: `desc` and `tex` are valid locals for `CreateTexture2D`.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex))? };
    tex.ok_or_else(windows::core::Error::empty)
}

struct FrameSurfaces {
    desktop: ID3D11Texture2D,
    out: [ID3D11Texture2D; 2],
    w: u32,
    h: u32,
}

impl FrameSurfaces {
    fn new(
        device: &ID3D11Device,
        w: u32,
        h: u32,
        format: DXGI_FORMAT,
    ) -> windows::core::Result<Self> {
        let out_bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        Ok(Self {
            desktop: make_gpu_tex(device, w, h, format, 0)?,
            out: [
                make_gpu_tex(device, w, h, format, out_bind)?,
                make_gpu_tex(device, w, h, format, out_bind)?,
            ],
            w,
            h,
        })
    }
}

/// RAII release guard so every exit path calls `IDXGIOutputDuplication::ReleaseFrame`.
struct AcquiredFrame<'a>(&'a IDXGIOutputDuplication);

impl Drop for AcquiredFrame<'_> {
    fn drop(&mut self) {
        // SAFETY: `self.0` holds an acquired frame from a successful `AcquireNextFrame`.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

fn is_reopenable(code: windows::core::HRESULT) -> bool {
    code == DXGI_ERROR_ACCESS_LOST
        || code == E_ACCESSDENIED
        || code == DXGI_ERROR_SESSION_DISCONNECTED
        || code == DXGI_ERROR_INVALID_CALL
}

fn read_pointer_shape(
    dupl: &IDXGIOutputDuplication,
    buf_size: u32,
    scratch: &mut Vec<u8>,
) -> Option<CursorShape> {
    let needed = buf_size as usize;
    if needed == 0 || needed > 4 * 1024 * 1024 {
        return None;
    }
    if scratch.len() < needed {
        scratch.resize(needed, 0);
    }
    let mut required = 0u32;
    let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
    // SAFETY: `scratch` is at least `buf_size` bytes; `required` and `info` are live locals.
    let res = unsafe {
        dupl.GetFramePointerShape(
            buf_size,
            scratch.as_mut_ptr().cast::<c_void>(),
            &mut required,
            &mut info,
        )
    };
    if res.is_err() || info.Width == 0 || info.Height == 0 || info.Pitch == 0 {
        return None;
    }
    let (kind, height) = if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
        (PointerKind::Monochrome, info.Height / 2)
    } else if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
        (PointerKind::Color, info.Height)
    } else if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32 {
        (PointerKind::MaskedColor, info.Height)
    } else {
        return None;
    };
    if height == 0 || info.Width > MAX_CURSOR_SIDE || height > MAX_CURSOR_SIDE {
        return None;
    }
    let len = (required as usize).min(scratch.len());
    Some(CursorShape {
        kind,
        width: info.Width,
        height,
        pitch: info.Pitch,
        data: scratch[..len].to_vec(),
    })
}

#[allow(clippy::too_many_arguments)]
fn composite_cursor(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    desktop_tex: &ID3D11Texture2D,
    out_tex: &ID3D11Texture2D,
    format: DXGI_FORMAT,
    staging: &mut Option<(u32, u32, ID3D11Texture2D)>,
    patch_buf: &mut Vec<u8>,
    shape: &CursorShape,
    clip: ClippedCursor,
) {
    if clip.w > MAX_CURSOR_SIDE || clip.h > MAX_CURSOR_SIDE {
        return;
    }
    let needs_new = match staging {
        Some((sw, sh, _)) => *sw < clip.w || *sh < clip.h,
        None => true,
    };
    if needs_new {
        let sw = clip.w.max(64).min(MAX_CURSOR_SIDE);
        let sh = clip.h.max(64).min(MAX_CURSOR_SIDE);
        match make_staging_tex(device, sw, sh, format) {
            Ok(tex) => *staging = Some((sw, sh, tex)),
            Err(_) => return,
        }
    }
    let Some((_, _, staging_tex)) = staging.as_ref() else {
        return;
    };

    let bpp: u32 = if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
        8
    } else {
        4
    };
    let row_bytes = clip.w * bpp;
    let total_bytes = (row_bytes * clip.h) as usize;
    if patch_buf.len() < total_bytes {
        patch_buf.resize(total_bytes, 0);
    }

    let rect_box = D3D11_BOX {
        left: clip.dst_x,
        top: clip.dst_y,
        front: 0,
        right: clip.dst_x + clip.w,
        bottom: clip.dst_y + clip.h,
        back: 1,
    };
    // SAFETY: `rect_box` is clipped to `desktop_tex` and fits inside `staging_tex`.
    unsafe {
        context.CopySubresourceRegion(staging_tex, 0, 0, 0, 0, desktop_tex, 0, Some(&rect_box));
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: `staging_tex` is `D3D11_USAGE_STAGING` with `CPU_ACCESS_READ`.
    if unsafe { context.Map(staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.is_err() {
        return;
    }
    let mapped_pitch = mapped.RowPitch as usize;
    let row_len = row_bytes as usize;
    if !mapped.pData.is_null() && mapped_pitch >= row_len {
        let src_base = mapped.pData.cast::<u8>();
        for row in 0..clip.h as usize {
            // SAFETY: each row is within the mapped staging region (`clip.h` rows, `row_len <= RowPitch`).
            let src_slice = unsafe {
                std::slice::from_raw_parts(src_base.add(row * mapped_pitch), row_len)
            };
            patch_buf[row * row_len..(row + 1) * row_len].copy_from_slice(src_slice);
        }
    }
    // SAFETY: pairs with the successful `Map` above.
    unsafe { context.Unmap(staging_tex, 0) };

    let patch = &mut patch_buf[..total_bytes];
    if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
        blend_fp16(patch, row_len, shape, clip);
    } else {
        blend_bgra8(patch, row_len, shape, clip);
    }

    // SAFETY: `patch` holds `clip.h` rows of `row_bytes` matching `rect_box` on `out_tex`.
    unsafe {
        context.UpdateSubresource(
            out_tex,
            0,
            Some(&rect_box),
            patch.as_ptr().cast::<c_void>(),
            row_bytes,
            0,
        );
    }
}

/// A pointer update can arrive before the first desktop present. Only a present
/// seeds the picture that the encoder can reuse over a still desktop.
#[allow(clippy::too_many_arguments)]
fn capture_thread(
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    gdi: String,
    format: DXGI_FORMAT,
    fp16: bool,
    want_cursor: bool,
    shared: Arc<Shared>,
    init_tx: mpsc::SyncSender<Result<(u32, u32), Refusal>>,
) {
    // SAFETY: `GetThreadDesktop` returns a borrowed handle (never closed).
    let original_desk = unsafe { GetThreadDesktop(GetCurrentThreadId()).ok() };
    let mut current_desk: Option<HDESK> = None;
    let _ = bind_input_desktop(&mut current_desk);

    let (mut dupl, init_w, init_h) = match open_duplication(&device, &gdi, fp16) {
        Ok(opened) => opened,
        Err(refusal) => {
            let _ = init_tx.send(Err(refusal));
            release_desktop(original_desk, &mut current_desk);
            return;
        }
    };
    let mut surfaces = match FrameSurfaces::new(&device, init_w, init_h, format) {
        Ok(s) => s,
        Err(e) => {
            let _ = init_tx.send(Err(failed("surfaces")(e)));
            drop(dupl);
            release_desktop(original_desk, &mut current_desk);
            return;
        }
    };
    lock(&shared.feed).size = (init_w, init_h);
    let _ = init_tx.send(Ok((init_w, init_h)));

    let mut out_idx = 0usize;
    let mut have_desktop = false;
    let mut cursor_visible = false;
    let mut cursor_pos = (0i32, 0i32);
    let mut cursor_shape: Option<CursorShape> = None;
    let mut cursor_overlay: Option<CursorOverlay> = None;
    let mut cursor_serial = 0u64;
    let mut cursor_pass = want_cursor.then(|| match CursorBlendPass::new(&device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "DDA GPU cursor pass unavailable; using CPU patch fallback");
            None
        }
    }).flatten();
    let linear_scale = if fp16 { 1.0 } else { 0.0 };
    let mut shape_scratch: Vec<u8> = Vec::new();
    let mut staging: Option<(u32, u32, ID3D11Texture2D)> = None;
    let mut patch_buf: Vec<u8> = Vec::new();
    let mut last_presence = Instant::now();

    while !shared.stop.load(Ordering::Acquire) {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut desktop_res: Option<IDXGIResource> = None;
        // SAFETY: `dupl` is live; `info` and `desktop_res` are live out-params.
        let res = unsafe { dupl.AcquireNextFrame(ACQUIRE_TIMEOUT_MS, &mut info, &mut desktop_res) };

        match res {
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                if last_presence.elapsed() >= PRESENCE_EVERY {
                    last_presence = Instant::now();
                    if !output_present(&device, &gdi) {
                        tracing::info!(gdi = %gdi, "DDA monitor is no longer present");
                        shared.mark_gone();
                        break;
                    }
                }
                continue;
            }
            Err(e) if is_reopenable(e.code()) => {
                lock(&shared.feed).last = None;
                tracing::info!(
                    gdi = %gdi,
                    code = format!("{:#010x}", e.code().0 as u32),
                    "DDA access lost; rebinding input desktop and reopening"
                );
                drop(dupl);
                let mut reopened = None;
                for _ in 0..REOPEN_ATTEMPTS {
                    if shared.stop.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = bind_input_desktop(&mut current_desk);
                    if let Ok(next) = open_duplication(&device, &gdi, fp16) {
                        reopened = Some(next);
                        break;
                    }
                    std::thread::sleep(REOPEN_SLEEP);
                }
                let Some((new_dupl, new_w, new_h)) = reopened else {
                    if !shared.stop.load(Ordering::Acquire) {
                        tracing::warn!(gdi = %gdi, "DDA did not reopen after desktop/mode change");
                        shared.mark_gone();
                    }
                    release_desktop(original_desk, &mut current_desk);
                    return;
                };
                dupl = new_dupl;
                have_desktop = false;
                cursor_shape = None;
                cursor_overlay = None;
                cursor_visible = false;
                if (new_w, new_h) != (surfaces.w, surfaces.h) {
                    match FrameSurfaces::new(&device, new_w, new_h, format) {
                        Ok(next_surfaces) => {
                            surfaces = next_surfaces;
                            let mut feed = lock(&shared.feed);
                            feed.sink = None;
                            feed.last = None;
                            feed.size = (new_w, new_h);
                            drop(feed);
                            (shared.on_resize)(new_w, new_h);
                        }
                        Err(err) => {
                            tracing::warn!(gdi = %gdi, error = %err, "DDA surface reallocation failed");
                            shared.mark_gone();
                            break;
                        }
                    }
                }
                tracing::info!(gdi = %gdi, width = new_w, height = new_h, "DDA reopened");
                continue;
            }
            Err(e) => {
                tracing::warn!(gdi = %gdi, error = %e, "DDA AcquireNextFrame failed");
                shared.mark_gone();
                break;
            }
            Ok(()) => {}
        }

        let mut dirty = false;
        let mut resized_to: Option<(u32, u32)> = None;
        let mut format_mismatch = false;
        {
            let _guard = AcquiredFrame(&dupl);
            if info.LastPresentTime != 0
                && let Some(res) = desktop_res
                && let Ok(tex) = res.cast::<ID3D11Texture2D>()
            {
                let mut td = D3D11_TEXTURE2D_DESC::default();
                // SAFETY: `tex` is live; `td` is a local out-param.
                unsafe { tex.GetDesc(&mut td) };
                if td.Width > 0 && td.Height > 0 && (td.Width, td.Height) != (surfaces.w, surfaces.h)
                {
                    if let Ok(next_surfaces) =
                        FrameSurfaces::new(&device, td.Width, td.Height, format)
                    {
                        surfaces = next_surfaces;
                        resized_to = Some((td.Width, td.Height));
                    }
                }
                if td.Format == format && (td.Width, td.Height) == (surfaces.w, surfaces.h) {
                    // SAFETY: same device, size, and format verified above.
                    unsafe { context.CopyResource(&surfaces.desktop, &tex) };
                    have_desktop = true;
                    dirty = true;
                } else if td.Format != format {
                    tracing::warn!(
                        gdi = %gdi,
                        got = td.Format.0,
                        want = format.0,
                        "DDA surface format changed; signalling source gone for host rebuild"
                    );
                    format_mismatch = true;
                }
            }
            if want_cursor && info.LastMouseUpdateTime != 0 {
                cursor_visible = info.PointerPosition.Visible.as_bool();
                cursor_pos = (
                    info.PointerPosition.Position.x,
                    info.PointerPosition.Position.y,
                );
                if info.PointerShapeBufferSize > 0 {
                    if let Some(shape) =
                        read_pointer_shape(&dupl, info.PointerShapeBufferSize, &mut shape_scratch)
                    {
                        cursor_serial = cursor_serial.wrapping_add(1).max(1);
                        let rgba = Arc::new(shape_to_rgba(&shape));
                        cursor_overlay = Some(CursorOverlay {
                            x: cursor_pos.0,
                            y: cursor_pos.1,
                            w: shape.width,
                            h: shape.height,
                            rgba,
                            serial: cursor_serial,
                            hot_x: 0,
                            hot_y: 0,
                            visible: cursor_visible,
                        });
                        cursor_shape = Some(shape);
                    }
                }
                dirty = true;
            }
        }

        if format_mismatch {
            shared.mark_gone();
            break;
        }

        if let Some((nw, nh)) = resized_to {
            let mut feed = lock(&shared.feed);
            feed.sink = None;
            feed.last = None;
            feed.size = (nw, nh);
            drop(feed);
            (shared.on_resize)(nw, nh);
        }

        if dirty && have_desktop {
            let dst = &surfaces.out[out_idx];
            out_idx ^= 1;
            // SAFETY: same device, size, and format by construction.
            unsafe { context.CopyResource(dst, &surfaces.desktop) };
            if want_cursor && cursor_visible {
                let mut blended_gpu = false;
                if let (Some(pass), Some(ov)) = (cursor_pass.as_mut(), cursor_overlay.as_mut()) {
                    ov.x = cursor_pos.0;
                    ov.y = cursor_pos.1;
                    ov.visible = true;
                    if pass.blend(&device, &context, dst, ov, linear_scale).is_ok() {
                        blended_gpu = true;
                    }
                }
                if !blended_gpu
                    && let Some(shape) = cursor_shape.as_ref()
                    && let Some(clip) = clip_cursor(
                        cursor_pos.0,
                        cursor_pos.1,
                        shape.width,
                        shape.height,
                        surfaces.w,
                        surfaces.h,
                    )
                {
                    composite_cursor(
                        &device,
                        &context,
                        &surfaces.desktop,
                        dst,
                        format,
                        &mut staging,
                        &mut patch_buf,
                        shape,
                        clip,
                    );
                }
            }
            let qpc = if info.LastPresentTime > 0 {
                info.LastPresentTime as u64
            } else {
                0
            };
            let mut feed = lock(&shared.feed);
            let taken = offer_frame(feed.sink.as_ref(), dst, qpc);
            feed.last = Some(dst.clone());
            drop(feed);
            if !taken {
                // SAFETY: `context` is multithread-protected; flush copies from `AcquireNextFrame`
                // even when no encoder slot took the frame.
                unsafe { context.Flush() };
            }
        }
    }

    drop(dupl);
    release_desktop(original_desk, &mut current_desk);
}
