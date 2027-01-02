//! Reader publishing settings stored in a project (PM-21). The separate
//! manifest types describe what actually leaves the project after review.
use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::manifest::Sharing;
use crate::{Bbox, Crs, LayerId, PageId};

// Scenes have a PublishProfile too (`crate::scene_profile`). Capability rows name
// a definition of the project schema, so the two need different names there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ReaderPublishProfile")]
pub struct PublishProfile {
    /// Assigned once on creation, retained on rename and subsequent builds.
    pub id: Uuid,
    #[schemars(length(min = 1, max = 128))]
    pub name: String,
    pub destination: PublishDestination,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishDestination {
    ReaderMap(ReaderMapSettings),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReaderMapSettings {
    #[schemars(length(min = 1, max = 64))]
    pub sheets: Vec<PublishSheet>,
    /// Native pixels per sheet point (RD-D5).
    #[serde(default = "default_density")]
    #[schemars(extend("enum" = [6, 9, 12, 18]))]
    pub density: u8,
    #[serde(default)]
    pub quality: PublishQuality,
    #[serde(default)]
    #[schemars(length(max = 16))]
    pub groups: Vec<PublishGroup>,
    #[serde(default)]
    pub picks: Vec<PublishPick>,
    #[serde(default = "default_on")]
    pub position: bool,
    /// Permanent credit line on view sheets. Page sheets use page artwork.
    #[serde(default)]
    pub credits: Vec<String>,
    #[serde(default)]
    pub return_hint: String,
    #[serde(default = "default_sharing")]
    pub onward_sharing: Sharing,
}

fn default_density() -> u8 {
    12
}

fn default_sharing() -> Sharing {
    Sharing::Allowed
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PublishSheet {
    View {
        /// Map bounds in the saved CRS. Later pans do not move this sheet.
        extent: Bbox,
        crs: Crs,
        #[schemars(extend("exclusiveMinimum" = 0))]
        width_pt: f64,
        #[schemars(extend("exclusiveMinimum" = 0))]
        height_pt: f64,
    },
    Page {
        page_id: PageId,
    },
}

impl PublishSheet {
    pub fn view(extent: Bbox, crs: Crs) -> Self {
        Self::View {
            extent,
            crs,
            width_pt: 750.5,
            height_pt: 997.8,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishQuality {
    #[default]
    High,
    Lossless,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishGroup {
    pub name: String,
    #[schemars(length(min = 1))]
    pub layers: Vec<LayerId>,
    #[serde(default = "default_on")]
    pub default_on: bool,
}

fn default_on() -> bool {
    true
}

/// Every column that may leave the document must be named explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishPick {
    pub layer_id: LayerId,
    pub title_field: String,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_field: Option<String>,
}

fn valid_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text.trim() == text
        && !text.chars().any(char::is_control)
}

impl PublishProfile {
    pub fn settings(&self) -> &ReaderMapSettings {
        let PublishDestination::ReaderMap(settings) = &self.destination;
        settings
    }

    /// Validate structure, leaving references to removed layers or pages
    /// intact so the author can open the document and fix a blocked check.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_nil() || !valid_name(&self.name) {
            return Err(
                "A publish profile needs a non-nil ID and a trimmed name of 1–128 printable bytes."
                    .into(),
            );
        }
        let settings = self.settings();
        if !matches!(settings.density, 6 | 9 | 12 | 18) {
            return Err("Choose a density of 6, 9, 12 or 18 pixels per point.".into());
        }
        if !(1..=64).contains(&settings.sheets.len()) {
            return Err("Choose between 1 and 64 sheets.".into());
        }
        for sheet in &settings.sheets {
            match sheet {
                PublishSheet::View {
                    extent,
                    crs,
                    width_pt,
                    height_pt,
                } => {
                    if !extent.is_valid() {
                        return Err("View bounds must be finite and increasing.".into());
                    }
                    let valid_crs = match crs {
                        Crs::Epsg { code } => *code != 0,
                        Crs::Proj { definition } => {
                            !definition.trim().is_empty() && !definition.contains('\0')
                        }
                    };
                    if !valid_crs {
                        return Err(
                            "A view sheet needs a nonempty coordinate reference system.".into()
                        );
                    }
                    if [*width_pt, *height_pt]
                        .into_iter()
                        .any(|d| !d.is_finite() || d <= 0.)
                    {
                        return Err("View dimensions must be finite and positive.".into());
                    }
                }
                PublishSheet::Page { page_id } if page_id.0.is_nil() => {
                    return Err("A page sheet needs a non-nil page ID.".into());
                }
                _ => {}
            }
        }
        if settings.groups.len() > 16 {
            return Err("A Reader map supports at most 16 toggle groups.".into());
        }
        let mut groups = HashSet::new();
        let mut assigned = HashSet::new();
        for group in &settings.groups {
            if !valid_name(&group.name) || !groups.insert(&group.name) {
                return Err(
                    "Use distinct, trimmed names of 1–128 printable bytes for toggle groups."
                        .into(),
                );
            }
            if group.layers.is_empty()
                || group
                    .layers
                    .iter()
                    .any(|id| id.0.is_nil() || !assigned.insert(*id))
            {
                return Err("Each toggle group needs layers. Assign each layer only once.".into());
            }
        }
        let mut picks = HashSet::new();
        for pick in &settings.picks {
            if pick.layer_id.0.is_nil() || !picks.insert(pick.layer_id) {
                return Err("Use one field allowlist per layer.".into());
            }
            let valid_field = |name: &str| !name.trim().is_empty() && !name.contains('\0');
            let mut fields = HashSet::new();
            if !valid_field(&pick.title_field)
                || pick
                    .label_field
                    .as_deref()
                    .is_some_and(|name| !valid_field(name))
                || pick
                    .fields
                    .iter()
                    .any(|name| !valid_field(name) || !fields.insert(name))
            {
                return Err("Name the title, label and allowed fields explicitly. List each attribute only once.".into());
            }
        }
        if settings
            .credits
            .iter()
            .any(|text| text.trim().is_empty() || text.contains('\0'))
            || settings.return_hint.contains('\0')
        {
            return Err(
                "Use nonempty credits and omit null characters from credits and instructions."
                    .into(),
            );
        }
        Ok(())
    }
}

pub(crate) fn validate_profiles(profiles: &[PublishProfile]) -> Result<(), String> {
    if profiles.len() > 128 {
        return Err("A document can hold at most 128 publish profiles.".into());
    }
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for profile in profiles {
        profile.validate()?;
        if !ids.insert(profile.id) || !names.insert(&profile.name) {
            return Err("Publish profile IDs and names must be unique.".into());
        }
    }
    Ok(())
}
