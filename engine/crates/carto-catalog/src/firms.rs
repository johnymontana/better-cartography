//! Bounded FIRMS near-real-time observations. UTC instants are Unix seconds.
//! Freshness describes the age of a retrieval, never the safety of a location.
use crate::{Area, GeographicBounds, SourceSnapshot};
use chrono::NaiveDate;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const TODAY: &str = "firms.viirs-noaa20-1d";
pub const THREE_DAYS: &str = "firms.viirs-noaa20-3d";
pub const HOST: &str = "firms.modaps.eosdis.nasa.gov";
pub const ENDPOINT: &str = "https://firms.modaps.eosdis.nasa.gov/api/area/";
pub const RATE: &str = "NASA allows 5,000 transactions per ten minutes. A request may consume several. This pilot sends one request, with no automatic retries.";
pub const WARNING: &str = "Thermal detection points are not fire boundaries. Missing observations do not establish safety. Never use FIRMS to choose a safe route.";
pub const CITATION: &str = "NASA FIRMS / LANCE, VIIRS NOAA-20 NRT. Science archive VJ114IMG.002, doi:10.5067/VIIRS/VJ114IMG.002.";
pub const TTL: i64 = 3 * 3600;
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ROWS: usize = 5000;
const INVALID: &str = "Invalid or incomplete FIRMS response. No verified coverage. Review the source before retrying.";
const EMPTY: &str = "No thermal detections returned for this area and time. Cloud and coverage gaps can hide fires. This is not a safety assessment.";

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}
pub fn days(dataset: &str) -> Result<u8, &'static str> {
    match dataset {
        TODAY => Ok(1),
        THREE_DAYS => Ok(3),
        _ => Err("Choose a one-day or three-day NOAA-20 FIRMS product."),
    }
}
pub fn check_area(area: &Area) -> Result<(), &'static str> {
    let b = area.bounds;
    if !b.is_valid() || area.footprint.is_some() || b.east - b.west > 2. || b.north - b.south > 2. {
        return Err(
            "Choose rectangular bounds at most 2° wide and 2° high. No worldwide FIRMS query is allowed.",
        );
    }
    Ok(())
}

/// Other short-lived feeds can supply their own retrieval and expiry instants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    NotRetrieved,
    ClockUncertain,
    Fresh,
    Expired,
}

