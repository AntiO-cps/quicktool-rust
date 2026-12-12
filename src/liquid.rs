//! Shared glass for launcher, popup and pin viewports. Text and icons are
//! painted after the optical surface so they remain undistorted.
use eframe::egui::*;
use std::f32::consts::FRAC_PI_2;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Button,
    Accent,
    Selected,
    Panel,
    Quiet,
}

pub fn tint(rgb: [u8; 3], opacity: f32) -> Color32 {
    let alpha = opacity.clamp(0., 1.);
    let [r, g, b] = rgb.map(|channel| (f32::from(channel) * alpha).round() as u8);
    Color32::from_rgba_premultiplied(r, g, b, (alpha * 255.).round() as u8)
}

pub fn shadow(dark: bool, large: bool) -> epaint::Shadow {
    epaint::Shadow {
        offset: [0, if large { 4 } else { 2 }],
        blur: if large { 14 } else { 5 },
        spread: 0,
        color: Color32::from_black_alpha(if dark { 68 } else { 37 }),
    }
}
// Logical pixels shared by layout and native viewport sizing.
pub const GAP: f32 = 8.;
pub const PAD: f32 = 14.;
pub const POPUP_GAP: f32 = 12.;
pub const ICON_SIZE: f32 = 34.;

/// Paint the lens before the glyph. An icon has no separate interaction target.
pub fn icon_tile(ui: &Ui, rect: Rect, selected: bool) {
    let r = rect.size().min_elem() * 0.31;
    let kind = if selected {
        Kind::Selected
    } else {
        Kind::Button
    };
    let p = ui.painter();
    p.add(shape(p, rect, r, kind, ui.visuals().dark_mode, None));
}

/// Reserve the final tile even while shell thumbnails are still loading.
pub fn icon_slot(ui: &mut Ui, size: Vec2, selected: bool) -> Rect {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    icon_tile(ui, rect, selected);
    rect
}

pub fn dialog(style: &Style) -> Frame {
    let dark = style.visuals.dark_mode;
    Frame::window(style)
        .fill(panel_color(dark))
        .corner_radius(16)
        .stroke(Stroke::new(
            1.,
            tint([255; 3], if dark { 0.28 } else { 0.8 }),
        ))
        .shadow(shadow(dark, true))
        .inner_margin(PAD)
}
fn panel_color(dark: bool) -> Color32 {
    if dark {
        tint([19, 26, 40], 0.86)
    } else {
        tint([246, 250, 255], 0.86)
    }
}

// Offset every sample along the same normal. The inside and outside arcs
// therefore share their centers even at capsule ends.
pub fn rim(rect: Rect, radius: f32, dark: bool, light_dir: Vec2, energy: f32) -> Mesh {
    let mut mesh = Mesh::default();
    let r = radius.min(rect.width().min(rect.height()) * 0.5);
    let arc = (r * 0.65).ceil().clamp(4., 20.) as usize;
    let centers = [
        rect.right_top() + vec2(-r, r),
        rect.right_bottom() - vec2(r, r),
        rect.left_bottom() + vec2(r, -r),
        rect.left_top() + vec2(r, r),
    ];
    let thickness = (r * 0.30).clamp(1.6, 5.);
    let count = 4 * (arc + 1);
    for (corner, center) in centers.into_iter().enumerate() {
        for step in 0..=arc {
            let angle = (corner as f32 - 1. + step as f32 / arc as f32) * FRAC_PI_2;
            let n = vec2(angle.cos(), angle.sin());
            let dot = n.dot(light_dir);
            let shine = dot.max(0.).powi(4);
            let bounce = (-dot).max(0.).powi(6);
            let strength = (0.13 + shine * 0.64 + bounce * 0.36) * energy;
            let prism = if n.x > 0. {
                [255, 185, 135]
            } else {
                [107, 208, 255]
            };
            let profile = [
                (-0.35, Color32::TRANSPARENT),
                (0.48, tint([255; 3], strength)),
                (1.1, tint(prism, (shine + bounce) * 0.32 * energy)),
                (
                    thickness * 0.82,
                    tint(
                        if dark { [190, 224, 255] } else { [38, 65, 117] },
                        0.085 * energy,
                    ),
                ),
                (thickness, Color32::TRANSPARENT),
            ];
            let i = corner * (arc + 1) + step;
            let stride = profile.len();
            for (j, (inset, color)) in profile.into_iter().enumerate() {
                mesh.colored_vertex(center + n * (r - inset).max(0.), color);
                if j + 1 < stride {
                    let a = (i * stride + j) as u32;
                    let b = (((i + 1) % count) * stride + j) as u32;
                    mesh.indices
                        .extend_from_slice(&[a, b, a + 1, b, b + 1, a + 1]);
                }
            }
        }
    }
    mesh
}

