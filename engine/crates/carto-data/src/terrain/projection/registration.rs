//! R04 S5/S6/S8. Measurement only. From engine, with the audited 9.8.1 environment:
//! cargo test --workspace --lib registration_measurements -- --ignored --nocapture --test-threads=1
use super::*;
use crate::Database;
use std::{cell::Cell, process::Command};

thread_local! {
    // 0: unmodified resolver. 1: allow ballpark. 2: allow and drop missing grids.
    pub(super) static MODE: Cell<u8> = const { Cell::new(0) };
}
unsafe extern "C" {
    fn proj_get_name(operation: *const c_void) -> *const c_char;
    fn proj_coordoperation_has_ballpark_transformation(
        context: *mut c_void,
        operation: *const c_void,
    ) -> c_int;
}

pub(super) fn identify(ctx: *mut c_void, op: *mut c_void) {
    let name = unsafe { proj_get_name(op) };
    let label = if name.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    };
    println!(
        "S6 choice mode={} ballpark={} {label}",
        MODE.get(),
        unsafe { proj_coordoperation_has_ballpark_transformation(ctx, op) }
    );
}

type Point = [f64; 2];
type Bounds = [Point; 2];
const NAN: Point = [f64::NAN; 2];
const TETONS: Bounds = [[497196., 4807986.], [543264., 4869234.]];

#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    target: &'static str,
    area: Bounds,
    scale: f64,
    world: bool,
    compare: bool,
}

impl Case {
    fn tolerance(self) -> f64 {
        // Fixed sheet at 12 px per point.
        (self.scale * 0.0254 / (72. * 12. * 4.)).max(0.05)
    }
    fn wrap(self) -> bool {
        self.area[1][0] > 180.
    }
}

fn error(a: Point, b: Point, geographic: bool) -> f64 {
    if !geographic {
        return (a[0] - b[0]).hypot(a[1] - b[1]);
    }
    // Geographic output in degrees. Great-circle metres with a stated mean radius.
    let h = (0.5 * (a[1] - b[1]).to_radians()).sin().powi(2)
        + a[1].to_radians().cos()
            * b[1].to_radians().cos()
            * (0.5 * (a[0] - b[0]).to_radians()).sin().powi(2);
    2. * 6_371_008.8 * h.clamp(0., 1.).sqrt().asin()
}

fn transform(p: &Projection, input: Point, forward: bool, wrap: bool) -> Option<Point> {
    if forward {
        let [mut lon, lat] = input;
        if wrap && lon > 180. {
            lon -= 360.;
        }
        p.processing_to_source([lon, lat]).ok()
    } else {
        let [mut lon, lat] = p.source_to_processing(input).ok()?;
        if wrap && lon < 0. {
            lon += 360.;
        }
        (lat.abs() <= 90.).then_some([lon, lat])
    }
}

