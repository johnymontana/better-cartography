//! Emit whole-frame vector paths once. Clip them with the terrain image
//! downstream so a tile edge can never restart a dash or introduce a cap.
use super::*;
use crate::{
    scene_surface::route::{RouteRun, solve},
    scene_surface::scene_routes::{ROUTE_CASING_PT, supported},
};
use carto_core::{
    Color,
    display_list::{Item, LineCap, LineJoin, Path, PathItem, Stroke},
    scene_mesh::features::FeatureOverlay,
};

// Budget both the solved paths and a second copy for the compiled page.
const MAX_COMMANDS: usize = 65_536;

fn limit() -> SessionError {
    SessionError::Other(
        "Too many route segments for this frame. Show fewer routes or simplify the dash pattern."
            .into(),
    )
}

pub(super) fn overlay(
    grid: &SceneSurface,
    routes: &[FeatureOverlay],
    frame: &Frame,
    control: &TerrainReadControl,
) -> Result<(Vec<Item>, u64), SessionError> {
    if routes.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let mut items = Vec::new();
    let mut budget = MAX_COMMANDS;
    for feature in routes {
        control.check_cancelled()?;
        if !supported(feature) {
            continue;
        }
        let solved = solve(
            grid,
            frame.pose,
            frame.size,
            frame.size_pt,
            feature,
            ROUTE_CASING_PT,
            None,
            control,
        )?;
        let path = path_for_runs(&solved.runs, feature.dash_pt.as_deref(), &mut budget)?;
        if path.commands.is_empty() {
            continue;
        }
        let ink = feature.color;
        let Color { r, g, b, a } = ink;
        let light = (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) > 145_000;
        let casing = if light {
            Color::rgba(32, 39, 60, a)
        } else {
            Color::rgba(255, 250, 237, a)
        };
        items.push(stroked(path.clone(), casing, ROUTE_CASING_PT as f32));
        items.push(stroked(path, ink, 1.6));
    }
    let bytes =
        (MAX_COMMANDS - budget) * 6 * std::mem::size_of::<carto_core::display_list::PathCmd>()
            + items.capacity() * 2 * std::mem::size_of::<Item>();
    Ok((items, bytes as u64))
}

fn stroked(path: Path, color: Color, width: f32) -> Item {
    let mut stroke = Stroke::new(color, width);
    stroke.cap = LineCap::Butt;
    stroke.join = LineJoin::Round;
    Item::Path(PathItem {
        path,
        stroke: Some(stroke),
        fill: None,
        feature: None,
    })
}

/// Each visible run starts at its original projected distance. Resolve
/// dashes in page points to give every backend the same clipped geometry.
fn path_for_runs(
    runs: &[RouteRun],
    dash: Option<&[f64]>,
    budget: &mut usize,
) -> Result<Path, SessionError> {
    let mut path = Path::new();
    let mut pattern = dash.unwrap_or_default().to_vec();
    if pattern.iter().any(|d| !d.is_finite() || *d <= 0.) {
        return Err(SessionError::Other(
            "Use positive route dash lengths in page points.".into(),
        ));
    }
    if pattern.len() % 2 == 1 {
        pattern.extend_from_within(..);
    }
    let period: f64 = pattern.iter().sum();
    if !period.is_finite() {
        return Err(limit());
    }
    for run in runs {
        let mut index = 0;
        let mut left = f64::INFINITY;
        if period > 0. {
            let mut phase = run.phase_pt.rem_euclid(period);
            while index + 1 < pattern.len() && phase >= pattern[index] {
                phase -= pattern[index];
                index += 1;
            }
            left = pattern[index] - phase;
        }
        let mut pen_down = false;
        for edge in run.points_pt.windows(2) {
            let [x, y] = edge[0];
            let dx = edge[1][0] - x;
            let dy = edge[1][1] - y;
            let length = dx.hypot(dy);
            let at = |d: f64| {
                [
                    (x + dx * (d / length)) as f32,
                    (y + dy * (d / length)) as f32,
                ]
            };
            let mut walked = 0.;
            while walked < length {
                // Bound the gaps too, even on a path of subpixel dashes.
                *budget = budget.checked_sub(1).ok_or_else(limit)?;
                let delta = (length - walked).min(left);
                let end = walked + delta;
                if delta > 0. && end <= walked {
                    return Err(limit());
                }
                if index.is_multiple_of(2) && delta > 0. {
                    if !pen_down {
                        *budget = budget.checked_sub(1).ok_or_else(limit)?;
                        path.move_to(at(walked));
                        pen_down = true;
                    }
                    path.line_to(at(end));
                }
                walked = end;
                left -= delta;
                if left <= 0. {
                    pen_down = false;
                    index = (index + 1) % pattern.len();
                    left = pattern[index];
                }
            }
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::PathCmd::{LineTo, MoveTo};
    fn run(points_pt: Vec<[f64; 2]>, phase_pt: f64) -> RouteRun {
        RouteRun {
            points_pt,
            phase_pt,
            start_m: 0.,
            end_m: 1.,
        }
    }
    #[test]
    fn route_dash_phase_survives_a_hidden_join_and_never_spans_a_gap() {
        let runs = [
            run(vec![[0., 0.], [1., 0.], [1., 3.]], 0.),
            run(vec![[5., 3.], [10., 3.]], 8.),
        ];
        let mut budget = MAX_COMMANDS;
        let d = path_for_runs(&runs, Some(&[4., 2.]), &mut budget).unwrap();
        assert_eq!(
            d.commands,
            vec![
                MoveTo([0., 0.]),
                LineTo([1., 0.]),
                LineTo([1., 3.]),
                MoveTo([5., 3.]),
                LineTo([7., 3.]),
                MoveTo([9., 3.]),
                LineTo([10., 3.])
            ]
        );
        let solid = path_for_runs(&runs, None, &mut budget).unwrap();
        assert_eq!(solid.commands.len(), 5);
        assert_eq!(solid.commands[3], MoveTo([5., 3.]));
        assert!(path_for_runs(&runs, Some(&[1e-10]), &mut 100).is_err());
        assert!(path_for_runs(&runs, Some(&[0., 1.]), &mut budget).is_err());
    }
}
