"""Build the pinned native prefix for iOS or macOS.

iOS: static libraries and a GEOS framework (docs/design/ios.md PL-04 to PL-12).
macOS: shared libraries for the distributed app (docs/releasing.md). Both use
the sources and checksums in manifest.json and nothing from Homebrew.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "out"
MANIFEST = json.loads((HERE / "manifest.json").read_text())
PARTS = MANIFEST["components"]
SDKS = ("iphonesimulator", "iphoneos")
MACOS = "macosx"
TOOLS = OUT / "tools"


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def run(*args):
    subprocess.run(args, check=True)


def stage_tools():
    # CMake caches its own absolute path and that of each helper. Give it a
    # private bin directory so Homebrew is absent even from these entries.
    binary = TOOLS / "bin"
    binary.mkdir(parents=True, exist_ok=True)
    for program in ("cmake", "ninja", "pkg-config"):
        found = shutil.which(program)
        if not found:
            raise SystemExit(f"missing host tool: {program}")
        path = Path(found).resolve()
        # Homebrew's binaries can be mode 0555. Replace rather than overwrite.
        target = binary / program
        target.unlink(missing_ok=True)
        shutil.copy2(path, target)
        if program == "cmake":
            share = path.parent.parent / "share"
            for module in share.glob("cmake*"):
                dest = TOOLS / "share" / module.name
                if dest.is_symlink() and dest.resolve() != module:
                    dest.unlink()
                if not dest.exists():
                    dest.parent.mkdir(exist_ok=True)
                    dest.symlink_to(module, target_is_directory=True)
    os.environ["PATH"] = f"{binary}:/usr/bin:/bin:/usr/sbin:/sbin"


def check_cache(build):
    for cache in build.rglob("CMakeCache.txt"):
        for line in cache.read_text().splitlines():
            if line.startswith("CMAKE_IGNORE_PREFIX_PATH:"):
                continue  # names the host prefixes in order to exclude them
            if "/opt/homebrew" in line or "/usr/local" in line:
                raise SystemExit(f"host path in {cache}: {line}")


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        while block := stream.read(1024 * 1024):
            result.update(block)
    return result.hexdigest()


def fetch(url, checksum, *, bottle=False):
    archive = OUT / "downloads" / checksum
    archive.parent.mkdir(parents=True, exist_ok=True)
    if not archive.exists():
        args = ["curl", "-fsSL", "--retry", "3", "--proto", "=https"]
        if bottle:
            # Same anonymous registry pull as .github/actions/native-dependencies.
            args.extend(["-H", "Authorization: Bearer QQ=="])
        partial = archive.with_suffix(".partial")
        run(*args, "-o", partial, url)
        partial.replace(archive)
    if digest(archive) != checksum:
        raise SystemExit(f"SHA-256 mismatch for {url}, remove {archive} to retry")
    return archive


def unpack(key):
    part = PARTS[key]
    archive = fetch(part["url"], part["sha256"])
    source = OUT / "src" / f"{key}-{part['version']}"
    if not source.exists():
        with tempfile.TemporaryDirectory(dir=source.parent) as temporary:
            run("tar", "-xf", archive, "-C", temporary, "--strip-components=1")
            Path(temporary).rename(source)
    return source


def canonical_database(built):
    pin = MANIFEST["proj_db"]
    bottle = fetch(pin["bottle_url"], pin["bottle_sha256"], bottle=True)
    member = f"proj/{PARTS['proj']['version']}/share/proj/proj.db"
    canonical = subprocess.check_output(["tar", "-xOf", bottle, member])
    check_database(built.read_bytes(), canonical, pin)
    print(f"canonical proj.db: {len(canonical)} bytes {pin['sha256']}", flush=True)
    return canonical


def check_database(generated, canonical, pin):
    if len(canonical) != pin["size"] or hashlib.sha256(canonical).hexdigest() != pin["sha256"]:
        raise SystemExit("the bottle's proj.db does not match the manifest")
    # Header offset 96, four bytes: version of SQLite that last wrote the file.
    if generated[:96] != canonical[:96] or generated[100:] != canonical[100:]:
        raise SystemExit("generated proj.db differs from the bottle outside bytes 96-99")


def install_proj_data(prefix):
    """The Mac app carries the bottle's data directory: proj.db and its grids."""
    pin = MANIFEST["proj_db"]
    bottle = fetch(pin["bottle_url"], pin["bottle_sha256"], bottle=True)
    member = f"proj/{PARTS['proj']['version']}/share/proj"
    with tempfile.TemporaryDirectory(dir=OUT) as temporary:
        run("tar", "-xf", bottle, "-C", temporary, member)
        shutil.copytree(Path(temporary) / member, prefix / "share/proj", dirs_exist_ok=True)


