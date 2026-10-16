//! Inspection of the frozen descriptor, independent of geometry or readiness.
use super::DerivedTerrainVector;
use crate::{Session, SessionError, invoke::ValidationProblem};
use carto_core::{LayerKind, VectorSource};

/// Native descriptor admission, before allocating a copied Value. The enclosing
/// result and fence escaping have a separate whole-value model delivery bound.
pub const MAX_TERRAIN_LINEAGE_BYTES: usize = 8192;

struct LineageSize(usize);
impl std::io::Write for LineageSize {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_TERRAIN_LINEAGE_BYTES.saturating_sub(self.0) {
            return Err(std::io::Error::other(
                "terrain lineage exceeds reply budget",
            ));
        }
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// These typed fields already contain native integers/f64 values, rather than
// arbitrary SQL decimal lexemes. Int64-first Swift decoding cannot retain these
// two cases. Check every nested field after bounded native admission.
fn unrepresentable_number(value: &serde_json::Value) -> Option<&'static str> {
    match value {
        serde_json::Value::Number(number) => {
            if number.as_u64().is_some_and(|value| value > i64::MAX as u64) {
                Some("an unsigned integer above 9223372036854775807")
            } else if number
                .as_f64()
                .is_some_and(|value| value == 0.0 && value.is_sign_negative())
            {
                Some("native negative zero")
            } else {
                None
            }
        }
        serde_json::Value::Array(values) => values.iter().find_map(unrepresentable_number),
        serde_json::Value::Object(values) => values.values().find_map(unrepresentable_number),
        _ => None,
    }
}

impl Session {
    /// Complete recorded contour/class lineage, or None for an ordinary vector.
    /// Only stored metadata is borrowed: no database, geometry, asset, source or
    /// current terrain document is acquired or verified. Its source-layer ID can
    /// legitimately refer to a layer that no longer exists.
    pub fn terrain_vector_lineage(
        &self,
        id: &str,
    ) -> Result<Option<&DerivedTerrainVector>, SessionError> {
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.into()))?;
        let lineage = match &layer.kind {
            LayerKind::Vector {
                source: VectorSource::Table { derived, .. },
                ..
            } => derived.as_deref(),
            LayerKind::Vector { .. } => None,
            _ => return Err(SessionError::NotVectorLayer(id.into())),
        };
        if let Some(lineage) = lineage {
            serde_json::to_writer(LineageSize(0), lineage).map_err(|_| {
                SessionError::Validation(vec![ValidationProblem {
                    path: "/layer_id".into(), code: "result_limit".into(),
                    message: "Stored terrain lineage exceeds the 8192-byte native JSON descriptor budget; no partial lineage was returned. Ask the host to inspect the saved project before regeneration.".into(),
                }])
            })?;
            if let Some(cause) = unrepresentable_number(&serde_json::to_value(lineage)?) {
                return Err(SessionError::Validation(vec![ValidationProblem {
                    path: "/layer_id".into(),
                    code: "numeric_precision".into(),
                    message: format!(
                        "Stored terrain lineage contains {cause}; no partial or rounded lineage was returned. Ask the host to inspect the saved project before regeneration."
                    ),
                }]));
            }
        }
        Ok(lineage)
    }
}
