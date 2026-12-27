//! Geographic hit testing, snapping and bounded shared-node edits. Coordinates
//! are XY in the local layer CRS. The inspector's logical points are mapped
//! through one fitted extent. A gesture never submits intermediate changes.
use super::*;
use crate::Bbox;

const WIDTH: f64 = 560.;
const HEIGHT: f64 = 240.;
const HIT_PT: f64 = 9.;
const MAX_NODES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapMode {
    Off,
    Vertex,
    Segment,
    Both,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapUnit {
    ScreenPoints,
    GroundMetres,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MoveKind {
    Vertex,
    Segment,
    Feature,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Snap {
    pub mode: SnapMode,
    pub unit: SnapUnit,
    pub tolerance: f64,
    /// Other feature UUIDs in this editable layer. Empty means all other
    /// features. Neither the source nor a shared peer can be a snap target.
    pub targets: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Origin {
    /// Logical points of the fitted surface returned by data.editable.get.
    Screen {
        id: String,
        start: Position,
        end: Position,
    },
    /// Move this vertex, the segment starting there, or the complete feature
    /// with the selected vertex as the handle, to a source XY coordinate.
    Coordinate {
        id: String,
        at: Vertex,
        position: Position,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Adjustment {
    pub origin: Origin,
    pub mode: MoveKind,
    pub snap: Snap,
    /// Require an exact interior seam with this one adjacent polygon.
    pub neighbor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Path {
    pub id: String,
    pub part: usize,
    pub ring: usize,
    pub points: Vec<Position>,
    pub closed: bool,
}
impl Path {
    fn length(&self) -> usize {
        self.points.len().saturating_sub(usize::from(self.closed))
    }
    fn address(&self, index: usize) -> Vertex {
        Vertex {
            part: self.part,
            ring: self.ring,
            index,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Surface {
    pub width_pt: f64,
    pub height_pt: f64,
    pub bounds: Bbox,
    pub paths: Vec<Path>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Hit {
    pub id: String,
    pub at: Vertex,
    pub segment: bool,
    pub position: Position,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdjustmentResult {
    pub handle: Hit,
    pub requested: Position,
    pub snapped: Option<Hit>,
    pub position: Position,
    pub affected: Vec<String>,
    pub overlay: Vec<Path>,
}

fn paths(features: &[Feature]) -> Result<Vec<Path>, String> {
    let mut all = vec![];
    let mut total = 0;
    for feature in features {
        let mut push = |part, ring, points: &[Position]| {
            total += points.len();
            all.push(Path {
                id: feature.id.clone(),
                part,
                ring,
                points: points.to_vec(),
                closed: feature.geometry.family() == "polygon",
            });
        };
        use Geometry::*;
        match &feature.geometry {
            Point(p) => push(0, 0, std::slice::from_ref(p)),
            MultiPoint(p) => {
                for (i, v) in p.iter().enumerate() {
                    push(i, 0, std::slice::from_ref(v));
                }
            }
            LineString(p) => push(0, 0, p),
            MultiLineString(p) => {
                for (i, v) in p.iter().enumerate() {
                    push(i, 0, v);
                }
            }
            Polygon(p) => {
                for (i, v) in p.iter().enumerate() {
                    push(0, i, v);
                }
            }
            MultiPolygon(p) => {
                for (i, area) in p.iter().enumerate() {
                    for (j, v) in area.iter().enumerate() {
                        push(i, j, v);
                    }
                }
            }
        }
        if total > MAX_NODES {
            return Err(
                "The editor canvas supports up to 65,536 coordinates. Work on a smaller selection."
                    .into(),
            );
        }
    }
    Ok(all)
}

fn fit(paths: &[Path]) -> Result<Bbox, String> {
    let mut p = paths.iter().flat_map(|path| path.points.iter().copied());
    let [x, y] = p.next().unwrap_or([0., 0.]);
    let mut b = Bbox::new(x, y, x, y);
    for [x, y] in p {
        b.min_x = b.min_x.min(x);
        b.max_x = b.max_x.max(x);
        b.min_y = b.min_y.min(y);
        b.max_y = b.max_y.max(y);
    }
    let spread = b.width().max(b.height());
    let margin = if spread > 0. { spread * 0.07 } else { 1. };
    let b = Bbox::new(
        b.min_x - margin,
        b.min_y - margin,
        b.max_x + margin,
        b.max_y + margin,
    )
    .fit_aspect(WIDTH / HEIGHT);
    if !b.is_valid() {
        return Err("The source extent cannot be displayed at this precision.".into());
    }
    Ok(b)
}
fn project(mut paths: Vec<Path>, b: Bbox) -> Vec<Path> {
    for p in paths.iter_mut().flat_map(|path| &mut path.points) {
        *p = [
            (p[0] - b.min_x) * WIDTH / b.width(),
            (b.max_y - p[1]) * HEIGHT / b.height(),
        ];
    }
    paths
}
impl Surface {
    pub fn for_features(features: &[Feature]) -> Result<Self, String> {
        let paths = paths(features)?;
        let bounds = fit(&paths)?;
        Ok(Self {
            width_pt: WIDTH,
            height_pt: HEIGHT,
            bounds,
            paths: project(paths, bounds),
        })
    }
}

fn subtract(a: Position, b: Position) -> Position {
    [a[0] - b[0], a[1] - b[1]]
}
fn add(a: Position, b: Position) -> Position {
    [a[0] + b[0], a[1] + b[1]]
}
fn closest(q: Position, a: Position, b: Position) -> Position {
    let [dx, dy] = subtract(b, a);
    let [x, y] = subtract(q, a);
    let t = ((x * dx + y * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
    add(a, [t * dx, t * dy])
}
fn nearest<'a>(
    paths: impl Iterator<Item = &'a Path>,
    q: Position,
    mode: SnapMode,
    tolerance: f64,
) -> Option<Hit> {
    let mut best: Option<(f64, Hit)> = None;
    for path in paths {
        let mut consider = |i, segment, position| {
            let [x, y] = subtract(position, q);
            let distance = x.hypot(y);
            if !distance.is_finite() || distance > tolerance {
                return;
            }
            let order = |h: &Hit| (h.segment, h.id.clone(), h.at.part, h.at.ring, h.at.index);
            let hit = Hit {
                id: path.id.clone(),
                at: path.address(i),
                segment,
                position,
            };
            if best
                .as_ref()
                .is_none_or(|(d, old)| distance < *d || distance == *d && order(&hit) < order(old))
            {
                best = Some((distance, hit));
            }
        };
        if matches!(mode, SnapMode::Vertex | SnapMode::Both) {
            for (i, p) in path.points[..path.length()].iter().enumerate() {
                consider(i, false, *p);
            }
        }
        if matches!(mode, SnapMode::Segment | SnapMode::Both) {
            for (i, w) in path.points.windows(2).enumerate() {
                consider(i, true, closest(q, w[0], w[1]));
            }
        }
    }
    best.map(|(_, hit)| hit)
}

fn same_path(path: &Path, hit: &Hit) -> bool {
    path.id == hit.id && path.part == hit.at.part && path.ring == hit.at.ring
}
fn handle(
    origin: &Origin,
    mode: MoveKind,
    paths: &[Path],
    bounds: Bbox,
) -> Result<(Hit, Position), String> {
    let err = "Choose an existing visible feature and a valid vertex or segment.";
    match origin {
        Origin::Screen { id, start, end } => {
            let on_screen =
                |[x, y]: Position| (0.0..=WIDTH).contains(&x) && (0.0..=HEIGHT).contains(&y);
            if !on_screen(*start) || !on_screen(*end) {
                return Err("Keep both ends of the drag inside the geographic canvas.".into());
            }
            let factor = bounds.width() / WIDTH;
            let [x, y] = *start;
            let source = [bounds.min_x + x * factor, bounds.max_y - y * factor];
            let kind = match mode {
                MoveKind::Vertex => SnapMode::Vertex,
                MoveKind::Segment => SnapMode::Segment,
                MoveKind::Feature => SnapMode::Both,
            };
            let hit = nearest(
                paths.iter().filter(|path| &path.id == id),
                source,
                kind,
                HIT_PT * factor,
            )
            .ok_or("Start within nine points of the selected type of handle.")?;
            let [dx, dy] = subtract(*end, *start);
            let requested = add(hit.position, [dx * factor, -dy * factor]);
            Ok((hit, requested))
        }
        Origin::Coordinate { id, at, position } => {
            let path = paths
                .iter()
                .find(|p| p.id == *id && p.ring == at.ring && p.part == at.part)
                .ok_or(err)?;
            if at.index >= path.length()
                || mode == MoveKind::Segment && at.index + 1 >= path.points.len()
            {
                return Err(err.into());
            }
            Ok((
                Hit {
                    id: id.clone(),
                    at: *at,
                    segment: mode == MoveKind::Segment,
                    position: path.points[at.index],
                },
                *position,
            ))
        }
    }
}

fn shared(paths: &[Path], hit: &Hit, neighbor: &str) -> Result<Vertex, String> {
    let err = "Select exactly two adjacent polygons with an identical interior seam vertex and matching incident edges.";
    if neighbor == hit.id
        || paths.len() > 128
        || paths.iter().map(|p| p.points.len()).sum::<usize>() > 8192
    {
        return Err(err.into());
    }
    let matches: Vec<_> = paths
        .iter()
        .flat_map(|p| {
            p.points[..p.length()]
                .iter()
                .enumerate()
                .filter(|(_, q)| **q == hit.position)
                .map(move |(i, _)| (p, i))
        })
        .collect();
    if matches.len() != 2 || matches.iter().any(|(p, _)| !p.closed || p.ring != 0) {
        return Err(err.into());
    }
    let (a, i) = matches
        .iter()
        .copied()
        .find(|(p, _)| same_path(p, hit))
        .ok_or(err)?;
    let (b, j) = matches
        .iter()
        .copied()
        .find(|(p, _)| p.id == neighbor)
        .ok_or(err)?;
    let incident = |p: &Path, i: usize| {
        [
            p.points[(i + p.length() - 1) % p.length()],
            p.points[(i + 1) % p.length()],
        ]
    };
    let [x, y] = incident(a, i);
    let peer = incident(b, j);
    if peer != [x, y] && peer != [y, x] {
        return Err(err.into());
    }
    Ok(b.address(j))
}

impl Adjustment {
    pub fn plan(
        &self,
        features: &[Feature],
        metres_per_unit: Option<f64>,
    ) -> Result<(Delta, AdjustmentResult), String> {
        let all = paths(features)?;
        let bounds = fit(&all)?;
        let (hit, requested) = handle(&self.origin, self.mode, &all, bounds)?;
        let snap = &self.snap;
        if !snap.tolerance.is_finite()
            || snap.tolerance < 0.
            || snap.unit == SnapUnit::ScreenPoints && snap.tolerance > 80.
        {
            return Err(
                "Use a finite nonnegative tolerance. Screen snapping permits up to 80 points."
                    .into(),
            );
        }
        let tolerance=match snap.unit{
            SnapUnit::ScreenPoints=>snap.tolerance*bounds.width()/WIDTH,
            SnapUnit::GroundMetres=>snap.tolerance/metres_per_unit.filter(|n|*n>0.&&n.is_finite()).ok_or("Ground-metre snapping needs a projected CRS with known linear units. Choose screen points for geographic degrees.")?,
        };
        let eligible = |id: &str| id != hit.id && self.neighbor.as_deref() != Some(id);
        if snap
            .targets
            .iter()
            .any(|id| !eligible(id) || !features.iter().any(|f| f.id == *id))
        {
            return Err("Choose existing snap targets excluding the features being moved.".into());
        }
        let snapped = nearest(
            all.iter().filter(|p| {
                eligible(&p.id) && (snap.targets.is_empty() || snap.targets.contains(&p.id))
            }),
            requested,
            snap.mode,
            tolerance,
        );
        let position = snapped.as_ref().map_or(requested, |s| s.position);
        if position == hit.position || !position.iter().all(|x| x.is_finite()) {
            return Err("Choose a different finite coordinate.".into());
        }
        let mut changes = vec![];
        let shift = subtract(position, hit.position);
        match self.mode {
            MoveKind::Vertex => changes.push((hit.id.clone(), hit.at, position)),
            MoveKind::Segment => {
                let p = all
                    .iter()
                    .find(|p| same_path(p, &hit))
                    .ok_or("No matching segment.")?;
                for i in [hit.at.index, (hit.at.index + 1) % p.length()] {
                    changes.push((hit.id.clone(), p.address(i), add(p.points[i], shift)));
                }
            }
            MoveKind::Feature => {
                for p in all.iter().filter(|p| p.id == hit.id) {
                    for (i, q) in p.points[..p.length()].iter().enumerate() {
                        changes.push((p.id.clone(), p.address(i), add(*q, shift)));
                    }
                }
            }
        }
        if let Some(neighbor) = &self.neighbor {
            if self.mode != MoveKind::Vertex {
                return Err("Shared-boundary mode moves one vertex on both sides.".into());
            }
            changes.push((neighbor.clone(), shared(&all, &hit, neighbor)?, position));
        }
        let mut before = vec![];
        let mut after = vec![];
        for f in features
            .iter()
            .filter(|f| f.id == hit.id || self.neighbor.as_ref() == Some(&f.id))
        {
            before.push(f.clone());
            let mut next = f.clone();
            for (id, at, target) in changes.iter().filter(|(id, _, _)| id == &f.id) {
                next.geometry.apply(&Edit::MoveVertex {
                    id: id.clone(),
                    at: *at,
                    position: *target,
                })?;
            }
            next.geometry.validate()?;
            after.push(next);
        }
        let report = AdjustmentResult {
            handle: hit,
            requested,
            snapped,
            position,
            affected: after.iter().map(|f| f.id.clone()).collect(),
            overlay: project(paths(&after)?, bounds),
        };
        Ok((Delta { before, after }, report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feature(id: &str, geometry: Geometry) -> Feature {
        Feature {
            id: id.into(),
            geometry,
            attributes: Default::default(),
            parents: Default::default(),
            sources: Default::default(),
        }
    }
    fn adjust(id: &str, index: usize, position: Position) -> Adjustment {
        Adjustment {
            origin: Origin::Coordinate {
                id: id.into(),
                at: Vertex {
                    part: 0,
                    ring: 0,
                    index,
                },
                position,
            },
            mode: MoveKind::Vertex,
            snap: Snap {
                mode: SnapMode::Both,
                unit: SnapUnit::ScreenPoints,
                tolerance: 8.,
                targets: Default::default(),
            },
            neighbor: None,
        }
    }
    #[test]
    fn snapping_respects_targets_and_units() {
        let features = [
            feature(
                "a",
                Geometry::LineString(vec![[0., 0.], [1., 1.], [2., 2.]]),
            ),
            feature("c", Geometry::LineString(vec![[4., 0.], [4., 4.]])),
            feature("b", Geometry::LineString(vec![[4., 0.], [4., 4.]])),
        ];
        let mut change = adjust("a", 1, [3.9, 2.]);
        let (_, preview) = change.plan(&features, None).unwrap();
        assert_eq!(preview.position, [4., 2.]);
        let target = preview.snapped.unwrap();
        assert_eq!(target.id, "b");
        assert!(target.segment);
        change.snap.targets.insert("c".into());
        change.snap.unit = SnapUnit::GroundMetres;
        assert!(change.plan(&features, None).is_err());
        change.snap.tolerance = 0.05;
        assert!(
            change
                .plan(&features, Some(1.))
                .unwrap()
                .1
                .snapped
                .is_none()
        );
        assert_eq!(
            change
                .plan(&features, Some(0.3048))
                .unwrap()
                .1
                .snapped
                .unwrap()
                .id,
            "c"
        );
        change.snap.mode = SnapMode::Vertex;
        assert!(
            change
                .plan(&features, Some(0.3048))
                .unwrap()
                .1
                .snapped
                .is_none()
        );
        change.snap.targets.insert("a".into());
        assert!(change.plan(&features, Some(1.)).is_err());
        change.snap.targets.clear();
        change.snap.tolerance = f64::NAN;
        assert!(change.plan(&features, Some(1.)).is_err());
    }
    #[test]
    fn fitted_hits_share_the_coordinate_edit_path() {
        let features = [feature(
            "a",
            Geometry::LineString(vec![[0., 0.], [1., 1.], [2., 2.]]),
        )];
        let plane = Surface::for_features(&features).unwrap();
        let start = plane.paths[0].points[1];
        let mut change = adjust("a", 1, [1., 2.]);
        change.origin = Origin::Screen {
            id: "a".into(),
            start,
            end: [start[0] + 20., start[1] - 10.],
        };
        let (_, preview) = change.plan(&features, None).unwrap();
        assert_eq!(preview.handle.at.index, 1);
        assert!(preview.position[0] > 1. && preview.position[1] > 1.);
        let projected = preview.overlay[0].points[1];
        assert!((projected[0] - start[0] - 20.).abs() < 1e-8);
        assert!((projected[1] - start[1] + 10.).abs() < 1e-8);
        change.origin = Origin::Screen {
            id: "a".into(),
            start: [1., 1.],
            end: start,
        };
        assert!(change.plan(&features, None).is_err());
        let mut change = adjust("a", 1, [2., 1.]);
        change.mode = MoveKind::Segment;
        let moved = change.plan(&features, None).unwrap().0.after;
        assert_eq!(
            moved[0].geometry,
            Geometry::LineString(vec![[0., 0.], [2., 1.], [3., 2.]])
        );
        change.mode = MoveKind::Feature;
        let moved = change.plan(&features, None).unwrap().0.after;
        assert_eq!(
            moved[0].geometry,
            Geometry::LineString(vec![[1., 0.], [2., 1.], [3., 2.]])
        );
    }
    #[test]
    fn shared_node_requires_exactly_two_matching_incident_edges() {
        let mut features = vec![
            feature(
                "a",
                Geometry::Polygon(vec![vec![
                    [1., 1.],
                    [1., 2.],
                    [0., 2.],
                    [0., 0.],
                    [1., 0.],
                    [1., 1.],
                ]]),
            ),
            feature(
                "b",
                Geometry::Polygon(vec![vec![
                    [1., 0.],
                    [2., 0.],
                    [2., 2.],
                    [1., 2.],
                    [1., 1.],
                    [1., 0.],
                ]]),
            ),
        ];
        let mut change = adjust("a", 0, [1.2, 1.]);
        change.neighbor = Some("b".into());
        let (delta, preview) = change.plan(&features, None).unwrap();
        assert_eq!(preview.affected, ["a", "b"]);
        assert_eq!(delta.before, features);
        assert!(preview.snapped.is_none());
        for f in delta.after {
            let Geometry::Polygon(rings) = f.geometry else {
                panic!()
            };
            assert!(rings[0].contains(&[1.2, 1.]));
            assert_eq!(rings[0].first(), rings[0].last());
        }
        features.push(feature("c", features[1].geometry.clone()));
        assert!(change.plan(&features, None).is_err());
        features.pop();
        if let Geometry::Polygon(rings) = &mut features[1].geometry {
            rings[0][3] = [1.1, 2.];
        }
        assert!(change.plan(&features, None).is_err());
    }
}
