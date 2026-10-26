//! Conservative committed write provenance, independent of delivered events.
use super::{ChangeFacet, ChangeSet};
use crate::LayerId;

pub const WRITE_JOURNAL_LIMIT: usize = 256;

/// A canonical atomic write footprint. `/` is a wildcard within a layer;
/// `None` + `/` covers the whole document. Prefixes match whole segments.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WriteTarget {
    pub layer_id: Option<LayerId>,
    pub path: String,
}
impl WriteTarget {
    pub fn overlaps(&self, other: &Self) -> bool {
        if (self.layer_id.is_none() && self.path == "/")
            || (other.layer_id.is_none() && other.path == "/")
        {
            return true;
        }
        if self.layer_id != other.layer_id {
            return false;
        }
        fn prefix(a: &str, b: &str) -> bool {
            a == "/" || a == b || b.strip_prefix(a).is_some_and(|tail| tail.starts_with('/'))
        }
        prefix(&self.path, &other.path) || prefix(&other.path, &self.path)
    }
    pub(super) fn from_changes(changes: &ChangeSet) -> Vec<Self> {
        let mut targets = Vec::new();
        for (layer, facets) in &changes.layers {
            for facet in facets {
                targets.push(Self {
                    layer_id: Some(*layer),
                    path: match facet {
                        ChangeFacet::Style => "/style",
                        ChangeFacet::Labels => "/labels",
                        ChangeFacet::Terrain => "/terrain",
                        _ => "/",
                    }
                    .into(),
                });
            }
        }
        for facet in &changes.document {
            targets.push(Self {
                layer_id: None,
                path: match facet {
                    ChangeFacet::View => "/view",
                    ChangeFacet::Page => "/pages",
                    _ => "/",
                }
                .into(),
            });
        }
        if targets.is_empty() {
            targets.push(Self {
                layer_id: None,
                path: "/".into(),
            });
        }
        Self::canonical(targets)
    }
    pub(super) fn canonical(mut targets: Vec<Self>) -> Vec<Self> {
        // An unfamiliar or unbounded footprint is unknown, never proof of no write.
        if targets.is_empty() || targets.len() > 4096 {
            return vec![Self {
                layer_id: None,
                path: "/".into(),
            }];
        }
        for target in &mut targets {
            if !target.path.starts_with('/')
                || target.path.len() > 1024
                || target.path.contains("//")
                || target.path.ends_with('/') && target.path != "/"
                || target
                    .path
                    .split('/')
                    .any(|part| matches!(part, "." | ".."))
            {
                target.path = "/".into();
            }
        }
        targets.sort();
        targets.dedup();
        targets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn write_target_prefixes_are_segment_aware_and_unknown_is_conservative() {
        let layer = Some(LayerId::new());
        let target = |path: &str| WriteTarget {
            layer_id: layer,
            path: path.into(),
        };
        assert!(target("/labels").overlaps(&target("/labels/1")));
        assert!(!target("/labels/1").overlaps(&target("/labels/10")));
        assert!(!target("/style").overlaps(&target("/name")));
        assert!(
            WriteTarget {
                layer_id: None,
                path: "/".into()
            }
            .overlaps(&target("/style"))
        );
        assert_eq!(
            WriteTarget::canonical(vec![target("unsafe")]),
            vec![target("/")]
        );
        // Page edits write `/pages` of the document, which a view edit
        // does not overlap and a whole-document write does.
        let pages = WriteTarget::from_changes(&ChangeSet::document(ChangeFacet::Page));
        assert_eq!(
            pages,
            [WriteTarget {
                layer_id: None,
                path: "/pages".into()
            }]
        );
        let view = WriteTarget::from_changes(&ChangeSet::document(ChangeFacet::View));
        assert!(!pages[0].overlaps(&view[0]));
        assert!(pages[0].overlaps(&WriteTarget {
            layer_id: None,
            path: "/".into()
        }));
    }
}