def pkg_config(prefix, key, sdk):
    # Upstream .pc files contain the neutral (nonexistent) configure path.
    # Static consumers need the SDK libraries and the whole codec closure.
    packages = {
        "geos": ("geos", "-F${prefix}/Frameworks -framework GEOS", "", ""),
        "libtiff": ("libtiff-4", "-ltiff", "-ljpeg -llzma -lzstd -lwebp -lsharpyuv -lz", ""),
        "proj": ("proj", "-lproj", "-lsqlite3 -lc++", "libtiff-4"),
        "gdal": ("gdal", "-lgdal", "-lpng16 -lsqlite3 -lexpat -lxml2 -liconv -lz -lc++",
                 "proj geos libtiff-4"),
    }
    if sdk == MACOS or key not in packages:
        for pc in (prefix / "lib/pkgconfig").glob("*.pc"):
            content = pc.read_text()
            if MANIFEST["neutral_prefix"] in content:
                pc.write_text(content.replace(MANIFEST["neutral_prefix"], "${pcfiledir}/../.."))
        return
    name, libs, private, requires = packages[key]
    pc = prefix / "lib/pkgconfig" / f"{name}.pc"
    pc.parent.mkdir(parents=True, exist_ok=True)
    pc.write_text(f"""prefix=${{pcfiledir}}/../..
libdir=${{prefix}}/lib
includedir=${{prefix}}/include
datadir=${{prefix}}/share/{name}

Name: {name}
Description: {name} for iOS
Version: {PARTS[key]['version']}
Requires.private: {requires}
Libs: -L${{libdir}} {libs}
Libs.private: {private}
Cflags: -I${{includedir}}
""")


def check_binary(path, sdk):
    if not path.is_file() or output("lipo", "-archs", path) != "arm64":
        raise SystemExit(f"missing or incorrect architecture: {path}")
    platform = {"iphonesimulator": "7", "iphoneos": "2", MACOS: "1"}[sdk]
    versions = set(re.findall(
        r"cmd LC_BUILD_VERSION\s+cmdsize \d+\s+platform (\S+)\s+minos (\S+)",
        output("otool", "-l", path),
    ))
    if versions != {(platform, MANIFEST["deployment_target"])}:
        raise SystemExit(f"wrong platform or minimum in {path}: {versions}")
    if b"/Users/" in path.read_bytes():
        raise SystemExit(f"local checkout path in {path}")


def verify(sdk):
    prefix = OUT / sdk / "prefix"
    for platform in (MACOS,) if sdk == MACOS else SDKS:
        check_cache(OUT / platform / "build")
    if not (prefix / "share/gdal/gdalvrt.xsd").is_file():
        raise SystemExit("GDAL data missing")
    if digest(prefix / "share/proj/proj.db") != MANIFEST["proj_db"]["sha256"]:
        raise SystemExit("wrong installed proj.db")
    if sdk == MACOS:
        return verify_shared(prefix)
    for library in sorted((prefix / "lib").glob("*.a")):
        if "geos" in library.name:
            raise SystemExit(f"static GEOS not allowed: {library}")
        check_binary(library, sdk)
        print(f"{library.name}: arm64 {sdk} {MANIFEST['deployment_target']}")


def verify_shared(prefix):
    """Every shared library is relocatable and reaches only its siblings or macOS."""
    if list((prefix / "lib").glob("*.a")):
        raise SystemExit("unexpected static library in the macOS prefix")
    libraries = [p for p in sorted((prefix / "lib").glob("*.dylib")) if not p.is_symlink()]
    for library in libraries:
        check_binary(library, MACOS)
        for dependency in re.findall(r"^\t(\S+) \(", output("otool", "-L", library), re.M):
            sibling = dependency.startswith("@rpath/") and (prefix / "lib" / dependency[7:]).is_file()
            if not sibling and not dependency.startswith(("/usr/lib/", "/System/Library/")):
                raise SystemExit(f"{library.name} loads {dependency}")
        print(f"{library.name}: arm64 macOS {MANIFEST['deployment_target']}")


def framework(sdk):
    return OUT / sdk / "prefix/Frameworks/GEOS.framework"


