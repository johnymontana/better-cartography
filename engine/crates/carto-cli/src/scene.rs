//! Named terrain scenes. Only successful edits write the supplied package.
use std::path::PathBuf;

use anyhow::Result;
use carto_session::Bbox;
use clap::Subcommand;

use crate::{open_cli_session, parse_extent, save_cli_session};

#[derive(Debug, Subcommand)]
pub(crate) enum SceneAction {
    /// Select stable source features for the 3D view.
    Feature {
        #[command(subcommand)]
        action: crate::scene_feature::FeatureAction,
    },
    /// Inspect and repair a changed feature without losing its original anchor.
    Repair {
        #[command(subcommand)]
        action: crate::scene_repair::RepairAction,
    },
    /// Check a profile. With --output create a NEW private test folder, never a production export.
    TestBuild {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
        #[arg(long)]
        profile_id: String,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Private CPU proof and model experiment for a reviewed 12 × 8 page.
    Probe {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
        #[arg(long)]
        profile_id: String,
        #[arg(long)]
        expected_revision: u64,
        /// Inline JSON from the transfer plan with the author's confirmations.
        #[arg(long)]
        approval: String,
        /// New private folder. Existing destinations are refused.
        #[arg(long)]
        output: PathBuf,
    },
    /// Validate a portable model, or export with both --approval and --output.
    ExportGlb {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
        #[arg(long)]
        profile_id: String,
        #[arg(long)]
        expected_revision: u64,
        /// Choose baked or relightable. Omit for geometry only.
        #[arg(long)]
        material: Option<carto_session::scene_glb::GlbMaterial>,
        /// Inline JSON from the transfer plan with the author's confirmations.
        #[arg(long, requires = "output")]
        approval: Option<String>,
        /// New private folder. Only terrain.glb and credits.json are for sharing.
        #[arg(long, requires = "approval")]
        output: Option<PathBuf>,
    },
    /// Validate an artist kit, or export with both --approval and --output.
    ExportKit {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
        #[arg(long)]
        profile_id: String,
        #[arg(long)]
        expected_revision: u64,
        /// JSON booleans matching transfer plan --kit. Height requires geographic consent.
        #[arg(long, default_value = "{}")]
        options: String,
        /// Inline JSON from the kit plan with the author's confirmations.
        #[arg(long, requires = "output")]
        approval: Option<String>,
        /// New folder to share in full including manifest.json.
        #[arg(long, requires = "approval")]
        output: Option<PathBuf>,
    },
    /// Verify the complete artist kit against its manifest without opening a project.
    VerifyKit { folder: PathBuf },
    /// Check the lengths and SHA-256 of products against a private build receipt.
    VerifyBuild { folder: PathBuf },
    /// Review terrain dependencies, duplicate and safely remove scenes and views.
    Links {
        #[command(subcommand)]
        action: crate::scene_links::LinkAction,
    },
    /// Inspect, duplicate and edit independent scene delivery settings.
    Profile {
        #[command(subcommand)]
        action: crate::scene_profile::ProfileAction,
    },
    /// Save, recall and manage independent camera views.
    View {
        #[command(subcommand)]
        action: crate::scene_view::ViewAction,
    },
    /// Review publication rights, losses and exclusions without creating a file.
    Transfer {
        #[command(subcommand)]
        action: crate::scene_transfer::TransferAction,
    },
    /// Check compatibility or recover a protected copy into a new package.
    Compatibility {
        #[command(subcommand)]
        action: crate::scene_compat::CompatibilityAction,
    },
    /// Write a static scene alternative with a loss report.
    Handoff(crate::scene_handoff::Handoff),
    /// Inspect tint, shading, local water layer options and warnings.
    GetAppearance {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
    },
    /// Replace the scene appearance. Omit --water-layer-id to clear water.
    SetAppearance {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
        /// Use original to reset all appearance choices.
        #[arg(long,value_parser=["original","linked","alpine","parchment"])]
        palette: String,
        #[arg(long)]
        unshaded: bool,
        /// Imported polygon table from get-appearance.
        #[arg(long)]
        water_layer_id: Option<String>,
        #[arg(long, requires = "water_layer_id")]
        water_visible: bool,
        #[arg(long)]
        expected_revision: u64,
    },
    /// Print scenes, available terrain sources and the document revision as JSON.
    List { package: PathBuf },
    /// Inspect a verified physical grid. Window indices are absolute, from the north-west.
    Surface {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
        /// x,y,width,height in native samples (up to 257 per side). Default: overview.
        #[arg(long, value_parser = parse_window)]
        window: Option<carto_session::scene_surface::SceneWindow>,
        #[arg(long)]
        expected_revision: u64,
    },
    /// Write a 960 × 640 draft PNG to standard output. No changes to the package.
    Preview {
        package: PathBuf,
        #[arg(long)]
        scene_id: String,
        #[arg(long)]
        expected_revision: u64,
        /// Look down at 25° instead of overhead.
        #[arg(long)]
        tilted: bool,
        /// Explicit orthographic camera record in metres and degrees (JSON).
        #[arg(long, conflicts_with = "tilted")]
        camera: Option<String>,
        /// Recall the complete camera, crop and colors of this saved view.
        #[arg(long, conflicts_with_all = ["camera", "tilted"])]
        view_id: Option<String>,
        /// Return JSON with the winning physical sample at preview pixel x,y instead of PNG.
        #[arg(long)]
        pick: Option<String>,
    },
    /// Add a named scene to this package using an existing terrain layer.
    Create {
        package: PathBuf,
        /// Terrain layer UUID from 'scene list'.
        #[arg(long)]
        layer_id: String,
        #[arg(long)]
        name: String,
        /// minx,miny,maxx,maxy in metres in the terrain processing CRS.
        /// Omit to use the full grid.
        #[arg(long, value_parser = parse_extent, allow_hyphen_values = true)]
        crop: Option<Bbox>,
        /// N in 1:N. Defaults to the source terrain's scale.
        #[arg(long)]
        style_scale_denominator: Option<f64>,
        /// Document revision from 'scene list'.
        #[arg(long)]
        expected_revision: u64,
    },
    /// Change only the name of an existing scene.
    Rename {
        package: PathBuf,
        /// Scene UUID from 'scene list'.
        #[arg(long)]
        scene_id: String,
        #[arg(long)]
        name: String,
        /// Document revision from 'scene list'.
        #[arg(long)]
        expected_revision: u64,
    },
}

fn parse_window(text: &str) -> Result<carto_session::scene_surface::SceneWindow, String> {
    let message = "Use x,y,width,height as four unsigned grid indices.";
    let parts = text
        .split(',')
        .map(|p| p.trim().parse::<u32>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| message)?;
    let [x, y, width, height] = parts[..] else {
        return Err(message.into());
    };
    Ok(carto_session::scene_surface::SceneWindow {
        x,
        y,
        width,
        height,
    })
}

pub(crate) fn run(action: SceneAction, events: bool) -> Result<()> {
    let session = match action {
        SceneAction::TestBuild {
            package,
            scene_id,
            profile_id,
            expected_revision,
            output,
        } => {
            let session = open_cli_session(&package)?;
            if let Some(path) = output {
                let control = carto_session::terrain::TerrainReadControl::new(128 << 20)?;
                let capture = session.capture_scene_build(
                    &scene_id,
                    &profile_id,
                    expected_revision,
                    control,
                )?;
                let prepared = capture.prepare(&path)?;
                let receipt = session.finish_scene_build(prepared)?.publish()?;
                println!("{}", serde_json::to_string_pretty(&receipt)?);
            } else {
                let validation =
                    session.validate_scene_build(&scene_id, &profile_id, expected_revision)?;
                println!("{}", serde_json::to_string_pretty(&validation)?);
            }
            return Ok(());
        }
        SceneAction::Probe {
            package,
            scene_id,
            profile_id,
            expected_revision,
            approval,
            output,
        } => {
            let approval = serde_json::from_str(&approval)?;
            let session = open_cli_session(&package)?;
            let control = carto_session::terrain::TerrainReadControl::new(128 << 20)?;
            let capture = session.capture_guide_probe(
                &scene_id,
                &profile_id,
                expected_revision,
                &approval,
                control,
            )?;
            let prepared = capture.prepare(&output)?;
            let receipt = session.finish_scene_build(prepared)?.publish()?;
            println!("{}", serde_json::to_string_pretty(&receipt)?);
            return Ok(());
        }
        SceneAction::ExportGlb {
            package,
            scene_id,
            profile_id,
            expected_revision,
            material,
            approval,
            output,
        } => {
            let session = open_cli_session(&package)?;
            match (approval, output) {
                (Some(approval), Some(path)) => {
                    let approval = serde_json::from_str(&approval)?;
                    let capture = match material {
                        Some(mode) => session.capture_scene_material(
                            &scene_id,
                            &profile_id,
                            expected_revision,
                            mode,
                            &approval,
                            carto_session::terrain::TerrainReadControl::new(256 << 20)?,
                        )?,
                        None => session.capture_scene_glb(
                            &scene_id,
                            &profile_id,
                            expected_revision,
                            &approval,
                            carto_session::terrain::TerrainReadControl::new(128 << 20)?,
                        )?,
                    };
                    let receipt = session
                        .finish_scene_build(capture.prepare(&path)?)?
                        .publish()?;
                    println!("{}", serde_json::to_string_pretty(&receipt)?);
                }
                (None, None) => {
                    let validation = match material {
                        Some(mode) => session.validate_scene_material(
                            &scene_id,
                            &profile_id,
                            expected_revision,
                            mode,
                        )?,
                        None => {
                            session.validate_scene_glb(&scene_id, &profile_id, expected_revision)?
                        }
                    };
                    println!("{}", serde_json::to_string_pretty(&validation)?);
                }
                _ => anyhow::bail!("Export requires both --approval and --output."),
            }
            return Ok(());
        }
        SceneAction::ExportKit {
            package,
            scene_id,
            profile_id,
            expected_revision,
            options,
            approval,
            output,
        } => {
            let options = serde_json::from_str(&options)?;
            let session = open_cli_session(&package)?;
            match (approval, output) {
                (Some(approval), Some(path)) => {
                    let capture = session.capture_scene_kit(
                        &scene_id,
                        &profile_id,
                        expected_revision,
                        options,
                        &serde_json::from_str(&approval)?,
                        carto_session::terrain::TerrainReadControl::new(256 << 20)?,
                    )?;
                    let report = session
                        .finish_scene_kit(capture.prepare(&path)?)?
                        .publish()?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                }
                (None, None) => {
                    let validation = session.validate_scene_kit(
                        &scene_id,
                        &profile_id,
                        expected_revision,
                        options,
                    )?;
                    println!("{}", serde_json::to_string_pretty(&validation)?);
                }
                _ => anyhow::bail!("Export requires both --approval and --output."),
            }
            return Ok(());
        }
        SceneAction::VerifyKit { folder } => {
            let report = carto_session::scene_glb::verify_scene_kit(&folder)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }
        SceneAction::VerifyBuild { folder } => {
            let receipt = carto_session::scene_surface::build::verify_scene_build(&folder)?;
            println!("{}", serde_json::to_string_pretty(&receipt)?);
            return Ok(());
        }
        SceneAction::Preview {
            package,
            scene_id,
            expected_revision,
            tilted,
            camera,
            view_id,
            pick,
        } => {
            use carto_session::scene_surface::{PREVIEW_HEIGHT, PREVIEW_WIDTH, PreviewPose};
            let session = open_cli_session(&package)?;
            let pose = if let Some(id) = view_id {
                PreviewPose::View(session.scene_views(&scene_id)?.saved_pose(&id)?)
            } else if let Some(camera) = camera {
                PreviewPose::Custom(serde_json::from_str(&camera)?)
            } else if tilted {
                PreviewPose::Tilted
            } else {
                PreviewPose::Overhead
            };
            let frame = session.preview_terrain_scene(&scene_id, pose, expected_revision)?;
            let focus = frame
                .image
                .focus_spacing_m
                .map_or_else(String::new, |spacing| {
                    format!(" · {spacing} m in the detailed area")
                });
            eprintln!(
                "Draft preview · {} · {} triangles · {} m spacing{focus} · {} µs render · {} bytes for frame and solve, excluding presentation",
                frame.image.backend(),
                frame.image.triangles(),
                frame.image.spacing_m,
                frame.image.render_micros,
                frame.image.reserved_bytes
            );
            if let Some(message) = frame.image.warning() {
                eprintln!("{message}");
            }
            if let Some(pixel) = pick {
                let (x, y) = pixel
                    .split_once(',')
                    .ok_or_else(|| anyhow::anyhow!("Supply x,y in preview pixels"))?;
                let hit = frame.image.pick(x.trim().parse()?, y.trim().parse()?);
                println!(
                    "{}",
                    serde_json::json!({"camera":frame.camera,"hit":hit,
                    "spacing_m":frame.image.spacing_m,"focus_spacing_m":frame.image.focus_spacing_m,
                    "render_micros":frame.image.render_micros,
                    "reserved_bytes":frame.image.reserved_bytes})
                );
                return Ok(());
            }
            let mut encoder =
                png::Encoder::new(std::io::stdout().lock(), PREVIEW_WIDTH, PREVIEW_HEIGHT);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(frame.image.rgba())?;
            writer.finish()?;
            return Ok(());
        }
        SceneAction::Surface {
            package,
            scene_id,
            window,
            expected_revision,
        } => {
            let session = open_cli_session(&package)?;
            let surface = session.inspect_scene_surface(&scene_id, window, expected_revision)?;
            println!("{}", serde_json::to_string(&surface)?);
            return Ok(());
        }
        SceneAction::Feature { action } => return crate::scene_feature::run(action, events),
        SceneAction::Repair { action } => return crate::scene_repair::run(action, events),
        SceneAction::Profile { action } => return crate::scene_profile::run(action, events),
        SceneAction::Links { action } => return crate::scene_links::run(action, events),
        SceneAction::Transfer { action } => return crate::scene_transfer::run(action),
        SceneAction::Compatibility { action } => return crate::scene_compat::run(action),
        SceneAction::Handoff(args) => return crate::scene_handoff::run(args),
        SceneAction::View { action } => return crate::scene_view::run(action, events),
        SceneAction::GetAppearance { package, scene_id } => {
            let session = open_cli_session(&package)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&session.scene_appearance(&scene_id)?)?
            );
            return Ok(());
        }
        SceneAction::SetAppearance {
            package,
            scene_id,
            palette,
            unshaded,
            water_layer_id,
            water_visible,
            expected_revision,
        } => {
            let mut session = open_cli_session(&package)?;
            if session.set_scene_appearance(
                &scene_id,
                &palette,
                !unshaded,
                water_layer_id.as_deref(),
                water_visible,
                expected_revision,
            )? {
                save_cli_session(&mut session, &package, events)?;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&session.scene_appearance(&scene_id)?)?
            );
            return Ok(());
        }
        SceneAction::List { package } => open_cli_session(&package)?,
        SceneAction::Create {
            package,
            layer_id,
            name,
            crop,
            style_scale_denominator,
            expected_revision,
        } => {
            let mut session = open_cli_session(&package)?;
            session.create_terrain_scene(
                &layer_id,
                &name,
                crop,
                style_scale_denominator,
                expected_revision,
            )?;
            save_cli_session(&mut session, &package, events)?;
            session
        }
        SceneAction::Rename {
            package,
            scene_id,
            name,
            expected_revision,
        } => {
            let mut session = open_cli_session(&package)?;
            if session.rename_terrain_scene(&scene_id, &name, expected_revision)? {
                save_cli_session(&mut session, &package, events)?;
            }
            session
        }
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&session.terrain_scenes())?
    );
    Ok(())
}
