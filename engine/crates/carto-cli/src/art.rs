//! `carto art add rect|path|text|frame|image|scale-bar|north-arrow`, `list`,
//! `get`, `set`, `crop` and `remove` (#837, #842, #845, #844, #874, #853,
//! #865; frames in `crate::art_frame`, images in `crate::art_image`): artwork on a
//! package's pages, through `Session::add_rect`, `add_path`, `add_text`,
//! `art_list`, `art_get`, `path_get`, `text_get`, `set_art`,
//! `set_path_nodes`, `set_text`, `set_art_locked` and `remove_art`. Positions and sizes
//! are page lengths (`20mm`, `1.5in`, `12pt`, a bare number of points), x
//! right and y down from the trim box's top-left corner; `--json` prints the
//! engine's JSON exactly (`ArtRecord`, or `PathRecord` for `art get` of a
//! path, as `Engine.art_*` and the `art.*` rows return them).
//!
//! A path's nodes are given as SVG path data (`--svg-d`), in points of the
//! path's own space, whose origin `--at` puts on the page (the page's
//! top-left corner when omitted, so the data's coordinates are page
//! points). SVG path data is the syntax every illustration tool and the
//! SVG export already speak, so no mini-syntax of our own is needed;
//! `--subpaths` takes the engine's `Subpath` JSON instead, for exact node
//! ids and modes.
//!
//! Point text (`art add text --text … --font … --size …`) is placed by its
//! anchor, the first line's baseline at the end `--align` names; `\n` in
//! `--text` is kept as typed, so a line break is a real newline in the
//! argument (`$'Larkspur\nRange'` in a shell). `--box` wraps it in a box
//! whose top-left corner is `--at`, `--on-path` sets it along a path
//! (#851, `crate::art_text`).

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_core::ArtKind;
use carto_core::art::Paint;
use carto_core::art::{FillRule, FontSpec, Subpath, TextAlign};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;
use carto_session::{
    ArtPatch, ArtRecord, PathNodes, PathSpec, RectSpec, Session, TextLayout, TextPatch, TextSpec,
};
use clap::{ArgGroup, Subcommand};

