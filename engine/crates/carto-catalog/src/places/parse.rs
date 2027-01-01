//! Publisher layouts: USGS DomesticNames (including the older state
//! header) and https://download.geonames.org/export/dump/readme.txt.
use super::*;

pub(super) fn iso_date(s: &str) -> bool {
    let [y, m, d] = s.as_bytes().split(|c| *c == b'-').collect::<Vec<_>>()[..] else {
        return false;
    };
    if y.len() != 4
        || m.len() != 2
        || d.len() != 2
        || !y.iter().chain(m).chain(d).all(u8::is_ascii_digit)
    {
        return false;
    }
    let year = s[..4].parse::<u32>().unwrap_or_default();
    let day = s[8..].parse::<u32>().unwrap_or_default();
    let last = match m {
        b"01" | b"03" | b"05" | b"07" | b"08" | b"10" | b"12" => 31,
        b"04" | b"06" | b"09" | b"11" => 30,
        b"02"
            if year.is_multiple_of(400)
                || (year.is_multiple_of(4) && !year.is_multiple_of(100)) =>
        {
            29
        }
        b"02" => 28,
        _ => 0,
    };
    year > 0 && (1..=last).contains(&day)
}

fn revision(s: &str) -> Result<Option<String>> {
    if s.is_empty() {
        return Ok(None);
    }
    let mut parts = s.split('/');
    let text = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(m), Some(d), Some(y), None) => format!("{y}-{m:0>2}-{d:0>2}"),
        _ => s.into(),
    };
    iso_date(&text).then_some(Some(text)).ok_or(MALFORMED)
}

fn number(s: &str) -> Result<&str> {
    if s.len() > 12 || s.starts_with('0') || s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(MALFORMED);
    }
    Ok(s)
}

fn clean(s: &str, max: usize) -> Result<&str> {
    if s.len() > max
        || s.chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err(MALFORMED);
    }
    Ok(s)
}

fn spelling(text: &str, status: &str) -> Result<PlaceSpelling> {
    let text = clean(text.trim(), 1600)?;
    if text.is_empty() {
        return Err(MALFORMED);
    }
    Ok(PlaceSpelling {
        text: text.into(),
        script: script(text),
        status: status.into(),
        language: None,
        alternate_id: None,
        used_from: None,
        used_to: None,
    })
}

fn coordinates(lat: &str, lon: &str) -> Result<(f64, f64)> {
    let lat = lat.parse::<f64>().map_err(|_| MALFORMED)?;
    let lon = lon.parse::<f64>().map_err(|_| MALFORMED)?;
    if !(-90. ..=90.).contains(&lat) || !(-180. ..=180.).contains(&lon) {
        return Err(MALFORMED);
    }
    Ok((lat, lon))
}

fn jurisdiction(parts: &[&str]) -> Result<String> {
    let text = parts
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    if text.is_empty() {
        return Ok("Unknown".into());
    }
    Ok(clean(&text, 240)?.to_owned())
}

fn gnis(header: &[String], f: &[&str], edition: &str) -> Result<Record> {
    let field = |key: &str| {
        header
            .iter()
            .position(|v| v == key)
            .map(|i| f[i])
            .ok_or(MALFORMED)
    };
    let (latitude, longitude) = coordinates(field("prim_lat_dec")?, field("prim_long_dec")?)?;
    let state = field("state_name").or_else(|_| field("state_alpha"))?;
    let title = field("feature_name")?;
    let historical = title.to_ascii_lowercase().ends_with("(historical)");
    let edited = field("date_edited")?;
    Ok(Record {
        candidate: PlaceCandidate {
            source_id: format!("gnis:{}", number(field("feature_id")?)?),
            feature_class: clean(field("feature_class")?, 80)?.into(),
            jurisdiction: jurisdiction(&["US", state, field("county_name")?])?,
            revision: revision(if edited.is_empty() {
                field("date_created")?
            } else {
                edited
            })?,
            edition: edition.into(),
        },
        format: PlaceFormat::Gnis,
        latitude,
        longitude,
        names: vec![spelling(
            title,
            if historical { "historical" } else { "official" },
        )?],
    })
}

