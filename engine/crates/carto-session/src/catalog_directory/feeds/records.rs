use super::*;

fn publisher(props: &Value) -> String {
    let contacts = props["contacts"].as_array().into_iter().flatten().take(32);
    // Only expose the organisation. Names, phones and email addresses
    // from a point of contact are not publisher identities.
    let organization = contacts
        .filter_map(|c| {
            let name = bounded(c["organization"].as_str()?, 96)?;
            let authoritative = c["roles"]
                .as_array()
                .is_some_and(|roles| roles.iter().any(|v| v == "publisher"));
            Some((authoritative, name))
        })
        .max_by_key(|(publisher, _)| *publisher);
    props["publisher"]
        .as_str()
        .and_then(|s| bounded(s, 96))
        .or_else(|| organization.map(|(_, name)| name))
        .unwrap_or_else(|| UNKNOWN.into())
}

fn record(v: &Value, now: u64, partial: &mut bool) -> Option<PublicRecord> {
    let portal = Portal::OgcRecords;
    let publisher_id = stable_id(&v["id"])?;
    let props = &v["properties"];
    if v["type"] != "Feature"
        || !v["conformsTo"].as_array()?.iter().any(|entry| {
            entry
                .as_str()
                .is_some_and(|s| s.ends_with("/ogcapi-records-1/1.0/conf/record-core"))
        })
    {
        return None;
    }
    let edition = props["updated"]
        .as_str()
        .and_then(|s| bounded(s, 40))
        .unwrap_or_else(|| UNKNOWN.into());
    let publisher = publisher(props);
    let terms = props["license"]
        .as_str()
        .and_then(rights)
        .unwrap_or_else(|| TERMS.into());
    let id = sha256_hex(
        format!(
            "{}\n{publisher_id}\n{publisher}\n{edition}\n{terms}",
            portal.host()
        )
        .as_bytes(),
    );
    let mut titles = BTreeMap::new();
    let lang = &props["language"];
    let primary = lang["code"]
        .as_str()
        .or_else(|| lang.as_str())
        .and_then(language);
    if let Some(map) = props["title"].as_object() {
        *partial |= map.len() > MAX_LANGUAGES;
        for (code, title) in map.iter().take(MAX_LANGUAGES) {
            if let (Some(l), Some(t)) =
                (language(code), title.as_str().and_then(|t| bounded(t, 128)))
            {
                titles.insert(l, t);
            }
        }
    }
    let title = props["title"]
        .as_str()
        .and_then(|s| bounded(s, 128))
        .or_else(|| primary.as_ref().and_then(|l| titles.get(l).cloned()))
        .or_else(|| titles.values().next().cloned())
        .unwrap_or_else(|| publisher_id.into());
    if let Some(code) = primary {
        titles.entry(code).or_insert_with(|| title.clone());
    }
    let languages = titles.keys().cloned().collect();
    let mut out = PublicRecord {
        id,
        portal,
        publisher_id: publisher_id.into(),
        publisher,
        title,
        titles,
        languages,
        description: props["description"].as_str().and_then(|s| bounded(s, 240)),
        edition,
        terms,
        distributions: vec![],
        retrieved_at: now,
        stale: false,
    };
    let links = v["links"].as_array().map_or(&[][..], Vec::as_slice);
    *partial |= links.len() > 128;
    for link in links.iter().take(128) {
        let rel = link["rel"].as_str().unwrap_or_default();
        let mime = link["type"].as_str().unwrap_or_default();
        let kind = match (rel, mime) {
            ("service" | "service-desc" | "service-doc", _)
            | ("item", "OGC:WMS" | "OGC:WFS" | "OGC:WMTS") => DistributionKind::Service,
            ("data" | "enclosure" | "download", _) | ("item", "download") => DistributionKind::File,
            ("item", "landingpage") => DistributionKind::Web,
            _ => continue,
        };
        let Some(href) = link["href"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 2048)
        else {
            *partial = true;
            continue;
        };
        let identifier = stable_id(&link["id"]);
        let raw_format = link["format"].as_str().unwrap_or(mime);
        let choice = Choice {
            key: identifier,
            publisher_id: identifier,
            kind,
            raw_format,
            href,
            terms: link["license"].as_str().and_then(rights),
        };
        *partial |= !choice.append(&mut out);
    }
    Some(out)
}

pub(super) fn parse(
    q: &DirectoryQuery,
    offset: u32,
    v: &Value,
    now: u64,
) -> Result<FeedPage, &'static str> {
    if v["type"] != "FeatureCollection" {
        return Err(UNSUPPORTED);
    }
    let values = v["features"].as_array().ok_or(UNSUPPORTED)?;
    let total = v["numberMatched"].as_u64();
    let count = values.len() as u64;
    let end = u64::from(offset) + count;
    let inconsistent = v
        .get("numberReturned")
        .is_some_and(|n| n.as_u64() != Some(count))
        || total.is_some_and(|n| n < end);
    let mut links = v["links"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["rel"] == "next");
    let advertised = links.next();
    let next = advertised
        .and_then(|l| metadata::continuation(q, Portal::OgcRecords, offset, l))
        .filter(|n| {
            !inconsistent
                && total.is_none_or(|n| n > end)
                && links.next().is_none()
                && !values.is_empty()
                && *n == offset + values.len() as u32
                && *n < PAGE_LIMIT * PAGE_SIZE as u32
        });
    let mut page = FeedPage {
        records: vec![],
        total,
        next,
        partial: inconsistent
            || values.len() > MAX_ITEMS
            || (next.is_none()
                && (advertised.is_some()
                    || total.is_some_and(|t| t > u64::from(offset) + values.len() as u64))),
    };
    for value in values.iter().take(MAX_ITEMS) {
        if let Some(row) = record(value, now, &mut page.partial) {
            page.add(row);
        } else {
            page.partial = true
        }
    }
    if !values.is_empty() && page.records.is_empty() {
        return Err(UNSUPPORTED);
    }
    Ok(page)
}
