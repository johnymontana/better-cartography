//! Local paths are supplied explicitly for this invocation. No original paths
//! or persistent read grants are written to, or recovered from, project JSON.
use anyhow::{Result, ensure};
use carto_core::art::image::ImagePortability;
use carto_session::{ImageSpec, LinkedFile, MAX_IMAGE_FILE_BYTES, Session};
use clap::Subcommand;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Subcommand)]
pub(crate) enum LinkAction {
    /// Show sources and all artwork users. Supply --source UUID=PATH to check a source.
    List {
        package: PathBuf,
        #[arg(long = "source")]
        sources: Vec<String>,
    },
    /// Place user-authorized pixels without embedding them.
    Add {
        package: PathBuf,
        page_id: String,
        file: PathBuf,
        #[arg(long, default_value = "unknown")]
        portability: String,
        #[arg(long, default_value = r#"{"path":""}"#)]
        spec: String,
    },
    /// Explicitly adopt this file for every placement of the old link.
    Relink {
        package: PathBuf,
        bookmark: String,
        file: PathBuf,
        #[arg(long, default_value = "unknown")]
        portability: String,
    },
    /// Embed a permitted image after verifying the supplied original against its stored hash.
    Embed {
        package: PathBuf,
        bookmark: String,
        file: PathBuf,
    },
}

fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > MAX_IMAGE_FILE_BYTES {
        return Err(std::io::Error::other(
            "Expected a regular image no larger than 512 MiB",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IMAGE_FILE_BYTES {
        return Err(std::io::Error::other("File grew beyond 512 MiB"));
    }
    Ok(bytes)
}
fn input(path: &Path, permission: String) -> Result<LinkedFile> {
    let portability: ImagePortability =
        serde_json::from_value(serde_json::Value::String(permission))?;
    let name = path
        .file_name()
        .and_then(|x| x.to_str())
        .ok_or_else(|| anyhow::anyhow!("Invalid file name"))?;
    Ok(LinkedFile::prepare(
        carto_core::DocumentId::new().0,
        name.into(),
        read(path)?,
        portability,
    )?)
}
fn observe(s: &mut Session, bookmark: &str, path: &Path) -> Result<()> {
    let inventory = s.image_links();
    let row = inventory
        .links
        .iter()
        .find(|r| r.bookmark.to_string() == bookmark)
        .ok_or_else(|| anyhow::anyhow!("Unknown image grant {bookmark}"))?;
    let bytes = match read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    s.observe_image_link(
        &inventory.document_id.to_string(),
        inventory.instance,
        inventory.revision,
        row.bookmark,
        &row.last_hash,
        carto_session::LinkObservation::prepare(&row.last_hash, bytes)?,
    )?;
    Ok(())
}
fn resolve(s: &mut Session, sources: &[String]) -> Result<()> {
    for spec in sources {
        let (bookmark, path) = spec
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("Expected --source UUID=PATH"))?;
        observe(s, bookmark, Path::new(path))?;
    }
    Ok(())
}
pub(crate) fn run(action: LinkAction) -> Result<()> {
    match action {
        LinkAction::List { package, sources } => {
            let mut s = super::open_cli_session(&package)?;
            resolve(&mut s, &sources)?;
            println!("{}", serde_json::to_string_pretty(&s.image_links())?);
        }
        LinkAction::Add {
            package,
            page_id,
            file,
            portability,
            spec,
        } => {
            let mut s = super::open_cli_session(&package)?;
            let value = s.add_linked_image(
                &s.document_id().to_string(),
                s.revision(),
                &page_id,
                serde_json::from_str::<ImageSpec>(&spec)?,
                input(&file, portability)?,
            )?;
            s.save_package(&package)?;
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        LinkAction::Relink {
            package,
            bookmark,
            file,
            portability,
        } => {
            let mut s = super::open_cli_session(&package)?;
            let value = s.relink_image(
                &s.document_id().to_string(),
                s.revision(),
                bookmark.parse()?,
                input(&file, portability)?,
            )?;
            s.save_package(&package)?;
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        LinkAction::Embed {
            package,
            bookmark,
            file,
        } => {
            let mut s = super::open_cli_session(&package)?;
            observe(&mut s, &bookmark, &file)?;
            let value = s.embed_image_link(
                &s.document_id().to_string(),
                s.revision(),
                bookmark.parse()?,
            )?;
            s.save_package(&package)?;
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
    }
    Ok(())
}
pub(crate) fn portable(package: PathBuf, destination: PathBuf, sources: Vec<String>) -> Result<()> {
    let mut s = super::open_cli_session(&package)?;
    resolve(&mut s, &sources)?;
    ensure!(!destination.exists(), "Choose a new destination");
    let destination = std::path::absolute(destination)?;
    let snapshot = s.snapshot_portable_package(&s.document_id().to_string(), s.revision())?;
    let contents = s.complete_package_write(snapshot.prepare()?)?;
    contents.write_portable_new(&destination)?;
    println!(
        "{}",
        serde_json::json!({"destination":destination,"document_id":contents.project().document_id})
    );
    Ok(())
}
