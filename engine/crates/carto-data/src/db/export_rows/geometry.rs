//! Counts only the narrow two-dimensional line form emitted by ST_AsGeoJSON.
//! The caller admits the existing 64× encoded parser allowance before entering
//! serde (float_roundtrip itself can allocate). Values still use the ordinary
//! geojson conversion in the renderer; this visitor never supplies geometry.
use super::{DataError, TerrainReadControl, overflow};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Counts {
    pub points: u64,
    pub parts: u64,
    pub multi: bool,
}

impl Counts {
    pub fn retained(self) -> Result<u64, DataError> {
        // geo-types collects Coord<f64> pairs and, for MultiLineString, a Vec
        // of LineString(Vec<Coord>) headers. Include spare/growth capacity,
        // including the minimum allocation for very short/empty components.
        let coordinates = self
            .points
            .checked_mul(2)
            .and_then(|v| v.checked_add(self.parts.checked_mul(4)?))
            .and_then(|v| v.checked_mul(size_of::<[f64; 2]>() as u64))
            .ok_or_else(overflow)?;
        let parts = if self.multi {
            self.parts
                .checked_mul(2)
                .and_then(|v| v.checked_add(4))
                .and_then(|v| v.checked_mul(size_of::<Vec<[f64; 2]>>() as u64))
                .ok_or_else(overflow)?
        } else {
            0
        };
        coordinates.checked_add(parts).ok_or_else(overflow)
    }

    pub fn workspace(self, encoded_floor: u64) -> Result<u64, DataError> {
        // Preserve the complete old 64× parser allowance, plus an explicit
        // structural envelope. DOM Vecs hold Value (preserve_order is enabled,
        // so do not assume 32 bytes). Every position has two numeric elements;
        // outer/part arrays include doubling/minimum capacity and old+new
        // backing buffers. Geojson then copies Position(Vec<f64>) buffers.
        let outer = if self.multi {
            self.parts.checked_mul(2).and_then(|v| v.checked_add(4))
        } else {
            Some(0)
        }
        .ok_or_else(overflow)?;
        let dom = self
            .points
            .checked_mul(6)
            .and_then(|v| v.checked_add(self.parts.checked_mul(4)?))
            .and_then(|v| v.checked_add(outer))
            .and_then(|v| v.checked_mul(2 * size_of::<serde_json::Value>() as u64))
            .ok_or_else(overflow)?;
        let positions = self
            .points
            .checked_mul(2 * size_of::<f64>() as u64 + size_of::<Vec<f64>>() as u64)
            .and_then(|v| v.checked_add(self.parts.checked_mul(size_of::<Vec<Vec<f64>>>() as u64)?))
            .and_then(|v| v.checked_mul(2))
            .ok_or_else(overflow)?;
        encoded_floor
            .checked_add(dom)
            .and_then(|v| v.checked_add(positions))
            .ok_or_else(overflow)
    }
}

pub(super) fn count(
    value: &[u8],
    control: &TerrainReadControl,
) -> Result<Option<Counts>, DataError> {
    // This is only an eligibility limit; serde remains the JSON/number parser.
    // Escaped keys, coordinate-first objects and long numeric forms fall back
    // unchanged. Do not allocate a token or a second parsed representation.
    if value
        .split(|b| !matches!(b, b'0'..=b'9' | b'e' | b'E' | b'+' | b'-' | b'.'))
        .any(|run| run.len() > 64)
    {
        return Ok(None);
    }
    let mut de = serde_json::Deserializer::from_slice(value);
    let result = Shape(control).deserialize(&mut de);
    control
        .check_cancelled()
        .map_err(|e| DataError::Other(e.to_string()))?;
    Ok(result.ok().filter(|_| de.end().is_ok()))
}

struct Shape<'a>(&'a TerrainReadControl);
impl<'de> DeserializeSeed<'de> for Shape<'_> {
    type Value = Counts;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Counts, D::Error> {
        de.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for Shape<'_> {
    type Value = Counts;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an internal two-dimensional line geometry")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Counts, M::Error> {
        if map.next_key::<&str>()? != Some("type") {
            return Err(de::Error::custom("generic geometry"));
        }
        let multi = match map.next_value::<&str>()? {
            "LineString" => false,
            "MultiLineString" => true,
            _ => return Err(de::Error::custom("generic geometry")),
        };
        if map.next_key::<&str>()? != Some("coordinates") {
            return Err(de::Error::custom("generic geometry"));
        }
        let counts = map.next_value_seed(Lines {
            control: self.0,
            multi,
        })?;
        if map.next_key::<de::IgnoredAny>()?.is_some() {
            return Err(de::Error::custom("generic geometry"));
        }
        Ok(counts)
    }
}

struct Lines<'a> {
    control: &'a TerrainReadControl,
    multi: bool,
}
impl<'de> DeserializeSeed<'de> for Lines<'_> {
    type Value = Counts;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Counts, D::Error> {
        de.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for Lines<'_> {
    type Value = Counts;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("two-dimensional line coordinates")
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Counts, S::Error> {
        let mut counts = Counts {
            points: 0,
            parts: if self.multi { 0 } else { 1 },
            multi: self.multi,
        };
        if self.multi {
            while let Some(line) = seq.next_element_seed(Lines {
                control: self.control,
                multi: false,
            })? {
                counts.points = counts
                    .points
                    .checked_add(line.points)
                    .ok_or_else(|| de::Error::custom("geometry count overflow"))?;
                counts.parts = counts
                    .parts
                    .checked_add(1)
                    .ok_or_else(|| de::Error::custom("geometry count overflow"))?;
                self.control.check_cancelled().map_err(de::Error::custom)?;
            }
        } else {
            while let Some(point) = seq.next_element::<[f64; 2]>()? {
                if !point.into_iter().all(f64::is_finite) {
                    return Err(de::Error::custom("generic geometry"));
                }
                counts.points = counts
                    .points
                    .checked_add(1)
                    .ok_or_else(|| de::Error::custom("geometry count overflow"))?;
                if counts.points.is_multiple_of(64) {
                    self.control.check_cancelled().map_err(de::Error::custom)?;
                }
            }
        }
        Ok(counts)
    }
}
