//! Edit parametric page artwork using the same session commands as the layout inspector.
use std::path::{Path, PathBuf};

use anyhow::Result;
use carto_core::color::PaintRef;
use carto_session::{Session, ShapeGeometry, ShapeSpec};
use clap::Subcommand;
use serde_json::Value;

use crate::{
    art::art_line,
    color::parse_paint_ref,
    open_cli_session,
    page::{parse_length, parse_length_pair, resolve_page},
    save_cli_session,
};

#[derive(Subcommand, Debug)]
pub(crate) enum ShapeAction {
    /// Draw at a page position. Supply anchor flags before the geometry subcommand.
    Add {
        package: PathBuf,
        /// Page number (starting at 1) or UUID.
        #[arg(long)]
        page: String,
        /// Upper-left corner, or the starting endpoint for a line. Use pt, mm or in.
        #[arg(long,value_parser=parse_length_pair,allow_hyphen_values=true)]
        at: [f64; 2],
        #[arg(long)]
        name: Option<String>,
        #[arg(long,value_parser=parse_paint_ref)]
        fill: Option<PaintRef>,
        #[arg(long,value_parser=parse_paint_ref)]
        stroke: Option<PaintRef>,
        #[arg(long,value_parser=parse_length,requires="stroke")]
        stroke_width: Option<f64>,
        /// Zero-based stacking order, bottom first.
        #[arg(long)]
        index: Option<usize>,
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        shape: GeometryArgs,
    },
    /// Replace geometry on a shape of the same type in one undo step.
    Set {
        package: PathBuf,
        art_id: String,
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        shape: GeometryArgs,
    },
    /// Convert a parametric shape to an editable path under its original artwork ID.
    Expand {
        package: PathBuf,
        art_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum GeometryArgs {
    Rect {
        #[arg(long,value_parser=parse_length_pair)]
        size: [f64; 2],
        #[arg(long,value_parser=parse_length,default_value="0")]
        corner: f64,
    },
    Ellipse {
        #[arg(long,value_parser=parse_length_pair)]
        size: [f64; 2],
    },
    Polygon {
        #[arg(long,value_parser=parse_length_pair)]
        size: [f64; 2],
        #[arg(long)]
        sides: u16,
    },
    Star {
        #[arg(long,value_parser=parse_length_pair)]
        size: [f64; 2],
        #[arg(long)]
        points: u16,
        /// Inner radius as a fraction of the outer radius.
        #[arg(long)]
        inner: f64,
    },
    Line {
        /// Signed horizontal and vertical distance from the starting endpoint.
        #[arg(long,value_parser=parse_length_pair,allow_hyphen_values=true)]
        to: [f64; 2],
    },
}

impl From<GeometryArgs> for ShapeGeometry {
    fn from(args: GeometryArgs) -> Self {
        match args {
            GeometryArgs::Rect {
                size: [w, h],
                corner,
            } => Self::Rect { w, h, corner },
            GeometryArgs::Ellipse { size: [w, h] } => Self::Ellipse { w, h },
            GeometryArgs::Polygon {
                size: [w, h],
                sides,
            } => Self::Polygon { w, h, sides },
            GeometryArgs::Star {
                size: [w, h],
                points,
                inner,
            } => Self::Star {
                w,
                h,
                points,
                inner,
            },
            GeometryArgs::Line { to } => Self::Line { to },
        }
    }
}

fn edit(
    package: &Path,
    events: bool,
    json: bool,
    run: impl FnOnce(&mut Session) -> Result<(Value, String)>,
) -> Result<()> {
    let mut session = open_cli_session(package)?;
    let revision = session.revision();
    let (result, summary) = run(&mut session)?;
    if session.revision() != revision {
        save_cli_session(&mut session, package, events)?;
    }
    if json {
        println!("{result}");
    } else {
        println!("{summary}");
    }
    Ok(())
}

pub(crate) fn run(action: ShapeAction, events: bool) -> Result<()> {
    match action {
        ShapeAction::Add {
            package,
            page,
            at,
            name,
            fill,
            stroke,
            stroke_width,
            index,
            json,
            shape,
        } => edit(&package, events, json, |s| {
            let page_id = resolve_page(s, &page)?;
            let record = s.add_shape(
                &page_id,
                ShapeSpec {
                    at_pt: at,
                    geometry: shape.into(),
                    name,
                    fill,
                    stroke,
                    stroke_width_pt: stroke_width,
                    index,
                },
            )?;
            Ok((serde_json::to_value(&record)?, art_line(&record)))
        }),
        ShapeAction::Set {
            package,
            art_id,
            json,
            shape,
        } => edit(&package, events, json, |s| {
            let changed = s.set_shape(&art_id, shape.into())?;
            Ok((changed.into(), art_line(&s.art_get(&art_id)?)))
        }),
        ShapeAction::Expand {
            package,
            art_id,
            json,
        } => edit(&package, events, json, |s| {
            let changed = s.expand_shape(&art_id)?;
            Ok((changed.into(), art_line(&s.art_get(&art_id)?)))
        }),
    }
}
