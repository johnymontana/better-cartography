//! Disk staging and display-list encoding, wholly off the authoring thread.
use super::*;
use carto_core::display_list::{Group, Item, Path as InkPath, PathItem, TextItem};
use carto_render::proof_png::{self, ProofPng};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

fn io_error(path: &Path, error: io::Error) -> SessionError {
    SessionError::Write {
        path: path.to_owned(),
        error,
    }
}

pub(super) fn validate(
    path: &Path,
    package: Option<&Path>,
    format: Format,
) -> Result<(), SessionError> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(format.extension()))
    {
        return Err(fail(format!(
            "Choose a destination ending in .{}.",
            format.extension()
        )));
    }
    let dest = std::path::absolute(path).map_err(|e| io_error(path, e))?;
    let parent = dest
        .parent()
        .ok_or_else(|| fail("Choose an output folder."))?
        .canonicalize()
        .map_err(|e| io_error(path, e))?;
    if parent.ancestors().any(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(carto_core::package::EXTENSION))
    }) || package.is_some_and(|p| {
        parent.starts_with(p) || p.canonicalize().is_ok_and(|p| parent.starts_with(p))
    }) {
        return Err(fail("Export outside the project package."));
    }
    match fs::symlink_metadata(&dest) {
        Ok(info) if !info.is_file() => {
            return Err(fail(
                "Choose a regular file. Links and directories cannot be replaced.",
            ));
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_error(path, e)),
        _ => {}
    }
    format.sidecars(&dest)
}

pub(super) fn create(
    stage: &PublicationStage,
    usage: &TerrainProofUsage,
    format: Format,
) -> Result<File, SessionError> {
    let path = stage.candidate();
    // Worst-case uncompressed RGBA plus filter, PNG and deflate overhead.
    let bytes = match format {
        Format::Png => u64::from(usage.width) * u64::from(usage.height) * 5 + 65536,
        Format::Svg { .. } => super::super::svg_export::MAX_BYTES,
    };
    let directory = path
        .parent()
        .ok_or_else(|| fail("Missing staging folder."))?;
    crate::acquisition::checkpoint::require_space(directory, bytes)
        .map_err(|e| io_error(stage.destination(), e))?;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| io_error(stage.destination(), e))
}

/// Constant-time recheck of the synced private candidate at admission and
/// again at publish. No large reads or second encoding under the engine lock.
#[derive(PartialEq, Eq)]
pub(super) struct Identity {
    dev: u64,
    ino: u64,
    bytes: u64,
    modified: [i64; 2],
}

impl Identity {
    fn read(meta: fs::Metadata) -> Result<Self, SessionError> {
        if !meta.is_file() {
            return Err(fail("The staged output is no longer a regular file."));
        }
        Ok(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            bytes: meta.len(),
            modified: [meta.ctime(), meta.ctime_nsec()],
        })
    }
    pub(super) fn seal(
        stage: &PublicationStage,
        file: &File,
        bytes: u64,
    ) -> Result<Self, SessionError> {
        file.sync_all()
            .map_err(|e| io_error(stage.destination(), e))?;
        let identity = Self::read(
            file.metadata()
                .map_err(|e| io_error(stage.destination(), e))?,
        )?;
        if bytes == 0 || identity.bytes != bytes {
            return Err(fail("The staged output is incomplete."));
        }
        identity.verify(stage)?;
        Ok(identity)
    }
    pub(super) fn verify(&self, stage: &PublicationStage) -> Result<(), SessionError> {
        let meta = fs::symlink_metadata(stage.candidate())
            .map_err(|e| io_error(stage.destination(), e))?;
        if Self::read(meta)? != *self {
            return Err(fail("The staged output changed. Export it again."));
        }
        Ok(())
    }
}

struct DigestWriter<W> {
    writer: W,
    hash: Sha256,
    bytes: u64,
}

impl<W: Write> Write for DigestWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.writer.write(data)?;
        if n != data.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "Short write to the private export.",
            ));
        }
        self.hash.update(data);
        self.bytes += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

fn stamp(list: &mut DisplayList, usage: &TerrainProofUsage) -> Result<(), SessionError> {
    let scale = (usage.width as f32 / 250.)
        .min(usage.height as f32 / 75.)
        .min(1.);
    if scale < 0.3 {
        return Err(fail("This page is too small for a legible DRAFT mark."));
    }
    list.root.items.push(Item::Group(Group {
        transform: [scale, 0., 0., scale, 0., 0.],
        items: vec![
            Item::Path(PathItem {
                path: InkPath::polygon(&[[0., 0.], [60., 0.], [60., 18.], [0., 18.]]),
                fill: Some(Color::rgb(164, 34, 35).into()),
                stroke: None,
                feature: None,
            }),
            Item::Text(TextItem::new("DRAFT", [7., 13.], 12., Color::WHITE)),
        ],
        ..Default::default()
    }));
    Ok(())
}

pub(in crate::terrain_proof) fn encode(
    proof: &mut TerrainPageProof,
    mut progress: impl FnMut(u32, u32),
    writer: impl Write,
    options: &PageOptions,
    format: Format,
) -> Result<(u64, String), SessionError> {
    let context = &proof.context;
    let control = &context.control;
    let usage = &context.usage;
    let list = proof
        .list
        .get_mut()
        .map_err(|_| fail("Could not read the prepared artwork."))?;
    if options.draft {
        stamp(list, usage)?;
    } else if !list.warnings.is_empty() {
        return Err(fail(format!(
            "The composed page has unresolved artwork. {}",
            list.warnings.join(" ")
        )));
    }
    let mut sink = DigestWriter {
        writer,
        hash: Sha256::new(),
        bytes: 0,
    };
    let background = (!options.transparent).then_some(Color::WHITE);
    match format {
        Format::Png => proof_png::write(
            &mut sink,
            list,
            ProofPng {
                width: usage.width,
                height: usage.height,
                dpi: usage.dpi,
                background,
            },
            control,
            |list, rect, draw| context.plates.with_crop(list, rect, [1.; 2], control, draw),
            |lines| progress(lines, usage.height),
        )?,
        Format::Svg { outline_text } => {
            let bytes = super::super::svg_export::encode(
                context,
                list,
                background,
                outline_text,
                &mut sink,
                progress,
            )?;
            if bytes != sink.bytes {
                return Err(fail("The SVG stream ended before its declared length."));
            }
        }
    }
    Ok((sink.bytes, format!("{:x}", sink.hash.finalize())))
}
