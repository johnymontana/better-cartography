//! Previewed classification on an immutable read snapshot. The native
//! inspector retains a prepared edit. CLI and local tools replay the exact
//! recipe and compare the review before acquiring command admission.
mod studio;
use crate::{
    Session, SessionError, ValidationProblem, constraint_edits::EditIntent, package_io, style_patch,
};
use carto_core::library::{self, PresetGeometry, StylePreset};
use carto_core::thematic::reuse::{self, Catalog, Field, Rebind, Starter};
use carto_core::{
    ArtKind, LayerId, LayerKind, Project, VectorSource,
    command::{Command, SetStyle},
    measurement::MeasurementPolicy,
    thematic::{self, Binding, BreakPolicy, Inspection, Preview, Review, ThematicSpec},
};
use carto_data::{DatabaseReadCapture, thematic as data};
use carto_terrain::TerrainReadControl;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn invalid(reason: impl ToString) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: "/thematic".into(),
        code: "classification".into(),
        message: reason.to_string(),
    }])
}

struct Source {
    incarnation: String,
    data_revision: u64,
    database_id: u64,
}
pub struct ThematicCapture {
    source: Source,
    project: Project,
    database: DatabaseReadCapture,
    id: LayerId,
    spec: ThematicSpec,
    policy: MeasurementPolicy,
}

pub struct PreparedThematic {
    source: Source,
    preview: Preview,
    command: SetStyle,
    cancel: Arc<AtomicBool>,
}

impl PreparedThematic {
    pub(crate) fn into_command(self) -> SetStyle {
        self.command
    }

    pub fn preview(&self) -> &Preview {
        &self.preview
    }
}

impl Session {
    fn thematic_fields(&self, id: &str) -> Result<Vec<Field>, SessionError> {
        let (table, geometry, _) = self.layer_table(id)?;
        let columns = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .describe(table)?;
        Ok(columns
            .into_iter()
            .filter(|c| c.name != geometry)
            .map(|c| Field {
                sql: carto_data::quote_ident(&c.name),
                name: c.name,
                data_type: c.data_type,
            })
            .collect())
    }

    /// Curated #27 entries and literal field bindings. The complete set of
    /// library ramps remains available through style.ramp.list.
    pub fn thematic_catalog(&self, id: &str) -> Result<Catalog, SessionError> {
        let fields = self.thematic_fields(id)?;
        let starters = library::presets()
            .iter()
            .filter_map(|p| {
                Some(Starter {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    description: p.description.clone(),
                    geometry: p.geometry.as_str().into(),
                    spec: p.thematic.clone()?,
                })
            })
            .collect();
        let palettes = [
            "Tidewater",
            "Ice and Rust",
            "Trail Signs",
            "cividis",
            "RdBu",
            "Paired",
        ]
        .into_iter()
        .filter_map(library::ramp)
        .cloned()
        .collect();
        Ok(Catalog {
            fields,
            starters,
            palettes,
        })
    }

    /// Export the existing style-preset format, never source rows or row IDs.
    pub fn thematic_preset(&self, id: &str) -> Result<StylePreset, SessionError> {
        let binding = self
            .thematic_inspect(id)?
            .binding
            .ok_or_else(|| invalid("Apply a classification before saving it as a preset."))?;
        let geometry = binding
            .template
            .symbol
            .layers
            .iter()
            .find_map(|item| match item {
                carto_core::SymbolLayer::Fill(_) => Some(PresetGeometry::Polygon),
                carto_core::SymbolLayer::Marker(_) => Some(PresetGeometry::Point),
                carto_core::SymbolLayer::Stroke(_) => Some(PresetGeometry::Line),
                _ => None,
            })
            .ok_or_else(|| invalid("No reusable symbol."))?;
        let mut style = self.style(id)?;
        style.rules = vec![binding.template.clone()];
        Ok(StylePreset {
            id: "saved-thematic".into(),
            name: self.layer(id)?.name,
            description: "Saved thematic recipe with fixed class boundaries.".into(),
            geometry,
            match_words: vec![],
            style,
            thematic: Some(binding.fixed_spec()),
        })
    }

