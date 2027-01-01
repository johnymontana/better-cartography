//! Query the exact offline frame proof, independently of LABEL-01's sample.
use super::*;
use carto_core::display_list::{Group, Item, LabelDiagnostics};

impl Session {
    /// Results follow request order. An empty match means no request was
    /// observed under these frame settings, never absence in the source.
    pub fn required_names(
        &self,
        page_id: PageId,
        art_id: ArtId,
        expected_revision: u64,
        names: Vec<String>,
    ) -> Result<Value, SessionError> {
        self.check_revision(Some(expected_revision))?;
        if !(1..=12).contains(&names.len())
            || names.iter().any(|q| {
                q.trim().is_empty()
                    || q.chars().take(129).count() > 128
                    || q.contains(char::is_control)
            })
        {
            return Err(SessionError::Other(
                "Supply 1–12 names or id:label IDs, each 1–128 characters on one line.".into(),
            ));
        }
        let frame = self.frame_get(&art_id.to_string())?;
        if frame.record.page_id != page_id {
            return Err(SessionError::Other(
                "The selected map frame belongs to another page.".into(),
            ));
        }
        let ArtKind::Frame { w, h, .. } = frame.record.node.kind else {
            return Err(SessionError::Other("Select a map frame.".into()));
        };
        let mut scene = self.export_scene_options();
        scene.offline = true;
        scene.required_names = Some((art_id, names.clone()));
        let dl = carto_render::page::compile_page_with(
            &self.project,
            self.db.as_ref(),
            page_id,
            &Default::default(),
            &scene,
        )
        .map_err(|e| SessionError::Other(e.to_string()))?;
        let evidence = find_proof(&dl.root, 1.);
        let empty = LabelDiagnostics::default();
        let (d, opacity) = evidence.unwrap_or((&empty, 0.));
        let rows: Vec<_> = names
            .into_iter()
            .enumerate()
            .map(|(i, query)| {
                let row = d.required_names.get(i);
                json!({
                    "query": query,
                    "count": row.map_or(0, |r| r.count),
                    "matches": row.map_or(&[][..], |r| r.examples.as_slice()),
                })
            })
            .collect();
        Ok(json!({
            "page_id": page_id, "art_id": art_id, "revision": self.revision(),
            "size_pt": [w, h], "frame_opacity": opacity, "evidence_available": evidence.is_some(),
            "warning_count": dl.warnings.len(), "unplaced": d.unplaced, "clipped": d.clipped,
            "names": rows,
        }))
    }
}

// Only the requested frame receives queries. Hidden frames, empty label
// passes and unavailable databases furnish no placement evidence.
fn find_proof(group: &Group, opacity: f32) -> Option<(&LabelDiagnostics, f32)> {
    let opacity = opacity * group.opacity;
    if let Some(d) = group.label_diagnostics.as_deref()
        && !d.required_names.is_empty()
    {
        return Some((d, opacity));
    }
    group.items.iter().find_map(|item| match item {
        Item::Group(child) => find_proof(child, opacity),
        _ => None,
    })
}
