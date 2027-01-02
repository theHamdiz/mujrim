use std::cell::RefCell;
use std::mem;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;

use anyhow::Result;
use floem_renderer::gpu_resources::GpuResources;
use floem_renderer::text::{
    EmboldenRule, FontEmbolden, Glyph, GlyphRunProps, synthetic_bold_strength,
};
use floem_renderer::{FinishedFrame, Img, Renderer, tiny_skia};
use floem_vger_rs::defs::{LocalPoint, LocalRect, LocalVector};
use floem_vger_rs::{FontInstance, GlyphImage, GlyphKey, Image, PaintIndex, PixelFormat, Vger};
use peniko::kurbo::{Join, PathEl, Size, Stroke, Vec2};
use peniko::{Blob, ImageAlphaType, ImageData, LinearGradientPosition};
use peniko::{
    BrushRef, Color, GradientKind,
    kurbo::{Affine, Point, Rect, Shape},
};
use swash::FontRef;
use swash::scale::{Render, ScaleContext, Scaler, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform, Vector};
use wgpu::{
    Adapter, CompositeAlphaMode, CurrentSurfaceTexture, Device, DeviceType, Queue, StoreOp,
    Surface, SurfaceConfiguration, TextureFormat,
};

thread_local! {
    /// Swash [`ScaleContext`] used for CPU glyph rasterization on vger cache misses.
    /// Thread-local so the `FnOnce` closure passed to `Vger::render_glyph` can
    /// borrow it without conflicting with the `&mut self` borrow on [`VgerRenderer`].
    static SCALE_CONTEXT: RefCell<ScaleContext> = RefCell::new(ScaleContext::new());
}

pub struct VgerRenderer {
    device: Arc<Device>,
    #[allow(unused)]
    queue: Arc<Queue>,
    surface: Surface<'static>,
    vger: Vger,
    alt_vger: Option<Vger>,
    config: SurfaceConfiguration,
    scale: f64,
    transform: Affine,
    clips: ClipStack,
    capture: bool,
    embolden: EmboldenRule,
    adapter: Adapter,
}

impl VgerRenderer {
    pub fn new(
        gpu_resources: GpuResources,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
        scale: f64,
        font_embolden: FontEmbolden,
        transparent: bool,
    ) -> Result<Self> {
        let GpuResources {
            adapter,
            device,
            queue,
            ..
        } = gpu_resources;

        if adapter.get_info().device_type == DeviceType::Cpu {
            return Err(anyhow::anyhow!("only cpu adapter found"));
        }

        let mut required_downlevel_flags = wgpu::DownlevelFlags::empty();
        required_downlevel_flags.set(wgpu::DownlevelFlags::VERTEX_STORAGE, true);

        if !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(required_downlevel_flags)
        {
            return Err(anyhow::anyhow!(
                "adapter doesn't support required downlevel flags"
            ));
        }

        let device = Arc::new(device);
        let queue = Arc::new(queue);

        let surface_caps = surface.get_capabilities(&adapter);
        let texture_format = surface_caps
            .formats
            .into_iter()
            .find(|it| matches!(it, TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm))
            .ok_or_else(|| anyhow::anyhow!("surface should support Rgba8Unorm or Bgra8Unorm"))?;

        let backend = adapter.get_info().backend;
        let alpha_mode = alpha_mode(transparent, &surface_caps.alpha_modes, backend);
        let latency = match backend {
            wgpu::Backend::Vulkan => 2,
            _ => 1,
        };

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: texture_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: latency,
        };
        surface.configure(&device, &config);

        let vger = floem_vger_rs::Vger::new(device.clone(), queue.clone(), texture_format);

        Ok(Self {
            device,
            queue,
            surface,
            vger,
            alt_vger: None,
            scale,
            config,
            transform: Affine::IDENTITY,
            clips: ClipStack::default(),
            capture: false,
            embolden: font_embolden.into(),
            adapter,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f64) {
        if width != self.config.width || height != self.config.height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
        self.scale = scale;
    }

    pub fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
    }

    pub fn size(&self) -> Size {
        Size::new(self.config.width as f64, self.config.height as f64)
    }
}

/// How the system puts a window's surface over what is behind it. What is drawn is premultiplied.
fn alpha_mode(
    transparent: bool,
    offered: &[CompositeAlphaMode],
    backend: wgpu::Backend,
) -> CompositeAlphaMode {
    use CompositeAlphaMode::{Auto, PostMultiplied, PreMultiplied};
    if !transparent {
        return Auto;
    }
    if offered.contains(&PreMultiplied) {
        return PreMultiplied;
    }
    // Metal's layers take premultiplied colors, and wgpu has this name for one that is not opaque.
    if backend == wgpu::Backend::Metal && offered.contains(&PostMultiplied) {
        return PostMultiplied;
    }
    Auto
}

