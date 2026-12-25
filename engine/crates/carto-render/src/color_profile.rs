//! ICC colour management with Little CMS 2 (#860, owner decision D-1).
//!
//! The document's colour settings are plain data in `carto_core`
//! ([`carto_core::color_profile`]); this module reads the profiles they
//! name from the package's assets and does what needs ICC:
//!
//! - [`inspect`] says whether a [`ProfileRef`] resolves, and to what: a
//!   missing asset, bytes Little CMS does not read as a profile, or a
//!   profile of another colour space are each a structured
//!   [`ProfileProblem`], never a silent fallback;
//! - [`ColorManager`] is the one place page compilation turns CMYK into the
//!   sRGB the display list draws: each CMYK value (and spot alternate) read
//!   in the working CMYK profile, or in a profile of its own, goes through
//!   that profile to sRGB with the document's rendering intent. Without a
//!   working CMYK profile CMYK keeps #854's naive placeholder; a profile
//!   that does not resolve keeps it too and adds a page warning. The
//!   display list keeps each value beside its display colour, with the
//!   profile it was read in, for PDF (#868). [`display_page`] gives the
//!   same colours on the page's artwork;
//! - [`convert_cmyk`] computes the values a conversion from one CMYK
//!   profile to another writes (`carto_core::command::ConvertProfile`).
//!
//! Little CMS is linked statically from the `lcms2-sys` crate's bundled
//! source (`lcms2`'s `static` feature): no Homebrew `liblcms2.dylib`.

pub mod proof;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use carto_core::art::{ArtNode, Page};
use carto_core::color::ColorValue;
use carto_core::color_profile::{
    ProfileRef, RenderingIntent, cmyk_part, map_cmyk, map_page_cmyk, own_cmyk_profile,
};
use carto_core::display_list::{self as dl, Group, Item};
use carto_core::{Assets, Color, Project};
use lcms2::{
    CIExyY, ColorSpaceSignature, GlobalContext, InfoType, Intent, Locale, PixelFormat, Profile,
    Transform,
};

/// A profile's colour space, as its header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileSpace {
    Rgb,
    Cmyk,
    Gray,
    Lab,
    Other,
}

impl ProfileSpace {
    pub fn name(self) -> &'static str {
        match self {
            ProfileSpace::Rgb => "rgb",
            ProfileSpace::Cmyk => "cmyk",
            ProfileSpace::Gray => "gray",
            ProfileSpace::Lab => "lab",
            ProfileSpace::Other => "other",
        }
    }

    fn of(profile: &Profile) -> ProfileSpace {
        match profile.color_space() {
            ColorSpaceSignature::RgbData => ProfileSpace::Rgb,
            ColorSpaceSignature::CmykData => ProfileSpace::Cmyk,
            ColorSpaceSignature::GrayData => ProfileSpace::Gray,
            ColorSpaceSignature::LabData => ProfileSpace::Lab,
            _ => ProfileSpace::Other,
        }
    }
}

/// Why a profile reference cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileProblem {
    /// The package has no asset of the reference's name.
    Missing,
    /// The asset is not an ICC profile Little CMS reads.
    Invalid(String),
    /// A profile of another colour space than the one asked for.
    WrongSpace(ProfileSpace),
}

impl ProfileProblem {
    /// What a person reads: `asset:press.icc is not in the package's assets`.
    pub fn describe(&self, r: &ProfileRef, wanted: ProfileSpace) -> String {
        match self {
            ProfileProblem::Missing => format!("{r} is not in the package's assets"),
            ProfileProblem::Invalid(why) => format!("{r} is not a valid ICC profile: {why}"),
            ProfileProblem::WrongSpace(space) => {
                format!("{r} is a {} profile, not {}", space.name(), wanted.name())
            }
        }
    }
}

/// What a resolved profile is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileInfo {
    pub space: ProfileSpace,
    /// The profile's description tag in English (`Generic CMYK Profile`),
    /// or in its first language when it has no English one.
    pub description: Option<String>,
}

/// The profile `r` names, opened.
fn open(r: &ProfileRef, assets: &Assets) -> Result<Profile, ProfileProblem> {
    match r {
        ProfileRef::Srgb => Ok(Profile::new_srgb()),
        ProfileRef::Asset(name) => {
            let asset = assets.get(name).ok_or(ProfileProblem::Missing)?;
            Profile::new_icc(&asset.bytes).map_err(|e| ProfileProblem::Invalid(e.to_string()))
        }
    }
}

