//! Desktop duplication feeds only the visible glass rectangles to egui.
//! D3D readback runs off the UI thread. Never retain or export the monitor frame.
use eframe::egui::*;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Error, Interface, Result},
};
use windows_sys::Win32::{System::Threading::GetCurrentProcessId, UI::WindowsAndMessaging::*};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Area {
    id: ViewportId,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct Output {
    bounds: RECT,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    stream: IDXGIOutputDuplication,
    staging: HashMap<(u32, u32), ID3D11Texture2D>,
}
impl Output {
    fn contains(&self, a: Area) -> bool {
        let b = self.bounds;
        a.x >= b.left && a.y >= b.top && a.x + a.w <= b.right && a.y + a.h <= b.bottom
    }
    fn open(a: Area) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for i in 0.. {
                let adapter = factory.EnumAdapters1(i)?;
                for j in 0.. {
                    let Ok(output) = adapter.EnumOutputs(j) else {
                        break;
                    };
                    let desc = output.GetDesc()?;
                    let bounds = desc.DesktopCoordinates;
                    if a.x < bounds.left
                        || a.y < bounds.top
                        || a.x + a.w > bounds.right
                        || a.y + a.h > bounds.bottom
                        || desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
                    {
                        continue;
                    }
                    let (mut device, mut context) = (None, None);
                    D3D11CreateDevice(
                        &adapter.cast::<IDXGIAdapter>()?,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_FLAG(0),
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )?;
                    let device = device.ok_or_else(Error::empty)?;
                    let stream = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
                    return Ok(Self {
                        bounds,
                        device,
                        context: context.ok_or_else(Error::empty)?,
                        stream,
                        staging: HashMap::new(),
                    });
                }
            }
            Err(Error::empty())
        }
    }
    fn crop(&mut self, src: &ID3D11Texture2D, a: Area) -> Result<ColorImage> {
        let (w, h) = (a.w as u32, a.h as u32);
        let left = (a.x - self.bounds.left) as u32;
        let top = (a.y - self.bounds.top) as u32;
        unsafe {
            if let std::collections::hash_map::Entry::Vacant(entry) = self.staging.entry((w, h)) {
                let mut dst = None;
                self.device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut dst),
                )?;
                entry.insert(dst.ok_or_else(Error::empty)?);
            }
            let dst = &self.staging[&(w, h)];
            self.context.CopySubresourceRegion(
                dst,
                0,
                0,
                0,
                0,
                src,
                0,
                Some(&D3D11_BOX {
                    left,
                    top,
                    right: left + w,
                    bottom: top + h,
                    front: 0,
                    back: 1,
                }),
            );
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(dst, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            // A 2x2 box filter softens aliasing at the steepest bends and
            // quarters the upload size without touching text or icon textures.
            let size = [w.div_ceil(2) as usize, h.div_ceil(2) as usize];
            let mut pixels = Vec::with_capacity(size[0] * size[1]);
            let row = |y: u32| {
                std::slice::from_raw_parts(
                    map.pData
                        .cast::<u8>()
                        .add(y as usize * map.RowPitch as usize),
                    w as usize * 4,
                )
            };
            for y in (0..h).step_by(2) {
                for (a, b) in row(y).chunks(8).zip(row((y + 1).min(h - 1)).chunks(8)) {
                    let other = a.len() - 4;
                    let mean = |i: usize| {
                        ((a[i] as u16
                            + b[i] as u16
                            + a[other + i] as u16
                            + b[other + i] as u16
                            + 2)
                            / 4) as u8
                    };
                    pixels.push(Color32::from_rgb(mean(2), mean(1), mean(0)));
                }
            }
            self.context.Unmap(dst, 0);
            Ok(ColorImage { size, pixels })
        }
    }
    fn sample(&mut self, areas: &[Area], images: &mut Vec<(Area, ColorImage)>) -> Result<()> {
        self.staging
            .retain(|size, _| areas.iter().any(|a| *size == (a.w as u32, a.h as u32)));
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            if let Err(e) = self.stream.AcquireNextFrame(0, &mut info, &mut resource) {
                if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                    return Ok(());
                }
                return Err(e);
            }
            let result = (|| -> Result<()> {
                if info.LastPresentTime == 0 {
                    return Ok(());
                }
                let src = resource
                    .ok_or_else(Error::empty)?
                    .cast::<ID3D11Texture2D>()?;
                for &area in areas {
                    if self.contains(area) {
                        images.push((area, self.crop(&src, area)?));
                    }
                }
                Ok(())
            })();
            self.stream.ReleaseFrame()?;
            result
        }
    }
}