fn valid(p: &Projection, input: Point, forward: bool, case: Case) -> Option<Point> {
    let result = transform(p, input, forward, case.wrap())?;
    let back = transform(p, result, !forward, case.wrap())?;
    (error(input, back, forward) <= case.tolerance()).then_some(result)
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn at([a, b]: Bounds, x: f64, y: f64) -> Point {
    [a[0] + (b[0] - a[0]) * x, a[1] + (b[1] - a[1]) * y]
}

fn envelope(p: &Projection, b: Bounds, forward: bool, c: Case) -> Bounds {
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    // Dense sampling also catches polar extrema and interruptions inside the perimeter.
    for j in 0..=128 {
        for i in 0..=128 {
            if let Some(v) = valid(p, at(b, i as f64 / 128., j as f64 / 128.), forward, c) {
                for k in 0..2 {
                    low[k] = low[k].min(v[k]);
                    high[k] = high[k].max(v[k]);
                }
            }
        }
    }
    assert!(low[0] < high[0] && low[1] < high[1]);
    [low, high]
}

struct Grid {
    nx: usize,
    ny: usize,
    bounds: Bounds,
    nodes: Vec<Point>,
    compact: Vec<Point>,
    quantization: f64,
    invalid: usize,
}

impl Grid {
    fn sample(
        p: &Projection,
        c: Case,
        bounds: Bounds,
        forward: bool,
        nx: usize,
        ny: usize,
    ) -> Self {
        assert!(nx < 1025 && ny < 1025 && (nx + 1) * (ny + 1) <= 262144);
        let mut grid = Self {
            nx,
            ny,
            bounds,
            nodes: Vec::new(),
            compact: Vec::new(),
            quantization: 0.,
            invalid: 0,
        };
        for j in 0..=ny {
            for i in 0..=nx {
                let v = at(bounds, i as f64 / nx as f64, j as f64 / ny as f64);
                let result = valid(p, v, forward, c).unwrap_or(NAN);
                if !result[0].is_finite() {
                    grid.invalid += 1;
                }
                grid.nodes.push(result);
            }
        }
        // Byte round-trip both layouts before measuring. A single finite centre-of-range
        // origin per component minimizes absolute delta magnitude in f32le_offset.
        let origin: Point = std::array::from_fn(|k| {
            let component = || grid.nodes.iter().map(|v| v[k]).filter(|v| v.is_finite());
            let lo = component().fold(f64::INFINITY, f64::min);
            let hi = component().fold(f64::NEG_INFINITY, f64::max);
            f64::from_le_bytes(((lo + hi) * 0.5).to_le_bytes())
        });
        for node in &mut grid.nodes {
            let reduced = std::array::from_fn(|k| {
                origin[k] + f32::from_le_bytes(((node[k] - origin[k]) as f32).to_le_bytes()) as f64
            });
            if node[0].is_finite() {
                grid.quantization = grid.quantization.max(error(*node, reduced, !forward));
            }
            grid.compact.push(reduced);
            *node = node.map(|value| f64::from_le_bytes(value.to_le_bytes()));
        }
        grid
    }
    fn point(&self, x: f64, y: f64) -> Point {
        at(self.bounds, x / self.nx as f64, y / self.ny as f64)
    }
    fn interpolate(&self, x: f64, y: f64, compact: bool) -> Point {
        let ix = (x.floor() as usize).min(self.nx - 1);
        let iy = (y.floor() as usize).min(self.ny - 1);
        let nodes = if compact { &self.compact } else { &self.nodes };
        let row = |j| {
            let pos = j * (self.nx + 1) + ix;
            lerp(nodes[pos], nodes[pos + 1], x - ix as f64)
        };
        lerp(row(iy), row(iy + 1), y - iy as f64)
    }
}

#[derive(Default)]
struct Measurements {
    usable: usize,
    invalid: usize,
    failed: usize,
    peak: f64,
    accepted_peak: f64,
    missed: usize,
    points: Vec<(Point, Point)>,
}

fn measure(g: &Grid, p: &Projection, c: Case, forward: bool, compact: bool) -> Measurements {
    let mut m = Measurements::default();
    let mut active = vec![false; g.nx * g.ny];
    let mut state = 1546u64;
    let mut rand = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        (state >> 11) as f64 / (1_u64 << 53) as f64
    };
    for n in 0..g.nx * g.ny + 1024 {
        let random = n >= g.nx * g.ny;
        let (x, y) = if random {
            (rand() * g.nx as f64, rand() * g.ny as f64)
        } else {
            ((n % g.nx) as f64 + 0.5, (n / g.nx) as f64 + 0.5)
        };
        let index = y.floor() as usize * g.nx + x.floor() as usize;
        let input = g.point(x, y);
        let estimated = g.interpolate(x, y, compact);
        let exact = valid(p, input, forward, c);
        if let Some(output) = exact
            && c.compare
        {
            m.points.push(if forward {
                (input, output)
            } else {
                (output, input)
            });
        }
        let Some(output) = exact.filter(|_| estimated.iter().all(|v| v.is_finite())) else {
            if !random {
                m.invalid += 1;
            } else if active[index] {
                m.missed += 1;
            }
            continue;
        };
        let d = error(estimated, output, !forward);
        m.peak = m.peak.max(d);
        if !random {
            active[index] = d <= c.tolerance();
            if active[index] {
                m.usable += 1;
            } else {
                m.failed += 1;
            }
        } else if active[index] && d > c.tolerance() {
            m.missed += 1;
        }
        if active[index] {
            m.accepted_peak = m.accepted_peak.max(d);
        }
    }
    m
}

