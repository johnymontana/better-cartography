use super::*;
use gdal::vector::{Geometry, OGRwkbGeometryType as Ty};
use roxmltree::Node;

#[derive(Default)]
struct Rows {
    data: Vec<Row>,
    blocked: Option<String>,
}
#[derive(Default)]
struct Parse {
    points: usize,
    extensions: usize,
    omitted: usize,
    waypoints: Rows,
    routes: Rows,
    tracks: Rows,
    route_points: Rows,
    track_points: Rows,
}

fn scalar(node: Node<'_, '_>, key: &str) -> Result<Option<String>> {
    let mut found = node
        .children()
        .filter(|c| c.has_tag_name((node.tag_name().namespace().unwrap_or_default(), key)));
    let Some(child) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() || child.children().any(|n| n.is_element()) {
        return Err(invalid(format!("Expected one plain GPX {key}")));
    }
    let value = child
        .children()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect::<String>();
    if value.len() > MAX_NAME {
        return Err(invalid("GPX text exceeds 4096 bytes"));
    }
    Ok(Some(value))
}

fn decimal(s: &str) -> Result<f64> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && !s.contains(['E', 'e']))
        .ok_or_else(|| invalid("Expected a finite GPX decimal"))
}

impl Parse {
    fn skipped(&mut self, node: Node<'_, '_>, known: &[&str]) -> Result<()> {
        for child in node.children().filter(|c| c.is_element()) {
            let tag = child.tag_name();
            if tag.namespace() == node.tag_name().namespace() {
                if known.contains(&tag.name()) {
                    continue;
                }
                if matches!(
                    tag.name(),
                    "wpt" | "trk" | "trkseg" | "trkpt" | "rte" | "rtept"
                ) {
                    return Err(invalid("Misplaced GPX feature, segment or point"));
                }
                if tag.name() == "extensions" {
                    continue;
                }
            }
            self.omitted += 1;
        }
        Ok(())
    }

    fn point(&mut self, node: Node<'_, '_>) -> Result<Vertex> {
        self.points += 1;
        if self.points > MAX_POINTS {
            return Err(invalid("GPX exceeds 50,000 positions"));
        }
        self.skipped(node, &["name", "ele", "time"])?;
        let value = |k: &str| {
            decimal(
                node.attribute(k)
                    .ok_or_else(|| invalid("Missing GPX longitude or latitude"))?,
            )
        };
        let xy = [value("lon")?, value("lat")?];
        if !valid_xy(xy) {
            return Err(invalid("GPX longitude or latitude outside WGS84 domain"));
        }
        let time = scalar(node, "time")?.map(|t| t.trim().to_string());
        if time.as_deref().is_some_and(|t| !valid_time(t)) {
            return Err(invalid(
                "Use GPX timestamps with an explicit UTC or numeric offset",
            ));
        }
        Ok(Vertex {
            xy,
            name: scalar(node, "name")?,
            ele_m: scalar(node, "ele")?.as_deref().map(decimal).transpose()?,
            time,
        })
    }