impl VgerRenderer {
    fn device_transform(&self) -> Affine {
        self.transform
    }

    fn scale_components(&self) -> (f64, f64, f64) {
        scale_components(self.transform)
    }

    fn render_image(&mut self) -> Option<peniko::ImageBrush> {
        render_to_image(
            &self.device,
            &self.queue,
            &mut self.vger,
            self.config.width,
            self.config.height,
        )
    }
}

impl Renderer for VgerRenderer {
    fn begin(&mut self, capture: bool) {
        // Switch to the capture Vger if needed
        if self.capture != capture {
            self.capture = capture;
            if self.alt_vger.is_none() {
                self.alt_vger = Some(floem_vger_rs::Vger::new(
                    self.device.clone(),
                    self.queue.clone(),
                    TextureFormat::Rgba8Unorm,
                ));
            }
            mem::swap(&mut self.vger, self.alt_vger.as_mut().unwrap())
        }

        self.transform = Affine::IDENTITY;
        self.clips.clear();
        self.vger
            .begin(self.config.width as f32, self.config.height as f32, 1.0);
    }

    fn stroke<'b, 's>(
        &mut self,
        shape: &impl Shape,
        brush: impl Into<BrushRef<'b>>,
        stroke: &'s Stroke,
    ) {
        stroke_shape(&mut self.vger, self.transform, shape, brush.into(), stroke);
    }

