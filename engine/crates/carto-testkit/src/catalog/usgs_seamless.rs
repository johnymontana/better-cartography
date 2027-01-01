//! Native S1M seam in Florida. Both the polygons and elevations are synthetic.
use super::server::{FaultServer, Resource};
use std::path::PathBuf;
pub const DATASET: &str = "usgs.3dep-s1m";
pub const TNM: &str = "Seamless 1-m DEM (S1M)";
pub const AREA: [f64; 4] = [-80.89748, 25.96560, -80.89726, 25.96577];
pub const TILES: [&str; 2] = ["n0450e1510", "n0450e1520"];
pub const INDEX: &str = "/s1m/index?where=nwcorner+in+%28%27n0450e1510%27%2C%27n0450e1520%27%29&outFields=*&returnGeometry=false&f=json";
pub fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/terrain/usgs-seamless")
        .join(name)
}
pub fn route(tile: &str, extension: &str) -> String {
    format!("/StagedProducts/Elevation/S1M/n04e15/{tile}/S1M_{tile}_20260821.{extension}")
}
pub fn file(tile: &str) -> Resource {
    let mut bytes = std::fs::read(path(&format!("{tile}.tif"))).unwrap();
    bytes.resize(1024 * 1024, 0);
    Resource::new(bytes, &format!("\"{tile}\""), "image/tiff")
}
pub fn json(server: &FaultServer, name: &str) -> String {
    std::fs::read_to_string(path(name))
        .unwrap()
        .replace("{{base}}", &server.base_url())
}
pub fn serve(server: &FaultServer, query: &str, metadata: bool) {
    for (target, name) in [(query, "products.json"), (INDEX, "index.json")] {
        server.set_resource(
            target,
            Resource::new(
                json(server, name).into_bytes(),
                "\"listed\"",
                "application/json",
            ),
        );
    }
    for tile in TILES {
        server.set_resource(&route(tile, "tif"), file(tile));
        if metadata {
            server.set_resource(
                &route(tile, "gpkg"),
                Resource::new(
                    std::fs::read(path(&format!("{tile}.gpkg"))).unwrap(),
                    "\"footprints\"",
                    "application/geopackage+sqlite3",
                ),
            );
        }
    }
}
