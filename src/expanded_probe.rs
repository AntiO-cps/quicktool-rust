//! Normal-window expansion regression; native styles and clipping stay enabled.
use super::*;
#[cfg(windows)]
pub(super) struct ExpandedProbe {
    path: std::path::PathBuf,
    stage: usize,
    changed: Option<Instant>,
    started: Instant,
    checks: Vec<Value>,
}
#[cfg(windows)]
impl ExpandedProbe {
    pub(super) fn from_args() -> Option<Self> {
        Some(Self {
            path: std::env::args_os()
                .skip_while(|a| a != "--verify-expanded")
                .nth(1)?
                .into(),
            stage: 0,
            changed: None,
            started: Instant::now(),
            checks: vec![],
        })
    }
}
#[cfg(windows)]
pub(super) fn tick(app: &mut QuickTool, ctx: &Context) {
    use windows_sys::Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        UI::WindowsAndMessaging::*,
    };
    const CASES: &[&str] = &[
        "settings",
        "candidates",
        "history",
        "compact",
        "settings again",
        "candidates again",
    ];
    let Some(mut probe) = app.expanded_probe.take() else {
        return;
    };
    if app.frames < 5 || app.glow.owner == 0 {
        ctx.request_repaint_after(Duration::from_millis(20));
        app.expanded_probe = Some(probe);
        return;
    }
    if probe
        .changed
        .is_some_and(|t| t.elapsed() >= Duration::from_millis(500))
    {
        unsafe {
            let hwnd = app.glow.owner as HWND;
            let mut client: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut client);
            let region = CreateRectRgn(0, 0, 0, 0);
            let kind = GetWindowRgn(hwnd, region);
            let mut bounds: RECT = std::mem::zeroed();
            GetRgnBox(region, &mut bounds);
            let covers =
                kind != 0 && bounds.right >= client.right - 1 && bounds.bottom >= client.bottom - 1;
            let glass = app.backdrop.as_ref().map(|b| b.status());
            let rounded = |r| {
                let inset = (f32::from(glow::SHELL_RADIUS) * ctx.pixels_per_point() * 0.18) as i32;
                let right = client.right - 1 - inset;
                let bottom = client.bottom - 1 - inset;
                [
                    (inset, inset),
                    (right, inset),
                    (inset, bottom),
                    (right, bottom),
                ]
                .iter()
                .all(|&(x, y)| PtInRegion(r, x, y) == 0)
                    && PtInRegion(r, client.right / 2, client.bottom / 2) != 0
            };
            let material_region = CreateRectRgn(0, 0, 0, 0);
            let corners = rounded(region)
                && glass.as_ref().is_some_and(|g| {
                    GetWindowRgn(g.window as HWND, material_region) != 0
                        && EqualRgn(region, material_region) != 0
                });
            DeleteObject(material_region);
            // GetWindowRgn excludes the system frame. Check DWM separately
            // on Windows versions that expose corner preferences.
            let mut preference = 0i32;
            let query = DwmGetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &mut preference as *mut _ as _,
                std::mem::size_of_val(&preference) as u32,
            );
            let single_frame = query < 0 || preference == DWMWCP_DONOTROUND;
            DeleteObject(region);
            let expanded = probe.stage != 3;
            let rows = app.visible_indices().len();
            let mut point = POINT {
                x: (20. * ctx.pixels_per_point()) as i32,
                y: (140. * ctx.pixels_per_point()) as i32,
            };
            let mut rgb = None;
            let mut hit = true;
            if expanded {
                ClientToScreen(hwnd, &mut point);
                hit = GetAncestor(WindowFromPoint(point), GA_ROOT) == hwnd;
                if hit {
                    let dc = GetDC(std::ptr::null_mut());
                    let pixel = GetPixel(dc, point.x, point.y);
                    ReleaseDC(std::ptr::null_mut(), dc);
                    rgb = Some([pixel & 255, (pixel >> 8) & 255, (pixel >> 16) & 255]);
                }
            }
            let content = (!expanded || rgb.is_some())
                && glass.as_ref().is_some_and(|g| {
                    let expected = app.store.settings["blurStrength"].as_u64().unwrap_or(28) as f32;
                    g.visible
                        && (g.blur - expected).abs() < 0.01
                        && g.bounds[2..] == [client.right, client.bottom]
                });
            let candidates = !matches!(probe.stage, 1 | 5) || rows > 1;
            let passed = covers
                && corners
                && single_frame
                && hit
                && content
                && candidates
                && (!expanded || client.bottom > 200);
            probe.checks.push(serde_json::json!({"case":CASES[probe.stage],"passed":passed,"client":[client.right,client.bottom],"region":[bounds.right,bounds.bottom],"regionCoversClient":covers,"roundedBothLayers":corners,"dwmCornerPreference":(query >= 0).then_some(preference),"bodyHitIsMainWindow":hit,"bodyRgb":rgb,"blur":glass.map(|g|g.blur),"candidateRows":rows}));
        }
        probe.stage += 1;
        probe.changed = None;
    }
    if probe.stage == CASES.len() || probe.started.elapsed() > Duration::from_secs(20) {
        let passed = probe.stage == CASES.len() && probe.checks.iter().all(|c| c["passed"] == true);
        let report = serde_json::json!({"passed":passed,"checks":probe.checks,"method":"Actual production window, normal native styling and backdrop enabled; native clip bounds, body hit and own-window-only body pixel; no screenshot-mode bypass or OS input"});
        quicktool_rust::storage::atomic_write(
            &probe.path,
            &serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
        return;
    }
    if probe.changed.is_none() {
        app.panel = match probe.stage {
            0 | 4 => Panel::Settings,
            2 => Panel::History,
            _ => Panel::None,
        };
        app.input = if matches!(probe.stage, 1 | 5) {
            "0xFF".into()
        } else {
            String::new()
        };
        app.mode = None;
        app.submode = None;
        app.draft = app.store.settings.clone();
        app.rebuild();
        probe.changed = Some(Instant::now());
    }
    ctx.request_repaint_after(Duration::from_millis(20));
    app.expanded_probe = Some(probe);
}
#[cfg(not(windows))]
pub(super) struct ExpandedProbe;
#[cfg(not(windows))]
impl ExpandedProbe {
    pub(super) fn from_args() -> Option<Self> {
        None
    }
}
#[cfg(not(windows))]
pub(super) fn tick(_: &mut QuickTool, _: &Context) {}