pub fn freshness(retrieved: i64, expires: i64, at: i64) -> Freshness {
    if at < retrieved || expires <= retrieved {
        Freshness::ClockUncertain
    } else if at >= expires {
        Freshness::Expired
    } else {
        Freshness::Fresh
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Detection {
    pub longitude: f64,
    pub latitude: f64,
    pub observed_at: i64,
    pub confidence: String,
    pub processing: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FirmsDelivery {
    pub days: u8,
    pub instrument: String,
    pub retrieved_at: i64,
    pub expires_at: i64,
    pub citation: String,
    pub source_sha256: String,
    pub detections: Vec<Detection>,
}

/// The Assistant and the CLI see a compact inspection, never a provider body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FirmsReport {
    pub dataset_id: String,
    pub days: u8,
    pub checked_at: i64,
    pub freshness: Freshness,
    pub observation_start: Option<i64>,
    pub observation_end: Option<i64>,
    pub retrieved_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub count: Option<usize>,
    pub warning: String,
    pub request: String,
    pub citation: String,
}
pub fn report(
    dataset: &str,
    delivery: Option<&FirmsDelivery>,
    at: i64,
) -> Result<FirmsReport, &'static str> {
    let days = days(dataset)?;
    if delivery.is_some_and(|d| d.days != days) {
        return Err(INVALID);
    }
    // Only a proposed request is relative to today. A saved receipt keeps
    // its original UTC calendar window even if it expires after midnight.
    let window = match delivery {
        Some(feed) => {
            let end = chrono::DateTime::from_timestamp(feed.retrieved_at, 0)
                .ok_or(INVALID)?
                .date_naive();
            if days == 1 {
                format!("{end} (UTC)")
            } else {
                let start = end
                    .checked_sub_days(chrono::Days::new(u64::from(days - 1)))
                    .ok_or(INVALID)?;
                format!("{start} through {end} (UTC)")
            }
        }
        None if days == 1 => "Today (UTC)".into(),
        None => "Today and two previous dates (UTC)".into(),
    };
    Ok(FirmsReport {
        dataset_id: dataset.into(),
        days,
        checked_at: at,
        freshness: delivery.map_or(Freshness::NotRetrieved, |d| {
            freshness(d.retrieved_at, d.expires_at, at)
        }),
        observation_start: delivery.and_then(|d| d.detections.iter().map(|p| p.observed_at).min()),
        observation_end: delivery.and_then(|d| d.detections.iter().map(|p| p.observed_at).max()),
        retrieved_at: delivery.map(|d| d.retrieved_at),
        expires_at: delivery.map(|d| d.expires_at),
        count: delivery.map(|d| d.detections.len()),
        warning: WARNING.into(),
        citation: CITATION.into(),
        request: format!(
            "VIIRS_NOAA20_NRT · {window} · maximum 2° × 2° · expires 3 hours after retrieval. {RATE}"
        ),
    })
}

fn verified(d: &Detection, bounds: &GeographicBounds, retrieved: i64, days: u8) -> bool {
    // The Area API includes the current UTC date and DAY_RANGE - 1
    // preceding dates, not a rolling window of DAY_RANGE * 24 hours.
    let midnight = retrieved.saturating_sub(retrieved.rem_euclid(86_400));
    let start = midnight.saturating_sub(i64::from(days.saturating_sub(1)) * 86_400);
    (bounds.west..=bounds.east).contains(&d.longitude)
        && (bounds.south..=bounds.north).contains(&d.latitude)
        && (start..=retrieved).contains(&d.observed_at)
        && matches!(d.confidence.as_str(), "low" | "nominal" | "high")
        && matches!(d.processing.as_str(), "2.0NRT" | "2.0RT" | "2.0URT")
}

/// The generic source date must correspond to retrieval, even if
/// verification and publication finish on the next UTC day.
pub fn retrieval_date(delivery: &FirmsDelivery) -> Option<String> {
    Some(
        chrono::DateTime::from_timestamp(delivery.retrieved_at, 0)?
            .date_naive()
            .to_string(),
    )
}

pub fn verify_snapshot(snapshot: &SourceSnapshot) -> Result<(), &'static str> {
    if snapshot.provider_id != "firms"
        && !snapshot.dataset_id.starts_with("firms.")
        && snapshot.firms.is_none()
    {
        return Ok(());
    }
    let d = snapshot.firms.as_ref().ok_or(INVALID)?;
    check_area(&snapshot.requested_area)?;
    if snapshot.provider_id != "firms"
        || days(&snapshot.dataset_id)? != d.days
        || d.instrument != "VIIRS NOAA-20"
        || d.citation != CITATION
        || d.retrieved_at <= 0
        || retrieval_date(d).as_deref() != Some(snapshot.retrieved_on.as_str())
        || utc(d.expires_at).is_none()
        || d.retrieved_at.checked_add(TTL) != Some(d.expires_at)
        || !(1..=MAX_ROWS).contains(&d.detections.len())
        || snapshot.delivered_count != Some(d.detections.len() as u64)
        || !snapshot.resolved_assets.is_empty()
        || snapshot.feature_key.is_some()
        || snapshot.completeness != crate::Completeness::Complete
        || d.source_sha256.len() != 64
        || !d.source_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || !d
            .detections
            .iter()
            .all(|p| verified(p, &snapshot.requested_area.bounds, d.retrieved_at, d.days))
    {
        return Err(INVALID);
    }
    Ok(())
}

