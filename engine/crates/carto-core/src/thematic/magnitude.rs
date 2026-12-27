//! Physical dimensions for magnitude circles. Marker size in the existing
//! style and page IR is always a diameter in typographic points. The input
//! convention applies to every length in a recipe, including clamp limits.
use super::{Binding, Method, Observation, ThematicClass, ThematicSpec};
use crate::{MarkerPlacement, MarkerShape, MarkerSymbol, Symbol, SymbolLayer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mapping {
    #[default]
    Area,
    Linear,
    Graduated,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    #[default]
    Radius,
    Diameter,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Special {
    #[default]
    Omit,
    Minimum,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outside {
    #[default]
    Clamp,
    Omit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SizeSpec {
    /// Area scales the diameter by sqrt(value/reference_value). Linear
    /// scales the diameter itself. Graduated uses one length per class.
    #[serde(default)]
    pub mapping: Mapping,
    #[serde(default)]
    pub measure: Measure,
    pub reference_value: f64,
    pub reference_pt: f64,
    pub minimum_pt: f64,
    pub maximum_pt: f64,
    #[serde(default)]
    pub outside: Outside,
    #[serde(default)]
    pub zero: Special,
    #[serde(default)]
    pub negative: Special,
    #[serde(default)]
    pub missing: Special,
    /// One optional override per resulting class. Omit for automatic samples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 24))]
    pub samples: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 24))]
    pub graduated_pt: Vec<f64>,
    /// Decimal places in the legend. Units come from the classification.
    #[schemars(range(max = 8))]
    pub decimals: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SizeStatus {
    Mapped,
    Omitted,
    Minimum,
    Capped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SizeExample {
    pub class_id: String,
    pub value: Option<f64>,
    pub diameter_pt: f64,
    pub status: SizeStatus,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SizeReport {
    /// Class order followed by missing and invalid.
    pub entries: Vec<SizeExample>,
    pub omitted: usize,
    pub minimum: usize,
    pub capped: usize,
    pub zero: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SizeProbe {
    /// Normalized values in the saved classification units. Null probes
    /// the missing-value policy.
    #[schemars(length(min = 1, max = 128))]
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EffectiveSizes {
    pub entries: Vec<SizeExample>,
}

/// A circle's appearance must be reproducible without evaluating arbitrary
/// marker SQL on a synthetic legend feature. Label layers remain untouched.
pub fn circle(symbol: &mut Symbol) -> Result<&mut MarkerSymbol, String> {
    let mut shapes = symbol
        .layers
        .iter_mut()
        .filter(|item| !matches!(item, SymbolLayer::Label(_)));
    let Some(SymbolLayer::Marker(marker)) = shapes.next() else {
        return Err("Start with a simple point circle to map magnitude.".into());
    };
    if shapes.next().is_some()
        || marker.shape != MarkerShape::Circle
        || marker.placement != MarkerPlacement::Point
        || marker.stroke.as_ref().is_some_and(|s| {
            s.color.constant().is_none() || s.width.constant().is_none() || s.gradient.is_some()
        })
    {
        return Err(
            "Choose one point circle with a constant outline before mapping magnitude.".into(),
        );
    }
    Ok(marker)
}

impl SizeSpec {
    pub fn factor(&self) -> f64 {
        if self.measure == Measure::Radius {
            2.
        } else {
            1.
        }
    }

    pub(super) fn validate(&self, spec: &ThematicSpec) -> Result<(), String> {
        let length = |n: f64| n.is_finite() && n > 0. && n * self.factor() <= 216.;
        if spec.method == Method::Categorical {
            return Err("Magnitude needs a numeric classification.".into());
        }
        if self.decimals > 8
            || !self.reference_value.is_finite()
            || self.reference_value <= 0.
            || !length(self.reference_pt)
            || !length(self.maximum_pt)
            || !self.minimum_pt.is_finite()
            || self.minimum_pt < 0.
            || self.minimum_pt > self.maximum_pt
            || self.minimum_pt == 0.
                && [self.zero, self.negative, self.missing].contains(&Special::Minimum)
        {
            return Err("Use a positive reference, 0–216 pt diameters, ordered limits and up to 8 decimal places. A minimum policy needs a positive minimum.".into());
        }
        if self.samples.len() > usize::from(spec.classes)
            || self.samples.iter().any(|v| !v.is_finite())
            || self.samples.windows(2).any(|w| w[0] >= w[1])
        {
            return Err("Sample overrides must be finite and increasing in class order.".into());
        }
        if self.mapping == Mapping::Graduated {
            if self.graduated_pt.is_empty()
                || self.graduated_pt.len() > usize::from(spec.classes)
                || self.graduated_pt.iter().any(|&n| !length(n))
                || self.graduated_pt.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err(
                    "Graduated lengths must be positive and increasing in class order.".into(),
                );
            }
        } else if !self.graduated_pt.is_empty() {
            return Err("Only graduated mapping takes per-class lengths.".into());
        }
        Ok(())
    }

    pub fn special(&self, policy: Special) -> f64 {
        if policy == Special::Omit {
            0.
        } else {
            self.minimum_pt * self.factor()
        }
    }

    fn dimension(&self, value: Option<f64>, index: usize) -> (f64, SizeStatus) {
        let special = |policy| {
            if policy == Special::Omit {
                (0., SizeStatus::Omitted)
            } else {
                (self.special(policy), SizeStatus::Minimum)
            }
        };
        let Some(value) = value else {
            return special(self.missing);
        };
        if value == 0. {
            return special(self.zero);
        }
        if value < 0. {
            return special(self.negative);
        }
        let target = match self.mapping {
            Mapping::Area => self.reference_pt * (value / self.reference_value).sqrt(),
            Mapping::Linear => self.reference_pt * (value / self.reference_value),
            Mapping::Graduated => self.graduated_pt[index],
        };
        let status = if target < self.minimum_pt {
            SizeStatus::Minimum
        } else if target > self.maximum_pt {
            SizeStatus::Capped
        } else {
            SizeStatus::Mapped
        };
        if (target == 0. && self.minimum_pt == 0.)
            || (status != SizeStatus::Mapped && self.outside == Outside::Omit)
        {
            return (0., SizeStatus::Omitted);
        }
        (
            target.clamp(self.minimum_pt, self.maximum_pt) * self.factor(),
            status,
        )
    }

    fn example(
        &self,
        classes: &[ThematicClass],
        units: &str,
        index: usize,
        value: Option<f64>,
    ) -> SizeExample {
        let (diameter_pt, status) = self.dimension(value, index);
        let (class_id, mut label) = if let Some(n) = value {
            let mut label = format!("{n:.precision$}", precision = usize::from(self.decimals));
            if !units.is_empty() {
                label.push(' ');
                label.push_str(units);
            }
            (classes[index].id.clone(), label)
        } else if index == classes.len() {
            ("null".into(), "No data".into())
        } else {
            ("invalid".into(), "Invalid".into())
        };
        label.push_str(match status {
            SizeStatus::Mapped => "",
            SizeStatus::Minimum => " (minimum)",
            SizeStatus::Capped => " (capped)",
            SizeStatus::Omitted => " (omitted)",
        });
        SizeExample {
            class_id,
            value,
            diameter_pt,
            status,
            label,
        }
    }

    fn check_lengths(&self, count: usize) -> Result<(), String> {
        if self.mapping == Mapping::Graduated && self.graduated_pt.len() != count
            || !self.samples.is_empty() && self.samples.len() != count
        {
            return Err(format!(
                "There are {count} resulting classes. Review the sample overrides and graduated lengths before applying."
            ));
        }
        Ok(())
    }
}

fn index_of(classes: &[ThematicClass], n: f64) -> usize {
    classes.partition_point(|c| c.upper_exclusive.is_some_and(|cut| n >= cut))
}

impl Binding {
    pub fn inspect_sizes(&self, probe: SizeProbe) -> Result<EffectiveSizes, String> {
        let size = self
            .spec
            .size
            .as_ref()
            .ok_or("The classification has no magnitude mapping.")?;
        size.check_lengths(self.classes.len())?;
        if !(1..=128).contains(&probe.values.len())
            || probe.values.iter().flatten().any(|v| !v.is_finite())
        {
            return Err("Inspect 1–128 finite values or nulls.".into());
        }
        let entries = probe
            .values
            .into_iter()
            .map(|value| {
                let i = value.map_or(self.classes.len(), |v| index_of(&self.classes, v));
                size.example(&self.classes, &self.spec.units, i, value)
            })
            .collect();
        Ok(EffectiveSizes { entries })
    }

    fn size_sample(&self, size: &SizeSpec, i: usize) -> Option<f64> {
        size.samples
            .get(i)
            .or_else(|| self.spec.fixed_domain.as_ref()?.size_samples.get(i))
            .copied()
    }

    pub fn size_report(&self, rows: &[Observation]) -> Result<Option<SizeReport>, String> {
        let Some(size) = &self.spec.size else {
            return Ok(None);
        };
        let n = self.classes.len();
        size.check_lengths(n)?;
        circle(&mut self.template.symbol.clone())?;
        let mut samples = vec![None; n];
        let mut report = SizeReport {
            entries: vec![],
            omitted: 0,
            minimum: 0,
            capped: 0,
            zero: 0,
            warnings: vec![],
        };
        for row in rows {
            let (value, index) = match row {
                Observation::Number(x) => {
                    let index = index_of(&self.classes, *x);
                    let slot = &mut samples[index];
                    if slot.is_none_or(|prior| *x > prior) {
                        *slot = Some(*x);
                    }
                    report.zero += usize::from(*x == 0.);
                    (Some(*x), index)
                }
                _ => (None, n),
            };
            match size.dimension(value, index).1 {
                SizeStatus::Mapped => (),
                SizeStatus::Minimum => report.minimum += 1,
                SizeStatus::Omitted => report.omitted += 1,
                SizeStatus::Capped => report.capped += 1,
            }
        }
        for (i, automatic) in samples.into_iter().enumerate() {
            let value = self.size_sample(size, i).or(automatic).ok_or(
                "An empty class needs an explicit legend sample. Enter one value for each class.",
            )?;
            if index_of(&self.classes, value) != i {
                return Err(format!(
                    "Legend sample {} no longer falls in its class. Review its value or clear all overrides.",
                    i + 1
                ));
            }
            if self.summary.counts[i] == 0
                || self.summary.minimum.is_some_and(|v| value < v)
                || self.summary.maximum.is_some_and(|v| value > v)
            {
                report.warnings.push(format!(
                    "Sample {} lies outside current observations for its class.",
                    i + 1
                ));
            }
            let example = size.example(&self.classes, &self.spec.units, i, Some(value));
            if report
                .entries
                .last()
                .is_some_and(|prev| prev.label == example.label)
            {
                return Err(
                    "Increase decimal places to distinguish neighboring legend samples.".into(),
                );
            }
            report.entries.push(example);
        }
        for i in n..n + 2 {
            report
                .entries
                .push(size.example(&self.classes, &self.spec.units, i, None));
        }
        if report.omitted + report.minimum + report.capped > 0 {
            report.warnings.push(format!("At classification, {} omitted, {} shown at minimum size and {} capped. Zero {}, negative {}, missing or invalid {}.",report.omitted,report.minimum,report.capped,report.zero,self.summary.negative,self.summary.excluded));
        }
        Ok(Some(report))
    }

    pub(super) fn validate_sizes(&self) -> Result<(), String> {
        let (size, report) = match (&self.spec.size, &self.sizes) {
            (Some(s), Some(r)) => (s, r),
            (None, None) => return Ok(()),
            _ => return Err("Missing or unexpected size report.".into()),
        };
        circle(&mut self.template.symbol.clone())?;
        let n = self.classes.len();
        size.check_lengths(n)?;
        if report.entries.len() != n + 2
            || report.warnings.len() > n + 1
            || report.warnings.iter().any(|s| s.len() > 512)
            || [report.omitted, report.minimum, report.capped, report.zero]
                .iter()
                .any(|&count| count > self.summary.rows)
            || report.omitted + report.minimum + report.capped > self.summary.rows
        {
            return Err("Invalid magnitude counts or sample list.".into());
        }
        for (i, entry) in report.entries.iter().enumerate() {
            if entry.value.is_some() != (i < n)
                || entry
                    .value
                    .is_some_and(|v| !v.is_finite() || index_of(&self.classes, v) != i)
                || self
                    .size_sample(size, i)
                    .is_some_and(|x| entry.value != Some(x))
                || size.example(&self.classes, &self.spec.units, i, entry.value) != *entry
            {
                return Err("Invalid magnitude legend sample.".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        VectorStyle,
        thematic::{BreakPolicy, VERSION, estimate},
    };
    use serde_json::json;
    use std::sync::atomic::AtomicBool;

    fn fixture() -> (Binding, Vec<Observation>) {
        let spec: ThematicSpec = serde_json::from_value(json!({
            "value_sql":"n","method":"manual","classes":3,"breaks":[2,4],"units":"people",
            "low":"#abc","high":"#123","null_color":"#ccc","invalid_color":"#999",
            "size":{"reference_value":4,"reference_pt":6,"minimum_pt":1,"maximum_pt":12,
                "samples":[0,2,4],"decimals":0}
        }))
        .unwrap();
        let rows = vec![
            Observation::Null,
            Observation::Invalid,
            Observation::Number(-1.),
            Observation::Number(0.),
            Observation::Number(2.),
            Observation::Number(4.),
            Observation::Number(900.),
        ];
        let (classes, summary) = estimate(&spec, &rows, &AtomicBool::default()).unwrap();
        let original = VectorStyle::default_point();
        let mut binding = Binding {
            algorithm_version: VERSION,
            break_policy: BreakPolicy::Fixed,
            input_revision: 0,
            spec,
            density: None,
            classes,
            summary,
            sizes: None,
            template: original.rules[0].clone(),
        };
        binding.sizes = binding.size_report(&rows).unwrap();
        (binding, rows)
    }

    #[test]
    fn positive_values_that_underflow_still_obey_the_minimum_policy() {
        let (binding, _) = fixture();
        let mut spec = binding.spec.size.unwrap();
        spec.minimum_pt = 1.;
        spec.outside = Outside::Clamp;
        spec.reference_value = f64::MAX;
        let tiny = Some(f64::MIN_POSITIVE);
        assert_eq!(
            spec.dimension(tiny, 0),
            (spec.factor(), SizeStatus::Minimum)
        );
        spec.outside = Outside::Omit;
        assert_eq!(spec.dimension(tiny, 0), (0., SizeStatus::Omitted));
    }

    #[test]
    fn magnitude_editorial_and_clipping_policies_are_explicit() {
        let (mut binding, rows) = fixture();
        binding.validate().unwrap();
        let report = binding.sizes.as_ref().unwrap();
        assert_eq!((report.omitted, report.zero, report.capped), (4, 1, 1));
        assert_eq!(report.entries[0].diameter_pt, 0.);
        assert!((report.entries[1].diameter_pt / 2. - 4.242640687119286).abs() < 1e-12);
        assert_eq!(report.entries[2].diameter_pt, 12.);
        let probe = SizeProbe {
            values: vec![Some(1.), Some(4.), Some(900.), Some(-1.), Some(0.), None],
        };
        let sizes = binding.inspect_sizes(probe.clone()).unwrap().entries;
        assert_eq!(sizes[1].diameter_pt, 2. * sizes[0].diameter_pt);
        assert_eq!(sizes[2].status, SizeStatus::Capped);
        assert_eq!(sizes[2].diameter_pt, 24.);
        assert!(sizes[3..].iter().all(|x| x.status == SizeStatus::Omitted));

        let spec = binding.spec.size.as_mut().unwrap();
        spec.measure = Measure::Diameter;
        spec.mapping = Mapping::Linear;
        spec.negative = Special::Minimum;
        spec.zero = Special::Minimum;
        spec.missing = Special::Minimum;
        spec.outside = Outside::Omit;
        binding.sizes = binding.size_report(&rows).unwrap();
        binding.validate().unwrap();
        let sizes = binding.inspect_sizes(probe.clone()).unwrap().entries;
        assert_eq!(sizes[1].diameter_pt, 4. * sizes[0].diameter_pt);
        assert_eq!(sizes[2].status, SizeStatus::Omitted);
        assert!(sizes[3..].iter().all(|x| x.diameter_pt == 1.));

        let spec = binding.spec.size.as_mut().unwrap();
        spec.mapping = Mapping::Graduated;
        spec.graduated_pt = vec![3., 6., 9.];
        binding.sizes = binding.size_report(&rows).unwrap();
        binding.validate().unwrap();
        let sizes = binding.inspect_sizes(probe).unwrap().entries;
        assert_eq!(sizes[0].diameter_pt, 3.);
        assert_eq!(sizes[1].diameter_pt, 9.);
        assert_eq!(sizes[2].diameter_pt, 9.);
        let saved = serde_json::to_string(&binding).unwrap();
        assert_eq!(serde_json::from_str::<Binding>(&saved).unwrap(), binding);
    }

    #[test]
    fn stale_samples_unsupported_shapes_and_invalid_lengths_fail_closed() {
        let (mut binding, rows) = fixture();
        binding.spec.size.as_mut().unwrap().samples[0] = 2.;
        assert!(binding.size_report(&rows).is_err());
        assert!(binding.validate().is_err());
        binding.spec.size.as_mut().unwrap().samples.clear();
        binding.spec.size.as_mut().unwrap().maximum_pt = 150.;
        assert!(binding.validate().is_err());
        binding.spec.size.as_mut().unwrap().maximum_pt = 20.;
        binding.template = VectorStyle::default_polygon().rules.remove(0);
        assert!(binding.size_report(&rows).is_err());
        assert!(binding.inspect_sizes(SizeProbe { values: vec![] }).is_err());
    }
}