    fn fill<'b>(&mut self, path: &impl Shape, brush: impl Into<BrushRef<'b>>, blur_radius: f64) {
        fill_shape(
            &mut self.vger,
            self.transform,
            path,
            brush.into(),
            blur_radius,
        );
    }

    fn draw_glyphs<'a>(
        &mut self,
        origin: Point,
        props: &GlyphRunProps<'a>,
        glyphs: impl Iterator<Item = Glyph> + 'a,
    ) {
        let font = &props.font;
        let coeffs = props.transform.as_coeffs();
        let pos = self.device_transform() * (origin + Point::new(coeffs[4], coeffs[5]).to_vec2());
        // This assumes that text is axis-aligned.
        let (_, _, scale) = self.scale_components();

        let clip = self.clips.bounds();
        let color = match &props.brush {
            peniko::Brush::Solid(color) => Color::from(*color),
            _ => return,
        };
        let Some(paint) = brush_to_paint(&mut self.vger, props.brush, self.transform) else {
            return;
        };
        let instance = self.vger.font_instance(props.normalized_coords);
        let run = RunGlyphs::new(props, scale, self.embolden, color, instance);
        let Some(font_ref) = FontRef::from_index(font.data.data(), run.font_index as usize) else {
            return;
        };

        for glyph in glyphs {
            let glyph_x = pos.x as f32 + glyph.x * scale as f32;
            let glyph_y = pos.y as f32 + glyph.y * scale as f32;

            if let Some(rect) = clip
                && (glyph_x as f64) > rect.x1
            {
                break;
            }

            draw_glyph(
                &mut self.vger,
                &run,
                font_ref,
                props.normalized_coords,
                glyph.id as u16,
                glyph_x,
                glyph_y,
                paint,
            );
        }
    }

    fn draw_img(&mut self, img: Img<'_>, rect: Rect) {
        let transform = self.device_transform().as_coeffs();
        let (scale_x, scale_y, _) = self.scale_components();

        let origin = rect.origin();
        let transformed_x = transform[0] * origin.x + transform[2] * origin.y + transform[4];
        let transformed_y = transform[1] * origin.x + transform[3] * origin.y + transform[5];

        let x = transformed_x.round() as f32;
        let y = transformed_y.round() as f32;

        let width = (rect.width() * scale_x.abs()).round().max(1.0) as u32;
        let height = (rect.height() * scale_y.abs()).round().max(1.0) as u32;

        self.vger.render_image(x, y, img.hash, width, height, || {
            let (width, height) = (img.img.image.width, img.img.image.height);
            let data = match img.img.image.alpha_type {
                ImageAlphaType::Alpha => premultiplied(img.img.image.data.data()),
                ImageAlphaType::AlphaPremultiplied => img.img.image.data,
            };

            Image {
                width,
                height,
                data,
                pixel_format: PixelFormat::Rgba,
            }
        });
    }

    fn draw_svg<'b>(
        &mut self,
        svg: floem_renderer::Svg<'b>,
        rect: Rect,
        brush: Option<impl Into<BrushRef<'b>>>,
    ) {
        let brush = brush.map(Into::into);
        let pose = brush.and_then(Pose::of);
        let own_colors = brush.is_none() || pose.is_some_and(|pose| pose.ink.is_none());
        let paint = match pose {
            Some(pose) => {
                let ink = pose.ink.unwrap_or(Color::WHITE).with_alpha(pose.alpha);
                Some(self.vger.color_paint(vger_color(ink)))
            }
            None => brush_to_paint(
                &mut self.vger,
                brush.unwrap_or(BrushRef::Solid(Color::WHITE)),
                self.transform,
            ),
        };
        let Some(paint) = paint else {
            return;
        };
        let (scale_x, scale_y, _) = self.scale_components();
        let drawn = pose.map_or(rect.size(), |pose| pose.drawn);
        let width = (drawn.width * scale_x.abs()).round().max(1.0) as u32;
        let height = (drawn.height * scale_y.abs()).round().max(1.0) as u32;
        let picture = || {
            let mut img = tiny_skia::Pixmap::new(width, height).unwrap();
            let scale = (width as f32 / svg.tree.size().width())
                .min(height as f32 / svg.tree.size().height());
            let transform = tiny_skia::Transform::from_scale(scale, scale);
            resvg::render(svg.tree, transform, &mut img.as_mut());
            img.take()
        };
        let Some(pose) = pose else {
            let corner = self.device_transform() * rect.origin();
            let (x, y) = (corner.x.round() as f32, corner.y.round() as f32);
            self.vger
                .render_svg(x, y, svg.hash, width, height, picture, paint, own_colors);
            return;
        };
        let center = self.device_transform() * rect.center();
        let stretch = |now: f64, drawn: u32| (now / f64::from(drawn)) as f32;
        self.vger.save();
        self.vger
            .translate(LocalVector::new(center.x as f32, center.y as f32));
        self.vger.rotate(pose.turn as f32);
        self.vger.scale(LocalVector::new(
            stretch(rect.width() * scale_x.abs(), width),
            stretch(rect.height() * scale_y.abs(), height),
        ));
        self.vger.render_svg(
            width as f32 * -0.5,
            height as f32 * -0.5,
            svg.hash,
            width,
            height,
            picture,
            paint,
            own_colors,
        );
        self.vger.restore();
    }

    fn set_transform(&mut self, transform: Affine) {
        self.transform = transform;
    }

    fn set_z_index(&mut self, z_index: i32) {
        self.vger.set_z_index(z_index);
    }

    fn clip(&mut self, shape: &impl Shape) {
        let (rect, radius) = if let Some(rect) = shape.as_rect() {
            (rect, 0.0)
        } else if let Some(rect) = shape.as_rounded_rect() {
            (rect.rect(), rect.radii().top_left)
        } else {
            (shape.bounding_box(), 0.0)
        };

        let (_, _, scale) = self.scale_components();
        let bounds = self.device_transform().transform_rect_bbox(rect);
        let active = self.clips.push(ActiveClip {
            bounds,
            radius: (radius * scale) as f32,
            scissor: local_rect(bounds),
        });
        apply_scissor(&mut self.vger, Some(active));
    }

    fn clear_clip(&mut self) {
        let active = self.clips.pop();
        apply_scissor(&mut self.vger, active);
    }

    fn finish(&mut self, pre_present: impl FnOnce()) -> FinishedFrame {
        if self.capture {
            let image = self.render_image();
            image.map_or(FinishedFrame::Dropped, FinishedFrame::Captured)
        } else {
            let frame = match self.surface.get_current_texture() {
                CurrentSurfaceTexture::Success(frame)
                | CurrentSurfaceTexture::Suboptimal(frame) => frame,
                CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Outdated => {
                    self.surface.configure(&self.device, &self.config);
                    return FinishedFrame::Dropped;
                }
                _ => return FinishedFrame::Dropped,
            };
            let texture_view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let desc = wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &texture_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                multiview_mask: None,
                occlusion_query_set: None,
            };

            self.vger.encode(&desc);
            pre_present();
            self.queue.present(frame);
            FinishedFrame::Presented
        }
    }

    fn push_layer(
        &mut self,
        _blend: impl Into<peniko::BlendMode>,
        _alpha: f32,
        _transform: Affine,
        _clip: &impl Shape,
    ) {
    }

    fn pop_layer(&mut self) {}

    fn debug_info(&self) -> String {
        use std::fmt::Write;

        let mut out = String::new();
        writeln!(out, "name: Vger").ok();
        writeln!(out, "info: {:#?}", self.adapter.get_info()).ok();

        out
    }
}

/// The same pixels as all pictures of the atlas have them.
fn premultiplied(pixels: &[u8]) -> Blob<u8> {
    let (pixels, _) = pixels.as_chunks::<4>();
    let multiplied = pixels.iter().flat_map(|&[r, g, b, a]| {
        let part = |color: u8| ((u16::from(color) * u16::from(a) + 127) / 255) as u8;
        [part(r), part(g), part(b), a]
    });
    Blob::from(multiplied.collect::<Vec<_>>())
}