/// The profile `r` names, opened, if its colour space is `space`.
pub fn open_as(
    r: &ProfileRef,
    assets: &Assets,
    space: ProfileSpace,
) -> Result<Profile, ProfileProblem> {
    let profile = open(r, assets)?;
    match ProfileSpace::of(&profile) {
        s if s == space => Ok(profile),
        other => Err(ProfileProblem::WrongSpace(other)),
    }
}

/// Whether `r` resolves in `assets`, and to what.
pub fn inspect(r: &ProfileRef, assets: &Assets) -> Result<ProfileInfo, ProfileProblem> {
    let profile = open(r, assets)?;
    Ok(ProfileInfo {
        space: ProfileSpace::of(&profile),
        description: profile
            .info(InfoType::Description, Locale::new("en_US"))
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty()),
    })
}

fn intent(i: RenderingIntent) -> Intent {
    match i {
        RenderingIntent::Perceptual => Intent::Perceptual,
        RenderingIntent::RelativeColorimetric => Intent::RelativeColorimetric,
        RenderingIntent::Saturation => Intent::Saturation,
        RenderingIntent::AbsoluteColorimetric => Intent::AbsoluteColorimetric,
    }
}

/// CMYK in percent (0 to 100, Little CMS's floating-point CMYK) through a
/// transform from a CMYK profile to `out`.
fn transform<const N: usize>(
    from: &Profile,
    out: &Profile,
    out_format: PixelFormat,
    i: RenderingIntent,
    values: &[[f64; 4]],
) -> Result<Vec<[f64; N]>, String> {
    let t: Transform<[f64; 4], [f64; N]> =
        Transform::new(from, PixelFormat::CMYK_DBL, out, out_format, intent(i))
            .map_err(|e| e.to_string())?;
    let mut dst = vec![[0.0; N]; values.len()];
    t.transform_pixels(values, &mut dst);
    Ok(dst)
}

/// A transform from a CMYK profile to the display's sRGB.
pub struct DisplayTransform(Transform<[f64; 4], [f64; 3]>);

impl DisplayTransform {
    /// CMYK read in `profile` to sRGB with intent `i`.
    pub fn new(profile: &Profile, i: RenderingIntent) -> Result<DisplayTransform, String> {
        Transform::new(
            profile,
            PixelFormat::CMYK_DBL,
            &Profile::new_srgb(),
            PixelFormat::RGB_DBL,
            intent(i),
        )
        .map(DisplayTransform)
        .map_err(|e| e.to_string())
    }

    /// The sRGB colours `values` (CMYK in percent) are displayed in, each
    /// channel clipped to the sRGB gamut and rounded to 8 bits.
    pub fn apply(&self, values: &[[f64; 4]]) -> Vec<Color> {
        let mut rgb = vec![[0.0; 3]; values.len()];
        self.0.transform_pixels(values, &mut rgb);
        let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        rgb.into_iter()
            .map(|[r, g, b]| Color::rgb(byte(r), byte(g), byte(b)))
            .collect()
    }
}

/// The sRGB colours `values` (CMYK in percent, read in `profile`) are
/// displayed in ([`DisplayTransform`]).
pub fn cmyk_to_srgb(
    profile: &Profile,
    i: RenderingIntent,
    values: &[[f64; 4]],
) -> Result<Vec<Color>, String> {
    Ok(DisplayTransform::new(profile, i)?.apply(values))
}

/// CIE L*a*b* (D50, as Little CMS's built-in v4 Lab profile) of `values`
/// read in `profile`.
pub fn cmyk_to_lab(
    profile: &Profile,
    i: RenderingIntent,
    values: &[[f64; 4]],
) -> Result<Vec<[f64; 3]>, String> {
    let lab = Profile::new_lab4_context(GlobalContext::new(), CIExyY::d50())
        .map_err(|e| e.to_string())?;
    transform::<3>(profile, &lab, PixelFormat::Lab_DBL, i, values)
}

