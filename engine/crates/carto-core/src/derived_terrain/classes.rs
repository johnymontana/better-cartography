//! Versioned physical slope/aspect classification settings. Polygonization is
//! four-connected on complete processing-grid cell footprints, with no smoothing.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClassKind {
    Slope,
    Aspect,
}

/// Raw boundaries are the only v1 option. Independent polygon simplification
/// would change shared coverage and is deliberately not offered as a tolerance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClassSimplification {
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClassSettings {
    pub kind: ClassKind,
    /// Slope: 0 through 90 inclusive. Aspect: ordered starts in [0,360),
    /// including the final-to-first wrap interval. No tolerance at boundaries.
    pub boundaries_deg: Vec<f64>,
    pub simplification: ClassSimplification,
}
impl Default for ClassSettings {
    fn default() -> Self {
        Self::slope()
    }
}
impl ClassSettings {
    pub fn slope() -> Self {
        Self {
            kind: ClassKind::Slope,
            boundaries_deg: vec![0., 5., 15., 30., 45., 90.],
            simplification: ClassSimplification::None,
        }
    }
    pub fn aspect() -> Self {
        Self {
            kind: ClassKind::Aspect,
            boundaries_deg: vec![22.5, 67.5, 112.5, 157.5, 202.5, 247.5, 292.5, 337.5],
            simplification: ClassSimplification::None,
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        let max = if self.kind == ClassKind::Slope {
            257
        } else {
            256
        };
        if !(2..=max).contains(&self.boundaries_deg.len())
            || !self.boundaries_deg.iter().all(|v| v.is_finite())
            || !self.boundaries_deg.windows(2).all(|w| w[0] < w[1])
        {
            return Err("class boundaries must be finite, strictly increasing and define 1–256 slope or 2–256 aspect ranges".into());
        }
        match self.kind {
            ClassKind::Slope => {
                if self.boundaries_deg[0] != 0. || self.boundaries_deg.last() != Some(&90.) {
                    return Err("slope boundaries must cover 0 through 90 degrees".into());
                }
            }
            ClassKind::Aspect => {
                if self.boundaries_deg[0] < 0.
                    || self.boundaries_deg.last().is_none_or(|v| *v >= 360.)
                {
                    return Err(
                        "aspect boundaries must lie in [0,360); the last range wraps to the first"
                            .into(),
                    );
                }
            }
        }
        Ok(())
    }
    pub fn range_count(&self) -> usize {
        self.boundaries_deg
            .len()
            .saturating_sub(usize::from(self.kind == ClassKind::Slope))
    }
    /// Flat is not missing: it has its own stable class after the aspect ranges.
    pub fn flat_code(&self) -> Option<u16> {
        (self.kind == ClassKind::Aspect)
            .then(|| u16::try_from(self.boundaries_deg.len()).ok())
            .flatten()
    }
    pub fn definition(&self, code: u16) -> Result<ClassDefinition, String> {
        self.validate()?;
        if Some(code) == self.flat_code() {
            return Ok(ClassDefinition {
                code,
                kind: "flat".into(),
                label: "Flat / undefined aspect".into(),
                lower_deg: None,
                upper_deg: None,
                wraps: false,
            });
        }
        let i = usize::from(code);
        if i >= self.range_count() {
            return Err("class code is outside the validated ranges".into());
        }
        let lower = self.boundaries_deg[i];
        let upper = self.boundaries_deg[(i + 1) % self.boundaries_deg.len()];
        Ok(ClassDefinition {
            code,
            kind: "range".into(),
            label: format!("{lower}°–{upper}°"),
            lower_deg: Some(lower),
            upper_deg: Some(upper),
            wraps: self.kind == ClassKind::Aspect && i + 1 == self.range_count(),
        })
    }
}

/// Deterministic ordinary-vector attributes, derived from recorded settings.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassDefinition {
    pub code: u16,
    pub kind: String,
    pub label: String,
    pub lower_deg: Option<f64>,
    pub upper_deg: Option<f64>,
    pub wraps: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_cover_the_domain_and_flat_is_separate() {
        let slope = ClassSettings::slope();
        slope.validate().unwrap();
        assert_eq!(slope.range_count(), 5);
        assert_eq!(slope.flat_code(), None);
        assert_eq!(slope.definition(4).unwrap().upper_deg, Some(90.));
        let aspect = ClassSettings::aspect();
        aspect.validate().unwrap();
        assert!(aspect.definition(7).unwrap().wraps);
        assert_eq!(aspect.definition(7).unwrap().upper_deg, Some(22.5));
        assert_eq!(aspect.definition(8).unwrap().kind, "flat");
        assert!(aspect.definition(9).is_err());
        for settings in [slope, aspect] {
            assert_eq!(
                serde_json::from_str::<ClassSettings>(&serde_json::to_string(&settings).unwrap())
                    .unwrap(),
                settings
            );
        }
    }
    #[test]
    fn invalid_boundaries_fail_before_generation() {
        for boundaries_deg in [
            vec![],
            vec![0.],
            vec![0., 5., 5., 90.],
            vec![0., f64::NAN, 90.],
            vec![-1., 90.],
            vec![0., 91.],
            vec![1., 90.],
            vec![0., 45.],
        ] {
            assert!(
                ClassSettings {
                    boundaries_deg,
                    ..ClassSettings::slope()
                }
                .validate()
                .is_err()
            );
        }
        for boundaries_deg in [
            vec![-1., 0.],
            vec![0., 360.],
            vec![0., f64::INFINITY],
            vec![90., 0.],
        ] {
            assert!(
                ClassSettings {
                    boundaries_deg,
                    ..ClassSettings::aspect()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            ClassSettings {
                boundaries_deg: (0..=257).map(|v| f64::from(v) * 90. / 257.).collect(),
                ..ClassSettings::slope()
            }
            .validate()
            .is_err()
        );
    }
}