fn local_rect(rect: Rect) -> LocalRect {
    let corner = |x: f64, y: f64| LocalPoint::new(x as f32, y as f32);
    let (min, max) = (corner(rect.x0, rect.y0), corner(rect.x1, rect.y1));
    LocalRect::new(min, (max - min).to_size())
}

fn scale_components(transform: Affine) -> (f64, f64, f64) {
    let coeffs = transform.as_coeffs();
    let scale_x = coeffs[0].hypot(coeffs[1]);
    let scale_y = coeffs[2].hypot(coeffs[3]);
    let uniform = (scale_x + scale_y) * 0.5;
    (scale_x, scale_y, uniform)
}

fn vger_point(transform: Affine, point: Point) -> LocalPoint {
    let point = transform * point;
    LocalPoint::new(point.x as f32, point.y as f32)
}

/// The paint of `brush`, for a shape that vger is given in other coordinates: those that `to` takes
/// the brush's own to. `None` for a brush that vger has no paint for.
fn brush_to_paint(vger: &mut Vger, brush: BrushRef<'_>, to: Affine) -> Option<PaintIndex> {
    let gradient = match brush {
        BrushRef::Solid(color) => return Some(vger.color_paint(vger_color(color))),
        BrushRef::Gradient(gradient) => gradient,
        BrushRef::Image(_) => return None,
    };
    let GradientKind::Linear(LinearGradientPosition { start, end }) = gradient.kind else {
        return None;
    };
    let [first, second, ..] = &gradient.stops[..] else {
        return None;
    };
    let at = |offset: f32| start.lerp(end, offset.into());
    let (start, end) = gradient_line(at(first.offset), at(second.offset), to);
    Some(vger.linear_gradient(
        vger_point(Affine::IDENTITY, start),
        vger_point(Affine::IDENTITY, end),
        vger_color(first.color.to_alpha_color()),
        vger_color(second.color.to_alpha_color()),
        0.0,
    ))
}

/// The line of a gradient from `start` to `end` once `to` has moved its colors. One color lies along
/// lines at a right angle to it. A scale that is not the same both ways turns those another way
/// than the line, so its end is not where `to` takes `end`.
fn gradient_line(start: Point, end: Point, to: Affine) -> (Point, Point) {
    let line = end - start;
    let [a, b, c, d, ..] = to.inverse().as_coeffs();
    let steepest = Vec2::new(a * line.x + b * line.y, c * line.x + d * line.y);
    let start = to * start;
    let line = steepest * (line.hypot2() / steepest.hypot2());
    (
        start,
        if line.is_finite() {
            start + line
        } else {
            start
        },
    )
}

fn stroke_shape(
    vger: &mut Vger,
    transform: Affine,
    shape: &impl Shape,
    brush: BrushRef<'_>,
    stroke: &Stroke,
) {
    let (_, _, scale) = scale_components(transform);
    let width = (stroke.width * scale).round() as f32;
    let radius = if let Some(rect) = shape.as_rect() {
        // The outer edge goes half the width further out than the box, with a radius that is
        // as much larger.
        let radius = match stroke.join {
            Join::Miter => -width / 2.0,
            Join::Bevel | Join::Round => 0.0,
        };
        Some((rect, radius))
    } else {
        uniform_radius(shape).map(|(rect, radius)| (rect, (radius * scale) as f32))
    };
    let is_drawn = radius.is_some_and(|(rect, radius)| {
        draw_box(vger, transform, rect, |vger, rect, to| {
            if let Some(paint) = brush_to_paint(vger, brush, to) {
                vger.stroke_rect(rect.min(), rect.max(), radius, width, paint);
            }
        })
    });
    if is_drawn {
        return;
    }
    let Some(paint) = brush_to_paint(vger, brush, transform) else {
        return;
    };
    if let Some(line) = shape.as_line() {
        vger.stroke_segment(
            vger_point(transform, line.p0),
            vger_point(transform, line.p1),
            width,
            paint,
        );
        return;
    } else if let Some(circle) = shape.as_circle() {
        vger.stroke_arc(
            vger_point(transform, circle.center),
            (circle.radius * scale) as f32,
            width,
            0.0,
            std::f32::consts::PI,
            paint,
        );
        return;
    }

    for segment in shape.path_segments(0.001) {
        match segment {
            peniko::kurbo::PathSeg::Line(ln) => vger.stroke_segment(
                vger_point(transform, ln.p0),
                vger_point(transform, ln.p1),
                width,
                paint,
            ),
            peniko::kurbo::PathSeg::Quad(bez) => {
                vger.stroke_bezier(
                    vger_point(transform, bez.p0),
                    vger_point(transform, bez.p1),
                    vger_point(transform, bez.p2),
                    width,
                    paint,
                );
            }

            peniko::kurbo::PathSeg::Cubic(cubic) => {
                // Approximates the cubic curve (p0, p1, p2, p3) with a quadratic curve (p0, q1, p3)
                let q1 = ((cubic.p1.to_vec2() + cubic.p2.to_vec2()) * 3.0
                    - cubic.p0.to_vec2()
                    - cubic.p3.to_vec2())
                    / 4.0;

                vger.stroke_bezier(
                    vger_point(transform, cubic.p0),
                    vger_point(transform, q1.to_point()),
                    vger_point(transform, cubic.p3),
                    width,
                    paint,
                );
            }
        }
    }
}

