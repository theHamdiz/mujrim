//! Parsed SVG trees shared by board pieces, annotation badges, and chrome icons.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use floem::Renderer;
use floem::context::PaintCx;
use floem::kurbo::{Point, Rect, Size};
use floem::peniko::{Blob, Color, Gradient, ImageAlphaType, ImageData, ImageFormat};

use crate::app_core::board_art::Texture;
use crate::app_core::remains;

thread_local! {
    static TREES: RefCell<HashMap<Box<str>, usvg::Tree>> = RefCell::new(HashMap::new());
}

pub fn draw(cx: &mut PaintCx<'_>, svg: &str, rect: Rect) {
    with_tree(svg, |tree| {
        let hash = svg.as_bytes();
        cx.draw_svg(
            floem::RendererSvg { tree, hash },
            rect,
            None::<&floem::peniko::Brush>,
        );
    });
}

/// Draws a picture made of pixels over all of `rect`.
pub fn draw_texture(cx: &mut PaintCx<'_>, picture: &Texture, rect: Rect) {
    let image = ImageData {
        data: Blob::new(Arc::new(Arc::clone(&picture.pixels))),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::AlphaPremultiplied,
        width: picture.wide,
        height: picture.high,
    };
    let hash = &picture.id.to_le_bytes();
    let img = image.into();
    cx.draw_img(floem_renderer::Img { img, hash }, rect);
}

/// The same picture, see-through. The renderer has no opacity for pictures.
pub fn draw_faded(cx: &mut PaintCx<'_>, svg: &str, rect: Rect, strength: f64) {
    type Level = (Box<str>, u8);
    thread_local! {
        static FADED: RefCell<HashMap<Level, Box<str>>> = RefCell::new(HashMap::new());
    }
    // Every strength is a picture of its own, so there are only a few.
    let level = (strength.clamp(0.0, 1.0) * 10.0).round() as u8;
    match level {
        0 => return,
        10 => return draw(cx, svg, rect),
        _ => {}
    }
    FADED.with(|cache| {
        let mut cache = cache.borrow_mut();
        let faded = cache
            .entry((svg.into(), level))
            .or_insert_with(|| faded(svg, level).into());
        draw(cx, faded, rect);
    });
}

/// How a moving picture is drawn. Its size when it stands still is `drawn`.
#[derive(Clone, Copy, Debug)]
pub struct Posed {
    pub center: Point,
    pub size: Size,
    pub drawn: Size,
    /// Clockwise, in radians.
    pub turn: f64,
    pub alpha: f64,
    /// One colour for all of the picture, in place of its own.
    pub ink: Option<Color>,
}

/// Draws a picture that moves. The graphics card turns, stretches and fades the one picture that
/// was made for the size in which it stands.
pub fn draw_posed(cx: &mut PaintCx<'_>, svg: &str, posed: &Posed) {
    if posed.alpha <= 0.004 || posed.size.width < 1.0 || posed.size.height < 1.0 {
        return;
    }
    let rect = Rect::from_center_size(posed.center, posed.size);
    // The other renderers know nothing of turning.
    if !matches!(**cx, floem::paint::renderer::Renderer::Active(_)) {
        if posed.ink.is_none() {
            draw_faded(cx, svg, rect, posed.alpha);
        }
        return;
    }
    // This is how the vendored renderer is told about a pose, see `Pose` there.
    let start = (posed.drawn.width, posed.drawn.height);
    let mut pose = Gradient::new_linear(start, (posed.turn, posed.alpha.min(1.0)));
    if let Some(ink) = posed.ink {
        pose = pose.with_stops([ink]);
    }
    with_tree(svg, |tree| {
        let hash = svg.as_bytes();
        cx.draw_svg(floem::RendererSvg { tree, hash }, rect, Some(&pose));
    });
}

/// The splinter `number` of a picture, and the share of the whole that it shows.
pub fn splinter(svg: &str, number: u32) -> (Rc<str>, Rect) {
    type Number = (Box<str>, u32);
    thread_local! {
        static CUT: RefCell<HashMap<Number, (Rc<str>, Rect)>> = RefCell::new(HashMap::new());
    }
    CUT.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache
            .entry((svg.into(), number))
            .or_insert_with(|| cut(svg, &remains::splinter(number)))
            .clone()
    })
}

/// A grain of a picture: its place, from 0 to 1, and its colour.
pub type Grain = ((f64, f64), [u8; 4]);

/// How many grains lie beside each other.
pub const GRAINS: u32 = 22;

/// The picture as grains, without those that would be empty.
pub fn grains(svg: &str) -> Rc<[Grain]> {
    thread_local! {
        static GROUND: RefCell<HashMap<Box<str>, Rc<[Grain]>>> = RefCell::new(HashMap::new());
    }
    GROUND.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(grains) = cache.get(svg) {
            return grains.clone();
        }
        let grains: Rc<[Grain]> = grind(svg).into();
        cache.insert(svg.into(), grains.clone());
        grains
    })
}

fn grind(svg: &str) -> Vec<Grain> {
    let mut grains = Vec::new();
    with_tree(svg, |tree| {
        let Some(mut picture) = resvg::tiny_skia::Pixmap::new(GRAINS, GRAINS) else {
            return;
        };
        let scale = resvg::tiny_skia::Transform::from_scale(
            GRAINS as f32 / tree.size().width(),
            GRAINS as f32 / tree.size().height(),
        );
        resvg::render(tree, scale, &mut picture.as_mut());
        let place = |at: usize| (at as f64 + 0.5) / f64::from(GRAINS);
        let row = GRAINS as usize;
        grains.extend(
            picture
                .pixels()
                .iter()
                .enumerate()
                .filter_map(|(index, pixel)| {
                    let color = pixel.demultiply();
                    (color.alpha() > 70).then(|| {
                        let at = (place(index % row), place(index / row));
                        (
                            at,
                            [color.red(), color.green(), color.blue(), color.alpha()],
                        )
                    })
                }),
        );
    });
    grains
}