struct Worker {
    send: SyncSender<Vec<Area>>,
    recv: Receiver<Result<Vec<(Area, ColorImage)>>>,
}
impl Worker {
    fn start() -> Option<Self> {
        let (send, jobs) = mpsc::sync_channel::<Vec<Area>>(0);
        let (tx, recv) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("glass-sampler".into())
            .spawn(move || {
                let mut outputs = Vec::<Output>::new();
                let mut previous: HashMap<ViewportId, (Area, ColorImage)> = HashMap::new();
                while let Ok(areas) = jobs.recv() {
                    let result = (|| {
                        outputs.retain(|o| areas.iter().any(|a| o.contains(*a)));
                        for &area in &areas {
                            if !outputs.iter().any(|o| o.contains(area)) {
                                outputs.push(Output::open(area)?);
                            }
                        }
                        let mut images = vec![];
                        for o in &mut outputs {
                            o.sample(&areas, &mut images)?;
                        }
                        previous.retain(|_, (area, _)| areas.contains(area));
                        images.retain(|(a, img)| {
                            if previous
                                .get(&a.id)
                                .is_some_and(|(old, pixels)| old == a && pixels == img)
                            {
                                return false;
                            }
                            previous.insert(a.id, (*a, img.clone()));
                            true
                        });
                        Ok(images)
                    })();
                    if tx.send(result).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { send, recv })
    }
}

#[derive(Default)]
struct State {
    pending: Vec<Area>,
    windows: HashSet<isize>,
    excluded: HashSet<isize>,
    textures: HashMap<ViewportId, (Area, TextureHandle)>,
    worker: Option<Worker>,
    retry: Option<Instant>,
    next: Option<Instant>,
}
thread_local! {static STATE:RefCell<State>=RefCell::default();}

fn affinity(hwnd: isize, enabled: bool) -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd as _, &mut pid);
        pid == GetCurrentProcessId()
            && SetWindowDisplayAffinity(
                hwnd as _,
                if enabled {
                    WDA_EXCLUDEFROMCAPTURE
                } else {
                    WDA_NONE
                },
            ) != 0
    }
}

pub fn register(ctx: &Context, hwnd: isize, material: isize) {
    unsafe {
        let mut b = std::mem::zeroed();
        if IsWindowVisible(hwnd as _) == 0
            || IsIconic(hwnd as _) != 0
            || GetWindowRect(hwnd as _, &mut b) == 0
        {
            return;
        }
        let (w, h) = (b.right - b.left, b.bottom - b.top);
        if w <= 0 || h <= 0 {
            return;
        }
        STATE.with_borrow_mut(|s| {
            s.windows.insert(hwnd);
            if material != 0 {
                s.windows.insert(material);
            }
            s.pending.push(Area {
                id: ctx.viewport_id(),
                x: b.left,
                y: b.top,
                w,
                h,
            });
        });
    }
}

impl State {
    fn stop(&mut self) {
        self.worker = None;
        self.textures.clear();
        for hwnd in self.excluded.drain() {
            affinity(hwnd, false);
        }
    }
    fn tick(&mut self, ctx: &Context, enabled: bool) -> Result<()> {
        let areas = std::mem::take(&mut self.pending);
        let windows = std::mem::take(&mut self.windows);
        let now = Instant::now();
        if !enabled || areas.is_empty() {
            self.stop();
            return Ok(());
        }
        if let Some(retry) = self.retry.take().filter(|t| *t > now) {
            self.retry = Some(retry);
            ctx.request_repaint_after(retry - now);
            return Ok(());
        }
        self.excluded.retain(|hwnd| {
            if windows.contains(hwnd) {
                true
            } else {
                affinity(*hwnd, false);
                false
            }
        });
        for hwnd in windows {
            if !self.excluded.contains(&hwnd) {
                if !affinity(hwnd, true) {
                    return Err(Error::from_win32());
                }
                self.excluded.insert(hwnd);
            }
        }
        self.textures.retain(|_, (area, _)| areas.contains(area));
        if self.worker.is_none() {
            self.worker = Worker::start();
        }
        let worker = self.worker.as_ref().ok_or_else(Error::empty)?;
        match worker.recv.try_recv() {
            Ok(result) => {
                for (area, image) in result? {
                    if !areas.contains(&area) {
                        continue;
                    }
                    if let Some((_, texture)) = self.textures.get_mut(&area.id) {
                        texture.set(image, TextureOptions::LINEAR);
                    } else {
                        self.textures.insert(
                            area.id,
                            (
                                area,
                                ctx.load_texture("glass", image, TextureOptions::LINEAR),
                            ),
                        );
                    }
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => return Err(Error::empty()),
            _ => {}
        }
        let next = self.next.get_or_insert(now);
        if now >= *next {
            let _ = worker.send.try_send(areas);
            *next = now + Duration::from_millis(40);
        }
        ctx.request_repaint_after(*next - now);
        Ok(())
    }
}
pub fn finish(ctx: &Context, enabled: bool) {
    STATE.with_borrow_mut(|s| {
        if let Err(e) = s.tick(ctx, enabled) {
            s.stop();
            eprintln!("Glass sampling unavailable: {e}");
            let delay = Duration::from_secs(15);
            s.retry = Some(Instant::now() + delay);
            ctx.request_repaint_after(delay);
        }
    });
}
pub(crate) fn texture(ctx: &Context) -> Option<(TextureId, Vec2)> {
    let id = ctx.viewport_id();
    STATE.with_borrow(|s| {
        s.textures.get(&id).map(|(a, t)| {
            (
                t.id(),
                vec2(a.w as f32, a.h as f32) / ctx.pixels_per_point(),
            )
        })
    })
}