/// CIE L*a*b* (D50) of sRGB colours, for comparing what is displayed.
pub fn srgb_to_lab(colors: &[Color]) -> Result<Vec<[f64; 3]>, String> {
    let lab = Profile::new_lab4_context(GlobalContext::new(), CIExyY::d50())
        .map_err(|e| e.to_string())?;
    let t: Transform<[f64; 3], [f64; 3]> = Transform::new(
        &Profile::new_srgb(),
        PixelFormat::RGB_DBL,
        &lab,
        PixelFormat::Lab_DBL,
        Intent::RelativeColorimetric,
    )
    .map_err(|e| e.to_string())?;
    let src: Vec<[f64; 3]> = colors
        .iter()
        .map(|c| [c.r, c.g, c.b].map(|v| f64::from(v) / 255.0))
        .collect();
    let mut dst = vec![[0.0; 3]; src.len()];
    t.transform_pixels(&src, &mut dst);
    Ok(dst)
}

/// `values` (CMYK in percent read in `from`) converted to `to` with intent
/// `i`, each ink rounded to 0.01 % and kept within 0 to 100.
pub fn convert_cmyk(
    from: &Profile,
    to: &Profile,
    i: RenderingIntent,
    values: &[[f64; 4]],
) -> Result<Vec<[f64; 4]>, String> {
    let out = transform::<4>(from, to, PixelFormat::CMYK_DBL, i, values)?;
    Ok(out
        .into_iter()
        .map(|v| v.map(|ink| ((ink * 100.0).round() / 100.0).clamp(0.0, 100.0) + 0.0))
        .collect())
}

/// The four inks of a CMYK value.
fn inks(value: &ColorValue) -> Option<[f64; 4]> {
    match value {
        ColorValue::Cmyk { c, m, y, k, .. } => Some([*c, *m, *y, *k]),
        _ => None,
    }
}

/// Resolves CMYK values in their ICC profiles for display: the one place
/// [`display_page`] and [`ColorManager`] read the document's colour
/// settings. Each profile's transform is made on first use; a profile that
/// does not resolve is warned about once, naming the first artwork it
/// paints.
struct Resolver<'a> {
    project: &'a Project,
    assets: &'a Assets,
    /// The profile each CMYK value reads (`None`: the working one), its
    /// display transform, or why it cannot be used.
    transforms: BTreeMap<Option<String>, Result<(ProfileRef, DisplayTransform), String>>,
    warned: BTreeSet<Option<String>>,
    problems: Vec<String>,
}

impl<'a> Resolver<'a> {
    fn new(project: &'a Project, assets: &'a Assets) -> Self {
        Resolver {
            project,
            assets,
            transforms: BTreeMap::new(),
            warned: BTreeSet::new(),
            problems: Vec::new(),
        }
    }

    /// The sRGB `value` (CMYK, painting `node`) is displayed in and the
    /// profile it is read in; `None` keeps #854's naive placeholder: no
    /// working CMYK profile and none of its own (silently), or a profile
    /// that does not resolve (warned once).
    fn display(&mut self, node: &ArtNode, value: &ColorValue) -> Option<(Color, ProfileRef)> {
        let settings = &self.project.color;
        let own = own_cmyk_profile(value).map(str::to_string);
        // Without a working CMYK profile, a value without its own keeps the
        // placeholder, as before #860, and says nothing.
        if own.is_none() && settings.working_cmyk.is_none() {
            return None;
        }
        let assets = self.assets;
        let transform = self.transforms.entry(own.clone()).or_insert_with(|| {
            let (r, what) = match &own {
                None => (
                    settings.working_cmyk.clone().expect("checked above"),
                    "the working CMYK profile",
                ),
                Some(text) => match ProfileRef::of_value(text) {
                    Some(r) => (r, "its CMYK profile"),
                    None => {
                        return Err(format!(
                            "its CMYK profile “{text}” is no profile reference (builtin:srgb \
                             or asset:<name>.icc)"
                        ));
                    }
                },
            };
            let profile = open_as(&r, assets, ProfileSpace::Cmyk)
                .map_err(|p| format!("{what} {}", p.describe(&r, ProfileSpace::Cmyk)))?;
            let t = DisplayTransform::new(&profile, settings.intent)
                .map_err(|e| format!("Little CMS cannot transform {what} {r}: {e}"))?;
            Ok((r, t))
        });
        match transform {
            Ok((r, t)) => Some((t.apply(&[inks(value)?])[0], r.clone())),
            Err(why) => {
                let why = why.clone();
                if self.warned.insert(own) {
                    self.problems.push(format!(
                        "artwork “{}” ({}) is painted in CMYK, but {why}: it is shown by the \
                         naive conversion, not colour-managed",
                        node.name, node.id
                    ));
                }
                None
            }
        }
    }
}

