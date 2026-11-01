//! The internal PDF/X-4 checklist (#899, ADR 0016 appendix) over
//! `qpdf --json`: the structural requirements of ISO 15930-7:2010 that the
//! PDF writer claims to meet, checked on the file it wrote.
//!
//! This is not a PDF/X validator. It checks the requirements listed in the
//! ADR's appendix, by the ids there (`X4-01` …), from qpdf's parse of the
//! file: what a preflight tool (callas pdfToolbox, owner decision D-2) also
//! checks, and much it does not. It is the gate that a deliberately broken
//! file fails for the intended reason, and that a corpus file meets the
//! requirements the ADR lists; it is no PDF/X conformance claim.
//!
//! [`check_bytes`] and [`check_file`] return `None` where `qpdf` is not
//! installed, so a test that uses them prints `skipped …` and passes there.
//! Nothing here touches the network.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use base64::Engine as _;
use serde_json::{Map, Value};

/// One requirement of the checklist and what the file showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `X4-01` …, the ADR appendix's id.
    pub id: &'static str,
    pub requirement: &'static str,
    pub ok: bool,
    /// What failed, or what was seen.
    pub detail: String,
}

/// Every finding of one file, in checklist order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.findings.iter().all(|f| f.ok)
    }

    /// The ids of the requirements the file fails.
    pub fn failed(&self) -> BTreeSet<&'static str> {
        (self.findings.iter())
            .filter(|f| !f.ok)
            .map(|f| f.id)
            .collect()
    }

    /// One line a finding: `PASS X4-01 … — detail`.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for f in &self.findings {
            let mark = if f.ok { "PASS" } else { "FAIL" };
            out.push_str(&format!(
                "{mark} {} {} — {}\n",
                f.id, f.requirement, f.detail
            ));
        }
        out
    }
}

/// The version of the installed qpdf, or `None` without one.
pub fn qpdf_version() -> Option<String> {
    let out = Command::new("qpdf").arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    Some(text.lines().next().unwrap_or("qpdf").trim().to_string())
}