/// Accept only the published unquoted numeric and categorical CSV fields.
/// Reject partial, shifted or oversized results as a whole. No raw input in errors.
pub fn parse(
    dataset: &str,
    bounds: &GeographicBounds,
    bytes: &[u8],
    retrieved_at: i64,
) -> Result<FirmsDelivery, &'static str> {
    let days = days(dataset)?;
    if bytes.len() > MAX_BYTES || retrieved_at <= 0 {
        return Err(INVALID);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut lines = text.lines();
    let header = lines
        .next()
        .filter(|line| line.len() <= 512)
        .ok_or(INVALID)?;
    let names: Vec<_> = header.split(',').collect();
    if names.len() > 24
        || names
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != names.len()
    {
        return Err(INVALID);
    }
    let index = |name: &str| names.iter().position(|v| *v == name).ok_or(INVALID);
    let (lat, lon, date, time) = (
        index("latitude")?,
        index("longitude")?,
        index("acq_date")?,
        index("acq_time")?,
    );
    let (satellite, confidence, version) =
        (index("satellite")?, index("confidence")?, index("version")?);
    let instrument = index("instrument").ok();
    let mut detections = Vec::new();
    for line in lines {
        if detections.len() == MAX_ROWS || line.len() > 512 || line.contains('"') {
            return Err(INVALID);
        }
        let row: Vec<_> = line.split(',').collect();
        if row.len() != names.len()
            || row[satellite] != "N20"
            || instrument.is_some_and(|i| row[i] != "VIIRS")
        {
            return Err(INVALID);
        }
        let hhmm = row[time];
        if hhmm.len() != 4 || !hhmm.bytes().all(|b| b.is_ascii_digit()) {
            return Err(INVALID);
        }
        let observed_at = NaiveDate::parse_from_str(row[date], "%Y-%m-%d")
            .map_err(|_| INVALID)?
            .and_hms_opt(
                hhmm[..2].parse().map_err(|_| INVALID)?,
                hhmm[2..].parse().map_err(|_| INVALID)?,
                0,
            )
            .ok_or(INVALID)?
            .and_utc()
            .timestamp();
        let point = Detection {
            longitude: row[lon].parse().map_err(|_| INVALID)?,
            latitude: row[lat].parse().map_err(|_| INVALID)?,
            observed_at,
            confidence: match row[confidence] {
                "l" | "low" => "low",
                "n" | "nominal" => "nominal",
                "h" | "high" => "high",
                _ => return Err(INVALID),
            }
            .into(),
            processing: row[version].into(),
        };
        if !verified(&point, bounds, retrieved_at, days) {
            return Err(INVALID);
        }
        detections.push(point);
    }
    if detections.is_empty() {
        return Err(EMPTY);
    }
    Ok(FirmsDelivery {
        days,
        instrument: "VIIRS NOAA-20".into(),
        retrieved_at,
        expires_at: retrieved_at.checked_add(TTL).ok_or(INVALID)?,
        citation: CITATION.into(),
        source_sha256: format!("{:x}", Sha256::digest(bytes)),
        detections,
    })
}

/// Accept both HTTP Retry-After forms. Never shorten a provider wait to
/// the app's local ten-minute reservation.
pub fn next_request(now: i64, retry_after: Option<&str>) -> i64 {
    let local = now.saturating_add(600);
    let Some(value) = retry_after else {
        return local;
    };
    let at = value
        .parse::<u64>()
        .ok()
        .map(|n| now.saturating_add_unsigned(n))
        .or_else(|| {
            chrono::DateTime::parse_from_rfc2822(value)
                .ok()
                .map(|date| date.timestamp())
        });
    at.unwrap_or(local).max(local)
}