    pub fn thematic_rebind(
        &self,
        id: &str,
        spec: ThematicSpec,
        request: Rebind,
    ) -> Result<ThematicSpec, SessionError> {
        reuse::rebind(spec, request, &self.thematic_fields(id)?).map_err(invalid)
    }

    pub fn thematic_inspect(&self, id: &str) -> Result<Inspection, SessionError> {
        self.vector_style(id)?;
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.into()))?;
        Ok(Inspection {
            revision: self.revision(),
            binding: layer.thematic.clone(),
        })
    }

    pub fn thematic_sizes(
        &self,
        id: &str,
        probe: thematic::magnitude::SizeProbe,
    ) -> Result<thematic::magnitude::EffectiveSizes, SessionError> {
        let binding = self
            .thematic_inspect(id)?
            .binding
            .ok_or_else(|| invalid("Choose a layer with a saved magnitude mapping."))?;
        binding.inspect_sizes(probe).map_err(invalid)
    }

    pub fn capture_thematic(
        &self,
        id: &str,
        spec: ThematicSpec,
    ) -> Result<ThematicCapture, SessionError> {
        spec.validate().map_err(invalid)?;
        self.vector_style(id)?;
        let database = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .capture_read_snapshot()?;
        Ok(ThematicCapture {
            source: Source {
                incarnation: self.agent_document_control().incarnation_id().to_string(),
                data_revision: self.data_revision,
                database_id: database.id(),
            },
            project: self.project.clone(),
            database,
            id: Self::parse_id(id)?,
            spec,
            policy: self.measurement_policy().policy,
        })
    }

    fn stage_thematic(
        &self,
        id: &str,
        spec: ThematicSpec,
    ) -> Result<PreparedThematic, SessionError> {
        let token = Arc::default();
        let _lease = self
            .active_agent_run()
            .map(|agent| agent.track_read_cancellation(&token))
            .transpose()?;
        self.capture_thematic(id, spec)?.prepare(token)
    }

    pub fn thematic_preview(&self, id: &str, spec: ThematicSpec) -> Result<Preview, SessionError> {
        Ok(self.stage_thematic(id, spec)?.preview)
    }

    pub fn thematic_apply(&mut self, id: &str, review: Review) -> Result<bool, SessionError> {
        self.check_revision(Some(review.revision))?;
        if self.document_id() != review.document_id || Self::parse_id(id)? != review.layer_id {
            return Err(invalid(
                "This preview belongs to a different document or layer.",
            ));
        }
        let prepared = self.stage_thematic(id, review.spec.clone())?;
        if prepared.preview.review != review {
            return Err(invalid(
                "Classification changed. Preview the current data again.",
            ));
        }
        self.publish_thematic(prepared, EditIntent::Capability)
    }

    pub fn insert_thematic(&mut self, prepared: PreparedThematic) -> Result<bool, SessionError> {
        self.publish_thematic(prepared, EditIntent::Manual)
    }

    fn publish_thematic(
        &mut self,
        prepared: PreparedThematic,
        intent: EditIntent,
    ) -> Result<bool, SessionError> {
        let PreparedThematic {
            source,
            preview,
            command,
            cancel,
        } = prepared;
        let review = preview.review;
        self.terrain_writable()?;
        self.check_page_snapshot(&source.incarnation, review.revision)?;
        if self.document_id() != review.document_id
            || self.data_revision != source.data_revision
            || self.database().map(|db| db.id()) != Some(source.database_id)
        {
            return Err(invalid("Data changed. Preview the current data again."));
        }
        self.check_unlocked(review.layer_id)?;
        self.check_style_constraints(&review.layer_id.to_string(), intent)?;
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        self.execute_command(Some(Box::new(command)))
    }

    pub fn thematic_detach(
        &mut self,
        id: &str,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        self.check_revision(Some(expected_revision))?;
        let layer = self.existing_layer(id)?;
        self.check_unlocked(layer)?;
        self.check_style_constraints(id, EditIntent::Capability)?;
        if self.thematic_inspect(id)?.binding.is_none() {
            return Ok(false);
        }
        let command = SetStyle::for_classification(layer, self.style(id)?, None);
        self.execute_command(Some(Box::new(command)))
    }
}