use crate::color::parse_paint_ref;
use crate::page::{mm, parse_length, parse_length_pair, resolve_page};
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum ArtAction {
    /// Insert a terrain frame, inspect its effective pose or edit its local camera.
    TerrainFrame {
        #[command(subcommand)]
        action: crate::art_terrain_frame::Action,
    },
    /// Put artwork on a page, as one undo step.
    Add {
        package: PathBuf,
        #[command(subcommand)]
        kind: ArtAddKind,
    },
    /// The artwork of every page in page order, or of one page, bottom
    /// first, one line each:
    /// `<page>.<n> <id> <kind> “<name>” at <x>,<y> mm <geometry> fill <c>|none stroke <c> <w> mm|none [+<n> slots] [hidden] [locked]`,
    /// a colour `<c>` being `#rrggbb[aa]`, `cmyk(c,m,y,k)[@<profile>]` or
    /// `spot “<ink>” <tint>%`, then ` swatch:<id>` when linked to a swatch;
    /// `+<n> slots` counts the appearance slots beyond the first fill and
    /// stroke shown (`art appearance get` lists them, #866);
    /// the geometry being `size <w>×<h> mm` for a rectangle,
    /// `nodes <n> open|closed[,…] bounds <x0>,<y0>–<x1>,<y1> mm` (exact, on
    /// the page) for a path and
    /// `text “<first line>”[ +<n> lines] font “<family>” <size> pt[ <weight>][ italic] <align>`
    /// for text and
    /// `size <w>×<h> mm centre <x>,<y> scale 1:<n>[ unclipped]` for a map
    /// frame,
    /// `size <w>×<h> mm image “<asset>” <pw>×<ph> px crop <x>,<y>,<w>,<h>`
    /// for a placed image (#874) and
    /// `children <n> bounds <x0>,<y0>–<x1>,<y1> mm[ clip <id>]`
    /// for a group (#855; `clip` names the child a clipping group is
    /// clipped by and the bounds are the clip's, #879; `mask <id>
    /// luminance|alpha[ inverted][ unclipped]` names a masked group's mask,
    /// #882), whose children follow it, each line ending `in <group id>`
    /// and numbered among the group's children, and
    /// `frame <id> <units> <n> segments <style> length ≤<l> mm font “<family>” <size> pt[ no note]`
    /// for a scale bar (#853) and
    /// `frame <id> <mode> north at centre|<x>,<y> <crs> <style> size <s> mm font “<family>” <size> pt`
    /// for a north arrow (#865).
    List {
        package: PathBuf,
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: Option<String>,
        /// Print the `ArtRecord` array as JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// One artwork node: its `art list` line and, for a path, a second line
    /// `svg-d <path data>` (absolute, in the path's own space, points) and
    /// one line per node on the page (#861),
    /// `node <id> subpath <n> <mode> at <x>,<y> mm in <x>,<y> mm|none out <x>,<y> mm|none`; for
    /// text, a line `set in “<family>”` (with `instead of “<requested>” (not
    /// installed)` when the font was substituted), a line
    /// `bounds <x0>,<y0>–<x1>,<y1> mm` (the glyphs' box on the page, as the
    /// label shaper sets them) and one `line <n> “<text>”` per line; for a
    /// map frame, `map <crs> extent <x0>,<y0>–<x1>,<y1>` (what it shows)
    /// and `scale fixed 1:<n>` or `scale fit 1:<n> centre <x>,<y>` (#850);
    /// for an image,
    /// `ppi <x>×<y> sha256 <hex> source “<file>”[ profile “<name>”][ missing]`
    /// (#874); for a scale bar, what it measures on its frame now (#853):
    /// `scale bar 0–<n> <unit> at <l> mm, projected k=<k>|geodesic, <note>`
    /// or `scale bar not drawn: <why>`; for a legend, its entries (#856):
    /// `legend <n> of <m> entries in <c> column(s)[, <k> do not fit]`, one
    /// `entry <column>,<row> <fill|line|marker|ramp> “<label>” layer
    /// “<layer>” rule <index>` line each, one `over …` line per entry that
    /// does not fit and one `note …` line per diagnostic; for a north arrow,
    /// where it points and the convergence at its reference (#865): `north
    /// arrow <mode> north at <drawn>°, convergence <γ>° at <lon>° E <lat>° N
    /// (<x>, <y> in <crs>), grid north <g>°, true north <t>°` or `north arrow
    /// not drawn: <why>`.
    /// With --layout, a text's layout instead (#851):
    /// `layout <frame> lines <drawn>/<total> glyphs <drawn>/<total>[ overset]`
    /// and one `line <n> “<text>”` per line drawn.
    Get {
        package: PathBuf,
        /// The node's id, as `art list` prints it.
        art_id: String,
        /// A text's layout: with --json its `TextLayout` (`frame`,
        /// `overset`, `lines`, `line_count`, `visible_line_count`, …).
        #[arg(long)]
        layout: bool,
        /// Inspect a text selection in UTF-8 bytes (start,end), including mixed values.
        #[arg(long, requires = "json", conflicts_with = "layout", value_parser = crate::art_text_style::parse_range)]
        range: Option<[usize; 2]>,
        /// Print the node's JSON instead: a path's `PathRecord` (its
        /// `ArtRecord` with `svg_d`, `local_bounds_pt`, `node_count` and
        /// `closed`), a text's `TextRecord` (its `ArtRecord` with `layout`),
        /// a map frame's `FrameRecord` (its `ArtRecord` with `crs`, `extent`,
        /// `units_per_point`, `scale_policy`, `center`, `scale_denominator`
        /// and `fit_extent`), an image's `ImageRecord` (its `ArtRecord` with
        /// `image`: `asset`, `sha256`, `px`, `crop_px`, `size_pt`,
        /// `effective_ppi`, …), a scale bar's `ScaleBarRecord` (#853), a
        /// legend's `LegendRecord` (#856), a north arrow's `NorthArrowRecord`
        /// (#865), another kind's `ArtRecord`.
        #[arg(long)]
        json: bool,
    },
    /// Edit one artwork node, as one undo step per change. A locked node
    /// takes no edit but --unlock, which runs first; --svg-d replaces a
    /// path's nodes after the other edits, the text options (--text,
    /// --font, --font-size, --weight, --italic/--upright, --align,
    /// --tracking) change a text in one more step, its frame (--box,
    /// --inset, --valign, --on-path, --offset, --point) in one more, and
    /// --center, --scale, --clip, --crs, --project-crs and --fit-extent
    /// change a map frame's view in one more, and --frame, --units,
    /// --segments, --length, --style, --note/--no-note and, for a scale
    /// bar, the font options change a scale bar in one more (#853), and
    /// --policy, --columns, --max-height, --heading and, for a legend,
    /// --frame, the font options, --align and --tracking change a legend in
    /// one more (#856), and --mode, --reference, --arrow-style, --arrow-size
    /// and, for a north arrow, --frame and the font options change a north
    /// arrow in one more (#865); --lock runs last.
    #[command(group(ArgGroup::new("visibility").args(["show", "hide"])))]
    #[command(group(ArgGroup::new("locking").args(["lock", "unlock"])))]
    Set {
        package: PathBuf,
        /// The node's id, as `art list` prints it.
        art_id: String,
        #[arg(long)]
        name: Option<String>,
        /// The top-left corner, `x,y`: moves the node (its transform's
        /// translation). Refused for text set along a path, which follows
        /// its path: move the path, or give --offset.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: Option<[f64; 2]>,
        /// A rectangle's `w,h`.
        #[arg(long, value_parser = parse_length_pair)]
        size: Option<[f64; 2]>,
        /// A rectangle's corner radius.
        #[arg(long, value_parser = parse_length)]
        corner: Option<f64>,
        /// A path's new nodes as SVG path data, replacing every node.
        #[arg(long, allow_hyphen_values = true)]
        svg_d: Option<String>,
        /// A path's fill rule: `nonzero` or `evenodd`.
        #[arg(long, value_parser = parse_fill_rule)]
        fill_rule: Option<FillRule>,
        /// A colour (`#rrggbb[aa]`, `cmyk:c,m,y,k[@profile]`,
        /// `spot:<ink>@<alternate>[:<tint>]`, `swatch:<id>`) or `none`.
        #[arg(long, value_parser = parse_color_or_none)]
        fill: Option<ColorOrNone>,
        /// A colour or `none`.
        #[arg(long, value_parser = parse_color_or_none)]
        stroke: Option<ColorOrNone>,
        #[arg(long, value_parser = parse_length)]
        stroke_width: Option<f64>,
        /// A text's new content, replacing all of it.
        #[arg(long, allow_hyphen_values = true)]
        text: Option<String>,
        /// A text's font family.
        #[arg(long)]
        font: Option<String>,
        /// A text's font size (`48pt`, `12mm`, a bare number of points).
        #[arg(long, value_parser = parse_length)]
        font_size: Option<f64>,
        /// A text's CSS weight, 1–1000.
        #[arg(long)]
        weight: Option<u16>,
        #[arg(long, conflicts_with = "upright")]
        italic: bool,
        #[arg(long)]
        upright: bool,
        /// A text's alignment: `left`, `center` or `right`.
        #[arg(long, value_parser = parse_align)]
        align: Option<TextAlign>,
        /// A text's tracking, extra advance after each character.
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        tracking: Option<f64>,
        #[command(flatten)]
        frame: Box<crate::art_frame::SetFrame>,
        #[command(flatten)]
        text_frame: crate::art_text::FrameArgs,
        #[command(flatten)]
        bar: Box<crate::page_scale_bar::SetScaleBar>,
        #[command(flatten)]
        legend: Box<crate::page_legend::SetLegend>,
        #[command(flatten)]
        arrow: Box<crate::page_north_arrow::SetNorthArrow>,
        #[arg(long)]
        show: bool,
        #[arg(long)]
        hide: bool,
        #[arg(long)]
        lock: bool,
        #[arg(long)]
        unlock: bool,
    },
    /// Remove artwork nodes, from any pages, as one undo step. Nothing is
    /// removed when any is missing or locked, or is a map frame with a
    /// linked scale bar (#853) or north arrow (#865) that is not removed
    /// with it, unless --remove-linked or --retarget says what to do with
    /// it.
    Remove {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        #[command(flatten)]
        linked: crate::page_scale_bar::RemoveLinked,
    },
    /// A node's fill and stroke slots (#866).
    Appearance {
        #[command(subcommand)]
        action: crate::art_appearance::AppearanceAction,
    },
    /// Crop a placed image as one undo step (#874) and print its `art list`
    /// line: the box keeps the pixels' size and place on the page, growing
    /// or shrinking with the crop, unless --stretch keeps the box.
    Crop {
        package: PathBuf,
        /// The image's id, as `art list` prints it.
        art_id: String,
        /// The source pixels shown, `x,y,w,h` from the image's top-left.
        #[arg(long, value_parser = crate::art_image::parse_crop)]
        px: [f64; 4],
        /// Keep the box and stretch the crop to fill it.
        #[arg(long)]
        stretch: bool,
    },
    /// `hit`, `move`, `scale`, `rotate`, `reflect`, `transform`, `align` and `order` (#846).
    #[command(flatten)]
    Select(crate::art_transform::TransformAction),
    /// `group`, `ungroup` and `reparent` (#855).
    #[command(flatten)]
    Group(crate::art_group::GroupAction),
    /// List how each layer shows in a map frame, or with --layer hide or
    /// show a layer or its labels in that frame only, as one undo step
    /// (#859).
    Override(crate::art_frame_override::OverrideFrame),
    /// Clip a group by one of its children, or release the clip (#879).
    Clip {
        #[command(subcommand)]
        action: crate::art_clip::ClipAction,
    },
    /// A node's drop shadows and blurs (#885).
    Effect {
        #[command(subcommand)]
        action: crate::art_effect::EffectAction,
    },
    /// Mask a group by one of its children's luminance or alpha, change the
    /// mask, or release it (#882).
    Mask {
        #[command(subcommand)]
        action: crate::art_mask::MaskAction,
    },
    /// Outline texts (#862), as one undo step: each becomes one compound
    /// path of its glyphs directly above it, with its position and fill,
    /// and the text is hidden and kept. Prints
    /// `outlined <text id> as <path id> (<n> subpaths, <m> nodes); the text is hidden`.
    Outline {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        /// Print the `TextOutlines` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// `boolean` and `compound make|release` (#873).
    #[command(flatten)]
    Boolean(crate::art_boolean::BooleanAction),
    /// Paragraph and character styles and the text that uses them (#867).
    #[command(subcommand)]
    TextStyle(crate::art_text_style::TextStyleAction),
    /// Import an SVG file's paths and groups onto a page as one group, one
    /// undo step, and print what was imported, simplified or left out and
    /// the external references (never read) (#907).
    ImportSvg(crate::art_svg::ImportSvg),
    /// List a map frame's graticules and projected grids, or set one or
    /// clear them, as one undo step (#872).
    Grid(crate::art_frame_grid::GridFrame),
    /// `node move|mode|insert|delete` and `path split|join|close|open|reverse` (#861).
    #[command(flatten)]
    PathEdit(crate::art_path_edit::PathEditAction),
    /// `offset` and `outline-stroke` (#889).
    #[command(flatten)]
    Offset(crate::art_offset::OffsetAction),
}

#[derive(Subcommand, Debug)]
pub(crate) enum ArtAddKind {
    /// Place an editable Osborne Fire Finder schematic on a page.
    FireFinder {
        /// One-based page number or page id.
        #[arg(long)]
        page: String,
        /// Top-left x,y in page units, for example 407mm,46mm.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: Option<[f64; 2]>,
        /// Panel width, for example 175mm. Height scales proportionally.
        #[arg(long, value_parser = parse_length)]
        width: Option<f64>,
        #[arg(long)]
        json: bool,
    },
    /// A rectangle, and print its `art list` line.
    Rect {
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: String,
        /// The top-left corner, `x,y`.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: [f64; 2],
        /// `w,h`.
        #[arg(long, value_parser = parse_length_pair)]
        size: [f64; 2],
        #[arg(long, value_parser = parse_length)]
        corner: Option<f64>,
        /// "Rectangle <n>" when omitted.
        #[arg(long)]
        name: Option<String>,
        /// A colour: `#rrggbb[aa]`, `cmyk:c,m,y,k[@profile]`,
        /// `spot:<ink>@<alternate>[:<tint>]` or `swatch:<id>`.
        #[arg(long, value_parser = parse_paint_ref)]
        fill: Option<PaintRef>,
        #[arg(long, value_parser = parse_paint_ref)]
        stroke: Option<PaintRef>,
        /// 1 pt when --stroke is given without it.
        #[arg(long, value_parser = parse_length, requires = "stroke")]
        stroke_width: Option<f64>,
        /// Print the new node's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// A Bézier path, and print its `art list` line.
    #[command(group(ArgGroup::new("nodes").args(["svg_d", "subpaths"]).required(true)))]
    Path {
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: String,
        /// The nodes as SVG path data, in points: `M`, `L`, `H`, `V`, `C`,
        /// `S`, `Q`, `T`, `Z`, absolute or relative (no arcs), e.g.
        /// `'M10 10 C40 0 60 40 90 10'`.
        #[arg(long, allow_hyphen_values = true)]
        svg_d: Option<String>,
        /// The nodes as the engine's `Subpath` JSON array:
        /// `[{"closed": false, "nodes": [{"id": 1, "p": [x, y], "out": [x, y]}, …]}]`,
        /// handles absolute, in points.
        #[arg(long)]
        subpaths: Option<String>,
        /// Where the path's origin goes on the page, `x,y`; the page's
        /// top-left corner when omitted.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: Option<[f64; 2]>,
        /// `nonzero` (when omitted) or `evenodd`.
        #[arg(long, value_parser = parse_fill_rule)]
        fill_rule: Option<FillRule>,
        /// "Path <n>" when omitted.
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_parser = parse_paint_ref)]
        fill: Option<PaintRef>,
        #[arg(long, value_parser = parse_paint_ref)]
        stroke: Option<PaintRef>,
        /// 1 pt when --stroke is given without it.
        #[arg(long, value_parser = parse_length, requires = "stroke")]
        stroke_width: Option<f64>,
        /// Print the new node's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Point text, and print its `art list` line. Shaped as map labels are;
    /// a family that is not installed is kept and drawn in the fallback
    /// face, which `art get` and `page export` report.
    Text {
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: String,
        /// The anchor, `x,y`: the first line's baseline at the end
        /// `--align` names.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: [f64; 2],
        /// The content, any UTF-8, kept byte for byte; a newline breaks a
        /// line.
        #[arg(long, allow_hyphen_values = true)]
        text: String,
        /// The font family as the system names it ("Georgia").
        #[arg(long)]
        font: String,
        /// The font size: `48pt`, `12mm`, a bare number of points.
        #[arg(long, value_parser = parse_length)]
        size: f64,
        /// CSS weight, 1–1000; 400 when omitted.
        #[arg(long)]
        weight: Option<u16>,
        #[arg(long)]
        italic: bool,
        /// `left` (when omitted), `center` or `right`.
        #[arg(long, value_parser = parse_align)]
        align: Option<TextAlign>,
        /// Extra advance after each character; 0 when omitted.
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        tracking: Option<f64>,
        /// The content's first line when omitted.
        #[arg(long)]
        name: Option<String>,
        /// The glyphs' colour (as `art add rect --fill`); black when omitted.
        #[arg(long, value_parser = parse_paint_ref)]
        fill: Option<PaintRef>,
        /// Area or path text (#851); point text when omitted.
        #[command(flatten)]
        frame: crate::art_text::FrameArgs,
        /// Print the new node's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// A map frame showing the project's layers at its own centre and
    /// fixed scale, in the project CRS, and print its `art list` line. The
    /// map window's view is unchanged.
    Frame(crate::art_frame::AddFrame),
    /// A locator frame for the page's main map frame (#859): top right of
    /// the margin box, ten times its scale, labels off and point and line
    /// layers hidden in it; one undo step. Prints its `art list` line.
    Locator(crate::art_frame_override::AddLocator),
    /// A PNG, JPEG or TIFF file, copied into the package's assets (#874),
    /// and print its `art list` line.
    Image(crate::art_image::AddImage),
    /// A scale bar measuring a map frame on the same page (#853), and print
    /// its `art list` line and what it measures (`art get`'s second line).
    ScaleBar(crate::page_scale_bar::AddScaleBar),
    /// A legend listing the style rules of a map frame on the same page,
    /// each with a sample of its symbol (#856), and print its `art list`
    /// line and its entries (`art get`'s lines).
    Legend(crate::page_legend::AddLegend),
    /// A north arrow pointing to true or grid north of a map frame on the
    /// same page (#865), and print its `art list` line and what it measures
    /// (`art get`'s second line).
    NorthArrow(crate::page_north_arrow::AddNorthArrow),
}

/// A paint, or `none` to remove one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ColorOrNone(Option<PaintRef>);

fn parse_color_or_none(text: &str) -> Result<ColorOrNone, String> {
    if text.trim().eq_ignore_ascii_case("none") {
        Ok(ColorOrNone(None))
    } else {
        parse_paint_ref(text).map(|c| ColorOrNone(Some(c)))
    }
}

/// A paint as `art list` prints it: its colour (`#cc3333`,
/// `cmyk(100,72,0,6)`, `spot “Reflex Blue” 100%`) and ` swatch:<id>` when
/// it is linked to a swatch.
pub(crate) fn paint_text(p: &Paint) -> String {
    if let Some(g) = p.gradient() {
        return format!("{:?} gradient, {} stops", g.shape, g.stops.len()).to_lowercase();
    }
    if let Some(pattern) = p.pattern() {
        return format!("pattern {} at {} pt/px", pattern.asset, pattern.scale);
    }
    match p.swatch() {
        Some(id) => format!("{} swatch:{id}", p.value()),
        None => p.value().to_string(),
    }
}

fn parse_fill_rule(text: &str) -> Result<FillRule, String> {
    text.parse()
}

pub(crate) fn parse_align(text: &str) -> Result<TextAlign, String> {
    text.parse()
}

/// Points to two decimals, without trailing zeros.
pub(crate) fn pt(v: f64) -> String {
    let text = format!("{v:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

pub(crate) fn art_line(r: &ArtRecord) -> String {
    let node = &r.node;
    let [_, _, _, _, x, y] = node.transform;
    let geometry = match &node.kind {
        ArtKind::Ellipse { w, h } => format!("ellipse {}×{} mm", mm(*w), mm(*h)),
        ArtKind::Line { w, h } => format!("delta {}×{} mm", mm(*w), mm(*h)),
        ArtKind::Polygon { w, h, sides } => format!("{sides} sides {}×{} mm", mm(*w), mm(*h)),
        ArtKind::Star {
            w,
            h,
            points,
            inner,
        } => format!("{points} points, inner {inner} {}×{} mm", mm(*w), mm(*h)),
        ArtKind::Rect { w, h, .. } => format!("size {}×{} mm", mm(*w), mm(*h)),
        ArtKind::Path { subpaths, .. } => {
            let nodes: usize = subpaths.iter().map(|s| s.nodes.len()).sum();
            let closed: Vec<&str> = subpaths
                .iter()
                .map(|s| if s.closed { "closed" } else { "open" })
                .collect();
            let [x0, y0, x1, y1] = r.bounds_pt.map(mm);
            format!(
                "nodes {nodes} {} bounds {x0},{y0}–{x1},{y1} mm",
                closed.join(",")
            )
        }
        ArtKind::Text {
            content,
            font,
            align,
            frame,
            ..
        } => {
            let mut lines = content.lines();
            let first = lines.next().unwrap_or("");
            let more = lines.count();
            let mut g = format!(
                "text “{first}”{} font “{}” {} pt",
                if more > 0 {
                    format!(" +{more} lines")
                } else {
                    String::new()
                },
                font.family,
                pt(font.size_pt)
            );
            if font.weight != carto_core::art::text::DEFAULT_FONT_WEIGHT {
                g.push_str(&format!(" {}", font.weight));
            }
            if font.italic {
                g.push_str(" italic");
            }
            g.push_str(&format!(" {align}"));
            g.push_str(&crate::art_text::geometry(frame));
            g
        }
        ArtKind::Frame { w, h, view, clip } => crate::art_frame::geometry(*w, *h, view, *clip),
        ArtKind::TerrainFrame {
            w,
            h,
            scene_id,
            view_id,
            camera_override,
            labels,
            required_features,
        } => format!(
            "size {}×{} mm scene {scene_id} view {} camera {} labels {} required {}",
            mm(*w),
            mm(*h),
            view_id.0,
            if camera_override.is_some() {
                "local"
            } else {
                "linked"
            },
            labels.len(),
            required_features.len()
        ),
        ArtKind::Group {
            children,
            clip,
            mask,
        } => {
            crate::art_group::geometry(children.len(), &r.bounds_pt)
                + &crate::art_clip::geometry(*clip)
                + &crate::art_mask::geometry(mask.as_ref())
        }
        ArtKind::Attribution { .. } => crate::page_attribution::geometry(&node.kind),
        ArtKind::Image {
            w,
            h,
            asset,
            px,
            crop_px,
            ..
        } => crate::art_image::geometry(*w, *h, asset, *px, *crop_px),
        ArtKind::ScaleBar { .. } => crate::page_scale_bar::geometry(&node.kind),
        ArtKind::SymbolInstance { symbol, .. } => format!("symbol {symbol}"),
        ArtKind::Legend { .. } => crate::page_legend::geometry(&node.kind),
        ArtKind::NorthArrow { .. } => crate::page_north_arrow::geometry(&node.kind),
    };
    let fill = node
        .appearance
        .fill_paint()
        .map_or("none".to_string(), paint_text);
    let stroke = node.appearance.stroke().map_or("none".to_string(), |s| {
        format!("{} {} mm", paint_text(s.paint()), mm(s.width_pt()))
    });
    let mut line = format!(
        "{}.{} {} {} “{}” at {},{} mm {geometry} fill {fill} stroke {stroke}",
        r.page_index + 1,
        r.index + 1,
        node.id,
        node.kind.kind_name(),
        node.name,
        mm(x),
        mm(y)
    );
    // More slots than the first fill and stroke shown (#866).
    let shown = usize::from(node.appearance.fill_paint().is_some())
        + usize::from(node.appearance.stroke().is_some());
    let slots = node.appearance.slots().len();
    if slots > shown {
        line.push_str(&format!(" +{} slots", slots - shown));
    }
    if !node.visible {
        line.push_str(" hidden");
    }
    if node.locked {
        line.push_str(" locked");
    }
    // Inside a group (#855): its index is among the group's children.
    if let Some(parent) = r.parent_id {
        line.push_str(&format!(" in {parent}"));
    }
    line
}

/// `art get`'s extra lines for text: the face it is set in, the glyphs'
/// page box and each line.
pub(crate) fn text_lines(layout: &TextLayout) -> Vec<String> {
    let mut out = Vec::new();
    out.push(match (&layout.resolved_family, layout.substituted) {
        (Some(family), false) => format!("set in “{family}”"),
        (Some(family), true) => format!(
            "set in “{family}” instead of “{}” (not installed)",
            layout.requested_family
        ),
        (None, _) => format!("no installed face sets “{}”", layout.requested_family),
    });
    if let Some(b) = layout.page_bounds_pt {
        let [x0, y0, x1, y1] = b.map(mm);
        out.push(format!("bounds {x0},{y0}–{x1},{y1} mm"));
    }
    for (i, line) in layout.lines.iter().enumerate() {
        out.push(format!("line {} “{}”", i + 1, line.text));
    }
    out
}

fn record(s: &Session, id: &str) -> Result<ArtRecord> {
    s.art_get(id).context("reading the artwork")
}

pub(crate) fn run(action: ArtAction, events: bool) -> Result<()> {
    match action {
        ArtAction::Select(action) => return crate::art_transform::run(action, events),
        ArtAction::TerrainFrame { action } => return crate::art_terrain_frame::run(action, events),
        ArtAction::Appearance { action } => {
            return crate::art_appearance::run(action, events);
        }
        ArtAction::Group(action) => return crate::art_group::run(action, events),
        ArtAction::Override(o) => return crate::art_frame_override::run(o, events),
        ArtAction::Add {
            package,
            kind: ArtAddKind::Locator(add),
        } => {
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &add.page)?;
            let added = crate::art_frame_override::add_locator(&mut s, &page, &add)?;
            save_cli_session(&mut s, &package, events)?;
            if add.json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::Clip { action } => return crate::art_clip::run(action, events),
        ArtAction::Effect { action } => return crate::art_effect::run(action, events),
        ArtAction::Mask { action } => return crate::art_mask::run(action, events),
        ArtAction::Outline {
            package,
            art_ids,
            json,
        } => return crate::fonts::outline(package, art_ids, json, events),
        ArtAction::Boolean(action) => return crate::art_boolean::run(action, events),
        ArtAction::TextStyle(action) => return crate::art_text_style::run(action, events),
        ArtAction::ImportSvg(a) => return crate::art_svg::run(a, events),
        ArtAction::Grid(o) => return crate::art_frame_grid::run(o, events),
        ArtAction::PathEdit(action) => return crate::art_path_edit::run(action, events),
        ArtAction::Offset(action) => return crate::art_offset::run(action, events),
        ArtAction::Add {
            package,
            kind:
                ArtAddKind::FireFinder {
                    page,
                    at,
                    width,
                    json,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let page_id = resolve_page(&s, &page)?;
            let added = s.add_fire_finder(
                &page_id,
                carto_session::FireFinderPlacement {
                    at_pt: at,
                    width_pt: width,
                },
            )?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::Add {
            package,
            kind:
                ArtAddKind::Rect {
                    page,
                    at,
                    size,
                    corner,
                    name,
                    fill,
                    stroke,
                    stroke_width,
                    json,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &page)?;
            let added = s
                .add_rect(
                    &page,
                    RectSpec {
                        name,
                        at_pt: at,
                        size_pt: size,
                        corner_pt: corner,
                        fill,
                        stroke,
                        stroke_width_pt: stroke_width,
                        index: None,
                    },
                )
                .context("adding the rectangle")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::Add {
            package,
            kind:
                ArtAddKind::Path {
                    page,
                    svg_d,
                    subpaths,
                    at,
                    fill_rule,
                    name,
                    fill,
                    stroke,
                    stroke_width,
                    json,
                },
        } => {
            let subpaths = subpaths
                .map(|text| serde_json::from_str::<Vec<Subpath>>(&text))
                .transpose()
                .context("reading --subpaths as Subpath JSON")?;
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &page)?;
            let added = s
                .add_path(
                    &page,
                    PathSpec {
                        name,
                        subpaths,
                        svg_d,
                        at_pt: at,
                        fill_rule,
                        fill,
                        stroke,
                        stroke_width_pt: stroke_width,
                        index: None,
                    },
                )
                .context("adding the path")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::Add {
            package,
            kind:
                ArtAddKind::Text {
                    page,
                    at,
                    text,
                    font,
                    size,
                    weight,
                    italic,
                    align,
                    tracking,
                    name,
                    fill,
                    frame,
                    json,
                },
        } => {
            if frame.point {
                anyhow::bail!("--point is art set's; a new text is point text without a frame");
            }
            let frame = frame.frame(None)?;
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &page)?;
            let added = s
                .add_text(
                    &page,
                    TextSpec {
                        name,
                        at_pt: at,
                        content: text,
                        font: FontSpec {
                            weight: weight.unwrap_or(carto_core::art::text::DEFAULT_FONT_WEIGHT),
                            italic,
                            ..FontSpec::new(font, size)
                        },
                        align,
                        tracking_pt: tracking,
                        fill,
                        index: None,
                        frame,
                    },
                )
                .context("adding the text")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::Add {
            package,
            kind: ArtAddKind::Frame(add),
        } => {
            let json = add.json;
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &add.page)?;
            let added = crate::art_frame::add(&mut s, &page, add)?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::Add {
            package,
            kind: ArtAddKind::Image(add),
        } => {
            let json = add.json;
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &add.page)?;
            let added = crate::art_image::add(&mut s, &page, add)?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::Add {
            package,
            kind: ArtAddKind::ScaleBar(add),
        } => {
            let json = add.json;
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &add.page)?;
            let added = crate::page_scale_bar::add(&mut s, &page, add)?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added.record));
                println!("{}", crate::page_scale_bar::measure_line(&added));
            }
        }
        ArtAction::Add {
            package,
            kind: ArtAddKind::Legend(add),
        } => {
            let json = add.json;
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &add.page)?;
            let added = crate::page_legend::add(&mut s, &page, add)?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added.record));
                for line in crate::page_legend::entry_lines(&added) {
                    println!("{line}");
                }
            }
        }
        ArtAction::Crop {
            package,
            art_id,
            px,
            stretch,
        } => {
            let mut s = open_cli_session(&package)?;
            let changed = crate::art_image::crop(&mut s, &art_id, px, stretch)?;
            let line = art_line(&record(&s, &art_id)?);
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("cropped {line}");
            } else {
                println!("unchanged {line}");
            }
        }
        ArtAction::Add {
            package,
            kind: ArtAddKind::NorthArrow(add),
        } => {
            let json = add.json;
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &add.page)?;
            let added = crate::page_north_arrow::add(&mut s, &page, add)?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added.record));
                println!("{}", crate::page_north_arrow::measure_line(&added));
            }
        }
        ArtAction::Get {
            package,
            art_id,
            layout,
            range,
            json,
        } => {
            let s = open_cli_session(&package)?;
            if let Some(range) = range {
                println!(
                    "{}",
                    serde_json::to_string(&s.text_get_range(&art_id, Some(range))?)?
                );
                return Ok(());
            }
            let r = record(&s, &art_id)?;
            if layout {
                let layout = s
                    .text_layout(&art_id)
                    .context("reading the text's layout")?;
                if json {
                    println!("{}", serde_json::to_string(&layout)?);
                } else {
                    println!("{}", art_line(&r));
                    for line in crate::art_text::layout_lines(&layout) {
                        println!("{line}");
                    }
                }
                return Ok(());
            }
            if let ArtKind::Frame { .. } = r.node.kind {
                let frame = s.frame_get(&art_id).context("reading the map frame")?;
                if json {
                    println!("{}", serde_json::to_string(&frame)?);
                } else {
                    println!("{}", art_line(&r));
                    println!("{}", crate::art_frame::map_line(&frame));
                    println!("{}", crate::art_frame::scale_line(&frame));
                    let overrides = s.frame_overrides(&art_id)?;
                    if let Some(line) = crate::art_frame_override::summary_line(&overrides) {
                        println!("{line}");
                    }
                }
                return Ok(());
            }
            if let ArtKind::Image { .. } = r.node.kind {
                let image = s.image_get(&art_id).context("reading the image")?;
                if json {
                    println!("{}", serde_json::to_string(&image)?);
                } else {
                    println!("{}", art_line(&r));
                    println!("{}", crate::art_image::image_line(&image));
                }
                return Ok(());
            }
            if let ArtKind::ScaleBar { .. } = r.node.kind {
                let bar = s.scale_bar_get(&art_id).context("reading the scale bar")?;
                if json {
                    println!("{}", serde_json::to_string(&bar)?);
                } else {
                    println!("{}", art_line(&r));
                    println!("{}", crate::page_scale_bar::measure_line(&bar));
                }
                return Ok(());
            }
            if let ArtKind::Legend { .. } = r.node.kind {
                let legend = s.legend_get(&art_id).context("reading the legend")?;
                if json {
                    println!("{}", serde_json::to_string(&legend)?);
                } else {
                    println!("{}", art_line(&r));
                    for line in crate::page_legend::entry_lines(&legend) {
                        println!("{line}");
                    }
                }
                return Ok(());
            }
            if let ArtKind::NorthArrow { .. } = r.node.kind {
                let arrow = s
                    .north_arrow_get(&art_id)
                    .context("reading the north arrow")?;
                if json {
                    println!("{}", serde_json::to_string(&arrow)?);
                } else {
                    println!("{}", art_line(&r));
                    println!("{}", crate::page_north_arrow::measure_line(&arrow));
                }
                return Ok(());
            }
            let path = match r.node.kind {
                ArtKind::Path { .. } => Some(s.path_get(&art_id).context("reading the path")?),
                ArtKind::Ellipse { .. }
                | ArtKind::Polygon { .. }
                | ArtKind::Star { .. }
                | ArtKind::Line { .. }
                | ArtKind::Rect { .. }
                | ArtKind::Text { .. }
                | ArtKind::Frame { .. }
                | ArtKind::TerrainFrame { .. }
                | ArtKind::Image { .. }
                | ArtKind::Group { .. }
                | ArtKind::ScaleBar { .. }
                | ArtKind::Legend { .. }
                | ArtKind::NorthArrow { .. }
                | ArtKind::SymbolInstance { .. }
                | ArtKind::Attribution { .. } => None,
            };
            let text = match r.node.kind {
                ArtKind::Text { .. } => Some(s.text_get(&art_id).context("reading the text")?),
                ArtKind::Ellipse { .. }
                | ArtKind::Polygon { .. }
                | ArtKind::Star { .. }
                | ArtKind::Line { .. }
                | ArtKind::Rect { .. }
                | ArtKind::Path { .. }
                | ArtKind::Frame { .. }
                | ArtKind::TerrainFrame { .. }
                | ArtKind::Image { .. }
                | ArtKind::Group { .. }
                | ArtKind::ScaleBar { .. }
                | ArtKind::Legend { .. }
                | ArtKind::NorthArrow { .. }
                | ArtKind::SymbolInstance { .. }
                | ArtKind::Attribution { .. } => None,
            };
            match (json, path, text) {
                (true, Some(path), _) => println!("{}", serde_json::to_string(&path)?),
                (true, None, Some(text)) => println!("{}", serde_json::to_string(&text)?),
                (true, None, None) => println!("{}", serde_json::to_string(&r)?),
                (false, path, text) => {
                    println!("{}", art_line(&r));
                    if let Some(path) = path {
                        println!("svg-d {}", path.svg_d);
                        for line in crate::art_path_edit::node_lines(&path) {
                            println!("{line}");
                        }
                    }
                    if let Some(text) = text {
                        for line in text_lines(&text.layout) {
                            println!("{line}");
                        }
                    }
                }
            }
        }
        ArtAction::List {
            package,
            page,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let page = page.map(|p| resolve_page(&s, &p)).transpose()?;
            let records = s.art_list(page.as_deref()).context("listing artwork")?;
            if json {
                println!("{}", serde_json::to_string(&records)?);
            } else {
                for r in &records {
                    println!("{}", art_line(r));
                }
            }
        }
        ArtAction::Set {
            package,
            art_id,
            name,
            at,
            size,
            corner,
            svg_d,
            fill_rule,
            fill,
            stroke,
            stroke_width,
            text,
            font,
            font_size,
            weight,
            italic,
            upright,
            align,
            tracking,
            frame,
            text_frame,
            mut bar,
            legend,
            arrow,
            show,
            hide,
            lock,
            unlock,
        } => {
            let mut s = open_cli_session(&package)?;
            // A scale bar's label font is its own step below (#853), a
            // legend's font, alignment, tracking and frame too (#856), and a
            // north arrow's label font and --frame (#865).
            let kind = record(&s, &art_id)?.node.kind;
            let is_bar = matches!(kind, ArtKind::ScaleBar { .. });
            let is_legend = matches!(kind, ArtKind::Legend { .. });
            let is_arrow = matches!(kind, ArtKind::NorthArrow { .. });
            let font_patch = Some(FontPatch {
                family: font,
                size_pt: font_size,
                weight,
                italic: (italic || upright).then_some(italic),
            })
            .filter(|f| !f.is_empty());
            let (text_font, bar_font, furniture_font) = if is_bar {
                (None, font_patch, None)
            } else if is_legend || is_arrow {
                (None, None, font_patch)
            } else {
                (font_patch, None, None)
            };
            let (legend_font, arrow_font) = if is_legend {
                (furniture_font, None)
            } else {
                (None, furniture_font)
            };
            let arrow_frame = if is_arrow {
                bar.linked_frame.take()
            } else {
                None
            };
            let (align, tracking, legend_shared) = if is_legend {
                let shared = crate::page_legend::LegendShared {
                    frame: bar.linked_frame.take(),
                    font: legend_font,
                    align,
                    tracking_pt: tracking,
                };
                (None, None, Some(shared))
            } else {
                (align, tracking, None)
            };
            let mut changes = Vec::new();
            if unlock && s.set_art_locked(&art_id, false).context("unlocking")? {
                changes.push("unlocked");
            }
            let transform = match at {
                Some([x, y]) => {
                    let mut t = record(&s, &art_id)?.node.transform;
                    (t[4], t[5]) = (x, y);
                    Some(t)
                }
                None => None,
            };
            let patch = ArtPatch {
                name,
                visible: (show || hide).then_some(show),
                transform,
                fill: fill.map(|c| c.0),
                stroke: stroke.map(|c| c.0),
                stroke_width_pt: stroke_width,
                size_pt: size,
                corner_pt: corner,
                subpaths: None,
                // With new nodes the fill rule goes with them.
                fill_rule: fill_rule.filter(|_| svg_d.is_none()),
                // A text's own fields are one `set_text` step below, a
                // frame's view art_frame::set's.
                ..ArtPatch::default()
            };
            if patch != ArtPatch::default() && s.set_art(&art_id, patch).context("editing")? {
                changes.push("edited");
            }
            if let Some(d) = svg_d {
                let nodes = PathNodes {
                    subpaths: None,
                    svg_d: Some(d),
                    fill_rule,
                };
                if s.set_path_nodes(&art_id, nodes)
                    .context("replacing the path's nodes")?
                {
                    changes.push("nodes replaced");
                }
            }
            let text_patch = TextPatch {
                content: text,
                font: text_font,
                align,
                tracking_pt: tracking,
            };
            if text_patch != TextPatch::default()
                && s.set_text(&art_id, text_patch)
                    .context("editing the text")?
            {
                changes.push("text edited");
            }
            if crate::art_text::set(&mut s, &art_id, &text_frame)? {
                changes.push("text frame set");
            }
            if crate::art_frame::set(&mut s, &art_id, *frame)? {
                changes.push("view changed");
            }
            if crate::page_scale_bar::set(&mut s, &art_id, &bar, bar_font)? {
                changes.push("scale bar changed");
            }
            // Another kind refuses a legend's own options in set_legend.
            if crate::page_legend::set(&mut s, &art_id, &legend, legend_shared.unwrap_or_default())?
            {
                changes.push("legend changed");
            }
            if crate::page_north_arrow::set(&mut s, &art_id, &arrow, arrow_frame, arrow_font)? {
                changes.push("north arrow changed");
            }
            if lock && s.set_art_locked(&art_id, true).context("locking")? {
                changes.push("locked");
            }
            let line = art_line(&record(&s, &art_id)?);
            if changes.is_empty() {
                println!("unchanged {line}");
            } else {
                save_cli_session(&mut s, &package, events)?;
                println!("{} {line}", changes.join(", "));
            }
        }
        ArtAction::Remove {
            package,
            art_ids,
            linked,
        } => {
            let mut s = open_cli_session(&package)?;
            let ids: Vec<&str> = art_ids.iter().map(String::as_str).collect();
            let removed = s
                .remove_art_with(&ids, linked.choice())
                .map_err(crate::page_scale_bar::linked_hint)
                .context("removing artwork")?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed {removed} artwork item(s)");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_rules_read_in_any_case() {
        assert_eq!(parse_fill_rule("EvenOdd"), Ok(FillRule::Evenodd));
        assert_eq!(parse_fill_rule("nonzero"), Ok(FillRule::Nonzero));
        assert!(
            parse_fill_rule("winding")
                .unwrap_err()
                .contains("nonzero, evenodd")
        );
    }

    #[test]
    fn alignments_read_in_any_case_and_points_print_short() {
        assert_eq!(parse_align("Center"), Ok(TextAlign::Center));
        assert_eq!(parse_align("right"), Ok(TextAlign::Right));
        assert!(parse_align("justify").is_err());
        assert_eq!(pt(48.0), "48");
        assert_eq!(pt(10.5), "10.5");
        assert_eq!(pt(-0.001), "0");
    }

    #[test]
    fn colours_read_paints_or_none() {
        use carto_core::Color;
        assert_eq!(
            parse_color_or_none("#c33"),
            Ok(ColorOrNone(Some(Color::rgb(0xcc, 0x33, 0x33).into())))
        );
        assert_eq!(
            parse_color_or_none("cmyk:100,72,0,6"),
            Ok(ColorOrNone(Some(
                carto_core::color::ColorValue::cmyk(100.0, 72.0, 0.0, 6.0).into()
            )))
        );
        assert_eq!(parse_color_or_none("None"), Ok(ColorOrNone(None)));
        assert!(parse_color_or_none("red").is_err());
        assert!(parse_paint_ref("none").is_err());
    }
}