fn fill_shape(
    vger: &mut Vger,
    transform: Affine,
    path: &impl Shape,
    brush: BrushRef<'_>,
    blur_radius: f64,
) {
    let (_, _, scale) = scale_components(transform);
    let rect = path.as_rect().map(|rect| (rect, 0.0));
    let rect = rect.or_else(|| uniform_radius(path));
    let is_drawn = rect.is_some_and(|(rect, radius)| {
        draw_box(vger, transform, rect, |vger, rect, to| {
            if let Some(paint) = brush_to_paint(vger, brush, to) {
                vger.fill_rect(
                    rect,
                    (radius * scale) as f32,
                    paint,
                    (blur_radius * scale) as f32,
                );
            }
        })
    });
    if is_drawn {
        return;
    }
    let Some(paint) = brush_to_paint(vger, brush, transform) else {
        return;
    };
    if let Some(circle) = path.as_circle() {
        vger.fill_circle(
            vger_point(transform, circle.center),
            (circle.radius * scale) as f32,
            paint,
        );
        return;
    }

    fill_path(vger, transform, path, paint);
}

/// Fills all parts of `path`, which `transform` takes to device pixels.
fn fill_path(vger: &mut Vger, transform: Affine, path: &impl Shape, paint: PaintIndex) {
    let local = |point: Point| {
        let point = transform * point;
        LocalPoint::new(point.x as f32, point.y as f32)
    };
    // vger takes a part that begins where an open one ends for more of it.
    let close = |vger: &mut Vger, pen: Point, start: Point| {
        if pen != start {
            vger.quad_to(local(start), local(start));
        }
    };
    let (mut start, mut pen) = (Point::ORIGIN, Point::ORIGIN);
    for element in path.path_elements(0.001) {
        let (control, to) = match element {
            PathEl::MoveTo(to) => {
                close(vger, pen, start);
                vger.move_to(local(to));
                (start, pen) = (to, to);
                continue;
            }
            PathEl::ClosePath => {
                close(vger, pen, start);
                pen = start;
                continue;
            }
            PathEl::LineTo(to) => (to, to),
            PathEl::QuadTo(control, to) => (control, to),
            PathEl::CurveTo(p1, p2, to) => {
                // Approximates the cubic curve (p0, p1, p2, p3) with a quadratic curve
                // (p0, q1, p3).
                let control =
                    ((p1.to_vec2() + p2.to_vec2()) * 3.0 - pen.to_vec2() - to.to_vec2()) / 4.0;
                (control.to_point(), to)
            }
        };
        vger.quad_to(local(control), local(to));
        pen = to;
    }
    close(vger, pen, start);
    vger.fill(paint);
}

/// The box and the radius of a rounded box with one radius for all its corners.
fn uniform_radius(shape: &impl Shape) -> Option<(Rect, f64)> {
    let rounded = shape.as_rounded_rect()?;
    let radii = rounded.radii();
    let radius = radii.top_left;
    [radii.top_right, radii.bottom_right, radii.bottom_left]
        .iter()
        .all(|other| *other == radius)
        .then(|| (rounded.rect(), radius))
}

/// How a moving picture is drawn: turned about its middle, see-through, and stretched from the one
/// size it was drawn in, so that a movement does not need a new picture for each frame.
///
/// Floem has no way to say this, so it arrives as a linear gradient that no gradient can be: one
/// without colour stops. Its start is the size, and its end the turn and the opacity. A single
/// stop gives all of the picture that colour.
#[derive(Clone, Copy)]
struct Pose {
    drawn: Size,
    turn: f64,
    alpha: f32,
    ink: Option<Color>,
}

impl Pose {
    fn of(brush: BrushRef<'_>) -> Option<Self> {
        let BrushRef::Gradient(gradient) = brush else {
            return None;
        };
        let peniko::GradientKind::Linear(line) = &gradient.kind else {
            return None;
        };
        let ink = match &gradient.stops[..] {
            [] => None,
            [only] => Some(only.color.to_alpha_color()),
            _ => return None,
        };
        Some(Self {
            drawn: line.start.to_vec2().to_size(),
            turn: line.end.x,
            alpha: line.end.y as f32,
            ink,
        })
    }
}

