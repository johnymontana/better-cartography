//! PDF terrain plates reuse the normal document, page and image writers.
//! The display list carries a unique placeholder for each proof spool.
//! Allocate its reference at the original image operation. Only after page
//! composition succeeds do we encode the samples, a bounded strip at a time.
//! Each frame paints exactly once irrespective of strip or proof tile size.
use super::{
    DisplayList, Group, IccProfiles, Item, PdfError, PdfOptions, PdfPage, PdfPageLayers, Ref,
    Writer, effect_regions, pdfx, write_document,
};
use crate::{RenderError, export_admission::ExportSceneAdmission};
use carto_core::display_list::ImagePixels;
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use std::{collections::BTreeMap, io::Write};

mod encode;
mod inspect;
#[cfg(test)]
mod tests;

const PDF_LIMIT: u64 = 384 << 20;
const ART_LIMIT: u64 = 96 << 20;

/// Each key is an immutable placeholder ImagePixels::cache_identity(). Read
/// (key, first row, row count), returning complete top-to-bottom straight
/// RGBA8 scanlines at the proof's physical resolution. The returned buffer
/// retains its own memory reservation until the strip has been encoded.
pub struct PdfPlateSource<'a> {
    pub films: &'a BTreeMap<u64, [u32; 2]>,
    pub read: &'a mut dyn FnMut(u64, u32, u32) -> Result<ImagePixels, RenderError>,
    pub control: TerrainReadControl,
    pub max_bytes: u64,
}

fn stop(control: &TerrainReadControl) -> Result<(), PdfError> {
    control.check_cancelled().map_err(|_| PdfError::Cancelled)
}

fn limit() -> PdfError {
    PdfError::Plate("The document exceeds the PDF allowance. Reduce frame size or resolution and prepare a new proof.".into())
}

fn fail(e: impl std::fmt::Display) -> PdfError {
    PdfError::Plate(e.to_string())
}

#[derive(Clone, Copy)]
struct Film {
    id: u64,
    size: [u32; 2],
}

impl Film {
    fn allowance(self) -> u64 {
        let n = u64::from(self.size[0]) * u64::from(self.size[1]);
        encode::compressed_limit(3 * n) + encode::compressed_limit(n)
    }
}

pub(super) struct Job<'a> {
    source: PdfPlateSource<'a>,
    films: Vec<Film>,
    pub(super) capacity: usize,
    _art: ExportSceneAdmission,
    _workspace: TerrainMemoryReservation,
}

impl Job<'_> {
    pub(super) fn slots(&self) -> BTreeMap<u64, Option<Ref>> {
        self.films.iter().map(|film| (film.id, None)).collect()
    }

    pub(super) fn embed(&mut self, writer: &mut Writer<'_>) -> Result<(), PdfError> {
        // Include the two stream dictionaries per film, document info,
        // classic cross-reference entries, trailer and EOF in the bound.
        let tail = 4096 + 20 * (writer.next as usize + self.films.len() + 1);
        let mut left = self
            .capacity
            .checked_sub(writer.pdf.len())
            .and_then(|n| n.checked_sub(tail))
            .ok_or_else(limit)?;
        for (index, &film) in self.films.iter().enumerate() {
            let Some(Some(image)) = writer.plate_slots.remove(&film.id) else {
                return Err(fail(format!(
                    "Terrain frame {} was not drawn. Check its crop and proof again.",
                    index + 1
                )));
            };
            left = left
                .checked_sub(film.allowance() as usize + 4096)
                .ok_or_else(limit)?;
            let result = encode::image(&mut self.source, film, image, writer);
            stop(&self.source.control)?;
            result.map_err(|e| fail(format!("Terrain frame {}. {e}", index + 1)))?;
        }
        Ok(())
    }
}

/// Emit ordinary PDF 1.7 with physical plates, optional plan layer groups
/// and unchanged font, bleed and color policies. No geographic metadata or
/// PDF/X claim. Use a private destination, then commit only after a final
/// cancellation, document, source revision and destination check.
pub fn write_pdf_plates(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    opts: &PdfOptions,
    profiles: &IccProfiles,
    out: &mut dyn Write,
    source: PdfPlateSource<'_>,
) -> Result<u64, PdfError> {
    let control = source.control.clone();
    let limit_bytes = source.max_bytes.min(PDF_LIMIT);
    stop(&control)?;
    let result = (|| {
        let mut job = inspect::prepare(pages, opts, profiles, source)?;
        let bytes = write_document(
            pages,
            opts,
            profiles,
            None,
            &mut || stop(&control).is_ok(),
            Some(&mut job),
        )?;
        let n = bytes.len() as u64;
        if n > limit_bytes || bytes.len() > job.capacity {
            return Err(limit());
        }
        for block in bytes.chunks(64 << 10) {
            stop(&control)?;
            out.write_all(block).map_err(fail)?;
        }
        stop(&control)?;
        out.flush().map_err(fail)?;
        Ok(n)
    })();
    stop(&control)?;
    result
}