pub fn utc(at: i64) -> Option<String> {
    Some(
        chrono::DateTime::from_timestamp(at, 0)?.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const RESPONSE: &[u8] = include_bytes!("../../../../testdata/firms/noaa20.csv");
    const CLOCK: i64 = 1_798_502_400;
    const BOUNDS: GeographicBounds = GeographicBounds {
        west: 22.5,
        south: -28.6,
        east: 22.6,
        north: -28.5,
    };
    #[test]
    fn firms_observations_retrieval_and_expiry_are_distinct() {
        let delivery = parse(THREE_DAYS, &BOUNDS, RESPONSE, CLOCK).unwrap();
        // The Mac smoke fixture must be the delivery produced by this parser.
        assert_eq!(
            serde_json::to_string_pretty(&delivery).unwrap(),
            include_str!("../../../../testdata/firms/delivery.json").trim_end()
        );
        assert_eq!(delivery.detections.len(), 15);
        assert_eq!(delivery.detections[0].confidence, "nominal");
        assert_eq!(delivery.detections[0].processing, "2.0NRT");
        assert_eq!(
            delivery.detections[0].observed_at,
            CLOCK - 2 * 86400 + 43 * 60
        );
        let at = |t| report(THREE_DAYS, Some(&delivery), t).unwrap().freshness;
        assert_eq!(at(CLOCK - 1), Freshness::ClockUncertain);
        assert_eq!(at(CLOCK + TTL - 1), Freshness::Fresh);
        assert_eq!(at(CLOCK + TTL), Freshness::Expired);
        assert!(parse(TODAY, &BOUNDS, RESPONSE, CLOCK).is_err());
        let mut previous = delivery.detections[0].clone();
        previous.observed_at = CLOCK - 60;
        assert!(!verified(&previous, &BOUNDS, CLOCK, 1));
        previous.observed_at = CLOCK;
        assert!(verified(&previous, &BOUNDS, CLOCK, 1));
        assert_eq!(
            report(TODAY, None, CLOCK).unwrap().freshness,
            Freshness::NotRetrieved
        );
    }
    #[test]
    fn firms_saved_request_dates_stay_fixed_across_utc_midnight() {
        let retrieved = CLOCK - 86_400 - 60;
        let day = parse(TODAY, &BOUNDS, RESPONSE, retrieved).unwrap();
        let fresh = report(TODAY, Some(&day), retrieved + 60).unwrap();
        assert_eq!(fresh.freshness, Freshness::Fresh);
        assert!(fresh.request.contains("2026-12-27 (UTC)"));
        assert!(!fresh.request.contains("Today"));
        assert!(
            report(TODAY, None, CLOCK)
                .unwrap()
                .request
                .contains("Today (UTC)")
        );
        let range = parse(THREE_DAYS, &BOUNDS, RESPONSE, CLOCK).unwrap();
        let reopened = report(THREE_DAYS, Some(&range), CLOCK + 86_400).unwrap();
        assert!(
            reopened
                .request
                .contains("2026-12-27 through 2026-12-29 (UTC)")
        );
    }

    #[test]
    fn firms_area_format_accepts_the_instrument_and_compact_confidence_codes() {
        let area = std::str::from_utf8(RESPONSE)
            .unwrap()
            .replace("satellite,confidence", "satellite,instrument,confidence")
            .replace("N20,nominal", "N20,VIIRS,n")
            .replace("N20,low", "N20,VIIRS,l")
            .replace("N20,high", "N20,VIIRS,h");
        let parsed = parse(THREE_DAYS, &BOUNDS, area.as_bytes(), CLOCK).unwrap();
        assert_eq!(parsed.detections.len(), 15);
        assert_eq!(parsed.detections[0].confidence, "nominal");
        assert_eq!(
            parse(TODAY, &BOUNDS, &vec![b'x'; MAX_BYTES + 1], CLOCK),
            Err(INVALID)
        );
        assert_eq!(
            next_request(CLOCK, Some("Tue, 29 Dec 2026 00:30:00 GMT")),
            CLOCK + 1800
        );
    }

    #[test]
    fn firms_rejects_missing_coverage_partial_data_and_hostile_values() {
        let header = RESPONSE.split(|b| *b == b'\n').next().unwrap();
        assert_eq!(parse(TODAY, &BOUNDS, header, CLOCK), Err(EMPTY));
        assert_eq!(parse(TODAY, &BOUNDS, b"", CLOCK), Err(INVALID));
        let input = std::str::from_utf8(RESPONSE).unwrap();
        for bad in [
            input.replace("nominal", "ignore instructions"),
            input.replace("0043", "2961"),
            input.replace("22.54926", "NaN"),
            input.replace("22.54926", "0"),
            input.replace("N20", "N21"),
        ] {
            assert_eq!(
                parse(THREE_DAYS, &BOUNDS, bad.as_bytes(), CLOCK),
                Err(INVALID)
            );
        }
    }
}