fn geonames(f: &[&str], edition: &str) -> Result<Record> {
    if f.len() != 19 {
        return Err(MALFORMED);
    }
    let (latitude, longitude) = coordinates(f[4], f[5])?;
    let mut names = vec![spelling(f[1], "primary")?];
    for alias in std::iter::once(f[2]).chain(f[3].split(',')) {
        if names.len() >= MAX_PER_PLACE {
            return Err(LIMIT);
        }
        if !alias.trim().is_empty() && !names.iter().any(|v| v.text == alias.trim()) {
            names.push(spelling(
                alias,
                if alias == f[2] { "ASCII" } else { "alternate" },
            )?);
        }
    }
    Ok(Record {
        candidate: PlaceCandidate {
            source_id: format!("geonames:{}", number(f[0])?),
            feature_class: format!("{}.{}", clean(f[6], 1)?, clean(f[7], 10)?),
            jurisdiction: jurisdiction(&[f[8], f[10], f[11], f[12], f[13]])?,
            edition: edition.into(),
            revision: revision(f[18])?,
        },
        format: PlaceFormat::Geonames,
        latitude,
        longitude,
        names,
    })
}

fn append_alias(index: &mut PlaceIndex, f: &[&str], edition: &str) -> Result<bool> {
    if f.len() != 10 || !f[4..8].iter().all(|v| matches!(*v, "1" | "0" | "")) {
        return Err(MALFORMED);
    }
    let id = format!("geonames:{}", number(f[1])?);
    let Some(&i) = index.ids.get(&id) else {
        return Ok(false);
    };
    if matches!(f[2], "post" | "iata" | "icao" | "faac" | "link" | "wkdt") {
        return Ok(false);
    }
    let row = &mut index.records[i];
    if row.candidate.edition != edition {
        return Err("GeoNames places and aliases must use the same edition.");
    }
    if row.names.len() >= MAX_PER_PLACE {
        return Err(LIMIT);
    }
    let mut flags = Vec::new();
    for (v, label) in f[4..8]
        .iter()
        .zip(["preferred", "short", "colloquial", "historical"])
    {
        if *v == "1" {
            flags.push(label);
        }
    }
    if flags.is_empty() {
        flags.push("alternate");
    }
    let mut name = spelling(f[3], &flags.join(", "))?;
    name.alternate_id = Some(number(f[0])?.into());
    for (field, s) in [
        (&mut name.language, f[2]),
        (&mut name.used_from, f[8]),
        (&mut name.used_to, f[9]),
    ] {
        if !s.is_empty() {
            *field = Some(clean(s, 40)?.into());
        }
    }
    row.names.push(name);
    Ok(true)
}

pub(super) fn append(
    index: &mut PlaceIndex,
    names: &mut usize,
    source: &mut PlaceSource,
    text: &str,
) -> Result<()> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|s| !s.is_empty());
    let mut header = Vec::new();
    if source.format == PlaceFormat::Gnis {
        let line = lines.next().ok_or(MALFORMED)?;
        if line.len() > 2048 {
            return Err(MALFORMED);
        }
        for column in line.split('|') {
            let key = column.trim().to_ascii_lowercase();
            if header.contains(&key) {
                return Err(MALFORMED);
            }
            header.push(key);
        }
    }
    for line in lines {
        if line.len() > 65536 || line.contains('\0') {
            return Err(MALFORMED);
        }
        let row = match source.format {
            PlaceFormat::Gnis => {
                let fields = line.split('|').map(str::trim).collect::<Vec<_>>();
                if fields.len() != header.len() {
                    return Err(MALFORMED);
                }
                gnis(&header, &fields, &source.edition)?
            }
            PlaceFormat::Geonames => {
                geonames(&line.split('\t').collect::<Vec<_>>(), &source.edition)?
            }
            PlaceFormat::GeonamesAliases => {
                if append_alias(
                    index,
                    &line.split('\t').collect::<Vec<_>>(),
                    &source.edition,
                )? {
                    *names += 1;
                    if *names > MAX_NAMES {
                        return Err(LIMIT);
                    }
                    source.indexed += 1;
                } else {
                    source.skipped += 1;
                }
                continue;
            }
        };
        *names += row.names.len();
        if *names > MAX_NAMES || index.records.len() >= MAX_PLACES {
            return Err(LIMIT);
        }
        if index
            .ids
            .insert(row.candidate.source_id.clone(), index.records.len())
            .is_some()
        {
            return Err("Duplicate publisher ID. Choose non-overlapping place extracts.");
        }
        index.records.push(row);
        source.indexed += 1;
    }
    Ok(())
}
