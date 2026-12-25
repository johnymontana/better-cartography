//! The document's colour profiles (#860): inspect them, *assign* a working
//! CMYK profile (every value keeps its numbers) or *convert* to one (every
//! value read in the working profile is rewritten so its colour stays), each
//! as one undo step, and preview either without changing anything. The CLI
//! (`carto color profile show|assign|convert`), the FFI
//! (`Engine.color_profile_*`) and the `color.profile.*` capability rows all
//! call these methods.
//!
//! A profile is a [`ProfileRef`]: `builtin:srgb` or an ICC file among the
//! package's assets (`asset:<name>.icc`), imported as any asset is (`carto
//! asset add`, `asset.file.import`). No CMYK profile is built in (owner
//! decision D-1 on #68). Little CMS reads the profiles
//! (`carto_render::color_profile`); page compilation draws CMYK through the
//! working profile, and a profile that does not resolve is reported here
//! (`missing`, `invalid`, `wrong_space`) and on the page's warnings, never
//! silently.

use carto_core::color::ColorValue;
use carto_core::color_profile::{
    ColorLocation, DocumentColor, ProfileRef, RenderingIntent, cmyk_part, cmyk_values,
    location_name, map_cmyk, own_cmyk_profile,
};
use carto_core::command::{AssignProfile, ColorRewrite, ConvertProfile};
use carto_core::{Asset, Assets, Project};
use carto_render::color_profile::{
    ProfileProblem, ProfileSpace, convert_cmyk, inspect as inspect_profile, open_as,
};
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError, ValidationProblem};

/// Whether a profile reference resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfileState {
    /// A profile of the expected colour space.
    Ok,
    /// The package has no asset of its name.
    Missing,
    /// The asset is not an ICC profile Little CMS reads.
    Invalid,
    /// A valid profile of another colour space (an RGB profile as the
    /// working CMYK profile).
    WrongSpace,
}

/// A profile reference and what it resolves to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileStatus {
    pub profile: ProfileRef,
    pub state: ProfileState,
    /// `rgb`, `cmyk`, `gray`, `lab` or `other`, when it resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_space: Option<String>,
    /// The profile's own description (`Generic CMYK Profile`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Why it cannot be used, when it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The document's colour settings and what they resolve to, as
/// `color.profile.get` and `carto color profile show` report them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ColorProfileInfo {
    pub color: DocumentColor,
    pub working_rgb: ProfileStatus,
    /// Absent without a working CMYK profile: CMYK is then shown by the
    /// naive placeholder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_cmyk: Option<ProfileStatus>,
    /// Swatch values and page paints with CMYK read in the working CMYK
    /// profile (a spot ink's CMYK alternate included).
    pub working_cmyk_values: usize,
    /// Those whose CMYK names a profile of its own instead.
    pub own_profile_values: usize,
    /// Every ICC profile among the package's assets, by name.
    pub icc_assets: Vec<ProfileStatus>,
}

/// What `color.profile.set_assign` and `set_convert` are asked: the CMYK
/// profile (`asset:<name>.icc`; for assign also `none`, which stops
/// managing CMYK) and, optionally, a new rendering intent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileRequest {
    pub to: String,
    /// The rendering intent; the document's is kept when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<RenderingIntent>,
}

/// Assign or convert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfileOperation {
    Assign,
    Convert,
}

/// One colour value an assignment reads anew or a conversion rewrites.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileChange {
    pub location: ColorLocation,
    /// `swatch`, `fill`, `stroke`, `grid stroke`, `text style`, `text run` or an effect kind.
    pub what: String,
    /// The swatch's or the artwork's name.
    pub name: String,
    pub before: ColorValue,
    /// The same as `before` for an assignment.
    pub after: ColorValue,
}

/// A CMYK value left alone: it names a profile of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileSkip {
    pub location: ColorLocation,
    /// `swatch`, `fill`, `stroke`, `grid stroke`, `text style`, `text run` or an effect kind.
    pub what: String,
    pub name: String,
    pub value: ColorValue,
    pub reason: String,
}

/// What an assignment or a conversion does (or, previewed, would do): the
/// settings before and after, every value it affects and every CMYK value
/// it leaves alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileReport {
    pub operation: ProfileOperation,
    /// Whether the document was changed: false for a preview and for a
    /// request that changes nothing.
    pub applied: bool,
    pub from: DocumentColor,
    pub to: DocumentColor,
    /// Assign: the values now read in the new profile, their numbers kept.
    /// Convert: the values rewritten.
    pub values: Vec<ProfileChange>,
    pub skipped: Vec<ProfileSkip>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// `problem` as the refusal of `r` at `/to`.
