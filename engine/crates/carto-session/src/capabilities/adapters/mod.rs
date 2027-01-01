//! The handlers of the `implemented` rows, one file per domain (#43). A
//! domain adapter issue adds `<domain>.rs` with
//! `pub(super) const HANDLERS: &[(&str, Handler)]` and appends it to
//! [`LISTS`]; `registry::handlers` concatenates them, as `manifest()`
//! concatenates the row files, and refuses an id listed twice.

use super::registry::Handler;
pub(crate) use meta::prepare_registry_target;
pub(crate) use render::{RenderInput, complete_render_output, prepare_render_input};

mod agent;
mod art;
mod art_appearance;
#[cfg(test)]
mod art_appearance_tests;
// Compound paths and path booleans (#873).
mod art_boolean;
#[cfg(test)]
mod art_boolean_tests;
// Offset path and outline stroke (#889).
mod art_offset;
#[cfg(test)]
mod art_offset_tests;
// Clipping groups of page artwork (#879).
mod art_clip;
#[cfg(test)]
mod art_clip_tests;
mod art_clipboard;
mod art_library;
// Drop shadows and blurs of page artwork (#885).
mod art_effect;
#[cfg(test)]
mod art_effect_tests;
// Opacity and luminance masks of page artwork (#882).
mod art_frame;
mod art_frame_override;
#[cfg(test)]
mod art_frame_override_tests;
#[cfg(test)]
mod art_frame_tests;
mod art_mask;
#[cfg(test)]
mod art_mask_tests;
mod art_terrain_frame;
// Groups of page artwork (#855).
mod art_group;
#[cfg(test)]
mod art_group_tests;
mod art_image;
#[cfg(test)]
mod art_image_tests;
mod art_path;
#[cfg(test)]
mod art_path_tests;
// Node editing of page paths (#861).
mod art_path_edit;
#[cfg(test)]
mod art_path_edit_tests;
mod art_select;
#[cfg(test)]
mod art_select_tests;
// Editable SVG import (#907).
mod art_freeze;
mod art_profile;
mod art_svg;
#[cfg(test)]
mod art_svg_tests;
#[cfg(test)]
mod art_tests;
mod art_text;
#[cfg(test)]
mod art_text_tests;
// Paragraph and character styles (#867).
mod art_text_style;
#[cfg(test)]
mod art_text_style_tests;
mod catalog;
mod catalog_compare;
mod catalog_natural_earth;
mod catalog_proposal;
mod changeset;
mod color;
mod color_profile;
// Every page/art row reachable from the context's selection (#911).
#[cfg(test)]
mod color_profile_tests;
#[cfg(test)]
mod color_tests;
#[cfg(test)]
mod context_page_tests;
mod data;
mod delivery;
mod derived;
mod document;
mod elevation;
mod eval;
mod feature_override;
mod feature_override_conflict;
#[cfg(test)]
mod feature_override_conflict_tests;
#[cfg(test)]
mod feature_override_tests;
mod fonts;
#[cfg(test)]
mod fonts_tests;
mod gpx;
mod host;
mod jobs;
mod label;
mod layer;
mod layer_source;
mod meta;
mod model;
mod offline;
pub(crate) mod output;
mod page;
mod page_attribution;
#[cfg(test)]
mod page_attribution_tests;
mod page_export;
mod page_furniture;
#[cfg(test)]
mod page_furniture_tests;
mod page_preflight;
mod print_delivery;
mod raster_prepare;
// Graticules and projected grids of a map frame (#872).
mod measurement;
mod page_frame_grid;
#[cfg(test)]
mod page_frame_grid_tests;
mod page_legend;
#[cfg(test)]
mod page_legend_tests;
#[cfg(test)]
mod page_north_arrow_tests;
mod policy;
mod proposal;
mod recipe;
mod refresh;
mod render;
mod scene_appearance;
mod scene_build;
mod scene_compat;
mod scene_feature;
mod scene_kit;
mod scene_links;
mod scene_profile;
mod scene_repair;
mod scene_transfer;
mod scene_view;
mod service;
#[cfg(test)]
mod shared_tests;
mod stac;
mod style;
mod terrain;
mod terrain_scene;
mod thematic;
mod tile;
mod view;
mod visibility;

pub(super) const LISTS: &[&[(&str, Handler)]] = &[
    document::HANDLERS,
    eval::HANDLERS,
    layer::HANDLERS,
    meta::HANDLERS,
    model::HANDLERS,
    jobs::HANDLERS,
    output::HANDLERS,
    policy::HANDLERS,
    render::HANDLERS,
    host::HANDLERS,
    agent::HANDLERS,
    changeset::HANDLERS,
    proposal::HANDLERS,
    terrain::HANDLERS,
    scene_appearance::HANDLERS,
    scene_feature::HANDLERS,
    scene_build::HANDLERS,
    scene_kit::HANDLERS,
    terrain_scene::HANDLERS,
    scene_links::HANDLERS,
    scene_repair::HANDLERS,
    scene_profile::HANDLERS,
    scene_view::HANDLERS,
    scene_transfer::HANDLERS,
    scene_compat::HANDLERS,
    style::HANDLERS,
    label::HANDLERS,
    data::HANDLERS,
    delivery::HANDLERS,
    derived::HANDLERS,
    gpx::HANDLERS,
    raster_prepare::HANDLERS,
    tile::HANDLERS,
    view::HANDLERS,
    visibility::HANDLERS,
    catalog::HANDLERS,
    layer_source::HANDLERS,
    offline::HANDLERS,
    refresh::HANDLERS,
    recipe::HANDLERS,
    service::HANDLERS,
    stac::HANDLERS,
    elevation::HANDLERS,
    catalog_compare::HANDLERS,
    catalog_natural_earth::HANDLERS,
    catalog_proposal::HANDLERS,
    page::HANDLERS,
    art::HANDLERS,
    art_path::HANDLERS,
    art_frame::HANDLERS,
    art_terrain_frame::HANDLERS,
    page_export::HANDLERS,
    print_delivery::HANDLERS,
    art_select::HANDLERS,
    art_text::HANDLERS,
    art_text_style::HANDLERS,
    color::HANDLERS,
    art_appearance::HANDLERS,
    art_group::HANDLERS,
    art_frame_override::HANDLERS,
    art_clip::HANDLERS,
    art_clipboard::HANDLERS,
    art_library::HANDLERS,
    fonts::HANDLERS,
    art_boolean::HANDLERS,
    art_offset::HANDLERS,
    color_profile::HANDLERS,
    feature_override::HANDLERS,
    feature_override_conflict::HANDLERS,
    page_attribution::HANDLERS,
    page_preflight::HANDLERS,
    art_image::HANDLERS,
    page_furniture::HANDLERS,
    art_path_edit::HANDLERS,
    art_effect::HANDLERS,
    art_mask::HANDLERS,
    art_svg::HANDLERS,
    art_freeze::HANDLERS,
    art_profile::HANDLERS,
    page_frame_grid::HANDLERS,
    page_legend::HANDLERS,
    measurement::HANDLERS,
    thematic::HANDLERS,
];
