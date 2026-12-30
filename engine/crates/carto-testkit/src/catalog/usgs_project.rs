//! A shared, local-only replay of the two Boulder 1 m surveys (#1150).
use super::server::{FaultServer, Resource};
use std::path::PathBuf;

pub const DATASET: &str = "usgs.3dep-1m";
pub const PROJECT: &str = "CO_ArapahoRooseveltPikeNF_D23";
pub const OTHER: &str = "CO_DRCOG_2020_B20";
// Center the projected edges inside their metre cells. A NAD83 operation
// differing by centimetres can otherwise shift an edge across a grid line.
// The native 128 × 128 window gains six cells of halo on every side.
pub const NEAR: [f64; 4] = [-105.342537, 39.993888, -105.341055, 39.995027];
pub const SEAM: [f64; 4] = [-105.29308, 40.019746, -105.292846, 40.019927];
pub const TNM: &str = "Digital Elevation Model (DEM) 1 meter";

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/terrain/usgs-project")
        .join(name)
}

pub fn route(y: u16, project: &str, xml: bool) -> String {
    let (dir, ext) = if xml {
        ("metadata", "xml")
    } else {
        ("TIFF", "tif")
    };
    format!(
        "/StagedProducts/Elevation/1m/Projects/{project}/{dir}/USGS_1M_13_x47y{y}_{project}.{ext}"
    )
}

pub fn products(server: &FaultServer) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(fixture("products.json"))
            .unwrap()
            .replace("{{base}}", &server.base_url()),
    )
    .unwrap()
}

pub fn tile(y: u16) -> Resource {
    let mut bytes = std::fs::read(fixture(&format!("x47y{y}.tif"))).unwrap();
    bytes.resize(if y == 443 { 10_425_274 } else { 25_810_463 }, 0);
    Resource::new(bytes, &format!("\"survey-{y}\""), "image/tiff")
}

pub fn metadata(y: u16, project: &str) -> String {
    let path = route(y, project, true);
    std::fs::read_to_string(fixture(path.rsplit('/').next().unwrap())).unwrap()
}

/// The caller supplies the products route, built with tnm_products_url.
pub fn serve(server: &FaultServer, query: &str, reverse: bool, seam: bool) {
    for (y, project) in [(443, PROJECT), (443, OTHER), (444, PROJECT)] {
        server.set_resource(
            &route(y, project, true),
            Resource::new(
                metadata(y, project).into_bytes(),
                "\"xml\"",
                "application/xml",
            ),
        );
    }
    let mut body = products(server);
    let items = body["items"].as_array_mut().unwrap();
    if !seam {
        items.pop();
    }
    if reverse {
        items.reverse();
    }
    body["total"] = items.len().into();
    server.set_resource(
        query,
        Resource::new(
            serde_json::to_vec(&body).unwrap(),
            "\"projects\"",
            "application/json",
        ),
    );
}