/// A turn about the origin, then a move, and the box that they take to where `transform` takes
/// `rect`. None if that is not a box, as with a skew.
fn turned_box(transform: Affine, rect: Rect) -> Option<(Vec2, f64, Rect)> {
    let [a, b, c, d, e, f] = transform.as_coeffs();
    let (scale_x, scale_y) = (a.hypot(b), c.hypot(d));
    if (a * c + b * d).abs() > 1e-6 * scale_x * scale_y {
        return None;
    }
    let scale_y = scale_y.copysign(a * d - b * c);
    let (from, to) = (rect.origin(), Point::new(rect.x1, rect.y1));
    let rect = Rect::from_points(
        (from.x * scale_x, from.y * scale_y),
        (to.x * scale_x, to.y * scale_y),
    );
    Some((Vec2::new(e, f), b.atan2(a), rect))
}

/// Has `draw` draw `rect` as `transform` puts it, and gives it what takes a point of `rect` to the
/// coordinates it draws in. False if vger cannot draw that as a box.
fn draw_box(
    vger: &mut Vger,
    transform: Affine,
    rect: Rect,
    draw: impl FnOnce(&mut Vger, LocalRect, Affine),
) -> bool {
    let Some((offset, angle, rect)) = turned_box(transform, rect) else {
        return false;
    };
    let turned = angle != 0.0;
    let mut to = transform;
    let offset = if turned {
        to = Affine::rotate(-angle) * Affine::translate(-offset) * transform;
        vger.save();
        vger.translate(LocalVector::new(offset.x as f32, offset.y as f32));
        vger.rotate(angle as f32);
        Vec2::ZERO
    } else {
        offset
    };
    draw(vger, local_rect(rect + offset), to);
    if turned {
        vger.restore();
    }
    true
}

fn vger_color(color: Color) -> floem_vger_rs::Color {
    floem_vger_rs::Color {
        r: color.components[0],
        g: color.components[1],
        b: color.components[2],
        a: color.components[3],
    }
}

/// What to do to a glyph's outline once it is emboldened, then to slant it. swash's embolden
/// leaves the left and lower edges where they are, so the outline goes back to the left by the
/// whole strength, and down by `bold`, the part that is synthetic bold.
fn outline_transform(embolden: f32, bold: f32, skew: Option<f32>) -> Option<Transform> {
    if embolden == 0.0 && bold == 0.0 && skew.is_none() {
        return None;
    }
    let mut transform = Transform::skew(Angle::from_degrees(skew.unwrap_or(0.0)), Angle::ZERO);
    transform.x = -(embolden + bold) - bold * transform.yx;
    transform.y = -bold;
    Some(transform)
}

/// Renders a glyph with its edges `embolden` device pixels thicker, and `bold` more for synthetic
/// bold. A color glyph is not thickened, and so not moved.
fn render_glyph(
    scaler: &mut Scaler<'_>,
    glyph_id: u16,
    offset: Vector,
    embolden: f32,
    bold: f32,
    skew: Option<f32>,
) -> Option<swash::scale::image::Image> {
    let mut render = |sources: &[Source], embolden: f32, bold: f32| {
        Render::new(sources)
            .format(Format::Alpha)
            .offset(offset)
            .embolden(embolden + bold)
            .transform(outline_transform(embolden, bold, skew))
            .render(scaler, glyph_id)
    };
    render(
        &[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
        ],
        0.0,
        0.0,
    )
    .or_else(|| render(&[Source::Outline], embolden, bold))
}

/// Draws glyph `glyph_id` of `run` with its origin at device position (`x`, `y`).
#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    vger: &mut Vger,
    run: &RunGlyphs,
    font_ref: FontRef<'_>,
    normalized_coords: &[i16],
    glyph_id: u16,
    x: f32,
    y: f32,
    paint: PaintIndex,
) {
    let (key, (pixel_x, pixel_y), offset) = run.key(glyph_id, x, y);
    vger.render_glyph(
        pixel_x,
        pixel_y,
        key,
        || {
            let image = SCALE_CONTEXT.with_borrow_mut(|ctx| {
                let mut scaler = ctx
                    .builder(font_ref)
                    .size(run.scaled_size)
                    .hint(run.hint)
                    .normalized_coords(normalized_coords)
                    .build();
                let bold = if run.synthetic_bold {
                    synthetic_bold_strength(run.scaled_size)
                } else {
                    0.0
                };
                // swash's offset is y-up, so moving a glyph down the screen takes a negative y.
                let offset = Vector::new(offset.0, -offset.1);
                render_glyph(&mut scaler, glyph_id, offset, run.embolden, bold, run.skew)
            });
            match image {
                Some(img) => GlyphImage {
                    colored: img.content != swash::scale::image::Content::Mask,
                    data: img.data.into(),
                    width: img.placement.width,
                    height: img.placement.height,
                    left: img.placement.left,
                    top: img.placement.top,
                },
                None => GlyphImage {
                    data: Blob::new(Arc::new([])),
                    width: 0,
                    height: 0,
                    left: 0,
                    top: 0,
                    colored: false,
                },
            }
        },
        paint,
    );
}

