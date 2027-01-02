//! Reader publication review (PM-17 to PM-21). Checking is read-only. It neither
//! prepares an export nor grants permission to write a file.
use carto_core::published::{
    command::{RemovePublishProfile, SetPublishProfile},
    manifest::{Finding, FindingKind, SheetKind},
    profile::{PublishProfile, PublishQuality, PublishSheet},
    schema::{FORMAT_MAJOR, FORMAT_MINOR, RELEASED_READER},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{Session, SessionError};

mod credits;
mod estimate;
mod picks;
mod review;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize)]
pub struct PublishCheck {
    pub profile_id: Uuid,
    pub profile_name: String,
    pub findings: Vec<Finding>,
    pub estimates: Vec<SheetEstimate>,
    pub minimum_reader: String,
    pub reader_released: bool,
    pub blocked: bool,
    pub requires_acceptance: bool,
    pub review_digest: String,
}

/// Planning estimates for the image planes and pick grids. Feature text
/// and registration data depend on the eventual build.
#[derive(Debug, Serialize)]
pub struct SheetEstimate {
    pub sheet: u32,
    pub density: u8,
    pub quality: PublishQuality,
    pub bytes: u64,
    pub fits: bool,
}

impl Session {
    pub fn publish_profiles(&self) -> &[PublishProfile] {
        &self.project.publish_profiles
    }

    pub fn set_publish_profile_json(&mut self, json: &str) -> Result<PublishProfile, SessionError> {
        let mut value: serde_json::Value = serde_json::from_str(json)?;
        if let Some(fields) = value.as_object_mut()
            && !fields.contains_key("id")
        {
            // Only a new profile can take a snapshot of the live view.
            // Updating by ID requires complete sheet definitions.
            fields.insert("id".into(), Uuid::new_v4().to_string().into());
            let destination = fields
                .entry("destination")
                .or_insert_with(|| serde_json::json!({"reader_map":{}}));
            if let Some(settings) = destination
                .get_mut("reader_map")
                .and_then(|v| v.as_object_mut())
            {
                let extent = self.project.view.extent;
                let crs = &self.project.crs;
                let sheets = settings.entry("sheets").or_insert_with(|| {
                    serde_json::json!([PublishSheet::view(extent, crs.clone())])
                });
                if let Some(items) = sheets.as_array_mut() {
                    for item in items {
                        if item.get("kind").and_then(|v| v.as_str()) == Some("view")
                            && item.get("extent").is_none()
                            && item.get("crs").is_none()
                        {
                            item["extent"] = serde_json::to_value(extent)?;
                            item["crs"] = serde_json::to_value(crs)?;
                        }
                    }
                }
            }
        }
        self.set_publish_profile(serde_json::from_value(value)?)
    }

    pub fn set_publish_profile(
        &mut self,
        profile: PublishProfile,
    ) -> Result<PublishProfile, SessionError> {
        self.terrain_writable()?;
        if !self.publish_profiles().contains(&profile) {
            self.history.execute(
                &mut self.project,
                Box::new(SetPublishProfile::new(profile.clone())),
            )?;
        }
        Ok(profile)
    }

    fn reader_profile(&self, key: &str) -> Result<&PublishProfile, SessionError> {
        let id = Uuid::parse_str(key).ok();
        let mut items = self
            .publish_profiles()
            .iter()
            .filter(|p| p.name == key || Some(p.id) == id);
        let profile = items
            .next()
            .ok_or_else(|| SessionError::Other(format!("No publish profile named {key}.")))?;
        if items.next().is_some() {
            return Err(SessionError::Other(
                "A profile name matches another profile's ID. Rename it before continuing.".into(),
            ));
        }
        Ok(profile)
    }

    pub fn remove_publish_profile(&mut self, profile_id: &str) -> Result<(), SessionError> {
        self.terrain_writable()?;
        let id = self.reader_profile(profile_id)?.id;
        self.history
            .execute(&mut self.project, Box::new(RemovePublishProfile::new(id)))?;
        Ok(())
    }

    pub fn check_publish(&self, profile_id: &str) -> Result<PublishCheck, SessionError> {
        let profile = self.reader_profile(profile_id)?;
        let settings = profile.settings();
        let mut findings = Vec::new();
        let mut estimates = Vec::new();
        let mut review = review::Review::new(self, settings, &mut findings);
        for (i, spec) in settings.sheets.iter().enumerate() {
            let sheet = (i + 1) as u32;
            let (kind, size) = match *spec {
                PublishSheet::View {
                    width_pt,
                    height_pt,
                    ..
                } => (SheetKind::View, [width_pt, height_pt]),
                PublishSheet::Page { page_id } => (
                    SheetKind::Page,
                    self.project.page(page_id).map_or([0.; 2], |p| p.size_pt),
                ),
            };
            let (groups, picks) = review.sheet(sheet, spec);
            let choices = estimate::estimates(sheet, size, groups, picks, kind);
            if size != [0.; 2]
                && choices.iter().any(|v| {
                    v.density == settings.density && v.quality == settings.quality && !v.fits
                })
            {
                review.block_size(sheet, groups, &choices);
            }
            estimates.extend(choices);
        }
        review.finish();
        let mut check = PublishCheck {
            profile_id: profile.id,
            profile_name: profile.name.clone(),
            minimum_reader: format!("{FORMAT_MAJOR}.{FORMAT_MINOR}"),
            reader_released: RELEASED_READER.is_some(),
            blocked: findings.iter().any(|f| f.kind == FindingKind::Blocked),
            requires_acceptance: findings
                .iter()
                .any(|f| matches!(f.kind, FindingKind::Transformed | FindingKind::Omitted)),
            findings,
            estimates,
            review_digest: String::new(),
        };
        // PM-18 approval covers the exact choices, source state and findings.
        // The durable per-build fingerprint for Outdated (PM-22) is separate.
        let mut digest = Sha256::new();
        digest.update(b"carto.publish.review.v1\0");
        serde_json::to_writer(&mut digest, &(&self.project, self.data_revision, &check))?;
        check.review_digest = format!("{:x}", digest.finalize());
        Ok(check)
    }
}