/// `page` as page compilation drew it before #868: every CMYK value, and
/// every spot ink's CMYK alternate, replaced by the sRGB its profile
/// displays it in (see the module documentation). Borrowed when nothing
/// changes. A profile that does not resolve leaves its values to the naive
/// placeholder and adds one warning, naming the first artwork it paints.
/// Page compilation now keeps the values and sets the same display colours
/// on the display list ([`ColorManager`]), so PDF can print them (#868).
pub fn display_page<'a>(
    project: &Project,
    page: &'a Page,
    assets: &Assets,
    warnings: &mut Vec<String>,
) -> Cow<'a, Page> {
    let mut resolver = Resolver::new(project, assets);
    let mapped = map_page_cmyk(page, &mut |node: &ArtNode, value: &ColorValue| {
        resolver
            .display(node, value)
            .map(|(color, _)| ColorValue::rgb(color))
    });
    warnings.extend(resolver.problems);
    match mapped {
        Some(page) => Cow::Owned(page),
        None => Cow::Borrowed(page),
    }
}

/// Colour management of a compiled page's display list (#860, #868): page
/// compilation hands it each artwork's group, whose paints carry their
/// CMYK or spot value ([`carto_core::display_list::Paint::tagged`]).
///
/// [`manage`](Self::manage) sets each tagged paint's display colour as
/// [`display_page`] would have (a CMYK value, or a spot's CMYK alternate,
/// through its ICC profile; the paint's alpha kept), and records in the tag
/// the profile its CMYK was read in (`asset:<name>.icc`), or none when it
/// keeps the naive placeholder, which PDF prints as DeviceCMYK.
pub struct ColorManager<'a> {
    resolver: Resolver<'a>,
}

impl<'a> ColorManager<'a> {
    pub fn new(project: &'a Project, assets: &'a Assets) -> Self {
        ColorManager {
            resolver: Resolver::new(project, assets),
        }
    }

    /// Manage every tagged paint in `group`, which draws `node`.
    pub fn manage(&mut self, group: &mut Group, node: &ArtNode) {
        for item in &mut group.items {
            match item {
                Item::Group(g) => self.manage(g, node),
                Item::Path(p) => {
                    if let Some(fill) = &mut p.fill {
                        self.manage_paint(fill, node);
                    }
                    if let Some(stroke) = &mut p.stroke {
                        self.manage_paint(&mut stroke.paint, node);
                    }
                }
                Item::Text(t) => self.manage_paint(&mut t.paint, node),
                Item::Image(_) => {}
            }
        }
    }

    fn manage_paint(&mut self, paint: &mut dl::Paint, node: &ArtNode) {
        let Some(value) = paint.tagged.as_deref() else {
            return;
        };
        let Some(cmyk) = cmyk_part(value) else { return };
        let shown = self.resolver.display(node, cmyk);
        let profile = shown.as_ref().map(|(_, r)| r.to_string());
        if let Some((color, _)) = shown {
            let displayed = match value {
                ColorValue::Spot { name, tint, .. } => Color::from(&ColorValue::spot(
                    name.clone(),
                    *tint,
                    ColorValue::rgb(color),
                )),
                _ => color,
            };
            paint.color = Color::rgba(displayed.r, displayed.g, displayed.b, paint.color.a);
        }
        let retagged = map_cmyk(value, &mut |v| match v {
            ColorValue::Cmyk { c, m, y, k, .. } => Some(ColorValue::Cmyk {
                c: *c,
                m: *m,
                y: *y,
                k: *k,
                profile: profile.clone(),
            }),
            _ => None,
        });
        if retagged.is_some() {
            paint.tagged = retagged.map(Box::new);
        }
    }

    /// The warnings of profiles that did not resolve, one per profile.
    pub fn into_warnings(self) -> Vec<String> {
        self.resolver.problems
    }
}

#[cfg(test)]
#[path = "color_profile_tests.rs"]
mod tests;