/// The quarter of a pixel nearest to `pos`: the whole pixel it is in, and which quarter of it.
fn nearest_quarter(pos: f32) -> (f32, u8) {
    let quarters = (pos * 4.0).round();
    let pixel = (quarters / 4.0).floor();
    (pixel, (quarters - pixel * 4.0) as u8)
}

/// The parts of a glyph's cache key that every glyph of one run shares.
struct RunGlyphs {
    font_blob_id: u64,
    font_index: u32,
    /// The font size in device pixels.
    scaled_size: f32,
    hint: bool,
    instance: FontInstance,
    /// The window's embolden strength in device pixels.
    embolden: f32,
    synthetic_bold: bool,
    skew: Option<f32>,
}

impl RunGlyphs {
    fn new(
        props: &GlyphRunProps<'_>,
        scale: f64,
        embolden: EmboldenRule,
        color: Color,
        instance: FontInstance,
    ) -> Self {
        let scaled_size = props.font_size * scale as f32;
        Self {
            font_blob_id: props.font.data.id(),
            font_index: props.font.index,
            scaled_size,
            hint: props.hint,
            instance,
            embolden: embolden.strength(scaled_size, scale, color),
            synthetic_bold: props.synthetic_bold,
            skew: props.slant_degrees(),
        }
    }

    /// The cache key for glyph `glyph_id` drawn at device position (`x`, `y`), the pixel to draw
    /// it at, and the subpixel offset to rasterise it at.
    fn key(&self, glyph_id: u16, x: f32, y: f32) -> (GlyphKey, (f32, f32), (f32, f32)) {
        let (pixel_x, x_bin) = nearest_quarter(x);
        // Mujrim: every line of text stands on a whole pixel. Between two of them the level strokes
        // of all its letters are smeared over both.
        let (pixel_y, y_bin) = (y.round(), 0);
        let key = GlyphKey {
            font_blob_id: self.font_blob_id,
            font_index: self.font_index,
            glyph_id,
            size_bits: self.scaled_size.to_bits(),
            subpx: (x_bin, y_bin),
            hint: self.hint,
            embolden_bits: self.embolden.to_bits(),
            synthetic_bold: self.synthetic_bold,
            skew_bits: self.skew.unwrap_or(0.0).to_bits(),
            instance: self.instance,
        };
        (
            key,
            (pixel_x, pixel_y),
            (f32::from(x_bin) / 4.0, f32::from(y_bin) / 4.0),
        )
    }
}

/// Renders what `vger` has recorded since `begin` into an image `surface_width` by `height`.
fn render_to_image(
    device: &Device,
    queue: &Queue,
    vger: &mut Vger,
    surface_width: u32,
    height: u32,
) -> Option<peniko::ImageBrush> {
    let width_align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT - 1;
    let width = (surface_width + width_align) & !width_align;
    let texture_desc = wgpu::TextureDescriptor {
        size: wgpu::Extent3d {
            width: surface_width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        label: Some("render_texture"),
        view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
        texture_binding_view_dimension: None,
    };
    let texture = device.create_texture(&texture_desc);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let desc = wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: StoreOp::Store,
            },
            depth_slice: None,
        })],
        ..Default::default()
    };

    vger.encode(&desc);

    let bytes_per_pixel = 4;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (width as u64 * height as u64 * bytes_per_pixel),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bytes_per_row = width * bytes_per_pixel as u32;
    assert!(bytes_per_row.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));

    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: None,
            },
        },
        texture_desc.size,
    );
    let command_buffer = encoder.finish();
    queue.submit(Some(command_buffer));
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;

    let slice = buffer.slice(..);
    let (tx, rx) = sync_channel(1);
    slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());

    loop {
        if let Ok(r) = rx.try_recv() {
            break r.ok()?;
        }
        if let wgpu::PollStatus::WaitSucceeded =
            device.poll(wgpu::PollType::wait_indefinitely()).ok()?
        {
            rx.recv().ok()?.ok()?;
            break;
        }
    }

    let mut cropped_buffer = Vec::new();
    let buffer: Vec<u8> = slice.get_mapped_range().ok()?.to_vec();

    let mut cursor = 0;
    let row_size = surface_width as usize * bytes_per_pixel as usize;
    for _ in 0..height {
        cropped_buffer.extend_from_slice(&buffer[cursor..(cursor + row_size)]);
        cursor += bytes_per_row as usize;
    }

    Some(peniko::ImageBrush::new(ImageData {
        data: Blob::new(Arc::new(cropped_buffer)),
        format: peniko::ImageFormat::Rgba8,
        alpha_type: peniko::ImageAlphaType::AlphaPremultiplied,
        width: surface_width,
        height,
    }))
    // RgbaImage::from_raw(surface_width, height, cropped_buffer).map(DynamicImage::ImageRgba8)
}

