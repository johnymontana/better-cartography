use std::collections::HashSet;

use crate::Session;
use carto_core::{Layer, LayerKind, VectorSource};

/// Only named feature attributes can enter a Reader pick allowlist.
pub(super) fn pick_fields(session: &Session, layer: &Layer) -> Option<HashSet<String>> {
    let LayerKind::Vector { source, .. } = &layer.kind else {
        return None;
    };
    match source {
        VectorSource::Tiles {
            table,
            source_layer,
            ..
        } => {
            // describe_layer prepares the cache and exposes its storage columns,
            // including the entire properties object. Inspect only this source's keys.
            let (_, _, keys) = session.db.as_ref()?.tile_schema(table, source_layer).ok()?;
            Some(keys.into_iter().collect())
        }
        VectorSource::Table { .. } => {
            let schema = session.describe_layer(&layer.id.to_string()).ok()?;
            Some(
                schema
                    .columns
                    .into_iter()
                    .filter(|column| {
                        column.name != schema.geometry_column
                            && !column.data_type.starts_with("GEOMETRY")
                    })
                    .map(|column| column.name)
                    .collect(),
            )
        }
        VectorSource::File { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{TileUrl, VectorStyle, published::manifest::FindingKind};
    use serde_json::json;

    fn tile_profile(fields: &[&str]) -> (Session, String) {
        let mut session = Session::new("Map");
        let url = TileUrl::Xyz("https://example.invalid/{z}/{x}/{y}.pbf".into());
        let table = url.table_name();
        let layer = Layer::vector(
            "Water",
            VectorSource::Tiles {
                url,
                table: table.clone(),
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 14,
                attribution: None,
            },
            VectorStyle::default(),
        );
        let id = session.insert_tile_layer(layer, false).unwrap().id;
        let profile = json!({"name":"View","destination":{"reader_map":{
            "picks":[{"layer_id":id,"title_field":"name","fields":fields}]
        }}});
        session
            .set_publish_profile_json(&profile.to_string())
            .unwrap();
        (session, table)
    }

    #[test]
    fn publish_profile_keeps_a_missing_tile_cache_missing() {
        let (session, table) = tile_profile(&[]);
        let db = session.db.as_ref().unwrap();
        let before = db.list_tables().unwrap();
        assert!(!before.iter().any(|entry| entry.name == table));
        let report = session.check_publish("View").unwrap();
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.kind == FindingKind::Blocked && f.code == "pick_schema")
        );
        assert_eq!(db.list_tables().unwrap(), before);
    }

    #[test]
    fn publish_profile_only_accepts_keys_from_the_selected_tile_source() {
        let storage = [
            "properties",
            "z",
            "x",
            "y",
            "source_layer",
            "fid",
            "source_id",
            "geom",
        ];
        let (session, table) = tile_profile(&storage);
        let db = session.db.as_ref().unwrap();
        // An older cache lacks source_id and the companion fetch table.
        db.execute_batch(&format!(
            r#"CREATE TABLE "{table}" (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR,
                fid BIGINT, geom GEOMETRY('EPSG:3857'), properties JSON);
               INSERT INTO "{table}" (source_layer, properties) VALUES
                ('water', '{{"name":"Lake","class":"lake"}}'), ('roads', '{{"speed":35}}');"#
        ))
        .unwrap();
        let columns = db.describe(&table).unwrap();
        let tables = db.list_tables().unwrap();
        let layer = &session.project().layers[0];
        assert_eq!(
            pick_fields(&session, layer).unwrap(),
            HashSet::from(["name".into(), "class".into()])
        );
        let report = session.check_publish("View").unwrap();
        let invalid = report
            .findings
            .iter()
            .filter(|f| f.kind == FindingKind::Blocked && f.code == "pick_field")
            .count();
        assert_eq!(invalid, storage.len());
        assert_eq!(db.describe(&table).unwrap(), columns);
        assert_eq!(db.list_tables().unwrap(), tables);
    }
}
