use std::{
    collections::HashSet,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use super::platform;
use crate::build_support::{
    cargo,
    features::{self, Features, feature},
};

pub const SKIA_OUTPUT_DIR: &str = "skia";
const ICUDTL_DAT: &str = "icudtl.dat";

/// The libraries to link with.
pub mod lib {
    pub const SKIA: &str = "skia";
    pub const SKIA_BINDINGS: &str = "skia-bindings";
    pub const SK_SHAPER: &str = "skshaper";
    pub const SK_PARAGRAPH: &str = "skparagraph";
    pub const SVG: &str = "svg";
    pub const SKOTTIE: &str = "skottie";
    pub const SKSG: &str = "sksg";
    pub const JSON_READER: &str = "jsonreader";
    pub const SK_RESOURCES: &str = "skresources";
    pub const SK_UNICODE_CORE: &str = "skunicode_core";
    pub const SK_UNICODE_ICU: &str = "skunicode_icu";
}

/// The configuration of the resulting binaries.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BinariesConfiguration {
    /// The features we built with.
    pub features: Features,

    /// The output directory of the libraries we build and we need to inform cargo about.
    pub output_directory: PathBuf,

    /// The TARGET specific link libraries we need to inform cargo about.
    pub link_libraries: Vec<String>,

    /// The static Skia libraries built by ninja that dependent projects need to link with.
    pub ninja_built_libraries: Vec<String>,

    /// Static libraries that are generated in the binding process dependent projects need to link
    /// with.
    pub binding_libraries: Vec<String>,

    /// Files that are generated in the binding process (this is `bindings.rs`).
    pub binding_files: Vec<PathBuf>,

    /// Additional files relative to the output_directory
    /// that are needed to build dependent projects.
    pub additional_files: Vec<PathBuf>,

    /// `true` if the skia libraries are built with debugging information.
    pub skia_debug: bool,
}

impl BinariesConfiguration {
    /// Build a binaries configuration from a set of Skia features.
    pub fn from_features(features: &features::Features, skia_debug: bool) -> Self {
        let target = cargo::target();

        let mut ninja_built_libraries = Vec::new();
        let mut binding_libraries = Vec::new();
        let binding_files = vec!["bindings.rs".into()];
        let mut additional_files = Vec::new();

        if features[feature::TEXTLAYOUT] {
            if target.is_windows() {
                additional_files.push(ICUDTL_DAT.into());
            }
            ninja_built_libraries.push(lib::SK_PARAGRAPH.into());
            ninja_built_libraries.push(lib::SK_SHAPER.into());
            ninja_built_libraries.push(lib::SK_UNICODE_CORE.into());
            ninja_built_libraries.push(lib::SK_UNICODE_ICU.into());
        }
        if features[feature::SVG] {
            ninja_built_libraries.push(lib::SVG.into());
            ninja_built_libraries.push(lib::SK_RESOURCES.into());
        }
        if features[feature::SKOTTIE] {
            ninja_built_libraries.push(lib::SKOTTIE.into());
            ninja_built_libraries.push(lib::SKSG.into());
            ninja_built_libraries.push(lib::JSON_READER.into());
            // skottie depends on skresources, add it if not already added by SVG
            if !features[feature::SVG] {
                ninja_built_libraries.push(lib::SK_RESOURCES.into());
            }
        }

        let link_libraries = platform::link_libraries(features, &target);

        let output_directory = cargo::output_directory()
            .join(SKIA_OUTPUT_DIR)
            .to_str()
            .unwrap()
            .into();

        ninja_built_libraries.push(lib::SKIA.into());
        binding_libraries.push(lib::SKIA_BINDINGS.into());

        BinariesConfiguration {
            features: features.clone(),
            output_directory,
            link_libraries,
            ninja_built_libraries,
            binding_libraries,
            binding_files,
            additional_files,
            skia_debug,
        }
    }

    pub fn built_libraries(&self, include_bindings: bool) -> impl Iterator<Item = &str> {
        self.ninja_built_libraries
            .iter()
            .chain(if include_bindings {
                self.binding_libraries.iter()
            } else {
                [].iter()
            })
            .map(|x| x.as_str())
    }

    /// Inform cargo that the library files of the given configuration are available and
    /// can be used as dependencies.
    pub fn commit_to_cargo(&self) {
        // Better Cartography patch (#95), see PATCH.md.
        localize_private_externs(&self.output_directory, &cargo::target());

        cargo::add_link_search(self.output_directory.to_str().unwrap());

        let target = cargo::target();

        // On Linux, the order is significant, first the static libraries we built, and then
        // the system libraries.
        cargo::add_static_link_libs(&target, self.built_libraries(true));
        cargo::add_link_libs(&self.link_libraries);
    }