/// A clip as vger applies it: device-space bounds, the corner radius in device pixels, and the
/// scissor rect.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ActiveClip {
    bounds: Rect,
    radius: f32,
    scissor: floem_vger_rs::defs::LocalRect,
}

/// The clips pushed by `Renderer::clip` and not yet popped by `Renderer::clear_clip`.
#[derive(Debug, Default)]
struct ClipStack {
    active: Vec<ActiveClip>,
}

impl ClipStack {
    /// Pushes `clip` intersected with the active clip, and returns the result.
    ///
    /// vger's scissor is one rounded rect, so a clip inside another becomes the intersection of
    /// their device-space bounds, keeping a corner radius only where the intersection is that
    /// clip's own bounds.
    fn push(&mut self, clip: ActiveClip) -> ActiveClip {
        let active = match self.active.last() {
            None => clip,
            Some(outer) => {
                let bounds = outer.bounds.intersect(clip.bounds);
                let radius = if bounds == clip.bounds {
                    clip.radius
                } else if bounds == outer.bounds {
                    outer.radius
                } else {
                    0.
                };
                ActiveClip {
                    bounds,
                    radius,
                    scissor: floem_vger_rs::defs::LocalRect::new(
                        floem_vger_rs::defs::LocalPoint::new(bounds.x0 as f32, bounds.y0 as f32),
                        floem_vger_rs::defs::LocalSize::new(
                            bounds.width() as f32,
                            bounds.height() as f32,
                        ),
                    ),
                }
            }
        };
        self.active.push(active);
        active
    }

    /// Pops the last clip and returns the clip active again, if any. A pop with nothing pushed
    /// leaves drawing unclipped.
    fn pop(&mut self) -> Option<ActiveClip> {
        self.active.pop();
        self.active()
    }

    fn clear(&mut self) {
        self.active.clear();
    }

    fn active(&self) -> Option<ActiveClip> {
        self.active.last().copied()
    }

    /// The device-space bounds glyph culling keeps to.
    fn bounds(&self) -> Option<Rect> {
        self.active().map(|clip| clip.bounds)
    }
}

fn apply_scissor(vger: &mut Vger, clip: Option<ActiveClip>) {
    match clip {
        Some(clip) => vger.scissor(clip.scissor, clip.radius),
        None => vger.reset_scissor(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pose_is_told_from_a_gradient() {
        let pose = peniko::Gradient::new_linear((64.0, 48.0), (0.5, 0.25));
        let read = Pose::of((&pose).into()).expect("a pose");
        assert_eq!((read.drawn, read.turn), (Size::new(64.0, 48.0), 0.5));
        assert_eq!((read.alpha, read.ink), (0.25, None));
        let flash = pose.with_stops([Color::WHITE]);
        let read = Pose::of((&flash).into()).expect("a pose");
        assert_eq!(read.ink, Some(Color::WHITE));
        let gradient = peniko::Gradient::new_linear((0.0, 0.0), (1.0, 0.0))
            .with_stops([Color::WHITE, Color::BLACK]);
        assert!(Pose::of((&gradient).into()).is_none());
        assert!(Pose::of(BrushRef::Solid(Color::WHITE)).is_none());
    }

    #[test]
    fn pictures_are_multiplied_with_their_opacity() {
        let pixels = premultiplied(&[200, 100, 0, 128, 9, 9, 9, 255, 9, 9, 9, 0]);
        assert_eq!(pixels.data(), [100, 50, 0, 128, 9, 9, 9, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn letters_stand_on_whole_pixels() {
        let run = RunGlyphs {
            font_blob_id: 1,
            font_index: 0,
            scaled_size: 17.5,
            hint: false,
            instance: FontInstance::DEFAULT,
            embolden: 0.0,
            synthetic_bold: false,
            skew: None,
        };
        for (y, line) in [(20.0, 20.0), (20.3, 20.0), (20.75, 21.0)] {
            let (_, (x, pixel), (offset_x, offset_y)) = run.key(5, 10.25, y);
            assert_eq!((pixel, offset_y), (line, 0.0));
            assert_eq!((x, offset_x), (10.0, 0.25));
        }
    }
}