impl ThematicCapture {
    /// A join-and-style transaction classifies the private joined copy, then
    /// replays both commands against that same candidate under one admission.
    pub(crate) fn prepare_joined(
        mut self,
        db: &carto_data::Database,
    ) -> Result<PreparedThematic, SessionError> {
        self.database = db.capture_read_snapshot()?;
        self.prepare(Arc::default())
    }

    pub fn prepare(self, cancel: Arc<AtomicBool>) -> Result<PreparedThematic, SessionError> {
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let prepared = self.prepare_inner(cancel.clone(), None);
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        prepared
    }

    /// Extra native metadata never widens the portable Preview contract.
    pub fn prepare_studio(
        self,
        cancel: Arc<AtomicBool>,
    ) -> Result<(PreparedThematic, String), SessionError> {
        #[derive(serde::Serialize)]
        struct Report<'a> {
            #[serde(flatten)]
            preview: &'a Preview,
            #[serde(flatten)]
            detail: studio::Details,
        }
        let mut detail = studio::Details::default();
        let prepared = self.prepare_inner(cancel.clone(), Some(&mut detail));
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let prepared = prepared?;
        let report = serde_json::to_string(&Report {
            preview: prepared.preview(),
            detail,
        })?;
        Ok((prepared, report))
    }

    fn prepare_inner(
        self,
        cancel: Arc<AtomicBool>,
        detail: Option<&mut studio::Details>,
    ) -> Result<PreparedThematic, SessionError> {
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let layer = self
            .project
            .layer(self.id)
            .ok_or_else(|| SessionError::LayerNotFound(self.id.to_string()))?;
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
        } = &layer.kind
        else {
            return Err(invalid("Select an imported vector table."));
        };
        let previous = layer.thematic.as_deref();
        let template = if let Some(binding) = previous {
            if data::generated_style(binding, style).map_err(invalid)? != *style {
                return Err(invalid(
                    "The generated rules were edited. Detach the classification to keep these rules.",
                ));
            }
            binding.template.clone()
        } else if let [rule] = style.rules.as_slice()
            && rule.filter.is_none()
        {
            rule.clone()
        } else {
            return Err(invalid(
                "Choose a single unfiltered symbol before classifying. Existing rules will not be replaced.",
            ));
        };
        // Reject expansion before cloning a complex symbol for each rule.
        if serde_json::to_vec(&template)?.len() > (16 << 20) / (usize::from(self.spec.classes) + 3)
        {
            return Err(invalid(
                "The template symbol is too large for this many classes.",
            ));
        }
        let density = if self.spec.per_square_km {
            Some(data::density(
                self.policy,
                crs.to_auth_string(),
                geometry_column.clone(),
            )?)
        } else {
            None
        };
        let control =
            TerrainReadControl::with_cancellation(64 << 20, cancel.clone()).map_err(invalid)?;
        let snapshot = self
            .database
            .prepare_cancellable(&control, "classification")?;
        let data::Observations { rows, ids } = data::read_observations(
            &snapshot,
            table,
            &self.spec,
            density.as_ref(),
            &cancel,
            detail.is_some(),
        )?;
        snapshot.validate()?;
        drop(snapshot);
        let (classes, summary) = thematic::estimate(&self.spec, &rows, &cancel).map_err(invalid)?;
        let mut binding = Binding {
            sizes: None,
            algorithm_version: thematic::VERSION,
            break_policy: BreakPolicy::Fixed,
            input_revision: self.project.revision,
            spec: self.spec,
            density,
            classes,
            summary,
            template,
        };
        binding.sizes = binding.size_report(&rows).map_err(invalid)?;
        let new_style = data::generated_style(&binding, style).map_err(invalid)?;
        style_patch::validate_style_semantics(&new_style).map_err(SessionError::Validation)?;
        let membership_changes = previous
            .filter(|prior| {
                prior.spec.value_sql == binding.spec.value_sql
                    && prior.spec.denominator_sql == binding.spec.denominator_sql
                    && prior.density == binding.density
            })
            .map(|prior| {
                rows.iter()
                    .filter(|row| prior.class_id(row) != binding.class_id(row))
                    .count()
            });
        // Every legend can be affected by a changed rule list, including
        // those without any manual entry overrides yet.
        let affected_legends: Vec<_> = self
            .project
            .pages
            .iter()
            .flat_map(|page| carto_core::art::group::all_nodes(&page.items))
            .filter(|node| matches!(node.kind, ArtKind::Legend { .. }))
            .map(|node| node.id)
            .collect();
        let digest = Sha256::digest(serde_json::to_vec(&(
            &binding,
            &affected_legends,
            membership_changes,
        ))?);
        let zero_values = (binding.spec.method != thematic::Method::Categorical).then(|| {
            rows.iter()
                .filter(|row| matches!(row, thematic::Observation::Number(value) if *value == 0.0))
                .count()
        });
        let preview = Preview {
            zero_values,
            sizes: binding.sizes.clone(),
            review: Review {
                document_id: self.project.document_id,
                layer_id: self.id,
                revision: self.project.revision,
                spec: binding.spec.clone(),
                fingerprint: format!("{digest:x}"),
            },
            summary: binding.summary.clone(),
            classes: binding.classes.clone(),
            previous: previous.map(|b| b.summary.clone()),
            membership_changes,
            affected_legends,
        };
        let mut candidate = self.project;
        let mut check = SetStyle::for_classification(
            self.id,
            new_style.clone(),
            Some(Box::new(binding.clone())),
        );
        check.apply(&mut candidate)?;
        candidate.refresh_schema_version();
        if let Some(detail) = detail {
            *detail = studio::details(&candidate, self.id, &binding, &rows, ids, &cancel)?;
        }
        if !package_io::fits_after_import(candidate)? {
            return Err(invalid(
                "The resulting style exceeds the package's project metadata limit.",
            ));
        }
        Ok(PreparedThematic {
            source: self.source,
            preview,
            command: SetStyle::for_classification(self.id, new_style, Some(Box::new(binding))),
            cancel,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::invoke_approved;
    use crate::invoke::{InvokeRequest, Outcome};
    use serde_json::{Value, json};

    fn invoke(session: &mut Session, name: &str, args: Value) -> Value {
        let outcome = invoke_approved(session, InvokeRequest::new(name, args));
        let Outcome::Success { result, .. } = outcome else {
            panic!("{name}: {}", outcome.to_json())
        };
        result
    }

    #[test]
    fn thematic_preset_adapters_bind_columns_and_review_fixed_or_new_breaks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bind.geojson");
        let features:Vec<_>=[1,2,3,100].into_iter().map(|n|json!({
            "type":"Feature","properties":{"town":n,"other amount":n+200},"geometry":{"type":"Point","coordinates":[1,2]}
        })).collect();
        std::fs::write(
            &path,
            json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap();
        let mut s = Session::new("Presets");
        let id = s.import_vector(&path, None).unwrap().id;
        let file = dir.path().join("observations.csv");
        std::fs::write(&file, "code,value\n1,1\n2,2\n3,3\n100,100\n").unwrap();
        invoke(
            &mut s,
            "data.join.apply",
            json!({"layer_id":id,"path":file,"key":"town","other_key":"code","columns":["value"]}),
        );
        let catalog = invoke(&mut s, "style.thematic.list", json!({"layer_id":id}));
        assert!(
            catalog["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["sql"] == "\"other amount\"")
        );
        assert_eq!(catalog["palettes"].as_array().unwrap().len(), 6);
        let starter = catalog["starters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "population-circles")
            .unwrap();
        let mut spec = invoke(
            &mut s,
            "style.thematic.query_binding",
            json!({
                "layer_id":id,"spec":starter["spec"],"request":{"field":"value","policy":"recalculate"}
            }),
        );
        spec["classes"] = json!(2);
        spec["units"] = json!("people");
        let preview = invoke(
            &mut s,
            "style.thematic.preview",
            json!({"layer_id":id,"spec":spec}),
        );
        assert_eq!(preview["summary"]["counts"], json!([2, 2]));
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let before = s.project_json().unwrap();
        let mut apply = InvokeRequest::new(
            "style.thematic.apply",
            json!({"layer_id":id,"review":preview["review"]}),
        );
        let Outcome::NeedsApproval { approval_id, .. } =
            s.invoke_agent_controlled(&control, apply.clone())
        else {
            panic!("A local agent must present the exact classification for approval")
        };
        assert_eq!(s.project_json().unwrap(), before);
        s.grant_agent_approval(&control, &approval_id).unwrap();
        apply.approval_id = Some(approval_id);
        assert!(s.invoke_agent_controlled(&control, apply).is_ok());
        let page = invoke(
            &mut s,
            "page.tree.add",
            json!({"name":"Poster","size":"A4"}),
        );
        let frame = invoke(
            &mut s,
            "art.frame.add",
            json!({"page_id":page["id"],"at_pt":[40.,40.],"size_pt":[300.,200.],"center":[1.,2.],"scale_denominator":25000.}),
        );
        let legend = invoke(
            &mut s,
            "page.legend.add",
            json!({"page_id":page["id"],"frame":frame["node"]["id"],"at_pt":[40.,260.]}),
        );
        let node = &legend["node"]["id"];
        let linked = invoke(&mut s, "page.legend.get", json!({"art_id":node}));
        assert_eq!(linked["node"]["id"], *node);
        let entries = s
            .legend_overrides(node.as_str().unwrap())
            .unwrap()
            .list
            .entries;
        assert_eq!(entries.len(), 4);
        assert!(entries[0].source_label.contains("people"));
        let preset = invoke(&mut s, "style.thematic.get_preset", json!({"layer_id":id}));
        let spec = &preset["thematic"];
        assert_eq!(spec["fixed_domain"]["cuts"], json!([3.0]));
        assert!(
            s.thematic_rebind(
                &id,
                serde_json::from_value(spec.clone()).unwrap(),
                Rebind {
                    field: "value / 2".into(),
                    denominator: None,
                    policy: reuse::ReusePolicy::Fixed
                }
            )
            .is_err()
        );
        let before = s.project_json().unwrap();
        for (policy, counts) in [("fixed", [0, 4]), ("recalculate", [2, 2])] {
            let mut next = invoke(
                &mut s,
                "style.thematic.query_binding",
                json!({
                    "layer_id":id,"spec":spec,"request":{"field":"other amount","policy":policy}
                }),
            );
            assert_eq!(next["value_sql"], "\"other amount\"");
            assert_eq!(next["units"], "people");
            next["units"] = json!("homes");
            let p = invoke(
                &mut s,
                "style.thematic.preview",
                json!({"layer_id":id,"spec":next}),
            );
            assert_eq!(p["summary"]["counts"], json!(counts));
            let (_, prepared) = s
                .capture_thematic(&id, serde_json::from_value(next).unwrap())
                .unwrap()
                .prepare_studio(Arc::default())
                .unwrap();
            let studio: Value = serde_json::from_str(&prepared).unwrap();
            assert_eq!(studio["legends"][0]["page"], "Poster");
            assert_eq!(studio["legends"][0]["id"], *node);
            assert!(
                studio["legends"][0]["name"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty())
            );
            assert!(
                studio["legends"][0]["entries"][0]["label"]
                    .as_str()
                    .unwrap()
                    .contains("homes")
            );
            assert_eq!(studio["members"][0].as_array().unwrap().len(), counts[0]);
            assert_eq!(studio["members"][1].as_array().unwrap().len(), counts[1]);
            assert_eq!(studio["summary"], p["summary"]);
            assert_eq!(s.project_json().unwrap(), before);
            let sample = p["sizes"]["entries"][0]["value"].as_f64().unwrap();
            assert_eq!(sample, if policy == "fixed" { 2. } else { 202. });
            assert!(matches!(
                s.invoke(InvokeRequest::new(
                    "style.thematic.apply",
                    json!({"layer_id":id,"review":p["review"]})
                )),
                Outcome::NeedsApproval { .. }
            ));
            assert_eq!(s.project_json().unwrap(), before);
        }
    }

    #[test]
    fn district_rates_distinguish_zero_divisors_and_lower_bound_ties() {
        let input = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../evals/skills/data/district-rates.geojson");
        let mut s = Session::new("Districts");
        let layer = s.import_vector(&input, None).unwrap().id;
        let spec: ThematicSpec = serde_json::from_value(json!({
            "value_sql":"vacant","denominator_sql":"units","method":"manual",
            "classes":3,"breaks":[0.2,0.4],"units":"ratio",
            "low":"#e4f3ef","high":"#09577f","null_color":"#ddd","invalid_color":"#b14e3c"
        }))
        .unwrap();
        let preview = s.thematic_preview(&layer, spec).unwrap();
        assert_eq!(preview.zero_values, Some(1));
        assert_eq!(preview.summary.nulls, 1);
        assert_eq!(preview.summary.zero_denominators, 1);
        assert_eq!(preview.summary.counts, [2, 2, 2]);
        s.thematic_apply(&layer, preview.review).unwrap();
        let binding = s.thematic_inspect(&layer).unwrap().binding.unwrap();
        for (vacant, units, class) in [
            (0., 10., 0),
            (1., 10., 0),
            (2., 10., 1),
            (4., 20., 1),
            (4., 10., 2),
            (8., 10., 2),
        ] {
            let value = thematic::Observation::Number(vacant / units);
            assert_eq!(binding.class_id(&value), binding.classes[class].id);
        }
        let saved = binding.fixed_spec().fixed_domain.unwrap();
        assert_eq!(saved.cuts, [0.2, 0.4]);
        assert_eq!(binding.class_id(&thematic::Observation::Null), "null");
        assert_eq!(
            binding.class_id(&thematic::Observation::ZeroDenominator),
            "invalid"
        );
    }

    #[test]
    fn an_imported_rowid_never_impersonates_feature_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("areas.geojson");
        let features: Vec<_> = [(7, 1), (7, 2)].into_iter().map(|(key,n)|json!({
            "type":"Feature","properties":{"rowid":key,"area":n},"geometry":{"type":"Point","coordinates":[1,2]}
        })).collect();
        std::fs::write(
            &path,
            json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap();
        let mut session = Session::new("Areas");
        let id = session.import_vector(&path, None).unwrap().id;
        let spec: ThematicSpec = serde_json::from_value(json!({
            "value_sql":"area","method":"manual","classes":2,"breaks":[2.0],"units":"km²",
            "low":"#abc","high":"#456","null_color":"#999","invalid_color":"#ccc"
        }))
        .unwrap();
        let portable = session.thematic_preview(&id, spec.clone()).unwrap();
        assert_eq!(portable.summary.counts, vec![1, 1]);
        let (native, text) = session
            .capture_thematic(&id, spec)
            .unwrap()
            .prepare_studio(Arc::default())
            .unwrap();
        assert_eq!(native.preview(), &portable);
        assert!(serde_json::from_str::<Value>(&text).unwrap()["members"].is_null());
    }

    #[test]
    fn thematic_adapters_replay_review_and_preserve_fixed_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("thematic.geojson");
        let features:Vec<_>=[-5,0,0,0,4,5,100].into_iter().map(|n|json!({
            "type":"Feature","properties":{"n":n},"geometry":{"type":"Point","coordinates":[1,2]}
        })).collect();
        std::fs::write(
            &path,
            json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap();
        let mut s = Session::new("Thematic");
        let id = s.import_vector(&path, None).unwrap().id;
        let spec: ThematicSpec = serde_json::from_value(json!({
            "value_sql":"n * 2","method":"quantile","classes":3,"units":"people",
            "low":"#abc","high":"#456","null_color":"#999","invalid_color":"#ccc"
        }))
        .unwrap();
        let before = s.project_json().unwrap();
        let original = s.style(&id).unwrap();
        let p = s.thematic_preview(&id, spec.clone()).unwrap();
        assert_eq!(p.summary.counts, [4, 1, 2]);
        let report = invoke(
            &mut s,
            "style.thematic.preview",
            json!({"layer_id":id,"spec":spec}),
        );
        assert_eq!(report, serde_json::to_value(&p).unwrap());
        let native = s
            .capture_thematic(&id, spec.clone())
            .unwrap()
            .prepare(Arc::default())
            .unwrap();
        assert_eq!(native.preview(), &p);
        let mut forged = p.review.clone();
        forged.spec.reverse = true;
        assert!(s.thematic_apply(&id, forged).is_err());
        assert!(
            s.capture_thematic(&id, spec.clone())
                .unwrap()
                .prepare(Arc::new(AtomicBool::new(true)))
                .is_err()
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(
            invoke(
                &mut s,
                "style.thematic.apply",
                json!({"layer_id":id,"review":report["review"]})
            ),
            true
        );
        assert!(s.insert_thematic(native).is_err());
        let binding = s.thematic_inspect(&id).unwrap().binding.unwrap();
        assert_eq!(binding.classes, p.classes);
        assert_eq!(binding.summary, p.summary);
        let inspected = invoke(&mut s, "style.thematic.get", json!({"layer_id":id}));
        assert_eq!(
            inspected["binding"],
            serde_json::to_value(&binding).unwrap()
        );
        let fixed = s.style(&id).unwrap();
        assert_eq!(fixed.rules.len(), 5);
        assert!(s.set_style(&id, original.clone()).is_err());
        s.undo().unwrap();
        assert!(s.thematic_inspect(&id).unwrap().binding.is_none());
        assert_eq!(s.style(&id).unwrap(), original);
        s.redo().unwrap();
        assert_eq!(s.style(&id).unwrap(), fixed);
        assert_eq!(s.project.schema_version, 23);

        let package = dir.path().join("Thematic.bcarto");
        s.save_package(&package).unwrap();
        let mut reopened = Session::open_package(&package).unwrap();
        assert_eq!(
            reopened.thematic_inspect(&id).unwrap().binding.as_ref(),
            Some(&binding)
        );
        reopened.set_column(&id, "n", "n + 100").unwrap();
        assert_eq!(reopened.style(&id).unwrap(), fixed);
        assert_eq!(
            reopened.thematic_inspect(&id).unwrap().binding.as_ref(),
            Some(&binding)
        );
        let current = reopened.thematic_preview(&id, spec.clone()).unwrap();
        assert_eq!(current.membership_changes, Some(5));
        assert_eq!(current.previous.unwrap().minimum, Some(-10.));
        assert_eq!(current.summary.minimum, Some(190.));
        let next = reopened
            .capture_thematic(&id, spec.clone())
            .unwrap()
            .prepare(Arc::default())
            .unwrap();
        reopened.insert_thematic(next).unwrap();
        assert_ne!(reopened.style(&id).unwrap(), fixed);
        reopened.undo().unwrap();
        assert_eq!(reopened.style(&id).unwrap(), fixed);
        reopened.set_layer_locked(&id, true).unwrap();
        assert!(reopened.thematic_apply(&id, current.review).is_err());
        let current = reopened.thematic_preview(&id, spec).unwrap();
        assert!(reopened.thematic_apply(&id, current.review).is_err());
        assert!(reopened.thematic_detach(&id, reopened.revision()).is_err());
        reopened.set_layer_locked(&id, false).unwrap();
        let rev = reopened.revision();
        assert_eq!(
            invoke(
                &mut reopened,
                "style.thematic.remove_binding",
                json!({"layer_id":id,"expected_revision":rev})
            ),
            true
        );
        assert!(reopened.thematic_inspect(&id).unwrap().binding.is_none());
        assert_eq!(reopened.style(&id).unwrap(), fixed);
        reopened.undo().unwrap();
        assert_eq!(
            reopened.thematic_inspect(&id).unwrap().binding.as_ref(),
            Some(&binding)
        );
        reopened.redo().unwrap();
        reopened.set_style(&id, original).unwrap();
    }
}