fn refused_profile(r: &ProfileRef, problem_: ProfileProblem) -> SessionError {
    let code = match problem_ {
        ProfileProblem::Missing => "missing_target",
        ProfileProblem::Invalid(_) => "format",
        ProfileProblem::WrongSpace(_) => "range",
    };
    problem("/to", code, problem_.describe(r, ProfileSpace::Cmyk))
}

/// The status of `r` resolved in `assets`, expecting `space` (any space
/// when `None`).
fn status(r: &ProfileRef, assets: &Assets, space: Option<ProfileSpace>) -> ProfileStatus {
    let mut s = ProfileStatus {
        profile: r.clone(),
        state: ProfileState::Ok,
        color_space: None,
        description: None,
        message: None,
    };
    let problem_ = match inspect_profile(r, assets) {
        Ok(info) => {
            s.color_space = Some(info.space.name().into());
            s.description = info.description;
            space
                .filter(|&s| s != info.space)
                .map(|_| ProfileProblem::WrongSpace(info.space))
        }
        Err(p) => Some(p),
    };
    if let Some(p) = problem_ {
        s.state = match p {
            ProfileProblem::Missing => ProfileState::Missing,
            ProfileProblem::Invalid(_) => ProfileState::Invalid,
            ProfileProblem::WrongSpace(_) => ProfileState::WrongSpace,
        };
        s.message = Some(p.describe(r, space.unwrap_or(ProfileSpace::Cmyk)));
    }
    s
}

/// The CMYK profile `to` names, checked against the package's assets:
/// `None` for `none` when `none_allowed`.
fn target(
    to: &str,
    assets: &Assets,
    none_allowed: bool,
) -> Result<Option<ProfileRef>, SessionError> {
    if to.trim() == "none" {
        return if none_allowed {
            Ok(None)
        } else {
            Err(problem(
                "/to",
                "range",
                "a conversion needs a CMYK profile to convert to; assign none to stop \
                 colour-managing CMYK",
            ))
        };
    }
    let r: ProfileRef = to
        .parse()
        .map_err(|e| problem("/to", "format", format!("{e}")))?;
    open_as(&r, assets, ProfileSpace::Cmyk).map_err(|p| refused_profile(&r, p))?;
    Ok(Some(r))
}

/// How a profile report describes this colour.
fn what(project: &Project, location: ColorLocation) -> String {
    match location {
        ColorLocation::Swatch { .. } => "swatch",
        ColorLocation::Paint { art, slot } => project
            .art(art)
            .and_then(|n| n.appearance.slot(slot))
            .map_or("paint", |s| s.kind.name()),
        ColorLocation::GridPaint { .. } => "grid stroke",
        ColorLocation::Effect { art, effect } => project
            .art(art)
            .and_then(|node| node.appearance.effect(effect))
            .map_or("effect", |effect| effect.kind().name()),
        ColorLocation::TextStyle { .. } => "text style",
        ColorLocation::TextRun { .. } => "text run",
    }
    .to_string()
}

/// A value a report lists: where, what and whose, and the value.
type Read = (ColorLocation, String, String, ColorValue);

/// Every CMYK value read in the working profile, and every one with a
/// profile of its own, as a report lists them.
fn affected(project: &Project) -> (Vec<Read>, Vec<ProfileSkip>) {
    let mut reads = Vec::new();
    let mut skipped = Vec::new();
    for (location, value) in cmyk_values(project) {
        let name = location_name(project, location).unwrap_or_default();
        let what = what(project, location);
        match own_cmyk_profile(value) {
            None => reads.push((location, what, name, value.clone())),
            Some(own) => skipped.push(ProfileSkip {
                location,
                what,
                name,
                value: value.clone(),
                reason: format!("its CMYK names a profile of its own, “{own}”"),
            }),
        }
    }
    (reads, skipped)
}

impl Session {
    /// The document's colour settings, whether its profiles resolve, how
    /// many values read the working CMYK profile and the package's ICC
    /// profiles.
    pub fn color_profile_inspect(&self) -> ColorProfileInfo {
        let color = self.project.color.clone();
        let (reads, skipped) = affected(&self.project);
        let icc_assets = self
            .assets
            .iter()
            .filter(|(name, _)| Asset::kind(name) == "icc")
            .map(|(name, _)| status(&ProfileRef::Asset(name.to_string()), &self.assets, None))
            .collect();
        ColorProfileInfo {
            working_rgb: status(&color.working_rgb, &self.assets, Some(ProfileSpace::Rgb)),
            working_cmyk: color
                .working_cmyk
                .as_ref()
                .map(|r| status(r, &self.assets, Some(ProfileSpace::Cmyk))),
            working_cmyk_values: reads.len(),
            own_profile_values: skipped.len(),
            icc_assets,
            color,
        }
    }

