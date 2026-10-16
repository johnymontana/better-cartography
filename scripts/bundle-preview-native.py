#!/usr/bin/env python3
"""Stage and audit the pinned internal-preview native runtime (no signing)."""

import argparse
import hashlib
import json
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "deps/preview/native-dependencies.json"
PINS = json.loads(MANIFEST.read_text())
SYSTEM = ("/usr/lib/", "/System/Library/")
MACHO_MAGIC = {bytes.fromhex(value) for value in (
    "feedface", "feedfacf", "cefaedfe", "cffaedfe",  # Mach-O 32/64
    "cafebabe", "bebafeca", "cafebabf", "bfbafeca",  # universal 32/64
)}


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def dependencies(path):
    return [line.strip().split(" (", 1)[0]
            for line in run("otool", "-L", str(path)).splitlines()[1:]]


def rpaths(path):
    lines = run("otool", "-l", str(path)).splitlines()
    return [lines[i + 2].strip().split(" (", 1)[0].removeprefix("path ")
            for i, line in enumerate(lines) if line.strip() == "cmd LC_RPATH"]


def formula_prefix(name):
    prefix = (Path("/opt/homebrew/opt") / name).resolve(strict=True)
    if prefix.parent.name != name or prefix.name != PINS["homebrew"][name]["version"]:
        raise ValueError(f"Pinned {name} version differs: {prefix}")
    return prefix


def check_dependencies():
    for name, pin in PINS["homebrew"].items():
        prefix = formula_prefix(name)
        for notice in pin["notices"]:
            if not (prefix / notice).is_file():
                raise ValueError(f"Missing {name} notice: {notice}")


def formula_for(path, native_prefix):
    if path.is_relative_to(native_prefix):
        if not path.name.startswith("libgdal."):
            raise ValueError(f"Unexpected custom native library: {path}")
        return "gdal"
    for name in PINS["homebrew"]:
        if path.is_relative_to(formula_prefix(name)):
            return name
    raise ValueError(f"Unapproved dependency (do not bundle wholesale Homebrew): {path}")


def resolve_dependency(dep, owner):
    if dep.startswith(SYSTEM):
        return None
    if dep.startswith("@loader_path/"):
        candidate = owner.parent / dep.removeprefix("@loader_path/")
    elif dep.startswith("@rpath/"):
        # GEOS/webp use colocated @rpath siblings. Refuse unresolved paths rather
        # than accidentally finding a different formula through global DYLD state.
        candidate = owner.parent / dep.removeprefix("@rpath/")
    elif dep.startswith("/"):
        candidate = Path(dep)
    else:
        raise ValueError(f"Unsupported dependency {dep} in {owner}")
    return candidate.resolve(strict=True)


def closure(prefix):
    prefix = prefix.resolve(strict=True)
    pending = [(prefix / "lib/libgdal.dylib").resolve(strict=True)]
    found = {}
    while pending:
        path = pending.pop()
        if path in found:
            continue
        formula = formula_for(path, prefix)
        if run("lipo", "-archs", str(path)) != "arm64":
            raise ValueError(f"Preview requires arm64-only dependency: {path}")
        edges = {dep: resolve_dependency(dep, path) for dep in dependencies(path)}
        found[path] = {"formula": formula, "edges": edges}
        pending.extend(p for p in edges.values() if p is not None and p != path)
    names = [p.name for p in found]
    if len(set(names)) != len(names):
        raise ValueError("Two native libraries have the same basename")
    return found


def report_closure(found):
    return [{"file": p.name, "source": str(p), "sha256": sha256(p),
             "formula": row["formula"], "bytes": p.stat().st_size,
             "dependencies": list(row["edges"])} for p, row in sorted(found.items())]


