use super::*;
use carto_core::{
    Color, Expr, FeatureOverride, SymbolLayer, VectorStyle,
    feature_override::SourcePath,
    scene_feature::{SceneRole, validate_key},
};
use carto_data::{
    Database, Property, RenderParams, SlotValue, TableSource, quote_ident, style_query,
};
use sha2::{Digest, Sha256};

pub(super) struct Source {
    layer: LayerId,
    column: String,
    key: String,
    table: String,
    geom: String,
    crs: String,
    style: VectorStyle,
    opacity: f32,
    edit: FeatureOverride,
}

fn invalid(message: impl Into<String>) -> SessionError {
    problem("/key", "type", message.into())
}

// Keep half of the surface's 16 MiB feature allowance for paths and query
// scratch. Count every owned source, including repeated uses of one layer.
// A budget failure must not be mistaken for a missing link during label repair.
#[derive(Default)]
pub(super) struct SourceBudget(usize);

impl SourceBudget {
    fn charge(&mut self, bytes: usize) -> std::io::Result<()> {
        self.0 = self.0.checked_add(bytes)
            .filter(|&size| size <= 8 * 1024 * 1024)
            .ok_or_else(|| std::io::Error::other(
                "Scene feature metadata exceeds the preview budget. Hide some features or simplify their styles.",
            ))?;
        Ok(())
    }
}