// Rounded contour's normal is the gradient of its signed distance field.
// Each ring supplies a knot in the curved displacement profile. Red provides
// coverage once, then green and blue add their independently sampled light.
fn refracted(rect: Rect, radius: f32, texture: TextureId, size: Vec2, strength: f32) -> [Mesh; 3] {
    let mut meshes = std::array::from_fn(|_| Mesh::with_texture(texture));
    let r = radius.min(rect.width().min(rect.height()) * 0.5);
    let width = (r * 0.78).min(16.);
    let arc = (r * 0.7).ceil().clamp(5., 24.) as usize;
    let count = 4 * (arc + 1);
    let centers = [
        rect.right_top() + vec2(-r, r),
        rect.right_bottom() - vec2(r, r),
        rect.left_bottom() + vec2(r, -r),
        rect.left_top() + vec2(r, r),
    ];
    let profile = [
        (0., 0., 0.),
        (0.08, 0.54, 0.76),
        (0.18, 1., 1.),
        (0.32, 0.85, 0.82),
        (0.52, 0.44, 0.55),
        (0.76, 0.12, 0.24),
        (1., 0., 0.),
    ];
    for (corner, center) in centers.into_iter().enumerate() {
        for step in 0..=arc {
            let angle = (corner as f32 - 1. + step as f32 / arc as f32) * FRAC_PI_2;
            let normal = Vec2::angled(angle);
            let i = corner * (arc + 1) + step;
            for (j, (depth, bend, coverage)) in profile.into_iter().enumerate() {
                let pos = center + normal * (r - depth * width);
                let v = (255. * strength * coverage).round() as u8;
                let colors = [
                    Color32::from_rgba_premultiplied(v, 0, 0, v),
                    Color32::from_rgb_additive(0, v, 0),
                    Color32::from_rgb_additive(0, 0, v),
                ];
                for (channel, mesh) in meshes.iter_mut().enumerate() {
                    let displacement = normal * (width * 1.35 * bend * [1.14, 1., 0.86][channel]);
                    let uv = ((pos - displacement).to_vec2() / size).to_pos2();
                    mesh.vertices.push(epaint::Vertex {
                        pos,
                        uv,
                        color: colors[channel],
                    });
                    if j + 1 < profile.len() {
                        let a = (i * profile.len() + j) as u32;
                        let b = (((i + 1) % count) * profile.len() + j) as u32;
                        mesh.indices
                            .extend_from_slice(&[a, b, a + 1, b, b + 1, a + 1]);
                    }
                }
            }
        }
    }
    meshes
}

pub fn edge(p: &Painter, rect: Rect, r: f32, dark: bool, light: Vec2, energy: f32) -> Shape {
    let mut shapes = Vec::with_capacity(4);
    #[cfg(windows)]
    if let Some((texture, size)) = crate::optics::texture(p.ctx()) {
        shapes.extend(refracted(rect, r, texture, size, 0.36 * energy).map(Shape::mesh));
    }
    shapes.push(Shape::mesh(rim(rect, r, dark, light, energy)));
    Shape::Vec(shapes)
}

pub fn dialog_edge(ctx: &Context, response: &Response) {
    let painter = ctx.layer_painter(response.layer_id);
    painter.add(edge(
        &painter,
        response.rect,
        16.,
        ctx.style().visuals.dark_mode,
        vec2(-0.52, -0.85),
        0.95,
    ));
}