    pub fn copy_emscripten_ninja_archives_for_linking(&self) {
        // Since Skia milestone 148, the wasm GN toolchain emits static archives as
        // `*.wasm.a`.
        for lib in &self.ninja_built_libraries {
            let from = self.output_directory.join(format!("lib{lib}.wasm.a"));
            let to = self.output_directory.join(format!("lib{lib}.a"));
            fs::copy(&from, &to).unwrap_or_else(|e| {
                panic!(
                    "failed to prepare emscripten archive for linking: from '{}' to '{}': {}",
                    from.display(),
                    to.display(),
                    e
                )
            });
        }
    }

    /// Import library and additional files from `from_dir` to the output directory.
    pub fn import(&self, from_dir: &Path, import_bindings: bool) -> io::Result<()> {
        let output_directory = &self.output_directory;
        self.copy_libs_and_additional_files(from_dir, output_directory, import_bindings)
    }

    /// Export library and additional files from the output directory to a `to_dir`.
    #[allow(unused)]
    pub fn export(&self, to_dir: &Path) -> io::Result<()> {
        let output_directory = &self.output_directory;
        self.copy_libs_and_additional_files(output_directory, to_dir, true)
    }

    fn copy_libs_and_additional_files(
        &self,
        from_dir: &Path,
        to_dir: &Path,
        copy_bindings: bool,
    ) -> io::Result<()> {
        fs::create_dir_all(to_dir)?;

        let target = cargo::target();

        for lib in self.built_libraries(copy_bindings) {
            let filename = &target.library_to_filename(lib);
            copy(filename, from_dir, to_dir)?;
        }

        for filename in &self.additional_files {
            copy(filename, from_dir, to_dir)?;
        }

        if copy_bindings {
            for filename in &self.binding_files {
                copy(filename, from_dir, to_dir)?;
            }
        }

        return Ok(());

        fn copy(file_name: &Path, from_dir: &Path, to_dir: &Path) -> io::Result<()> {
            let from_path = from_dir.join(file_name);
            let to_path = to_dir.join(file_name);
            fs::copy(&from_path, &to_path).map(|_| ()).map_err(|e| {
                eprintln!(
                    "COPY OPERATION FAILED: from '{}' to '{}': {}",
                    from_path.display(),
                    to_path.display(),
                    e
                );
                e
            })
        }
    }
}

// Better Cartography patch (#95), see PATCH.md. Everything below this line is not upstream.

/// Turns the private external (hidden) symbols of `libskia-bindings.a` into local symbols.
///
/// The glue in this archive is compiled with `-fno-rtti`, so clang gives each object its own weak
/// hidden copy of the typeinfo for the libc++ exceptions its inline code throws: `std::exception`,
/// `logic_error`, `length_error`, `bad_alloc` and `bad_array_new_length`. ld64 prefers a
/// definition from an object file over the one in libc++abi.dylib, so every other C++ library in
/// the same binary then uses this copy too. DuckDB's `catch (std::exception &)` sites compare
/// against it and no longer match the exceptions DuckDB throws, whose base classes come from
/// libc++abi: errors lose their message, and a parser error aborts the process.
///
/// `ld -r` makes private externals local unless it is given `-keep_private_externs`, so after
/// relinking each object on its own, its copies are visible only to itself and the rest of the
/// binary resolves to libc++abi. The `C_*` entry points are plain externals and stay exported.
///
/// Runs on a macOS host for macOS and iOS targets (device `aarch64-apple-ios` and simulator
/// `aarch64-apple-ios-sim`): the prebuilt iOS archives are compiled the same way and carry the
/// same private externals, and `ld -r` and `libtool -static` work on a Mach-O object of any
/// Apple platform. It leaves an archive that defines no private externals alone, so running it
/// twice is harmless.
fn localize_private_externs(output_directory: &Path, target: &cargo::Target) {
    if !cfg!(target_os = "macos") || !is_mach_o_target(target) {
        return;
    }
    let archive = output_directory.join(target.library_to_filename(lib::SKIA_BINDINGS));
    if !defines_private_externs(&archive) {
        return;
    }
    println!("LOCALIZING PRIVATE EXTERNS IN: {}", archive.display());

    let work_dir = output_directory.join("skia-bindings-localize");
    if work_dir.exists() {
        fs::remove_dir_all(&work_dir).expect("failed to remove skia-bindings-localize/");
    }
    fs::create_dir_all(&work_dir).expect("failed to create skia-bindings-localize/");

    let listing = xcrun(&work_dir, "ar", &[OsStr::new("t"), archive.as_os_str()]);
    let members: Vec<String> = String::from_utf8_lossy(&listing)
        .lines()
        .filter(|member| !member.starts_with("__.SYMDEF"))
        .map(String::from)
        .collect();
    let unique: HashSet<&String> = members.iter().collect();
    assert!(
        !members.is_empty() && unique.len() == members.len(),
        "{} has no members or duplicate member names, which `ar x` cannot extract: {members:?}",
        archive.display()
    );
    xcrun(&work_dir, "ar", &[OsStr::new("x"), archive.as_os_str()]);

    for member in &members {
        let relinked = format!("{member}.relinked");
        xcrun(
            &work_dir,
            "ld",
            &[
                OsStr::new("-r"),
                OsStr::new(member),
                OsStr::new("-o"),
                OsStr::new(&relinked),
            ],
        );
        fs::rename(work_dir.join(&relinked), work_dir.join(member))
            .expect("failed to replace an archive member with its relinked object");
    }

    let repacked = work_dir.join(target.library_to_filename(lib::SKIA_BINDINGS));
    let mut libtool_args = vec![
        OsStr::new("-static"),
        OsStr::new("-o"),
        repacked.as_os_str(),
    ];
    libtool_args.extend(members.iter().map(OsStr::new));
    xcrun(&work_dir, "libtool", &libtool_args);
    assert!(
        !defines_private_externs(&repacked),
        "{} still defines private externs after `ld -r`",
        repacked.display()
    );

    fs::rename(&repacked, &archive).expect("failed to replace libskia-bindings.a");
    fs::remove_dir_all(&work_dir).expect("failed to remove skia-bindings-localize/");
}

