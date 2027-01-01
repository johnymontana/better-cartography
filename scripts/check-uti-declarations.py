#!/usr/bin/env python3
"""Match the shared document types in the two XcodeGen specs (PL-32)."""

import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
PROJECT = "com.bettercartography.bcarto.project"


def exports(path, owner):
    # Ruby's bundled YAML parser is also used by scripts/local_ci_plan.py.
    raw = subprocess.check_output([
        "ruby", "-ryaml", "-rjson", "-e",
        "puts JSON.generate(YAML.safe_load(File.read(ARGV[0])))", str(ROOT / path),
    ])
    targets = json.loads(raw)["targets"]
    types = {}
    for name, target in targets.items():
        properties = target.get("info", {}).get("properties", {})
        for declaration in properties.get("UTExportedTypeDeclarations", []):
            identifier = declaration["UTTypeIdentifier"]
            if identifier in types:
                raise ValueError(f"{path}: multiple exporters for {identifier}")
            if identifier == PROJECT and name != owner:
                raise ValueError(f"{path}: only {owner} may export {PROJECT}")
            types[identifier] = declaration
        if name == "Reader":
            imported = properties.get("UTImportedTypeDeclarations", [])
            documents = properties.get("CFBundleDocumentTypes", [])
            if any(t["UTTypeIdentifier"] == PROJECT for t in imported) or any(
                PROJECT in t.get("LSItemContentTypes", []) for t in documents
            ):
                raise ValueError(f"{path}: Reader cannot declare {PROJECT}")
    if PROJECT not in types:
        raise ValueError(f"{path}: missing {PROJECT} export on {owner}")
    return types


def check():
    mac = exports("app/project.yml", "BetterCartography")
    ios = exports("app/iOS/project.yml", "Authoring")
    for identifier in sorted(mac.keys() & ios.keys()):
        left, right = mac[identifier], ios[identifier]
        conforms = left["UTTypeConformsTo"]
        if not conforms or conforms != right["UTTypeConformsTo"]:
            raise ValueError(f"{identifier}: missing or inconsistent UTTypeConformsTo")
        extensions = left["UTTypeTagSpecification"]["public.filename-extension"]
        if not extensions or extensions != right["UTTypeTagSpecification"]["public.filename-extension"]:
            raise ValueError(f"{identifier}: missing or inconsistent public.filename-extension")
        print(f"{identifier}: document type matches")


if __name__ == "__main__":
    try:
        check()
    except (KeyError, TypeError, ValueError, AttributeError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f"error: invalid XcodeGen type declarations: {error}")