def executable_native_changes(deps, found):
    """Relocate direct native links, including terrain's direct PROJ calls."""
    changes = []
    for dep in deps:
        if Path(dep).name.startswith("libgdal."):
            # Replace development GDAL with the curated private driver build.
            target = next(p for p in found if found[p]["formula"] == "gdal")
        elif dep.startswith("/") and not dep.startswith(SYSTEM):
            # Homebrew's opt path can be a symlink to the pinned Cellar input.
            target = Path(dep).resolve(strict=True)
            if target not in found:
                raise ValueError(f"Executable native dependency is outside the pinned closure: {dep}")
        else:
            continue
        changes += ["-change", dep, f"@executable_path/../Frameworks/{target.name}"]
    return changes


def source_archives(archives=None):
    """Download separately in the build script; never fetch while packaging."""
    archives = archives or ROOT / "deps/downloads/preview"
    for name, pin in PINS["homebrew"].items():
        if "source_url" not in pin:
            continue
        path = archives / pin["source_url"].rsplit("/", 1)[1]
        if not path.is_file() or sha256(path) != pin["source_sha256"]:
            raise ValueError(f"Missing or changed {name} source archive: {path}")
        yield name, path


def copy_notices(resources, prefix, found, archives=None):
    folder = resources / "licenses/native"
    folder.mkdir(parents=True, exist_ok=True)
    used = {row["formula"] for row in found.values()}
    for name in sorted(used):
        target = folder / name
        target.mkdir(exist_ok=True)
        if name == "gdal":
            shutil.copy2(prefix / "LICENSE.TXT", target / "LICENSE.TXT")
            continue
        source = formula_prefix(name)
        for notice in PINS["homebrew"][name]["notices"]:
            shutil.copy2(source / notice, target / notice)
        # Exact bottle/build provenance and formula are useful for replacement.
        for file in (source / ".brew" / f"{name}.rb", source / "INSTALL_RECEIPT.json"):
            shutil.copy2(file, target / file.name)
    for name, archive in source_archives(archives):
        target = folder / name
        target.mkdir(exist_ok=True)
        shutil.copy2(archive, target / archive.name)
        if name == "jpeg-turbo":
            # Homebrew omits the referenced IJG notice from its package root.
            with tarfile.open(archive) as tar:
                candidates = [m for m in tar.getmembers() if m.name.endswith("/README.ijg")]
                if len(candidates) != 1:
                    raise ValueError("Pinned JPEG source must contain one README.ijg")
                with tar.extractfile(candidates[0]) as stream:
                    (target / "README.ijg").write_bytes(stream.read())
    (folder / "README.txt").write_text(
        "Native libraries for the internal Better Cartography preview.\n"
        "Versions, source hashes and relocated binary hashes are recorded in "
        "../../native-dependencies.json. GDAL was built by deps/build-preview-native.sh.\n"
        "GEOS remains dynamically linked. Its complete pinned upstream source archive "
        "and the Homebrew build formula accompany its LGPL notice. You may replace "
        "libgeos.3.14.1.dylib and libgeos_c.1.20.5.dylib with ABI-compatible builds; "
        "after replacement, ad-hoc sign the replaced libraries and app again.\n"
        "This software is based in part on the work of the Independent JPEG Group.\n"
        "Only liblzma from XZ Utils is included, under 0BSD, not its GPL tools.\n"
        "PROJ datum-grid attribution and licenses are preserved in "
        "../../proj/copyright_and_licenses.csv and the accompanying README files.\n")