// Compare the pinned check-point pairs in both directions to the actual
// spatial extension, batching inputs into one SQL query per direction.
fn offsets(db: &Database, c: Case, points: &[(Point, Point)]) {
    let conn = db.conn();
    conn.execute_batch(
        "CREATE OR REPLACE TEMP TABLE checks(lon DOUBLE,lat DOUBLE,e DOUBLE,n DOUBLE)",
    )
    .unwrap();
    {
        let mut out = conn.appender("checks").unwrap();
        for &([lon, lat], [x, y]) in points {
            out.append_row(duckdb::params![lon, lat, x, y]).unwrap();
        }
        out.flush().unwrap();
    }
    let sql = format!(
        "SELECT lon,lat,e,n, ST_X(f),ST_Y(f),ST_X(i),ST_Y(i) FROM (SELECT *,
         ST_Transform(ST_Point(lon,lat),'EPSG:4326','{0}',true) f,
         ST_Transform(ST_Point(e,n),'{0}','EPSG:4326',true) i FROM checks)",
        c.target
    );
    let mut statement = conn.prepare(&sql).unwrap();
    let mut rows = statement.query([]).unwrap();
    let mut max = [0.0_f64; 2];
    let mut count = 0;
    while let Some(row) = rows.next().unwrap() {
        let pair = |i: usize| {
            [
                row.get::<_, f64>(i).unwrap(),
                row.get::<_, f64>(i + 1).unwrap(),
            ]
        };
        let a = error(pair(2), pair(4), false);
        let b = error(pair(0), pair(6), true);
        assert!(a.is_finite() && b.is_finite());
        max = [max[0].max(a), max[1].max(b)];
        count += 1;
    }
    assert_eq!(count, points.len());
    println!(
        "S8 {} pairs={count} forward_m={:.7} inverse_m={:.7}",
        c.name, max[0], max[1]
    );
}

fn refine(p: &Projection, c: Case, bounds: Bounds, forward: bool) -> Measurements {
    let (mut nx, mut ny) = if c.world { (90, 45) } else { (32, 32) };
    let label = if forward { "F" } else { "I" };
    loop {
        let g = Grid::sample(p, c, bounds, forward, nx, ny);
        let full = measure(&g, p, c, forward, false);
        let fits = full.failed == 0 && full.missed == 0;
        let capped = nx * 2 >= 1025 || ny * 2 >= 1025 || (nx * 2 + 1) * (ny * 2 + 1) > 262144;
        if nx == 32 && !fits {
            println!("S5 {} {label} 33x33 initial_max={:.7}", c.name, full.peak);
        }
        if fits || capped {
            let small = measure(&g, p, c, forward, true);
            let reduced = g.quantization < c.tolerance() / 64.
                && small.failed <= full.failed
                && small.missed <= full.missed;
            println!(
                "S5 {} {label} {}x{} tol={:.7} raw_max={:.7} valid_peak={:.7} invalid_nodes={} invalid_cells={} over={} accepted={} random_miss={} q={:.7} f32={} f32_raw={:.7} cap={}",
                c.name,
                nx + 1,
                ny + 1,
                c.tolerance(),
                full.peak,
                full.accepted_peak,
                g.invalid,
                full.invalid,
                full.failed,
                full.usable,
                full.missed,
                g.quantization,
                reduced,
                small.peak,
                capped && !fits
            );
            assert!(full.usable > 0);
            return full;
        }
        nx *= 2;
        ny *= 2;
    }
}

fn run(c: Case, db: &Database) {
    let control = TerrainReadControl::new(256 << 20).unwrap();
    let [[west, south], [east, north]] = c.area;
    let aoi = if c.wrap() {
        Bbox::new(-180., south, 180., north)
    } else {
        Bbox::new(west, south, east, north)
    };
    let target = Crs::parse_auth_string(c.target);
    let mut selected = None;
    for mode in 0..=2 {
        MODE.set(mode);
        let resolved = resolve_in_area(&Crs::WGS84, &target, &control, aoi, Selection::WholeExtent);
        MODE.set(0);
        let (op, accuracy, _) = match resolved {
            Ok(r) => r,
            Err(e) => {
                println!("S6 {} mode={mode} refused: {e}", c.name);
                continue;
            }
        };
        assert_eq!(op.proj_version, "9.8.1");
        let p = match Projection::open(&op, [0., 1., 0., 0., 0., 1.], &control) {
            Ok(r) => r,
            Err(e) => {
                println!("S6 {} mode={mode} open refused: {e}", c.name);
                println!(
                    "S6 {} refused grid set {:?}",
                    c.name,
                    op.grids.iter().map(|g| &g.name).collect::<Vec<_>>()
                );
                continue;
            }
        };
        println!(
            "S6 {} mode={mode} {} datum_m={accuracy:?} grids={:?} pipeline={}",
            c.name,
            c.target,
            op.grids.iter().map(|g| &g.name).collect::<Vec<_>>(),
            op.pipeline
        );
        selected = Some(p);
        break;
    }
    let Some(p) = selected else {
        println!("S5 {} no operation", c.name);
        return;
    };
    let frame = if c.name == "UTM" {
        TETONS
    } else {
        envelope(&p, c.area, true, c)
    };
    let geographic = if c.name == "UTM" {
        envelope(&p, frame, false, c)
    } else {
        c.area
    };
    println!(
        "S5 {} geographic={geographic:?} projected={frame:?}",
        c.name
    );
    let mut f = refine(&p, c, geographic, true);
    let i = refine(&p, c, frame, false);
    if c.compare {
        f.points.extend(i.points);
        offsets(db, c, &f.points);
    }
    if c.wrap() {
        let a = valid(&p, [179.99, 50.], true, c).unwrap();
        let b = valid(&p, [180.01, 50.], true, c).unwrap();
        assert!(error(a, b, false) < 2500.);
        assert!(transform(&p, b, false, true).unwrap()[0] > 180.);
        println!("S5 wrap=ok seam_step_m={:.3}", error(a, b, false));
    }
}