pub fn outline(ui: &Ui, response: &Response) {
    rounded_outline(ui, response, 5.);
}
pub fn rounded_outline(ui: &Ui, response: &Response, radius: f32) {
    let p = ui.painter();
    p.add(edge(
        p,
        response.rect,
        radius,
        ui.visuals().dark_mode,
        vec2(-0.52, -0.85),
        0.85,
    ));
}
pub fn numeric(ui: &mut Ui, drag: DragValue<'_>) -> Response {
    let response = ui.add(drag);
    outline(ui, &response);
    response
}
pub fn toggle(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    let mut response = ui.add(widget(
        Button::new(label),
        if *value { Kind::Selected } else { Kind::Button },
    ));
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response
}
pub fn choice<T: PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    option: T,
    label: impl Into<WidgetText>,
) -> Response {
    let kind = if *value == option {
        Kind::Selected
    } else {
        Kind::Quiet
    };
    let mut response = ui.add(widget(Button::new(label), kind));
    if response.clicked() && *value != option {
        *value = option;
        response.mark_changed();
    }
    response
}

fn shape(
    p: &Painter,
    rect: Rect,
    radius: f32,
    kind: Kind,
    dark: bool,
    response: Option<&Response>,
) -> Shape {
    if !rect.is_positive() || !p.clip_rect().intersects(rect) {
        return Shape::Noop;
    }
    let pressed = response.is_some_and(|r| r.is_pointer_button_down_on());
    let hover = response.is_some_and(|r| r.hovered() || r.has_focus());
    let panel = kind == Kind::Panel;
    let quiet = kind == Kind::Quiet && !hover;
    let r = radius.min(rect.width().min(rect.height()) * 0.5);
    let rounding = CornerRadius::same(r.round() as u8);
    let mut light = vec2(-0.52, -0.85);
    if let Some(pos) = response.and_then(|r| r.hover_pos()) {
        light =
            (light + (pos - rect.center()) / rect.size().max(Vec2::splat(1.)) * 0.8).normalized();
    }
    let energy = if pressed {
        0.58
    } else if hover {
        1.25
    } else if quiet {
        0.42
    } else {
        0.95
    };
    let fill = match kind {
        Kind::Panel => panel_color(dark),
        Kind::Accent => tint(if pressed { [0, 82, 175] } else { [0, 107, 222] }, 0.93),
        Kind::Selected => tint(
            if dark {
                [77, 140, 218]
            } else {
                [120, 183, 255]
            },
            0.44,
        ),
        _ => tint(
            if dark { [202, 224, 255] } else { [255; 3] },
            if dark { 0.13 * energy } else { 0.40 * energy },
        ),
    };

    let mut shapes = Vec::with_capacity(4);
    if !pressed && !quiet {
        shapes.push(Shape::Rect(shadow(dark, panel).as_shape(rect, rounding)));
    }
    shapes.push(Shape::rect_filled(rect, rounding, fill));
    shapes.push(edge(p, rect, r, dark, light, energy));
    if response.is_some_and(|r| r.has_focus()) {
        shapes.push(Shape::rect_stroke(
            rect.shrink(1.),
            rounding,
            Stroke::new(1.2, Color32::from_rgb(70, 155, 255)),
            StrokeKind::Inside,
        ));
    }
    Shape::Vec(shapes)
}