def create_framework():
    arguments = []
    for sdk in SDKS:
        configure(sdk, "geos")
        binary = framework(sdk) / "GEOS"
        check_binary(binary, sdk)
        if output("otool", "-D", binary).splitlines()[-1] != "@rpath/GEOS.framework/GEOS":
            raise SystemExit(f"unexpected GEOS install name: {binary}")
        arguments.extend(["-framework", framework(sdk)])
    product = OUT / "GEOS.xcframework"
    with tempfile.TemporaryDirectory(dir=OUT) as temporary:
        staged = Path(temporary) / product.name
        run("xcodebuild", "-create-xcframework", *arguments, "-output", staged)
        if product.exists():
            shutil.rmtree(product)
        staged.rename(product)


def configure(sdk, key):
    if shutil.disk_usage(OUT).free < 4 * 1024**3:
        raise SystemExit(f"less than 4 GiB free at {OUT}")
    part = PARTS[key]
    source = unpack(key)
    build = OUT / sdk / "build" / key
    prefix = OUT / sdk / "prefix"
    os.environ["PKG_CONFIG_LIBDIR"] = str(prefix / "lib/pkgconfig")
    sysroot = output("xcrun", "--sdk", sdk, "--show-sdk-path")
    params = dict(root=HERE, sdk=sdk, source=source, prefix=prefix, sysroot=sysroot,
                  deployment_target=MANIFEST["deployment_target"], version=part["version"],
                  neutral_prefix=MANIFEST["neutral_prefix"])
    if sdk == MACOS:
        options = MANIFEST["macos"]["cmake"] + MANIFEST["macos"]["components"][key]
    else:
        options = MANIFEST["cmake"] + part["cmake"]
    cmake = ["-D" + option.format(**params) for option in options]
    cmake_dir = source / "build/cmake" if key == "zstd" else source
    if key == "geos" and sdk != MACOS:
        cmake_dir = HERE / "geos"  # one framework holding both GEOS APIs
    print(f"== {sdk} {key} {part['version']}", flush=True)
    run("cmake", "-G", "Ninja", "-S", cmake_dir, "-B", build, *cmake)
    check_cache(build)
    run("nice", "-n", "10", "cmake", "--build", build, "--parallel", os.getenv("NATIVE_JOBS", "5"))
    if key == "proj":
        canonical = canonical_database(build / "data/proj.db")
        # This release installs the data to CMAKE_INSTALL_FULL_DATADIR.
        # --prefix alone cannot relocate that absolute path.
        with tempfile.TemporaryDirectory(dir=build) as stage:
            run("env", f"DESTDIR={stage}", "cmake", "--install", build)
            installed = Path(stage) / MANIFEST["neutral_prefix"].lstrip("/")
            (installed / "share/proj/proj.db").write_bytes(canonical)
            shutil.copytree(installed, prefix, symlinks=True, dirs_exist_ok=True)
        if sdk == MACOS:
            install_proj_data(prefix)
    else:
        run("cmake", "--install", build, "--prefix", prefix)
    if key == "libtiff" and sdk != MACOS:
        config = prefix / "lib/cmake/tiff/TiffConfig.cmake"
        deps = (HERE / "tiff-deps.cmake").read_text()
        if not config.read_text().startswith(deps):
            config.write_text(deps + config.read_text())
    pkg_config(prefix, key, sdk)
    licenses = prefix / "share/licenses" / key
    licenses.mkdir(parents=True, exist_ok=True)
    for notice in part["notices"]:
        shutil.copy2(source / notice, licenses)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk", choices=(*SDKS, MACOS))
    args = parser.parse_args()
    if any(char.isspace() for char in str(OUT)):
        raise SystemExit(f"pkg-config needs a path without whitespace: {OUT}")
    if Path(MANIFEST["neutral_prefix"]).exists():
        raise SystemExit("the neutral data prefix must not exist")
    (OUT / "src").mkdir(parents=True, exist_ok=True)
    for variable in list(os.environ):
        if variable.startswith(("CMAKE_", "PKG_CONFIG_", "DYLD_")):
            del os.environ[variable]
    for variable in ("CC", "CXX", "SDKROOT", "DESTDIR",
                     "MACOSX_DEPLOYMENT_TARGET", "IPHONEOS_DEPLOYMENT_TARGET",
                     "CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS", "CPATH", "LIBRARY_PATH",
                     "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH"):
        os.environ.pop(variable, None)
    stage_tools()
    if args.sdk == MACOS:
        configure(MACOS, "geos")
    else:
        create_framework()
    for key in ("zstd", "xz", "webp", "jpeg-turbo", "libpng", "libtiff", "proj", "gdal"):
        configure(args.sdk, key)
    verify(args.sdk)


if __name__ == "__main__":
    main()