/// The Apple targets whose archives this patch relinks: macOS (`*-apple-darwin`) and iOS
/// (`*-apple-ios`, `*-apple-ios-sim`, `*-apple-ios-macabi`).
fn is_mach_o_target(target: &cargo::Target) -> bool {
    target.vendor == "apple" && matches!(target.system.as_str(), "darwin" | "ios")
}

/// Refuses the from-source Skia build for an iOS target.
///
/// `build.rs` falls back to a full build when no prebuilt archive can be downloaded. That build
/// downloads the Skia sources into `skia/` under the current directory, which for this vendored
/// crate is `vendor/skia-bindings/skia` inside the repository, and then needs depot tools and
/// about an hour. Prebuilt archives exist for both iOS targets with this project's features, so
/// a missing download is a network or configuration error and is reported as one. Set
/// `CARTO_SKIA_ALLOW_SOURCE_BUILD=1` to build from source anyway. Other targets keep upstream's
/// behaviour.
pub fn refuse_in_tree_source_build(target: &cargo::Target) {
    println!("cargo:rerun-if-env-changed=CARTO_SKIA_ALLOW_SOURCE_BUILD");
    if target.vendor != "apple"
        || target.system != "ios"
        || std::env::var("CARTO_SKIA_ALLOW_SOURCE_BUILD").is_ok_and(|value| value == "1")
    {
        return;
    }
    panic!(
        "no prebuilt Skia archive could be downloaded for {target}, and a from-source build \
         would write the Skia sources into vendor/skia-bindings/skia inside the repository. \
         Check the network (the archive comes from github.com/rust-skia/skia-binaries) or point \
         SKIA_BINARIES_URL at a local copy (file:// works); set CARTO_SKIA_ALLOW_SOURCE_BUILD=1 \
         to build Skia from source anyway."
    );
}

/// Whether any member of `archive` defines a private external symbol (`nm -m` prints
/// `private external` for those, and `non-external (was a private external)` once localized).
fn defines_private_externs(archive: &Path) -> bool {
    let dir = archive.parent().expect("archive path has no parent");
    let symbols = xcrun(dir, "nm", &[OsStr::new("-m"), archive.as_os_str()]);
    String::from_utf8_lossy(&symbols)
        .lines()
        .any(|line| line.contains("private external") && !line.contains("was a private external"))
}

/// Runs a developer tool through `xcrun`, so the Xcode toolchain's `ar`, `ld`, `nm` and `libtool`
/// are used even when other versions come first in `PATH`, and returns its standard output.
/// Panics if the tool fails: an unpatched archive would build but break C++ exception handling.
fn xcrun(dir: &Path, tool: &str, args: &[&OsStr]) -> Vec<u8> {
    let output = Command::new("xcrun")
        .arg(tool)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("failed to run `xcrun {tool}`: {e}"));
    if !output.status.success() {
        panic!(
            "`xcrun {tool} {args:?}` failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    output.stdout
}
