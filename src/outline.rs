use std::{fs, path::Path};

use anyhow::{Context, Result, bail, ensure};
use kurbo::{Affine, BezPath, CubicBez, PathEl, Point, Shape};
use tiny_skia_path::PathSegment;
use ttf_parser::{Face, GlyphId, OutlineBuilder};
use usvg::{FillRule, Group, ImageHrefResolver, Node, Options, Paint, Tree};
use write_fonts::tables::glyf::SimpleGlyph;

use crate::font::UNITS_PER_EM;

#[derive(Default)]
struct Pen(BezPath);

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0
            .quad_to((f64::from(x1), f64::from(y1)), (f64::from(x), f64::from(y)));
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.curve_to(
            (f64::from(x1), f64::from(y1)),
            (f64::from(x2), f64::from(y2)),
            (f64::from(x), f64::from(y)),
        );
    }

    fn close(&mut self) {
        self.0.close_path();
    }
}

pub fn from_font(face: &Face<'_>, id: GlyphId) -> Result<(SimpleGlyph, u16)> {
    let tables = face.tables();
    ensure!(
        tables.glyf.is_some() || tables.cff.is_some() || tables.cff2.is_some(),
        "font has no TrueType or CFF outlines"
    );
    ensure!(
        !face.is_color_glyph(id)
            && face.glyph_svg_image(id).is_none()
            && face.glyph_raster_image(id, u16::MAX).is_none(),
        "glyph uses color, SVG or bitmap data"
    );
    let mut pen = Pen::default();
    let scale = f64::from(UNITS_PER_EM) / f64::from(face.units_per_em());
    let advance = face
        .glyph_hor_advance(id)
        .context("missing horizontal advance")?;
    let advance = (f64::from(advance) * scale).round();
    ensure!(
        advance <= f64::from(u16::MAX),
        "horizontal advance is out of range"
    );
    if face.outline_glyph(id, &mut pen).is_none() {
        ensure!(pen.0.is_empty(), "incomplete outline");
    }
    if pen.0.area() > 0.0 {
        pen.0 = pen.0.reverse_subpaths();
    }
    Ok((to_glyph(&(Affine::scale(scale) * pen.0))?, advance as u16))
}

pub fn from_svg(path: &Path) -> Result<(SimpleGlyph, u16)> {
    let xml = fs::read_to_string(path)?;
    let document = roxmltree::Document::parse(&xml)?;
    ensure!(
        !document.descendants().any(|node| {
            node.is_element()
                && matches!(node.tag_name().name(), "text" | "image" | "foreignObject")
        }),
        "convert SVG text and images to filled outlines"
    );
    let options = Options {
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Options::default()
    };
    let tree = Tree::from_xmltree(&document, &options)?;
    let mut outline = BezPath::new();
    collect_paths(tree.root(), &mut outline)?;
    let bounds = outline.bounding_box();
    ensure!(
        bounds.width() > 0.0 && bounds.height() > 0.0,
        "SVG needs a two-dimensional filled outline"
    );
    let em = f64::from(UNITS_PER_EM);
    let scale = (em - 100.0) / bounds.width().max(bounds.height());
    let fit = Affine::translate((em / 2.0, em / 2.0))
        * Affine::scale(scale)
        * Affine::translate(-bounds.center().to_vec2());
    Ok((to_glyph(&(fit * outline))?, UNITS_PER_EM))
}

fn collect_paths(group: &Group, outline: &mut BezPath) -> Result<()> {
    ensure!(
        group.clip_path().is_none()
            && group.mask().is_none()
            && group.filters().is_empty()
            && group.opacity().get() == 1.0,
        "flatten SVG clipping, masks, filters and group opacity before importing"
    );
    for node in group.children() {
        match node {
            Node::Group(group) => collect_paths(group, outline)?,
            Node::Path(path) if path.is_visible() => {
                ensure!(
                    path.stroke().is_none(),
                    "convert SVG strokes to filled outlines"
                );
                let Some(fill) = path.fill() else { continue };
                ensure!(
                    matches!(fill.paint(), Paint::Color(_)) && fill.opacity().get() == 1.0,
                    "use solid opaque SVG fills"
                );
                ensure!(
                    fill.rule() == FillRule::NonZero,
                    "convert SVG even-odd fills to nonzero winding"
                );
                let ts = path.abs_transform();
                let transform = Affine::scale_non_uniform(1.0, -1.0)
                    * Affine::new([ts.sx, ts.ky, ts.kx, ts.sy, ts.tx, ts.ty].map(f64::from));
                let point = |p: tiny_skia_path::Point| {
                    transform * Point::new(f64::from(p.x), f64::from(p.y))
                };
                let mut filled_path: BezPath = path
                    .data()
                    .segments()
                    .map(|segment| match segment {
                        PathSegment::MoveTo(p) => PathEl::MoveTo(point(p)),
                        PathSegment::LineTo(p) => PathEl::LineTo(point(p)),
                        PathSegment::QuadTo(a, b) => PathEl::QuadTo(point(a), point(b)),
                        PathSegment::CubicTo(a, b, c) => {
                            PathEl::CurveTo(point(a), point(b), point(c))
                        }
                        PathSegment::Close => PathEl::ClosePath,
                    })
                    .collect();
                // TrueType outer contours run clockwise in y-up coordinates.
                if filled_path.area() > 0.0 {
                    filled_path = filled_path.reverse_subpaths();
                }
                outline.extend(filled_path);
            }
            Node::Path(_) => {}
            _ => bail!("convert SVG content to filled outlines"),
        }
    }
    Ok(())
}

fn to_glyph(outline: &BezPath) -> Result<SimpleGlyph> {
    if outline.is_empty() {
        return Ok(SimpleGlyph::default());
    }
    let mut quadratic = BezPath::new();
    let mut current = Point::ZERO;
    let mut start = Point::ZERO;
    for &element in outline.elements() {
        for point in element_point_iter(element) {
            ensure!(
                [point.x, point.y]
                    .into_iter()
                    .all(|v| (-32767.0..=32767.0).contains(&v)),
                "outline coordinates exceed TrueType range"
            );
        }
        match element {
            PathEl::CurveTo(a, b, end) => {
                for (_, _, quad) in CubicBez::new(current, a, b, end).to_quads(0.5) {
                    quadratic.quad_to(quad.p1, quad.p2);
                }
                current = end;
            }
            PathEl::MoveTo(point) => {
                current = point;
                start = point;
                quadratic.push(element);
            }
            PathEl::LineTo(end) | PathEl::QuadTo(_, end) => {
                current = end;
                quadratic.push(element);
            }
            PathEl::ClosePath => {
                current = start;
                quadratic.push(element);
            }
        }
    }
    let glyph = SimpleGlyph::from_bezpath(&quadratic)
        .map_err(|error| anyhow::anyhow!("invalid outline: {error:?}"))?;
    let (mut x, mut y) = (0i16, 0i16);
    for point in glyph.contours.iter().flat_map(|contour| contour.iter()) {
        ensure!(
            point.x.checked_sub(x).is_some() && point.y.checked_sub(y).is_some(),
            "outline point deltas exceed TrueType range"
        );
        (x, y) = (point.x, point.y);
    }
    Ok(glyph)
}

fn element_point_iter(element: PathEl) -> impl Iterator<Item = Point> {
    match element {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => [Some(p), None, None],
        PathEl::QuadTo(a, b) => [Some(a), Some(b), None],
        PathEl::CurveTo(a, b, c) => [Some(a), Some(b), Some(c)],
        PathEl::ClosePath => [None; 3],
    }
    .into_iter()
    .flatten()
}