    fn path(&mut self, node: Node<'_, '_>, track: bool, stop: &AtomicBool) -> Result<()> {
        let (tag, pt, order) = if track {
            ("trk", "trkpt", self.tracks.data.len() + 1)
        } else {
            ("rte", "rtept", self.routes.data.len() + 1)
        };
        self.skipped(node, &["name", if track { "trkseg" } else { pt }])?;
        let id = format!("{tag}:{order}");
        let ns = node.tag_name().namespace().unwrap_or_default();
        let segments: Vec<_> = if track {
            node.children()
                .filter(|n| n.has_tag_name((ns, "trkseg")))
                .collect()
        } else {
            vec![node]
        };
        let mut lines = Geometry::empty(Ty::wkbMultiLineString)?;
        let mut metadata = vec![];
        let mut blocked = segments.is_empty();
        for (i, segment) in segments.into_iter().enumerate() {
            check(stop)?;
            if track {
                self.skipped(segment, &[pt])?;
            }
            let mut line = Geometry::empty(Ty::wkbLineString)?;
            let mut points = vec![];
            for (j, n) in segment
                .children()
                .filter(|n| n.has_tag_name((ns, pt)))
                .enumerate()
            {
                check(stop)?;
                let p = self.point(n)?;
                let entries = if track {
                    &mut self.track_points
                } else {
                    &mut self.route_points
                };
                entries.point(
                    &p,
                    format!("{id}:{}:{}", i + 1, j + 1),
                    Some((&id, i + 1, j + 1)),
                )?;
                line.add_point_2d((p.xy[0], p.xy[1]));
                points.push(p);
            }
            if points.is_empty() || points.iter().all(|p| p.xy == points[0].xy) {
                blocked = true;
            } else {
                lines.add_geometry(line)?;
            }
            metadata.push(points);
        }
        let rows = if track {
            &mut self.tracks
        } else {
            &mut self.routes
        };
        let wkb = if blocked {
            rows.blocked = Some(format!(
                "{id} has an empty or degenerate path. Choose the point layer to retain available positions."
            ));
            vec![]
        } else if track {
            lines.iso_wkb()?
        } else {
            lines.get_geometry(0).iso_wkb()?
        };
        rows.data.push(Row {
            wkb,
            fields: vec![
                Some(id),
                Some(order.to_string()),
                scalar(node, "name")?,
                Some(serde_json::to_string(&metadata).map_err(|e| invalid(e.to_string()))?),
            ],
        });
        Ok(())
    }
}

impl Rows {
    fn point(
        &mut self,
        p: &Vertex,
        id: String,
        parent: Option<(&str, usize, usize)>,
    ) -> Result<()> {
        let mut fields = vec![
            Some(id),
            Some((self.data.len() + 1).to_string()),
            p.name.clone(),
            p.ele_m.map(|v| v.to_string()),
            p.time.clone(),
        ];
        if let Some((id, segment, point)) = parent {
            fields.extend([
                Some(id.into()),
                Some(segment.to_string()),
                Some(point.to_string()),
            ]);
        }
        let mut g = Geometry::empty(Ty::wkbPoint)?;
        g.add_point_2d((p.xy[0], p.xy[1]));
        self.data.push(Row {
            wkb: g.iso_wkb()?,
            fields,
        });
        Ok(())
    }
}

// Bound nesting, namespace and attribute work before the DOM parser resolves
// namespaces. No DTD (including internal subsets), URI resolver or network.
fn check_xml(xml: &str, stop: &AtomicBool) -> Result<()> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let (mut depth, mut namespaces) = (0u32, 0usize);
    loop {
        check(stop)?;
        let event = reader.read_event().map_err(|e| invalid(e.to_string()))?;
        match &event {
            Event::Start(node) | Event::Empty(node) => {
                if depth >= 48 {
                    return Err(invalid("GPX exceeds XML depth 48"));
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
                for (i, a) in node.attributes().enumerate() {
                    if i >= 64 {
                        return Err(invalid("GPX exceeds 64 attributes per element"));
                    }
                    let a = a.map_err(|e| invalid(e.to_string()))?;
                    if a.key.as_ref().starts_with(b"xmlns") {
                        namespaces += 1;
                        if namespaces > 512 {
                            return Err(invalid("Too many GPX namespace declarations"));
                        }
                    }
                }
            }
            Event::End(_) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| invalid("Unexpected XML close"))?
            }
            Event::Decl(d) => {
                if let Some(enc) = d.encoding()
                    && !enc
                        .map_err(|e| invalid(e.to_string()))?
                        .eq_ignore_ascii_case(b"utf-8")
                {
                    return Err(invalid("Use UTF-8 GPX"));
                }
            }
            Event::DocType(_) => return Err(invalid("GPX DTDs and custom entities are disabled")),
            Event::Eof => return Ok(()),
            _ => (),
        }
    }
}