#[test]
#[ignore = "branch-only measurement requiring audited PROJ and DuckDB spatial"]
fn registration_measurements() {
    let empty = std::env::var_os("CARTO_R04_NO_GRID").is_some();
    let db = Database::open_in_memory().unwrap();
    let proj: String = db
        .conn()
        .query_row("SELECT DuckDB_PROJ_Version()", [], |r| r.get(0))
        .unwrap_or_else(|_| "not reported".into());
    println!("S8 DuckDB spatial PROJ={proj}");
    let control = TerrainReadControl::new(256 << 20).unwrap();
    let database = Context::new().unwrap().database().unwrap();
    println!(
        "S5 proj.db {} {}",
        database.display(),
        sha_file(&database, &control).unwrap()
    );
    let uk = Case {
        name: "OSGB36",
        target: "EPSG:27700",
        area: [[-4., 50.8], [1., 54.]],
        scale: 1_000_000.,
        world: false,
        compare: true,
    };
    let local = Case {
        name: "UTM",
        target: "EPSG:26912",
        area: [[-111.1, 43.35], [-110.4, 44.05]],
        scale: 174_000.,
        world: false,
        compare: true,
    };
    let nad27 = Case {
        name: "NAD27",
        target: "EPSG:26712",
        ..local
    };
    if empty {
        assert!(
            Context::new()
                .unwrap()
                .grid("uk_os_OSTN15_NTv2_OSGBtoETRS.tif")
                .is_err()
        );
        run(
            Case {
                name: "OSGB36-no-grid",
                ..uk
            },
            &db,
        );
        // Separate diagnostic only. A refused installed grid must stay a refusal.
        let context = Context::new().unwrap();
        for grid in [
            "us_noaa_conus.tif",
            "us_noaa_nadcon5_nad27_nad83_1986_conus.tif",
        ] {
            assert!(context.grid(grid).is_err());
        }
        run(
            Case {
                name: "NAD27-no-grid",
                ..nad27
            },
            &db,
        );
        return;
    }
    let world = Case {
        name: "EqualEarth",
        target: "EPSG:8857",
        area: [[-180., -89.9], [180., 89.9]],
        scale: 100_000_000.,
        world: true,
        compare: false,
    };
    for c in [
        local,
        Case {
            name: "Lambert93",
            target: "EPSG:2154",
            area: [[-3., 43.], [7., 50.]],
            scale: 2_000_000.,
            compare: false,
            ..local
        },
        world,
        Case {
            name: "Robinson",
            target: "ESRI:54030",
            ..world
        },
        Case {
            name: "Polar",
            target: "EPSG:3413",
            area: [[-180., 62.], [180., 89.9]],
            scale: 25_000_000.,
            ..world
        },
        Case {
            name: "Interrupted",
            target: "+proj=igh +datum=WGS84 +type=crs",
            ..world
        },
        uk,
        Case {
            name: "LV95",
            target: "EPSG:2056",
            area: [[6., 46.], [10., 47.5]],
            ..uk
        },
        nad27,
        Case {
            name: "Dateline",
            target: "+proj=eqc +lon_0=180 +datum=WGS84 +type=crs",
            area: [[169., 45.], [191., 55.]],
            scale: 5_000_000.,
            compare: false,
            ..local
        },
        // A datum with no defined tie exercises the ballpark-only path.
        Case {
            name: "UnknownDatum",
            target: "+proj=utm +zone=12 +ellps=clrk66 +type=crs",
            compare: false,
            ..local
        },
    ] {
        run(c, &db);
    }
    // Native caches and search paths must not leak between installed and grid-free measurements.
    let directory = tempfile::tempdir().unwrap();
    std::fs::copy(database, directory.path().join("proj.db")).unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "registration_measurements",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env_remove("PROJ_LIB")
        .env("PROJ_DATA", directory.path())
        .env("CARTO_R04_NO_GRID", "1")
        .status()
        .unwrap();
    assert!(status.success());
}