/// A picture as small as the splinter, and the share of the whole that it shows.
fn cut(svg: &str, corners: &[(f64, f64)]) -> (Rc<str>, Rect) {
    let mut size = (1.0, 1.0);
    with_tree(svg, |tree| {
        size = (
            f64::from(tree.size().width()),
            f64::from(tree.size().height()),
        );
    });
    let whole = Rect::new(0.0, 0.0, 1.0, 1.0);
    let first = Rect::from_origin_size(corners[0], (0.0, 0.0));
    let share = corners
        .iter()
        .fold(first, |share, corner| share.union_pt(*corner))
        .intersect(whole);
    let points = corners
        .iter()
        .map(|(x, y)| format!("{},{}", x * size.0, y * size.1))
        .collect::<Vec<_>>()
        .join(" ");
    let picture = svg.find("<svg").map_or("", |start| &svg[start..]);
    let (x, y) = (share.x0 * size.0, share.y0 * size.1);
    let (width, height) = (share.width() * size.0, share.height() * size.1);
    // The inner frame keeps a picture without a size of its own from filling the cut-out.
    let cut = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} {y} {width} {height}"><clipPath id="splinter"><polygon points="{points}"/></clipPath><g clip-path="url(#splinter)"><svg width="{}" height="{}">{picture}</svg></g></svg>"#,
        size.0, size.1
    );
    (cut.into(), share)
}

fn faded(svg: &str, level: u8) -> String {
    let mut size = (1.0, 1.0);
    with_tree(svg, |tree| {
        size = (tree.size().width(), tree.size().height());
    });
    let picture = svg.find("<svg").map_or("", |start| &svg[start..]);
    let (width, height) = size;
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}"><g opacity="{}">{picture}</g></svg>"#,
        f32::from(level) / 10.0
    )
}

/// Hands the parsed picture to `show`, unless it cannot be read. Every text is parsed once.
fn with_tree(svg: &str, show: impl FnOnce(&usvg::Tree)) {
    if svg.is_empty() {
        return;
    }
    TREES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.contains_key(svg)
            && let Ok(tree) =
                usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
        {
            cache.insert(svg.into(), tree);
        }
        if let Some(tree) = cache.get(svg) {
            show(tree);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::icons;
    use super::*;

    #[test]
    fn a_picture_is_parsed_once_and_a_broken_one_is_left_out() {
        let mut shown = 0;
        for svg in [icons::HOUSE, icons::FLAG, icons::HOUSE, "no picture", ""] {
            with_tree(svg, |_| shown += 1);
        }
        assert_eq!(shown, 3);
        assert_eq!(TREES.with(|cache| cache.borrow().len()), 2);
    }

    #[test]
    fn every_text_has_its_own_picture_wherever_it_is_stored() {
        // The same memory is used again and again here.
        for width in 1..40 {
            let svg =
                format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="9"/>"#);
            with_tree(&svg, |tree| assert_eq!(tree.size().width(), width as f32));
        }
    }

    #[test]
    fn a_faded_picture_keeps_its_size() {
        let piece = include_str!("../../assets/pieces/cburnett/wN.svg");
        let mut sizes = Vec::new();
        for svg in [piece, &faded(piece, 4)] {
            with_tree(svg, |tree| sizes.push(tree.size()));
        }
        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes[0], sizes[1]);
    }

    #[test]
    fn a_splinter_is_a_picture_of_its_own_size() {
        let piece = include_str!("../../assets/pieces/cburnett/wN.svg");
        let (picture, share) = cut(piece, &[(0.25, 0.25), (0.75, 0.25), (0.5, 0.5)]);
        assert_eq!(share, Rect::new(0.25, 0.25, 0.75, 0.5));
        let mut size = None;
        with_tree(&picture, |tree| size = Some(tree.size()));
        let size = size.expect("a picture that can be read");
        assert!((size.width() / size.height() - 2.0).abs() < 1e-3);
        // The piece keeps its scale: together, two halves are as wide as the whole.
        let wide = |svg: &str| {
            let mut width = 0.0;
            with_tree(svg, |tree| {
                width = tree
                    .root()
                    .abs_bounding_box()
                    .map_or(0.0, |bounds| bounds.width())
            });
            width
        };
        let (all, _) = cut(piece, &[(-1.0, -1.0), (3.0, -1.0), (-1.0, 3.0)]);
        assert!((wide(&all) - wide(piece)).abs() < 1e-3);
        assert!((wide(&picture) - wide(piece)).abs() < 1e-3);
    }

    #[test]
    fn grains_have_the_colours_of_the_piece() {
        let white = grains(include_str!("../../assets/pieces/cburnett/wN.svg"));
        let black = grains(include_str!("../../assets/pieces/cburnett/bN.svg"));
        let light = |grains: &[Grain]| {
            let sum = grains
                .iter()
                .map(|grain| u32::from(grain.1[0]))
                .sum::<u32>();
            sum / grains.len() as u32
        };
        assert!(white.len() > 60 && white.len() < (GRAINS * GRAINS) as usize);
        assert!(light(&white) > light(&black) + 80);
    }
}