impl std::io::Write for SourceBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        // Allow for nested coordinates, string storage and signature encoding.
        self.charge(bytes.len().saturating_mul(4))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Source {
    pub(super) fn capture(
        project: &Project,
        layer: LayerId,
        column: &str,
        key: &str,
        budget: &mut SourceBudget,
    ) -> Result<Self, SessionError> {
        validate_key(column, key).map_err(invalid)?;
        let l = project.layer(layer).ok_or_else(|| {
            problem(
                "/layer_id",
                "missing_target",
                "Restore the scene feature layer or relink it.",
            )
        })?;
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                    ..
                },
            style,
            ..
        } = &l.kind
        else {
            return Err(problem(
                "/layer_id",
                "type",
                "Choose a project vector table.",
            ));
        };
        let overrides = &l.feature_overrides;
        if !overrides.layer.is_empty() && overrides.key_column.as_deref() != Some(column) {
            return Err(problem(
                "/key_column",
                "conflict",
                "Use the persistent key column for this layer’s edits. Repair row-only overrides in Map before linking a feature.",
            ));
        }
        let edit = overrides.layer.get(key);
        // Measure borrowed inputs before cloning even the geometry override.
        let slots = style
            .rules
            .iter()
            .fold(size_of::<(SceneFeature, Source)>(), |bytes, rule| {
                bytes
                    .saturating_add(size_of::<carto_core::Rule>())
                    .saturating_add(std::mem::size_of_val(rule.symbol.layers.as_slice()))
            });
        budget
            .charge(slots)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        serde_json::to_writer(
            budget,
            &(table, geometry_column, crs, style, column, key, edit),
        )
        .map_err(|e| SessionError::Other(e.to_string()))?;
        Ok(Self {
            layer,
            column: column.to_owned(),
            key: key.to_owned(),
            table: table.clone(),
            geom: geometry_column.clone(),
            crs: crs.to_auth_string(),
            style: style.clone(),
            opacity: l.opacity,
            edit: edit.cloned().unwrap_or_default(),
        })
    }

    // The transient row number is local to this exact lookup and connection.
    fn filter(&self, id: i64) -> String {
        let table = quote_ident(&self.table);
        format!(
            "{table}.rowid = {id} AND CAST({table}.{} AS VARCHAR) = {}",
            quote_ident(&self.column),
            carto_data::quote_literal(&self.key)
        )
    }

    fn row(&self, db: &Database) -> Result<(i64, String), SessionError> {
        let cols = db.describe(&self.table)?;
        if !cols.iter().any(|c| c.name == self.column)
            || cols.iter().any(|c| c.name.eq_ignore_ascii_case("rowid"))
        {
            return Err(problem(
                "/key_column",
                "missing_target",
                "Choose a stable column in a table without a shadowed rowid.",
            ));
        }
        let groups = db.feature_key_counts(&self.table, Some(&self.column), &[&self.key])?;
        let [(actual, id, count)] = groups.as_slice() else {
            return Err(problem(
                "/key",
                "missing_target",
                "Feature key no longer exists. Review the source or select a replacement.",
            ));
        };
        let id = *id;
        if *count != 1 || actual != &self.key {
            return Err(problem(
                "/key",
                "ambiguous",
                "This key selects several features. Choose a unique source key.",
            ));
        }
        let digest = style_query::editable_geometry_hash(&quote_ident(&self.geom));
        let incompatible=cols.iter().filter(|c|matches!(c.name.to_ascii_lowercase().as_str(),"bridge"|"tunnel"))
            .map(|c|format!("lower(trim(coalesce(cast({} as VARCHAR),''))) NOT IN ('','false','no','0','none')",quote_ident(&c.name)))
            .fold("FALSE".to_string(),|a,b|format!("{a} OR {b}"));
        let sql = format!(
            "SELECT {digest} AS digest, ({incompatible}) AS unsupported FROM {} WHERE {}",
            quote_ident(&self.table),
            self.filter(id)
        );
        let rows = db.query_json(&sql)?;
        let raw = rows
            .first()
            .ok_or_else(|| invalid("The feature changed. Read the layer again."))?;
        let value: serde_json::Value = serde_json::from_str(raw)?;
        if value["unsupported"] == true {
            return Err(invalid(
                "Bridge and tunnel elevations need a dedicated structure model.",
            ));
        }
        let hash = value["digest"].as_str().ok_or_else(|| {
            invalid("Choose a bounded 2D point, line or polygon with at most 16,384 vertices.")
        })?;
        Ok((id, hash.to_owned()))
    }

    pub(super) fn route_source<'a>(
        &'a self,
        row_id: i64,
        geometry_hash: &'a str,
        grid_crs: &'a str,
        displayed: &'a SourcePath,
    ) -> carto_data::measurement::RouteSource<'a> {
        carto_data::measurement::RouteSource {
            table: &self.table,
            column: &self.geom,
            crs: &self.crs,
            row_id,
            geometry_hash,
            grid_crs,
            displayed,
        }
    }

    pub(super) fn read(
        &self,
        db: &Database,
        scene: &Scene,
        height: SceneHeight,
    ) -> Result<(SceneFeature, FeatureOverlay, i64), SessionError> {
        height.validate().map_err(invalid)?;
        let (id, geometry_hash) = self.row(db)?;
        let where_id = self.filter(id);
        let source = TableSource {
            table: &self.table,
            geometry_column: &self.geom,
            crs: &self.crs,
            generalized: None,
            extra_where: Some(&where_id),
            feature_id_column: None,
            tile_geometry: false,
        };
        let grid_crs = scene.surface.grid.crs.to_auth_string();
        let params = RenderParams {
            target_crs: &grid_crs,
            scale_denominator: scene.style_scale_denominator,
            view_bbox: scene.crop,
            window: None,
        };
        if self
            .edit
            .geometry
            .as_ref()
            .is_some_and(|g| g.base_hash != geometry_hash || g.crs.to_auth_string() != self.crs)
        {
            return Err(invalid(
                "Review the edited path against its new source before using it in a scene.",
            ));
        }
        let edits = style_query::RepresentationQuery::for_table(
            db,
            &source,
            self.edit.geometry.iter().map(|g| (id, g)),
        )?;
        let compile =
            |rule| style_query::compile_representation(rule, &source, &params, edits.as_ref());
        let geometry_rule = style_query::probe_rule(None, None);
        let base = compile(&geometry_rule);
        let row = db
            .query_styled(&base)?
            .pop()
            .ok_or_else(|| invalid("The feature has no projected geometry."))?;
        if row.feature_id != id {
            return Err(invalid(
                "The projected feature changed. Review the selection.",
            ));
        }
        let path: SourcePath = serde_json::from_str(&row.geojson)
            .map_err(|_| invalid("Choose a point, line or polygon in the terrain CRS."))?;
        path.validate().map_err(invalid)?;
        let (role, anchor) = match &path {
            SourcePath::Point(p) => (SceneRole::Marker, *p),
            SourcePath::MultiPoint(p) => (SceneRole::Marker, p[0]),
            SourcePath::LineString(p) => (SceneRole::Route, p[0]),
            SourcePath::MultiLineString(p) => (SceneRole::Route, p[0][0]),
            SourcePath::Polygon(p) => (SceneRole::Area, p[0][0]),
            SourcePath::MultiPolygon(p) => (SceneRole::Area, p[0][0][0]),
        };
        if role == SceneRole::Area && height != SceneHeight::Ground {
            return Err(invalid(
                "Set areas to Ground so they drape on the scene surface.",
            ));
        }
        let mut dash_pt = None;
        let mut color = if self.style.rules.is_empty() {
            match role {
                SceneRole::Area => Color::rgba(71, 152, 201, 190),
                SceneRole::Marker => Color::rgb(184, 42, 18),
                SceneRole::Route => Color::rgb(209, 86, 29),
            }
        } else {
            Color::TRANSPARENT
        };
        for rule in self
            .style
            .rules
            .iter()
            .filter(|r| r.applies_at(scene.style_scale_denominator))
        {
            let query = compile(rule);
            let Some(row) = db.query_styled(&query)?.pop() else {
                continue;
            };
            if row.feature_id != id {
                return Err(invalid(
                    "The style changed the selected object. Review its filter.",
                ));
            }
            for (index, symbol) in rule.symbol.layers.iter().enumerate() {
                let (expr, property) = match (role, symbol) {
                    (SceneRole::Marker, SymbolLayer::Marker(m)) => (&m.fill, Property::MarkerFill),
                    (SceneRole::Area, SymbolLayer::Fill(f)) => (&f.color, Property::FillColor),
                    (SceneRole::Route, SymbolLayer::Stroke(s)) => {
                        dash_pt.clone_from(&s.dash);
                        (&s.color, Property::StrokeColor)
                    }
                    _ => continue,
                };
                color = match expr {
                    Expr::Constant(v) => *v,
                    Expr::Sql { .. } => query
                        .slots
                        .iter()
                        .zip(&row.values)
                        .find_map(|(slot, v)| match v {
                            Some(SlotValue::Text(hex))
                                if slot.layer == index && slot.property == property =>
                            {
                                Color::from_hex(hex).ok()
                            }
                            _ => None,
                        })
                        .ok_or_else(|| {
                            problem(
                                "/key",
                                "style",
                                "Supply a valid SQL color for the scene feature.",
                            )
                        })?,
                };
            }
        }
        color = match role {
            SceneRole::Route => self.edit.stroke,
            _ => self.edit.fill,
        }
        .unwrap_or(color);
        color.a = if self.edit.hidden {
            0
        } else {
            (f32::from(color.a) * self.opacity).round() as u8
        };
        let signature = serde_json::to_vec(&(
            &self.table,
            &self.geom,
            &self.crs,
            &self.edit,
            &self.style,
            color,
        ))?;
        let source_version = format!("{:x}", Sha256::digest(signature));
        let row_id = id;
        let id = uuid::Uuid::new_v4();
        let binding = SceneFeature {
            id,
            layer: self.layer,
            key_column: self.column.clone(),
            key: self.key.clone(),
            geometry_hash,
            source_version,
            role,
            height,
            style_scale_denominator: scene.style_scale_denominator,
            visible: true,
            suppressed: false,
            anchor,
        };
        Ok((
            binding,
            FeatureOverlay {
                dash_pt,
                feature_id: id,
                path,
                height,
                color,
            },
            row_id,
        ))
    }
}