/// The checklist on the PDF at `path`; `None` without qpdf. Panics when
/// qpdf cannot read the file at all, which is no PDF.
pub fn check_file(path: &Path) -> Option<Report> {
    qpdf_version()?;
    let out = Command::new("qpdf")
        .args([
            "--json",
            "--json-stream-data=inline",
            "--decode-level=generalized",
        ])
        .arg(path)
        .output()
        .expect("qpdf runs");
    // Exit code 3 is "warnings"; the JSON is still written.
    assert!(
        matches!(out.status.code(), Some(0 | 3)),
        "qpdf cannot read {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).expect("qpdf writes JSON");
    Some(check_json(&json))
}

/// [`check_file`] on `pdf`, written to a temporary file.
pub fn check_bytes(pdf: &[u8]) -> Option<Report> {
    qpdf_version()?;
    let dir = std::env::temp_dir().join(format!(
        "carto-pdfx-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("a temporary directory");
    let file = dir.join("checked.pdf");
    std::fs::write(&file, pdf).expect("the PDF is written");
    let report = check_file(&file);
    let _ = std::fs::remove_dir_all(&dir);
    report
}

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The objects of qpdf's JSON v2, by `"N 0 R"`, and the trailer.
struct Doc<'a> {
    objects: &'a Map<String, Value>,
    pdf_version: String,
}

impl<'a> Doc<'a> {
    fn new(json: &'a Value) -> Doc<'a> {
        let qpdf = json["qpdf"].as_array().expect("qpdf JSON v2");
        Doc {
            objects: qpdf[1].as_object().expect("the objects"),
            pdf_version: qpdf[0]["pdfversion"].as_str().unwrap_or("").to_string(),
        }
    }

    /// The object `r` (`"N 0 R"`) as its value or its stream.
    fn object(&self, r: &str) -> Option<&'a Value> {
        self.objects.get(&format!("obj:{r}"))
    }

    fn trailer(&self) -> &'a Value {
        &self.objects["trailer"]["value"]
    }

    /// `v` with a reference followed to its value (a stream's dictionary).
    fn deref(&self, v: &'a Value) -> &'a Value {
        match v.as_str().filter(|s| s.ends_with(" R")) {
            Some(r) => match self.object(r) {
                Some(o) if o.get("stream").is_some() => &o["stream"]["dict"],
                Some(o) => &o["value"],
                None => &Value::Null,
            },
            None => v,
        }
    }

    /// The decoded data of stream `r`.
    fn stream_data(&self, r: &str) -> Option<Vec<u8>> {
        let data = self.object(r)?["stream"]["data"].as_str()?;
        base64::engine::general_purpose::STANDARD.decode(data).ok()
    }

    /// Every stream's id and dictionary.
    fn streams(&self) -> impl Iterator<Item = (&'a str, &'a Value)> {
        self.objects.iter().filter_map(|(k, v)| {
            let id = k.strip_prefix("obj:")?;
            v.get("stream").map(|s| (id, &s["dict"]))
        })
    }
}

/// A qpdf JSON string as text: `u:…` is text, `b:…` hex bytes.
fn text(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    if let Some(t) = s.strip_prefix("u:") {
        return Some(t.to_string());
    }
    let hex = s.strip_prefix("b:")?;
    let bytes: Vec<u8> = (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
        .collect();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn numbers(v: &Value) -> Option<[f64; 4]> {
    let a = v.as_array()?;
    if a.len() != 4 {
        return None;
    }
    let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
    let [x0, y0, x1, y1] = <[f64; 4]>::try_from(n).ok()?;
    Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
}

fn inside(inner: [f64; 4], outer: [f64; 4]) -> bool {
    const EPS: f64 = 1e-3;
    inner[0] >= outer[0] - EPS
        && inner[1] >= outer[1] - EPS
        && inner[2] <= outer[2] + EPS
        && inner[3] <= outer[3] + EPS
}

/// The `D:YYYYMMDDHHmmSS…` date as XMP's `YYYY-MM-DDTHH:MM:SS`, its zone
/// `Z` (or `+00:00`) kept as `Z`.
fn pdf_date_as_xmp(date: &str) -> Option<String> {
    let d = date.strip_prefix("D:")?;
    if d.len() < 14 || !d[..14].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let zone = match &d[14..] {
        "Z" | "+00'00'" | "+00'00" | "Z00'00'" => "Z",
        other => other,
    };
    Some(format!(
        "{}-{}-{}T{}:{}:{}{zone}",
        &d[0..4],
        &d[4..6],
        &d[6..8],
        &d[8..10],
        &d[10..12],
        &d[12..14]
    ))
}

/// The text of XMP element `<tag>…</tag>`, the first `rdf:li` in it for a
/// language alternative.
fn xmp_value(xmp: &str, tag: &str) -> Option<String> {
    let open = xmp.find(&format!("<{tag}>"))? + tag.len() + 2;
    let close = open + xmp[open..].find(&format!("</{tag}>"))?;
    let mut inner = &xmp[open..close];
    if let Some(li) = inner.find("<rdf:li") {
        let start = li + inner[li..].find('>')? + 1;
        let end = start + inner[start..].find("</rdf:li>")?;
        inner = &inner[start..end];
    }
    Some(
        inner
            .trim()
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// Every name used as a value anywhere under `v`, skipping an ICC stream's
/// `/Alternate` (a fallback for readers without ICC, not a use).
fn names_in<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) if s.starts_with('/') => out.push(s),
        Value::Array(a) => a.iter().for_each(|x| names_in(x, out)),
        Value::Object(m) => {
            let icc = m.contains_key("/N");
            for (k, x) in m {
                if !(icc && k == "/Alternate") {
                    names_in(x, out);
                }
            }
        }
        _ => {}
    }
}

/// The colour operators of a content stream: `rg`/`RG` (DeviceRGB) and
/// `k`/`K` (DeviceCMYK), by whitespace-separated token. The writer shows
/// text as hex strings, so no string can hold such a token.
fn device_operators(data: &[u8]) -> BTreeSet<String> {
    String::from_utf8_lossy(data)
        .split_ascii_whitespace()
        .filter(|t| matches!(*t, "rg" | "RG" | "k" | "K"))
        .map(str::to_string)
        .collect()
}

/// The checklist on qpdf's JSON v2 of a file.
pub fn check_json(json: &Value) -> Report {
    let doc = Doc::new(json);
    let mut findings = Vec::new();
    let mut add = |id, requirement, ok: bool, detail: String| {
        findings.push(Finding {
            id,
            requirement,
            ok,
            detail,
        })
    };
    let trailer = doc.trailer();
    let catalog = doc.deref(&trailer["/Root"]);
    let info = doc.deref(&trailer["/Info"]);

    // X4-01: PDF 1.6.
    let v = &doc.pdf_version;
    add(
        "X4-01",
        "the file is PDF 1.6 or earlier (PDF/X-4 is based on PDF 1.6)",
        !v.is_empty() && v.as_str() <= "1.6",
        format!("header version {v}"),
    );

    // X4-02: no encryption.
    let encrypted = trailer.get("/Encrypt").is_some();
    add(
        "X4-02",
        "the file is not encrypted",
        !encrypted,
        if encrypted {
            "/Encrypt present"
        } else {
            "no /Encrypt"
        }
        .into(),
    );

    // X4-03: a file identifier.
    let id = trailer["/ID"].as_array();
    let id_ok = id.is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_string));
    add(
        "X4-03",
        "the trailer has an /ID of two strings",
        id_ok,
        if id_ok { "present" } else { "missing" }.into(),
    );

    // X4-04: the document information's PDF/X keys.
    let version = text(&info["/GTS_PDFXVersion"]);
    let title = text(&info["/Title"]).filter(|t| !t.is_empty());
    let created = text(&info["/CreationDate"]);
    let modified = text(&info["/ModDate"]);
    let trapped = info["/Trapped"].as_str();
    let mut missing = Vec::new();
    if !version.as_deref().is_some_and(|v| v.starts_with("PDF/X-4")) {
        missing.push("/GTS_PDFXVersion (PDF/X-4)");
    }
    if title.is_none() {
        missing.push("/Title");
    }
    if created.is_none() {
        missing.push("/CreationDate");
    }
    if modified.is_none() {
        missing.push("/ModDate");
    }
    if !matches!(trapped, Some("/True" | "/False")) {
        missing.push("/Trapped /True or /False");
    }
    add(
        "X4-04",
        "the document information has /GTS_PDFXVersion PDF/X-4, /Title, /CreationDate, /ModDate and /Trapped True or False",
        missing.is_empty(),
        if missing.is_empty() {
            format!(
                "{} “{}”, trapped {}",
                version.unwrap_or_default(),
                title.clone().unwrap_or_default(),
                trapped.unwrap_or_default()
            )
        } else {
            format!("missing {}", missing.join(", "))
        },
    );

    // X4-05: XMP metadata with the PDF/X keys.
    let metadata_ref = catalog["/Metadata"].as_str();
    let metadata_dict = doc.deref(&catalog["/Metadata"]);
    let xmp = metadata_ref
        .and_then(|r| doc.stream_data(r))
        .map(|b| String::from_utf8_lossy(&b).into_owned());
    let mut problems = Vec::new();
    match &xmp {
        None => problems.push("no /Metadata stream in the catalog".to_string()),
        Some(xmp) => {
            if metadata_dict["/Type"] != "/Metadata" || metadata_dict["/Subtype"] != "/XML" {
                problems.push("not /Type /Metadata /Subtype /XML".into());
            }
            if metadata_dict.get("/Filter").is_some() {
                problems.push("filtered".into());
            }
            for tag in [
                "pdfxid:GTS_PDFXVersion",
                "xmp:CreateDate",
                "xmp:ModifyDate",
                "dc:title",
                "pdf:Trapped",
                "xmpMM:DocumentID",
                "xmpMM:VersionID",
                "xmpMM:RenditionClass",
            ] {
                if xmp_value(xmp, tag).is_none_or(|v| v.is_empty()) {
                    problems.push(format!("no {tag}"));
                }
            }
            if xmp_value(xmp, "pdfxid:GTS_PDFXVersion").as_deref() != Some("PDF/X-4") {
                problems.push("pdfxid:GTS_PDFXVersion is not PDF/X-4".into());
            }
        }
    }
    add(
        "X4-05",
        "the catalog has uncompressed XMP metadata with pdfxid:GTS_PDFXVersion PDF/X-4, xmp:CreateDate, xmp:ModifyDate, dc:title, pdf:Trapped and xmpMM:DocumentID, VersionID and RenditionClass",
        problems.is_empty(),
        if problems.is_empty() {
            "present".into()
        } else {
            problems.join("; ")
        },
    );

    // X4-06: the document information and the XMP agree.
    let mut problems = Vec::new();
    if let Some(xmp) = &xmp {
        let pairs = [
            (
                "/CreationDate",
                created.as_deref().and_then(pdf_date_as_xmp),
                "xmp:CreateDate",
            ),
            (
                "/ModDate",
                modified.as_deref().and_then(pdf_date_as_xmp),
                "xmp:ModifyDate",
            ),
            ("/Title", title.clone(), "dc:title"),
            (
                "/Trapped",
                trapped.map(|t| t.trim_start_matches('/').to_string()),
                "pdf:Trapped",
            ),
        ];
        for (key, info_value, tag) in pairs {
            let xmp_value = xmp_value(xmp, tag).map(|v| v.replace("+00:00", "Z"));
            if info_value != xmp_value {
                problems.push(format!("{key} {info_value:?} ≠ {tag} {xmp_value:?}"));
            }
        }
    } else {
        problems.push("no XMP".into());
    }
    add(
        "X4-06",
        "the document information's dates, title and trapping equal the XMP's",
        problems.is_empty(),
        if problems.is_empty() {
            "equal".into()
        } else {
            problems.join("; ")
        },
    );

    // X4-07: one GTS_PDFX output intent with an embedded output profile.
    let intents: Vec<&Value> = (catalog["/OutputIntents"].as_array().into_iter().flatten())
        .map(|v| doc.deref(v))
        .filter(|v| v["/S"] == "/GTS_PDFX")
        .collect();
    let mut intent_space = None;
    let detail = match intents.as_slice() {
        [] => Err("no /GTS_PDFX output intent in the catalog".to_string()),
        [intent] => (|| {
            text(&intent["/OutputConditionIdentifier"])
                .filter(|t| !t.is_empty())
                .ok_or("no /OutputConditionIdentifier")?;
            let r = intent["/DestOutputProfile"]
                .as_str()
                .ok_or("no embedded /DestOutputProfile")?;
            let dict = doc.deref(&intent["/DestOutputProfile"]);
            let icc = doc
                .stream_data(r)
                .ok_or("the profile stream cannot be read")?;
            if icc.len() < 128 || &icc[36..40] != b"acsp" {
                return Err("the profile is not an ICC profile".to_string());
            }
            if &icc[12..16] != b"prtr" {
                return Err(format!(
                    "the profile's class is {:?}, not prtr",
                    String::from_utf8_lossy(&icc[12..16])
                ));
            }
            let n = match &icc[16..20] {
                b"CMYK" => 4,
                b"RGB " => 3,
                other => {
                    return Err(format!(
                        "the profile's colour space is {:?}",
                        String::from_utf8_lossy(other)
                    ));
                }
            };
            if dict["/N"].as_i64() != Some(n) {
                return Err(format!("/N {} for a {n}-component profile", dict["/N"]));
            }
            intent_space = Some(n);
            Ok(format!(
                "“{}”, {} ICC, {} bytes",
                text(&intent["/OutputConditionIdentifier"]).unwrap_or_default(),
                if n == 4 { "CMYK" } else { "RGB" },
                icc.len()
            ))
        })(),
        _ => Err(format!("{} GTS_PDFX output intents", intents.len())),
    };
    add(
        "X4-07",
        "the catalog has one /GTS_PDFX output intent with /OutputConditionIdentifier and an embedded 'prtr' CMYK or RGB /DestOutputProfile whose /N matches",
        detail.is_ok(),
        detail.unwrap_or_else(|e| e),
    );

    // X4-08: page boxes.
    let pages: Vec<&str> = (json["pages"].as_array().into_iter().flatten())
        .filter_map(|p| p["object"].as_str())
        .collect();
    let mut problems = Vec::new();
    for (i, r) in pages.iter().enumerate() {
        let page = doc.object(r).map(|o| &o["value"]).unwrap_or(&Value::Null);
        // A box a page inherits from its tree.
        let inherited = |key: &str| {
            let mut node = page;
            for _ in 0..32 {
                if let Some(b) = numbers(doc.deref(&node[key])) {
                    return Some(b);
                }
                node = doc.deref(&node["/Parent"]);
                if node.is_null() {
                    break;
                }
            }
            None
        };
        let n = i + 1;
        let Some(media) = inherited("/MediaBox") else {
            problems.push(format!("page {n}: no /MediaBox"));
            continue;
        };
        let Some(trim) = numbers(doc.deref(&page["/TrimBox"])) else {
            problems.push(format!("page {n}: no /TrimBox"));
            continue;
        };
        if page.get("/ArtBox").is_some() {
            problems.push(format!("page {n}: /ArtBox beside /TrimBox"));
        }
        let bleed = numbers(doc.deref(&page["/BleedBox"])).unwrap_or(media);
        if !inside(bleed, media) {
            problems.push(format!(
                "page {n}: /BleedBox {bleed:?} outside /MediaBox {media:?}"
            ));
        }
        if !inside(trim, bleed) {
            problems.push(format!(
                "page {n}: /TrimBox {trim:?} outside /BleedBox {bleed:?}"
            ));
        }
    }
    add(
        "X4-08",
        "every page has a /MediaBox and a /TrimBox, no /ArtBox, and TrimBox inside BleedBox inside MediaBox",
        problems.is_empty() && !pages.is_empty(),
        if problems.is_empty() {
            format!("{} page(s)", pages.len())
        } else {
            problems.join("; ")
        },
    );

    // X4-09: every font embedded.
    let mut problems = Vec::new();
    let mut fonts = 0;
    for (k, o) in doc.objects {
        let v = &o["value"];
        if v["/Type"] != "/Font" || v["/Subtype"] == "/Type3" || v["/Subtype"] == "/Type0" {
            continue;
        }
        fonts += 1;
        let d = doc.deref(&v["/FontDescriptor"]);
        let name = v["/BaseFont"].as_str().unwrap_or(k);
        if !["/FontFile", "/FontFile2", "/FontFile3"]
            .iter()
            .any(|f| d[*f].is_string())
        {
            problems.push(format!("{name} is not embedded"));
        }
    }
    add(
        "X4-09",
        "every font (each Type0 font's descendant) has an embedded font program",
        problems.is_empty(),
        if problems.is_empty() {
            format!("{fonts} font(s) embedded")
        } else {
            problems.join("; ")
        },
    );

    // X4-10: colour spaces the output intent allows.
    let mut used = BTreeSet::new();
    for (k, o) in doc.objects {
        if k == "trailer" {
            continue;
        }
        let mut names = Vec::new();
        if let Some(v) = o.get("value") {
            names_in(v, &mut names);
        }
        if let Some(s) = o.get("stream") {
            names_in(&s["dict"], &mut names);
        }
        for n in names {
            if matches!(n, "/DeviceRGB" | "/DeviceCMYK" | "/Separation" | "/DeviceN") {
                used.insert(n.to_string());
            }
        }
    }
    for (id, dict) in doc.streams() {
        let content = dict["/Subtype"] == "/Form"
            || dict["/PatternType"].as_i64() == Some(1)
            || pages.iter().any(|p| {
                let page = doc.object(p).map(|o| &o["value"]).unwrap_or(&Value::Null);
                let c = &page["/Contents"];
                c.as_str() == Some(id)
                    || c.as_array()
                        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(id)))
            });
        if content && let Some(data) = doc.stream_data(id) {
            for op in device_operators(&data) {
                used.insert(match op.as_str() {
                    "rg" | "RG" => "/DeviceRGB (rg, RG)".to_string(),
                    _ => "/DeviceCMYK (k, K)".to_string(),
                });
            }
        }
    }
    let forbidden: Vec<&String> = used
        .iter()
        .filter(|u| match intent_space {
            Some(4) => u.starts_with("/DeviceRGB"),
            Some(_) => {
                u.starts_with("/DeviceCMYK")
                    || u.as_str() == "/Separation"
                    || u.as_str() == "/DeviceN"
            }
            None => false,
        })
        .collect();
    add(
        "X4-10",
        "no device colour the output intent does not define: no DeviceRGB under a CMYK intent; no DeviceCMYK, Separation or DeviceN under an RGB one",
        forbidden.is_empty(),
        match intent_space {
            // X4-07 fails then; this one has nothing to check against.
            None => "not checked: no output intent (X4-07)".into(),
            Some(_) if forbidden.is_empty() => format!(
                "device spaces used: {}",
                if used.is_empty() {
                    "none".to_string()
                } else {
                    used.iter().cloned().collect::<Vec<_>>().join(", ")
                }
            ),
            Some(_) => format!(
                "uses {}",
                forbidden
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        },
    );

    // X4-11: optional content configurations are named, without /AS.
    let props = doc.deref(&catalog["/OCProperties"]);
    let detail = if props.is_null() {
        Ok("no optional content".to_string())
    } else {
        let configs: Vec<&Value> = std::iter::once(doc.deref(&props["/D"]))
            .chain((props["/Configs"].as_array().into_iter().flatten()).map(|c| doc.deref(c)))
            .collect();
        if configs
            .iter()
            .any(|c| !text(&c["/Name"]).is_some_and(|n| !n.is_empty()))
        {
            Err("a configuration has no /Name".to_string())
        } else if configs.iter().any(|c| c.get("/AS").is_some()) {
            Err("a configuration has /AS".to_string())
        } else {
            Ok(format!(
                "{} configuration(s), {} group(s)",
                configs.len(),
                props["/OCGs"].as_array().map_or(0, Vec::len)
            ))
        }
    };
    add(
        "X4-11",
        "every optional content configuration has a /Name and no /AS",
        detail.is_ok(),
        detail.unwrap_or_else(|e| e),
    );

    // X4-12: no image interpolation.
    let interpolated = doc
        .streams()
        .filter(|(_, d)| d["/Subtype"] == "/Image" && d["/Interpolate"] == true)
        .count();
    add(
        "X4-12",
        "no image has /Interpolate true",
        interpolated == 0,
        format!("{interpolated} interpolated image(s)"),
    );

    Report { findings }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_dates_read_as_xmp_dates() {
        assert_eq!(
            pdf_date_as_xmp("D:20261101120304Z").as_deref(),
            Some("2026-11-01T12:03:04Z")
        );
        assert_eq!(pdf_date_as_xmp("D:2026"), None);
    }

    #[test]
    fn xmp_values_read_language_alternatives_and_entities() {
        let xmp = "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">A &amp; B</rdf:li></rdf:Alt></dc:title><pdf:Trapped>False</pdf:Trapped>";
        assert_eq!(xmp_value(xmp, "dc:title").as_deref(), Some("A & B"));
        assert_eq!(xmp_value(xmp, "pdf:Trapped").as_deref(), Some("False"));
        assert_eq!(xmp_value(xmp, "xmp:CreateDate"), None);
    }

    #[test]
    fn colour_operators_are_whole_tokens() {
        let ops = device_operators(b"q 1 0 0 rg 0 0 m /CS3 cs 0.5 scn <006b> Tj 1 K Q");
        assert_eq!(
            ops.into_iter().collect::<Vec<_>>(),
            vec!["K".to_string(), "rg".to_string()]
        );
    }
}
