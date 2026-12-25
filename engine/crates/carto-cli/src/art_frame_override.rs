//! `carto art override` and `carto art add locator` (#859): per-frame layer
//! overrides and the locator frame, through `Session::frame_overrides`,
//! `set_frame_override` and `add_locator_frame`. A layer is named by its id
//! or, when no other layer has it, its name.
//!
//! `carto art override <package> <frame>` lists how each layer shows in the
//! frame, one line each (indented two spaces a group level):
//! `<id> “<name>” <kind> shown|hidden[ labels on|off][ override …]`, then
//! `missing <id>` for an override whose layer was removed. With `--layer`
//! and `--visible`, `--labels` or `--clear` it changes that layer's override
//! as one undo step and prints `override set` (or `unchanged`) and the
//! layer's line.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_core::art::FrameLayerOverride;
use carto_session::{FrameOverrideRow, FrameOverrides, Session};
use clap::{ArgGroup, Args};

use crate::{open_cli_session, save_cli_session};

/// `carto art override`'s arguments.
#[derive(Args, Debug)]
#[command(group(ArgGroup::new("change").args(["visible", "labels", "clear"]).multiple(true).requires("layer")))]
pub(crate) struct OverrideFrame {
    pub package: PathBuf,
    /// The map frame's id, as `art list` prints it.
    pub art_id: String,
    /// The layer to change: its id, or its name when no other layer has it.
    #[arg(long)]
    pub layer: Option<String>,
    /// Show (`true`) or hide (`false`) the layer in this frame only.
    #[arg(long)]
    pub visible: Option<bool>,
    /// Place (`true`) or leave out (`false`) the layer's labels in this
    /// frame only.
    #[arg(long)]
    pub labels: Option<bool>,
    /// Remove the frame's override of the layer.
    #[arg(long, conflicts_with_all = ["visible", "labels"])]
    pub clear: bool,
    /// Print the frame's `FrameOverrides` JSON instead.
    #[arg(long)]
    pub json: bool,
}

/// `carto art add locator`'s options.
#[derive(Args, Debug)]
pub(crate) struct AddLocator {
    /// A 1-based page number or a page id.
    #[arg(long)]
    pub page: String,
    /// The map frame to locate; the page's first map frame when omitted.
    #[arg(long)]
    pub main: Option<String>,
    /// Print the new node's `ArtRecord` JSON instead.
    #[arg(long)]
    pub json: bool,
}

/// The id of the layer `name_or_id` names: an id, or a name only one
/// layer has.
pub(crate) fn resolve_layer(s: &Session, name_or_id: &str) -> Result<String> {
    let layers = s.list_layers();
    let wanted = name_or_id.trim();
    if let Some(l) = layers.iter().find(|l| l.id == wanted) {
        return Ok(l.id.clone());
    }
    let named: Vec<_> = layers.iter().filter(|l| l.name == wanted).collect();
    match named.as_slice() {
        [one] => Ok(one.id.clone()),
        [] if wanted.parse::<carto_core::LayerId>().is_ok() => Ok(wanted.to_string()),
        [] => bail!("no layer has the id or name “{wanted}”"),
        many => bail!(
            "{} layers are named “{wanted}”; give one of their ids: {}",
            many.len(),
            many.iter()
                .map(|l| l.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// One layer's line (see the module documentation).
pub(crate) fn row_line(r: &FrameOverrideRow) -> String {
    let mut line = format!(
        "{}{} “{}” {} {}",
        "  ".repeat(r.depth as usize),
        r.layer_id,
        r.name,
        r.kind,
        if r.frame_visible { "shown" } else { "hidden" }
    );
    if r.labels_available {
        line.push_str(if r.frame_labels {
            " labels on"
        } else {
            " labels off"
        });
    }
    if r.overridden {
        line.push_str(" override");
        if let Some(v) = r.visible {
            line.push_str(&format!(" visible={v}"));
        }
        if let Some(l) = r.labels {
            line.push_str(&format!(" labels={l}"));
        }
    }
    line
}

/// `art get`'s line for a frame with overrides: `overrides hidden “A”,
/// “B”; labels off “C”`; `None` without any.
pub(crate) fn summary_line(list: &FrameOverrides) -> Option<String> {
    let names = |pick: &dyn Fn(&FrameOverrideRow) -> bool| {
        list.layers
            .iter()
            .filter(|r| r.overridden && pick(r))
            .map(|r| format!("“{}”", r.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut parts = Vec::new();
    for (what, list) in [
        ("hidden", names(&|r| r.visible == Some(false))),
        ("shown", names(&|r| r.visible == Some(true))),
        ("labels off", names(&|r| r.labels == Some(false))),
        ("labels on", names(&|r| r.labels == Some(true))),
    ] {
        if !list.is_empty() {
            parts.push(format!("{what} {list}"));
        }
    }
    if !list.missing_layers.is_empty() {
        parts.push(format!("{} of removed layers", list.missing_layers.len()));
    }
    (!parts.is_empty()).then(|| format!("overrides {}", parts.join("; ")))
}

/// `carto art override`.
pub(crate) fn run(o: OverrideFrame, events: bool) -> Result<()> {
    let change = o.clear || o.visible.is_some() || o.labels.is_some();
    if !change {
        if o.layer.is_some() {
            bail!("--layer needs --visible, --labels or --clear");
        }
        let s = open_cli_session(&o.package)?;
        let list = s
            .frame_overrides(&o.art_id)
            .context("reading the frame's overrides")?;
        if o.json {
            println!("{}", serde_json::to_string(&list)?);
        } else {
            for r in &list.layers {
                println!("{}", row_line(r));
            }
            for id in &list.missing_layers {
                println!("missing {id}");
            }
        }
        return Ok(());
    }
    let mut s = open_cli_session(&o.package)?;
    let layer = resolve_layer(&s, o.layer.as_deref().unwrap_or_default())?;
    let next = (!o.clear).then_some(FrameLayerOverride {
        visible: o.visible,
        labels: o.labels,
    });
    let changed = s
        .set_frame_override(&o.art_id, &layer, next)
        .context("setting the frame override")?;
    save_cli_session(&mut s, &o.package, events)?;
    let list = s.frame_overrides(&o.art_id)?;
    if o.json {
        println!("{}", serde_json::to_string(&list)?);
        return Ok(());
    }
    println!("{}", if changed { "override set" } else { "unchanged" });
    if let Some(r) = list.layers.iter().find(|r| r.layer_id.to_string() == layer) {
        println!("{}", row_line(r));
    }
    Ok(())
}

/// `carto art add locator`'s session call.
pub(crate) fn add_locator(
    s: &mut Session,
    page: &str,
    add: &AddLocator,
) -> Result<carto_session::ArtRecord> {
    s.add_locator_frame(page, add.main.as_deref())
        .context("adding the locator frame")
}
