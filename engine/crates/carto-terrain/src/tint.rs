//! Tint V1: metre stops relative to an explicit palette reference, linear light.
//! The source's elevation/reference metadata is never changed by this mapping.
use crate::{
    TerrainMemoryReservation, TerrainReadControl,
    executor::{Result, invalid},
};
use carto_core::terrain::TerrainTintStop;

/// Decode bounded UI sRGB, then premultiply each stop before interpolation.
/// This deliberately removes the hidden RGB of a fully transparent stop.
pub fn linear_premultiplied(srgb: [f64; 4]) -> [f64; 4] {
    let mut color = [0.; 4];
    color[3] = srgb[3];
    for i in 0..3 {
        let c = srgb[i];
        color[i] = srgb[3]
            * if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
    }
    color
}

struct Stop {
    height: f64,
    color: [f64; 4],
}

/// One bounded, ledger-owned conversion table per dispatch; no per-pixel pow.
pub(crate) struct PreparedTintV1 {
    stops: Vec<Stop>,
    reference_m: f64,
    stepped: bool,
    _memory: TerrainMemoryReservation,
}
impl PreparedTintV1 {
    pub(crate) fn new(
        stops: &[TerrainTintStop],
        reference_m: f64,
        stepped: bool,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        if !(2..=4096).contains(&stops.len())
            || !reference_m.is_finite()
            || stops.iter().any(|s| {
                !s.elevation_m.is_finite()
                    || s.srgb
                        .iter()
                        .any(|c| !c.is_finite() || !(0.0..=1.).contains(c))
            })
            || stops
                .windows(2)
                .any(|s| s[0].elevation_m >= s[1].elevation_m)
        {
            return Err(invalid(
                "tint requires 2–4096 strictly increasing finite metre stops, finite reference and sRGB/alpha in [0,1]",
            ));
        }
        let memory = control.reserve_bytes((stops.len() * std::mem::size_of::<Stop>()) as u64)?;
        let mut table = crate::provider::buffer(stops.len())?;
        let actual_bytes = (table.capacity() * std::mem::size_of::<Stop>()) as u64;
        if actual_bytes > memory.bytes() {
            return Err(crate::TerrainReadError::BudgetExceeded {
                requested: actual_bytes,
                available: memory.bytes(),
            });
        }
        for (i, stop) in stops.iter().enumerate() {
            if i.is_multiple_of(64) {
                control.check_cancelled()?;
            }
            table.push(Stop {
                height: stop.elevation_m,
                color: linear_premultiplied(stop.srgb),
            });
        }
        Ok(Self {
            stops: table,
            reference_m,
            stepped,
            _memory: memory,
        })
    }
    pub(crate) fn sample(&self, elevation: f32) -> [f32; 4] {
        let q = f64::from(elevation) - self.reference_m;
        let upper = self.stops.partition_point(|s| s.height <= q);
        let color = if upper == 0 {
            self.stops[0].color
        } else if self.stepped || upper == self.stops.len() {
            self.stops[upper - 1].color
        } else {
            let (a, b) = (&self.stops[upper - 1], &self.stops[upper]);
            let t = crate::tone::normalized_position(q, [a.height, b.height]);
            std::array::from_fn(|i| ((1. - t) * a.color[i] + t * b.color[i]).clamp(0., 1.))
        };
        let alpha = color[3].clamp(0., 1.) as f32;
        [
            (color[0] as f32).clamp(0., alpha),
            (color[1] as f32).clamp(0., alpha),
            (color[2] as f32).clamp(0., alpha),
            alpha,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ramp(colors: [[f64; 4]; 2], stepped: bool, reference: f64) -> PreparedTintV1 {
        PreparedTintV1::new(
            &[
                TerrainTintStop {
                    elevation_m: -100.,
                    srgb: colors[0],
                },
                TerrainTintStop {
                    elevation_m: 100.,
                    srgb: colors[1],
                },
            ],
            reference,
            stepped,
            &TerrainReadControl::new(4096).unwrap(),
        )
        .unwrap()
    }
    #[test]
    fn tint_decodes_srgb_and_interpolates_premultiplied_linear_light() {
        let mid = linear_premultiplied([0.5, 0.04045, 1., 0.5]);
        assert!((mid[0] - 0.10702057024111628).abs() < 1e-15);
        assert!((mid[1] - 0.0015654024767801857).abs() < 1e-15);
        assert_eq!(mid[2..], [0.5, 0.5]);
        let r = ramp([[0., 0., 0., 1.], [1., 1., 1., 1.]], false, 0.);
        assert_eq!(r.sample(0.), [0.5, 0.5, 0.5, 1.]);
        let r = ramp([[1., 0., 0., 0.], [0., 0., 1., 1.]], false, 0.);
        assert_eq!(r.sample(0.), [0., 0., 0.5, 0.5]); // no transparent red fringe
        assert_eq!(r.sample(-100.), [0.; 4]);
    }
    #[test]
    fn tint_reference_clamps_and_exact_step_ties_are_explicit() {
        let r = ramp([[0., 0., 1., 1.], [1., 1., 1., 1.]], true, 50.);
        for h in [-1000., -50., 0., 149.99998] {
            assert_eq!(r.sample(h), [0., 0., 1., 1.]);
        }
        for h in [150., 151., 1000.] {
            assert_eq!(r.sample(h), [1.; 4]);
        }
        let r = ramp([[0., 0., 0., 1.], [1., 1., 1., 1.]], false, 50.);
        assert_eq!(r.sample(50.), [0.5, 0.5, 0.5, 1.]);
        assert_eq!(r.sample(-51.), [0., 0., 0., 1.]);
        assert_eq!(r.sample(151.), [1.; 4]);
    }
    #[test]
    fn tint_table_releases_budget_and_honors_cancellation() {
        let control = TerrainReadControl::new(4096).unwrap();
        let stops = [
            TerrainTintStop {
                elevation_m: 0.,
                srgb: [0.; 4],
            },
            TerrainTintStop {
                elevation_m: 1.,
                srgb: [1.; 4],
            },
        ];
        let table = PreparedTintV1::new(&stops, 0., false, &control).unwrap();
        assert!(control.used_bytes() > 0);
        drop(table);
        assert_eq!(control.used_bytes(), 0);
        control.cancel();
        assert!(matches!(
            PreparedTintV1::new(&stops, 0., false, &control),
            Err(crate::TerrainReadError::Cancelled)
        ));
    }
}
