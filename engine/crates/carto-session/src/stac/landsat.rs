//! Earth Search identifies Requester Pays objects with s3:// hrefs. Resolve
//! only USGS Collection 2 OLI/TIRS Level-2 data and QA from the same product.
//! No alternate href, arbitrary bucket, query, redirect, or preview is used.
use super::{Object, Value, effective_band, is_cog};
use carto_catalog::{BandRef, LANDSAT_HOST, LandsatLineage, SceneAsset, StacCollection};

fn digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| c.is_ascii_digit())
}

pub(crate) fn valid_id(id: &str) -> bool {
    if id.len() != 31 {
        return false;
    }
    let mut parts = id.split('_');
    matches!(parts.next(), Some("LC08" | "LC09"))
        && matches!(parts.next(), Some("L2SP" | "L2SR"))
        && parts.next().is_some_and(|s| digits(s, 6))
        && parts.next().is_some_and(|s| digits(s, 8))
        && parts.next() == Some("02")
        && matches!(parts.next(), Some("T1" | "T2"))
        && parts.next().is_none()
}

pub(crate) fn quality_band() -> BandRef {
    BandRef {
        asset_key: "qa_pixel".into(),
        band_index: 1,
        eo_name: None,
        common_name: None,
        data_type: "uint16".into(),
        nodata: Some(1.),
        scale: 1.,
        offset: 0.,
    }
}

/// Use the published scene polygon before any signed HEAD. A rotated
/// Landsat scene leaves large empty corners inside its search bounding box.
pub(crate) fn overlaps(scene: &LandsatLineage, area: &carto_catalog::GeographicBounds) -> bool {
    let mut ring = scene.footprint.clone();
    // Clip the single, closed footprint against each side of the rectangle.
    // A shared edge or point alone cannot contribute a pixel.
    for (axis, edge, lower) in [
        (0, area.west, true),
        (0, area.east, false),
        (1, area.south, true),
        (1, area.north, false),
    ] {
        let Some(mut previous) = ring.last().copied() else {
            return false;
        };
        let inside = |p: [f64; 2]| {
            if lower {
                p[axis] >= edge
            } else {
                p[axis] <= edge
            }
        };
        let mut clipped = Vec::new();
        for current in ring {
            if inside(previous) != inside(current) {
                let fraction = (edge - previous[axis]) / (current[axis] - previous[axis]);
                let other = 1 - axis;
                let mut point = [0.; 2];
                point[axis] = edge;
                point[other] = previous[other] + fraction * (current[other] - previous[other]);
                clipped.push(point);
            }
            if inside(current) {
                clipped.push(current);
            }
            previous = current;
        }
        ring = clipped;
    }
    let Some([x, y]) = ring.first().copied() else {
        return false;
    };
    let twice_area: f64 = ring
        .windows(2)
        .map(|s| (s[0][0] - x) * (s[1][1] - y) - (s[1][0] - x) * (s[0][1] - y))
        .sum();
    twice_area.abs() > 0.
}

pub(super) fn reviewed(
    item: &Object,
    collection: &StacCollection,
    assets: &mut [SceneAsset],
) -> Option<LandsatLineage> {
    let id = item.get("id")?.as_str()?;
    if !valid_id(id) || item.get("collection")? != "landsat-c2-l2" || assets.len() != 4 {
        return None;
    }
    let mut parts = id.split('_');
    let sensor = if parts.next()? == "LC08" {
        "landsat-8"
    } else {
        "landsat-9"
    };
    let level = parts.next()?;
    let wrs = parts.next()?;
    let date = parts.next()?;
    let props = item.get("properties")?;
    let observed = props.get("datetime")?.as_str()?;
    let processed = props.get("landsat:product_generated")?.as_str()?;
    if carto_catalog::rfc3339_seconds(processed)? < carto_catalog::rfc3339_seconds(observed)?
        || date != observed.get(..10)?.replace('-', "")
        || props.get("platform")? != sensor
        || props.get("landsat:collection_number")? != "02"
        || props.get("landsat:correction")? != level
        || props.get("landsat:wrs_path")? != &wrs[..3]
        || props.get("landsat:wrs_row")? != &wrs[3..]
    {
        return None;
    }
    let geometry = item.get("geometry")?;
    if geometry.get("type")? != "Polygon" {
        return None;
    }
    let [ring] = geometry.get("coordinates")?.as_array()?.as_slice() else {
        return None;
    };
    let ring = ring.as_array()?;
    if !(4..=256).contains(&ring.len()) || ring.first() != ring.last() {
        return None;
    }
    let footprint = ring
        .iter()
        .map(|point| {
            let [x, y] = point.as_array()?.as_slice() else {
                return None;
            };
            let (x, y) = (x.as_f64()?, y.as_f64()?);
            ((-180.0..=180.).contains(&x) && (-90.0..=90.).contains(&y)).then_some([x, y])
        })
        .collect::<Option<Vec<_>>>()?;
    let day = processed.get(..10)?.replace('-', "");
    let product = format!(
        "{}_{}_02_{}",
        id.strip_suffix(&id[id.len() - 6..])?,
        day,
        &id[id.len() - 2..]
    );
    let root = format!(
        "collection02/level-2/standard/oli-tirs/{}/{}/{}/{product}/{product}",
        &date[..4],
        &wrs[..3],
        &wrs[3..]
    );
    let qa = quality_band();
    for (asset, (band, suffix)) in assets.iter_mut().zip([
        (&collection.red, "SR_B4"),
        (&collection.green, "SR_B3"),
        (&collection.blue, "SR_B2"),
        (&qa, "QA_PIXEL"),
    ]) {
        let key = &band.asset_key;
        let path = format!("{root}_{suffix}.TIF");
        let a = item.get("assets")?.get(key)?;
        let [facts] = a.get("raster:bands")?.as_array()?.as_slice() else {
            return None;
        };
        if &asset.key != key
            || a.get("href")?.as_str()? != format!("s3://usgs-landsat/{path}")
            || a.get("storage:platform")? != "AWS"
            || a.get("storage:region")? != "us-west-2"
            || !a.get("storage:requester_pays")?.as_bool()?
            || !is_cog(a.get("type").and_then(Value::as_str))
            || facts.get("data_type")? != "uint16"
            || facts.get("spatial_resolution")?.as_f64()? != 30.
            || facts.get("nodata")?.as_f64()? != band.nodata?
        {
            return None;
        }
        if suffix != "QA_PIXEL" {
            let [eo] = a.get("eo:bands")?.as_array()?.as_slice() else {
                return None;
            };
            if eo.get("common_name")?.as_str()? != key
                || !(0.0..=1.).contains(&facts.get("scale")?.as_f64()?)
                || facts.get("scale")?.as_f64()? == 0.
                || !(-1.0..=1.).contains(&facts.get("offset")?.as_f64()?)
            {
                return None;
            }
        } else if facts.get("scale").is_some() || facts.get("offset").is_some() {
            return None;
        }
        asset.href = format!("https://{LANDSAT_HOST}/{path}");
        asset.radiometry = Some(effective_band(item, band));
        asset.published_checksum = None;
        asset.media_type = Some(carto_catalog::COG_MEDIA_TYPE.into());
    }
    Some(LandsatLineage {
        platform: sensor.into(),
        product_id: product,
        processed: processed.into(),
        level: level.into(),
        footprint,
        valid_pixels: None,
    })
}
