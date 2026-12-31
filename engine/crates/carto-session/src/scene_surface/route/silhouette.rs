//! The front sheet of a continuous triangle mesh can only change at a
//! projected fold or mesh boundary. Index those *segments*, not just their
//! vertices or a few taps on the outer rails of a stroke.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Front,
    Back,
    EdgeOn,
    Gap,
    Cut,
}

impl Face {
    fn of([a, b, c]: [Point; 3]) -> Self {
        let p = (b[0] - a[0]) * (c[1] - a[1]);
        let q = (b[1] - a[1]) * (c[0] - a[0]);
        if (p - q).abs() <= 64. * f64::EPSILON * (p.abs() + q.abs()).max(1.) {
            Self::EdgeOn
        } else if p > q {
            Self::Front
        } else {
            Self::Back
        }
    }

    fn boundary(self, other: Self) -> Option<Section> {
        use Face::*;
        match (self, other) {
            (Cut | Gap, Cut | Gap) | (Front, Front) | (Back, Back) => None,
            (Cut, _) | (_, Cut) => Some(Section::Clipped),
            (Gap | EdgeOn, _) | (_, Gap | EdgeOn) => Some(Section::Unknown),
            (Front, Back) | (Back, Front) => Some(Section::Hidden),
        }
    }
}

#[derive(Clone, Copy)]
struct Edge {
    ids: [u32; 2],
    kind: Section,
}

pub(super) struct Silhouettes {
    positions: Vec<Point>,
    bins: Vec<Vec<Edge>>,
    columns: usize,
    grid_width: u32,
    pitch: Point,
}

impl Silhouettes {
    pub(super) fn build(
        request: Request<'_>,
        view: &View<'_>,
        tile: u32,
        scale: Point,
        margin: f64,
        control: &TerrainReadControl,
    ) -> Result<Self, SessionError> {
        let s = request.surface;
        let [l, t, r, b] = view.bounds;
        let columns = request.film[0].div_ceil(tile) as usize;
        let rows = request.film[1].div_ceil(tile) as usize;
        if rows * columns > 16384 {
            return Err(limit());
        }
        let mut out = Self {
            positions: Vec::with_capacity(s.heights_m.len()),
            bins: vec![Vec::new(); rows * columns],
            columns,
            grid_width: s.width,
            pitch: scale.map(|d| d * f64::from(tile)),
        };
        let (w, h) = (s.width, s.height);
        for row in 0..h {
            control.check_cancelled()?;
            for col in 0..w {
                let z = s.heights_m[(row * w + col) as usize];
                let point = if let Some(z) = z.filter(|z| z.is_finite()) {
                    let [x, y, _] = view
                        .projection
                        .frame_point([
                            s.easting_m + f64::from(col) * view.step,
                            s.northing_m - f64::from(row) * view.step,
                            f64::from(z),
                        ])
                        .map_err(SessionError::Other)?;
                    [x * scale[0], y * scale[1]]
                } else {
                    [0.; 2]
                };
                out.positions.push(point);
            }
        }

        // Keep just the previous row's south-facing triangles. A cell and
        // its neighbour share identical endpoint indices even at tile edges.
        let mut above = vec![Face::Cut; w as usize];
        let mut remaining = 262144usize;
        for row in 0..h {
            control.check_cancelled()?;
            let mut left = Face::Cut;
            for col in 0..w {
                let nw = row * w + col;
                let [ne, sw, se] = [nw + 1, nw + w, nw + w + 1];
                let (x, y) = (f64::from(col), f64::from(row));
                let [upper, lower] = if x < l || x >= r || y < t || y >= b {
                    [Face::Cut; 2]
                } else if view.cell(x, y).is_none()
                    || request.pose.show_colors
                        && [nw, ne, sw, se]
                            .iter()
                            .any(|&i| s.rgba[i as usize * 4 + 3] != 255)
                {
                    [Face::Gap; 2]
                } else {
                    let [a, b, c, d] = [nw, ne, sw, se].map(|i| out.positions[i as usize]);
                    [Face::of([a, b, d]), Face::of([a, d, c])]
                };
                for (ids, kind) in [
                    ([nw, ne], above[col as usize].boundary(upper)),
                    ([nw, sw], left.boundary(lower)),
                    ([nw, se], upper.boundary(lower)),
                ] {
                    if let Some(kind) = kind {
                        let [a, b] = ids.map(|i| out.positions[i as usize]);
                        let range = |axis: usize, n: usize| {
                            let first = ((a[axis].min(b[axis]) - margin) / out.pitch[axis]).floor()
                                as usize;
                            let end = ((a[axis].max(b[axis]) + margin) / out.pitch[axis]).floor()
                                as usize;
                            first.min(n)..end.saturating_add(1).min(n)
                        };
                        let xs = range(0, columns);
                        let ys = range(1, rows);
                        remaining = remaining
                            .checked_sub(xs.len() * ys.len())
                            .ok_or_else(limit)?;
                        for y in ys {
                            for x in xs.clone() {
                                out.bins[y * columns + x].push(Edge { ids, kind });
                            }
                        }
                    }
                }
                above[col as usize] = lower;
                left = upper;
            }
        }
        Ok(out)
    }

    pub(super) fn classify(
        &self,
        point: Point,
        radius: f64,
        view: &View<'_>,
        budget: &mut Budget,
        control: &TerrainReadControl,
    ) -> Result<Section, SessionError> {
        let [u, v] = point;
        let x = ((u / self.pitch[0]).floor() as usize).min(self.columns - 1);
        let y = ((v / self.pitch[1]).floor() as usize).min(self.bins.len() / self.columns - 1);
        let edges = &self.bins[y * self.columns + x];
        budget.edge_tests = budget
            .edge_tests
            .checked_sub(edges.len())
            .ok_or_else(limit)?;
        // The disk radius includes half the bracket length. It contains
        // the full swept casing and any round join over the interval.
        for edge in edges {
            let [a, b] = edge.ids.map(|i| self.positions[i as usize]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let length2 = dx * dx + dy * dy;
            let t = if length2 > 0. {
                (((u - a[0]) * dx + (v - a[1]) * dy) / length2).clamp(0., 1.)
            } else {
                0.
            };
            if distance(point, lerp(a, b, t)) > radius {
                continue;
            }
            // A folded edge behind the route's own foreground sheet is
            // not a break. Test its closest point against the same exact
            // terrain rays. Keep unresolved, cut and masked edges closed.
            if edge.kind == Section::Hidden {
                budget.ray(control)?;
                let [from, to] = edge.ids.map(|i| {
                    [
                        f64::from(i % self.grid_width),
                        f64::from(i / self.grid_width),
                    ]
                });
                let [x, y] = lerp(from, to, t);
                if view.sample(x, y, None)?.status == Visibility::Occluded {
                    continue;
                }
            }
            return Ok(edge.kind);
        }
        Ok(Section::Visible)
    }
}