def audit_macho(app, main):
    """Check every Mach-O, including optional plug-ins and the spatial extension.

    Resolve actual LC_RPATH entries in each loader's context, not an assumed
    Frameworks directory. Unreferenced plug-ins are checked as dlopen targets
    of the main executable; helper executables get their own executable path.
    LC_ID_DYLIB names are identities, not load requests, and are excluded.
    """
    binaries = {}
    symlinks = 0
    for path in app.rglob("*"):
        if path.is_symlink():
            symlinks += 1
            resolved = path.resolve(strict=True)
            if not resolved.is_relative_to(app):
                raise ValueError(f"Symlink escapes bundle: {path}")
        if not path.is_file():
            continue
        with path.open("rb") as stream:
            magic = stream.read(4)
        if magic not in MACHO_MAGIC:
            continue
        binary = path.resolve(strict=True)
        if binary in binaries:
            continue
        ids = run("otool", "-D", str(binary)).splitlines()[1:]
        binaries[binary] = {
            "dependencies": [dep for dep in dependencies(binary) if dep not in ids],
            "rpaths": rpaths(binary),
            "executable": bool(re.search(r"\bEXECUTE\b", run("otool", "-hv", str(binary)))),
        }
        if "arm64" not in run("lipo", "-archs", str(binary)).split():
            raise ValueError(f"Mach-O has no arm64 slice: {binary}")
    if main not in binaries:
        raise ValueError(f"Main executable is not a bundled Mach-O: {main}")

    def bounded(path, owner):
        normalized = path.resolve()
        if str(normalized).startswith(SYSTEM):
            return normalized
        if not normalized.is_relative_to(app):
            raise ValueError(f"Runtime path escapes bundle: {path} in {owner}")
        return normalized

    def expand(path, owner, executable):
        if path.startswith("@loader_path/"):
            return bounded(owner.parent / path.removeprefix("@loader_path/"), owner)
        if path == "@loader_path":
            return owner.parent
        if path.startswith("@executable_path/"):
            return bounded(executable.parent / path.removeprefix("@executable_path/"), owner)
        if path == "@executable_path":
            return executable.parent
        if path.startswith(SYSTEM):
            return Path(path)
        raise ValueError(f"Non-relocatable runtime path {path} in {owner}")

    graph = {binary: set() for binary in binaries}
    seen = set()
    visited = set()

    def visit(binary, executable, inherited):
        row = binaries[binary]
        search = tuple(dict.fromkeys([expand(p, binary, executable) for p in row["rpaths"]] + list(inherited)))
        key = (binary, executable, search)
        if key in seen:
            return
        seen.add(key)
        visited.add(binary)
        for dep in row["dependencies"]:
            if dep.startswith(SYSTEM):
                continue
            if dep.startswith("@rpath/"):
                tail = dep.removeprefix("@rpath/")
                candidates = [bounded(directory / tail, binary) for directory in search]
                candidate = next((p for p in candidates if p.is_file() or str(p).startswith(SYSTEM)), None)
                if candidate is None:
                    raise ValueError(f"Unresolved @rpath dependency {dep} in {binary}")
            else:
                candidate = expand(dep, binary, executable)
            if str(candidate).startswith(SYSTEM):
                continue
            if candidate not in binaries:
                raise ValueError(f"Missing/non-Mach-O dependency {dep} in {binary}: {candidate}")
            if candidate != binary:
                graph[binary].add(candidate)
            visit(candidate, executable, search)

    for binary, row in binaries.items():
        if row["executable"]:
            visit(binary, binary, ())
    main_paths = tuple(expand(p, main, main) for p in binaries[main]["rpaths"])
    for binary in binaries:
        if binary not in visited:
            visit(binary, main, main_paths)
    return {"mach_o_count": len(binaries), "symlink_count": symlinks,
            "mach_o_files": sorted(str(p.relative_to(app)) for p in binaries),
            "mach_o_executables": sorted(str(p.relative_to(app)) for p, row in binaries.items() if row["executable"]),
            "mach_o_dependencies": {str(p.relative_to(app)): sorted(str(d.relative_to(app)) for d in edges)
                                    for p, edges in sorted(graph.items())}}


def verify_app(app):
    app = app.resolve(strict=True)
    with (app / "Contents/Info.plist").open("rb") as stream:
        executable = plistlib.load(stream)["CFBundleExecutable"]
    main = (app / "Contents/MacOS" / executable).resolve(strict=True)
    manifest = json.loads((app / "Contents/Resources/native-dependencies.json").read_text())
    for row in manifest["libraries"]:
        if not (app / "Contents/Frameworks" / row["file"]).is_file():
            raise ValueError(f"Missing native library: {row['file']}")
    audit = audit_macho(app, main)
    for required in ("gdal/gdalvrt.xsd", "proj/proj.db", "proj/proj.ini",
                     "proj/copyright_and_licenses.csv", "licenses/native/geos/COPYING"):
        if not (app / "Contents/Resources" / required).is_file():
            raise ValueError(f"Required native resource missing: {required}")
    return {"verified": True, "native_library_count": len(manifest["libraries"]),
            "architecture": run("lipo", "-archs", str(main)), **audit}


