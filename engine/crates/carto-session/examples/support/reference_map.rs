use std::path::PathBuf;

use carto_session::{Session, SessionError};

pub const WIDTH: u32 = 1600;
pub const HEIGHT: u32 = 1000;
pub const LAYERS: [(&str, &str, &str); 4] = [
    ("ne_110m_admin_0_countries", "Countries", "world-regions"),
    ("ne_110m_lakes", "1 Seen & Flüsse", "water"),
    ("ne_110m_rivers_lake_centerlines", "Rivers", "rivers"),
    ("ne_110m_populated_places", "Populated places", "places"),
];

/// One recipe shared by the committed golden test and the editable deliverable.
pub fn build() -> Result<Option<Session>, SessionError> {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/natural-earth");
    if LAYERS
        .iter()
        .any(|(file, _, _)| !fixtures.join(format!("{file}.geojson")).is_file())
    {
        return Ok(None);
    }
    let mut session = Session::new("M1 reference world map");
    session.set_crs("EPSG:8857")?;
    for (file, name, preset) in LAYERS {
        let layer = session.import_vector(&fixtures.join(format!("{file}.geojson")), None)?;
        session.apply_style_preset(&layer.id, preset)?;
        session.rename_layer(&layer.id, name)?;
    }
    Ok(Some(session))
}