pub fn panel(p: &Painter, rect: Rect, radius: f32, dark: bool) {
    p.add(shape(p, rect, radius, Kind::Panel, dark, None));
}
pub fn control(ui: &Ui, response: &Response, rect: Rect, radius: f32, kind: Kind) {
    let p = ui.painter();
    p.add(shape(
        p,
        rect,
        radius,
        kind,
        ui.visuals().dark_mode,
        Some(response),
    ));
}
pub fn widget(button: Button<'_>, kind: Kind) -> impl Widget + '_ {
    move |ui: &mut Ui| {
        let slot = ui.painter().add(Shape::Noop);
        let response = ui.add(button.fill(Color32::TRANSPARENT).stroke(Stroke::NONE));
        let p = ui.painter();
        p.set(
            slot,
            shape(
                p,
                response.rect,
                response.rect.height() / 2.,
                kind,
                ui.visuals().dark_mode,
                Some(&response),
            ),
        );
        response
    }
}
pub fn button(ui: &mut Ui, text: impl Into<WidgetText>) -> Response {
    ui.add(widget(
        Button::new(text).min_size(vec2(56., 32.)),
        Kind::Button,
    ))
}

// Each detached egui viewport needs its own native backdrop. Store ownership
// on the UI thread and retire it on the first frame without that popup.
#[cfg(windows)]
mod popups {
    use super::*;
    use crate::{backdrop::Backdrop, platform};
    use std::{cell::RefCell, collections::HashMap};
    use windows_sys::Win32::{
        System::Threading::GetCurrentProcessId, UI::WindowsAndMessaging::GetWindowThreadProcessId,
    };
    struct Host {
        hwnd: isize,
        backdrop: Backdrop,
        active: bool,
    }
    thread_local! {
        static HOSTS: RefCell<HashMap<ViewportId,Host>> = RefCell::default();
    }
    pub(super) fn show(ctx: &Context, title: &str, inset: f32, radius: f32, topmost: bool) {
        let Some(hwnd) = platform::find_window(title) else {
            return;
        };
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd as _, &mut pid);
            if pid != GetCurrentProcessId() {
                return;
            }
        }
        let dpi = ctx.pixels_per_point();
        let margin = (dpi * inset).round();
        let curve = (dpi * radius).round();
        let dark = ctx.style().visuals.dark_mode;
        let id = ctx.viewport_id();
        HOSTS.with_borrow_mut(|hosts| {
            if hosts.get(&id).is_none_or(|h| h.hwnd != hwnd) {
                let Ok(backdrop) = Backdrop::new(hwnd) else {
                    return;
                };
                unsafe {
                    let _ = platform::apply_window_style(
                        hwnd,
                        dark,
                        0,
                        if inset == 0. { curve as i32 } else { 0 },
                    );
                }
                hosts.insert(
                    id,
                    Host {
                        hwnd,
                        backdrop,
                        active: true,
                    },
                );
            }
            let host = hosts.get_mut(&id).unwrap();
            host.active = true;
            crate::optics::register(ctx, hwnd, host.backdrop.status().window);
            let _ = host
                .backdrop
                .update(true, topmost, dark, 18., margin as i32, curve);
        });
    }
    pub(super) fn finish() {
        HOSTS.with_borrow_mut(|hosts| hosts.retain(|_, h| std::mem::take(&mut h.active)));
    }
}
pub fn popup(ctx: &Context, title: &str, inset: f32, radius: f32, topmost: bool) {
    #[cfg(windows)]
    popups::show(ctx, title, inset, radius, topmost);
    #[cfg(not(windows))]
    let _ = (ctx, title, inset, radius, topmost);
}
pub fn finish_popups() {
    #[cfg(windows)]
    popups::finish();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refraction_separates_channels_without_moving_the_outline() {
        let rect = Rect::from_min_size(pos2(4., 4.), vec2(140., 38.));
        let [red, green, blue] =
            refracted(rect, 19., TextureId::Managed(42), vec2(200., 100.), 0.4);
        for mesh in [&red, &green, &blue] {
            assert!(mesh.is_valid());
            assert!(
                mesh.vertices
                    .iter()
                    .all(|v| rect.expand(0.01).contains(v.pos))
            );
        }
        for ((r, g), b) in red.vertices.iter().zip(&green.vertices).zip(&blue.vertices) {
            assert_eq!(r.pos, g.pos);
            assert_eq!(r.pos, b.pos);
            assert_eq!((g.color.a(), b.color.a()), (0, 0));
        }
        assert!(
            red.vertices
                .iter()
                .zip(&green.vertices)
                .zip(&blue.vertices)
                .any(|((r, g), b)| r.uv.y > g.uv.y && g.uv.y > b.uv.y)
        );
    }
    #[test]
    fn rounded_lenses_have_closed_finite_meshes() {
        for size in [vec2(16., 16.), vec2(130., 34.), vec2(812., 642.)] {
            let rect = Rect::from_min_size(Pos2::ZERO, size);
            let mesh = rim(rect, 24., true, vec2(0., -1.), 1.);
            assert!(mesh.is_valid());
            assert!(
                mesh.vertices
                    .iter()
                    .all(|v| rect.expand(0.5).contains(v.pos))
            );
            assert!(mesh.indices.iter().rev().take(6).any(|&i| i < 5));
        }
    }
}

#[cfg(windows)]
pub use crate::optics::{finish, register};