def bundle(app, prefix, archives=None):
    prefix = prefix.resolve(strict=True)
    found = closure(prefix)
    # Validate archives and all inputs before touching the staging bundle.
    list(source_archives(archives))
    frameworks = app / "Contents/Frameworks"
    resources = app / "Contents/Resources"
    frameworks.mkdir(parents=True, exist_ok=True)
    resources.mkdir(parents=True, exist_ok=True)
    entries = report_closure(found)
    for path, row in found.items():
        destination = frameworks / path.name
        shutil.copy2(path, destination)
        destination.chmod(0o755)
        args = ["install_name_tool", "-id", f"@rpath/{path.name}"]
        for dep, resolved in row["edges"].items():
            if resolved is not None and resolved != path:
                args += ["-change", dep, f"@loader_path/{resolved.name}"]
        for path_value in rpaths(destination):
            if path_value.startswith("/") and not path_value.startswith(SYSTEM):
                args += ["-delete_rpath", path_value]
        subprocess.run(args + [str(destination)], check=True)
    with (app / "Contents/Info.plist").open("rb") as stream:
        executable = plistlib.load(stream)["CFBundleExecutable"]
    main = app / "Contents/MacOS" / executable
    changes = ["install_name_tool", *executable_native_changes(dependencies(main), found)]
    for path_value in rpaths(main):
        if path_value.startswith("/") and not path_value.startswith(SYSTEM):
            changes += ["-delete_rpath", path_value]
    if len(changes) > 1:
        subprocess.run(changes + [str(main)], check=True)
    shutil.copytree(prefix / "share/gdal", resources / "gdal", dirs_exist_ok=True)
    shutil.copytree(formula_prefix("proj") / "share/proj", resources / "proj", dirs_exist_ok=True)
    copy_notices(resources, prefix, found, archives)
    for row in entries:
        row["relocated_sha256_before_signing"] = sha256(frameworks / row["file"])
        original = Path(row["source"])
        if row["formula"] == "gdal":
            row["source"] = "native-prefix/" + str(original.relative_to(prefix))
        else:
            name = row["formula"]
            row["source"] = (f"homebrew/{name}/{PINS['homebrew'][name]['version']}/"
                             + str(original.relative_to(formula_prefix(name))))
        # Load paths in the original binary identify Homebrew formulae or the
        # build prefix. Keep the distributed report free of workspace paths.
        row["dependencies"] = dependencies(frameworks / row["file"])
    manifest = {"format": 1, "purpose": "internal ad-hoc preview", "pins": PINS,
                "proj_data": "Full installed PROJ 9.8.1 / proj-data 1.24 data, including grids",
                "libraries": entries}
    (resources / "native-dependencies.json").write_text(json.dumps(manifest, indent=2) + "\n")
    return verify_app(app)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path)
    parser.add_argument("--prefix", type=Path)
    parser.add_argument("--archives", type=Path, help="Read-only directory of manifest-pinned native notice archives")
    parser.add_argument("--report", type=Path)
    parser.add_argument("--audit-prefix", action="store_true")
    parser.add_argument("--verify-only", action="store_true")
    parser.add_argument("--check-dependencies", action="store_true")
    args = parser.parse_args()
    if args.verify_only:
        if args.app is None:
            parser.error("--verify-only needs --app")
        result = verify_app(args.app)
    else:
        check_dependencies()
        if args.check_dependencies:
            result = {"pinned_dependencies_verified": True}
        elif args.audit_prefix:
            if args.prefix is None:
                parser.error("--audit-prefix needs --prefix")
            result = {"libraries": report_closure(closure(args.prefix))}
        else:
            if args.app is None or args.prefix is None:
                parser.error("packaging needs --app and --prefix")
            result = bundle(args.app.resolve(strict=True), args.prefix, args.archives)
    if args.report:
        args.report.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Native preview packaging failed: {error}")