    /// Assign the working CMYK profile (`to`: `asset:<name>.icc`, or
    /// `none`) and optionally the rendering intent, as one undo step
    /// ("Assign colour profile"): every value keeps its numbers, so CMYK
    /// read in the working profile displays (and later prints) differently.
    /// With `preview`, or when nothing changes, nothing is done and the
    /// report says what would be. Refused at `/to` when the profile is not
    /// a CMYK ICC profile among the package's assets.
    pub fn color_profile_assign(
        &mut self,
        request: ProfileRequest,
        preview: bool,
    ) -> Result<ProfileReport, SessionError> {
        let from = self.project.color.clone();
        let working_cmyk = target(&request.to, &self.assets, true)?;
        let to = DocumentColor {
            working_cmyk,
            intent: request.intent.unwrap_or(from.intent),
            ..from.clone()
        };
        let (reads, skipped) = affected(&self.project);
        let values = reads
            .into_iter()
            .map(|(location, what, name, value)| ProfileChange {
                location,
                what,
                name,
                before: value.clone(),
                after: value,
            })
            .collect();
        let applied = !preview && to != from;
        if applied {
            self.history
                .execute(&mut self.project, Box::new(AssignProfile::new(to.clone())))?;
        }
        Ok(ProfileReport {
            operation: ProfileOperation::Assign,
            applied,
            from,
            to,
            values,
            skipped,
        })
    }

    /// Convert to the CMYK profile `to` (`asset:<name>.icc`) with the
    /// rendering intent given, or the document's, as one undo step
    /// ("Convert to colour profile"): every value read in the working CMYK
    /// profile is rewritten so its colour stays the same in `to` (each ink
    /// rounded to 0.01 %), and `to` becomes the working profile. CMYK with
    /// a profile of its own is left alone and reported as skipped. Undo
    /// restores the exact prior values. With `preview` nothing is done and
    /// the report says what would be.
    ///
    /// Refused at `/to` when `to` is not a CMYK ICC profile among the
    /// package's assets, or when the document has no working CMYK profile
    /// (or one that does not resolve) to convert from: assign it first.
    pub fn color_profile_convert(
        &mut self,
        request: ProfileRequest,
        preview: bool,
    ) -> Result<ProfileReport, SessionError> {
        let from = self.project.color.clone();
        let destination =
            target(&request.to, &self.assets, false)?.expect("none is refused for a conversion");
        let Some(source) = from.working_cmyk.clone() else {
            return Err(problem(
                "/to",
                "conflict",
                "the document has no working CMYK profile to convert from: assign the profile \
                 its CMYK values were made for first (color.profile.set_assign)",
            ));
        };
        let source_profile = open_as(&source, &self.assets, ProfileSpace::Cmyk).map_err(|p| {
            problem(
                "/to",
                "conflict",
                format!(
                    "cannot convert from the working CMYK profile: {}",
                    p.describe(&source, ProfileSpace::Cmyk)
                ),
            )
        })?;
        let intent = request.intent.unwrap_or(from.intent);
        let to = DocumentColor {
            working_cmyk: Some(destination.clone()),
            intent,
            ..from.clone()
        };
        let (reads, skipped) = affected(&self.project);
        let mut values = Vec::new();
        if destination != source {
            let destination_profile = open_as(&destination, &self.assets, ProfileSpace::Cmyk)
                .map_err(|p| refused_profile(&destination, p))?;
            let inks: Vec<[f64; 4]> = reads
                .iter()
                .filter_map(|(_, _, _, v)| match cmyk_part(v) {
                    Some(ColorValue::Cmyk { c, m, y, k, .. }) => Some([*c, *m, *y, *k]),
                    _ => None,
                })
                .collect();
            let converted = convert_cmyk(&source_profile, &destination_profile, intent, &inks)
                .map_err(|e| SessionError::Other(format!("Little CMS: {e}")))?;
            let mut next = converted.into_iter();
            for (location, what, name, before) in reads {
                let after = map_cmyk(&before, &mut |_| {
                    next.next().map(|[c, m, y, k]| ColorValue::cmyk(c, m, y, k))
                })
                .expect("one converted value per CMYK value");
                if after != before {
                    values.push(ProfileChange {
                        location,
                        what,
                        name,
                        before,
                        after,
                    });
                }
            }
        }
        let applied = !preview && to != from;
        if applied {
            let rewrites = values
                .iter()
                .map(|v| ColorRewrite {
                    location: v.location,
                    before: v.before.clone(),
                    after: v.after.clone(),
                })
                .collect();
            self.history.execute(
                &mut self.project,
                Box::new(ConvertProfile::new(to.clone(), rewrites)),
            )?;
        }
        Ok(ProfileReport {
            operation: ProfileOperation::Convert,
            applied,
            from,
            to,
            values,
            skipped,
        })
    }
}

#[cfg(test)]
#[path = "color_profile_tests.rs"]
mod tests;