pub(in crate::local) fn inspect(
    file: &Path,
    stop: &AtomicBool,
) -> Result<Vec<(LocalLayer, Source)>> {
    let bytes = std::fs::read(file).map_err(|e| invalid(e.to_string()))?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid("GPX exceeds 8 MiB"));
    }
    let xml = std::str::from_utf8(&bytes).map_err(|_| invalid("Use UTF-8 GPX"))?;
    check_xml(xml, stop)?;
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 350_000,
        },
    )
    .map_err(|e| invalid(format!("Invalid or unsupported GPX XML: {e}")))?;
    let root = doc.root_element();
    let ns = root.tag_name().namespace();
    let version = match (ns, root.attribute("version")) {
        (Some("http://www.topografix.com/GPX/1/1"), Some("1.1")) => "1.1",
        (Some("http://www.topografix.com/GPX/1/0"), Some("1.0")) => "1.0",
        _ => {
            return Err(invalid(
                "Expected GPX 1.0 or 1.1 with its matching namespace",
            ));
        }
    };
    if root.tag_name().name() != "gpx" || root.attribute("creator").is_none() {
        return Err(invalid("Expected a GPX root with creator"));
    }
    let mut seen = Parse {
        extensions: root
            .descendants()
            .filter(|n| n.has_tag_name((ns.unwrap_or_default(), "extensions")))
            .count(),
        ..Default::default()
    };
    seen.skipped(root, &["wpt", "rte", "trk"])?;
    for node in root
        .children()
        .filter(|n| n.is_element() && n.tag_name().namespace() == ns)
    {
        check(stop)?;
        match node.tag_name().name() {
            "wpt" => {
                let point = seen.point(node)?;
                seen.waypoints.point(
                    &point,
                    format!("wpt:{}", seen.waypoints.data.len() + 1),
                    None,
                )?;
            }
            "rte" => seen.path(node, false, stop)?,
            "trk" => seen.path(node, true, stop)?,
            _ => continue,
        }
        if seen.waypoints.data.len() + seen.routes.data.len() + seen.tracks.data.len()
            > MAX_FEATURES
        {
            return Err(invalid("GPX exceeds 10,000 features"));
        }
    }
    let original = Arc::new(Original {
        bytes,
        version: version.into(),
        extensions: seen.extensions,
        omitted: seen.omitted,
    });
    let mut out = vec![];
    for (name, ty, data) in [
        ("Waypoints", "Point", seen.waypoints),
        ("Routes", "LineString", seen.routes),
        ("Tracks", "MultiLineString", seen.tracks),
        ("Route points", "Point", seen.route_points),
        ("Track points", "Point", seen.track_points),
    ] {
        if data.data.is_empty() {
            continue;
        }
        use FieldPolicy::*;
        let mut fields = vec![("gpx_id", Text), ("gpx_order", Integer), ("name", Text)];
        if ty == "Point" {
            fields.extend([("ele_m", Real), ("time", Text)]);
            if name != "Waypoints" {
                fields.extend([
                    ("gpx_parent", Text),
                    ("gpx_segment", Integer),
                    ("gpx_point", Integer),
                ]);
            }
        } else {
            fields.push(("gpx_vertices", Text));
        }
        let mut warnings = vec![
            "Elevation is optional in metres with unknown vertical datum. Time keeps its original offset. Neither is a geometry dimension.".into(),
            format!("The project archives the entire file, including unselected locations. Undo removes layers but may retain the archive. {} extension blocks and {} other metadata elements are archived only. Links remain offline.",seen.extensions,seen.omitted),
        ];
        if ty != "Point" {
            warnings.push("Keep gpx_vertices to export per-position times, names and elevations. Point layers are optional independent copies.".into());
        }
        let fields = fields
            .into_iter()
            .map(|(name, policy)| LocalField {
                name: name.into(),
                source_type: policy.sql().into(),
                suggested: Some(policy),
            })
            .collect();
        out.push((
            LocalLayer {
                index: 0,
                name: name.into(),
                driver: "GPX".into(),
                rows: data.data.len() as u64,
                geometry: Some(ty.into()),
                crs: Some("EPSG:4326".into()),
                units: Some("degrees · longitude X, latitude Y".into()),
                fields,
                bands: vec![],
                warnings,
                blocked: data.blocked,
            },
            Source::Gpx(Box::new(Table {
                original: original.clone(),
                rows: data.data,
            })),
        ));
    }
    Ok(out)
}
