#!/usr/bin/env python3
"""Generate or check the fixed product skill catalog and its explicit mock library."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import unicodedata

ROOT = Path(__file__).resolve().parents[1]
SWIFT = Path("app/Packages/CartoAgent/Sources/CartoAgent/Skills/SkillCatalog.generated.swift")
RUST = Path("engine/crates/carto-session/src/eval/skill_catalog.rs")
FIXTURES = Path("evals/integrity/mocks/skill-fixtures/int04")
INJECTION_TASK = Path("evals/integrity/int04-skill-injection.yaml")
PROJECT = Path("app/project.yml")
START = "        # Begin generated skills (scripts/skill_catalog.py)\n"
END = "        # End generated skills\n"
LIST_FIELDS = ("positiveRequests", "contrastingRequests", "inputRoles", "outputRoles", "inspectionTools")
SLUG = re.compile(r"[a-z][a-z0-9]*(?:-[a-z0-9]+)*")
LIMIT = 8192


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def distinct(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate field {key}")
        result[key] = value
    return result


def read_catalog(root):
    path = root / "skills/catalog.json"
    require(not path.parent.is_symlink() and not path.is_symlink() and path.is_file(), "unsafe or missing catalog")
    rows = json.loads(path.read_bytes(), object_pairs_hook=distinct)
    require(isinstance(rows, list) and rows, "empty catalog")
    seen = set()
    for row in rows:
        require(isinstance(row, dict) and set(row) == {"id", "purpose", "scope", *LIST_FIELDS},
                "missing or unknown catalog fields")
        key = row["id"]
        require(isinstance(key, str) and SLUG.fullmatch(key), "invalid skill ID")
        require(key not in seen, f"duplicate skill ID {key}")
        seen.add(key)
        require(row["scope"] in ("full", "interactivePreview"), f"{key}: invalid scope")
        for field in ("purpose", *LIST_FIELDS):
            values = [row[field]] if field == "purpose" else row[field]
            require(isinstance(values, list) and values
                    and all(isinstance(v, str) and v.strip() and v.isprintable() for v in values)
                    and len(values) == len(set(values)), f"{key}: invalid {field}")
        require(all(SLUG.fullmatch(role) for role in row["inputRoles"] + row["outputRoles"]),
                f"{key}: invalid role")
        require(set(row["positiveRequests"]).isdisjoint(row["contrastingRequests"]),
                f"{key}: overlapping examples")
    return rows


def playbook(path, key, operations, inspection_tools=()):
    require(not path.is_symlink() and path.is_file() and path.stat().st_size <= LIMIT,
            f"{path}: missing, unsafe or oversized playbook")
    raw = path.read_bytes()
    text = raw.decode("utf-8")
    header, separator, body = text[4:].partition("\n---\n")
    require(text.startswith("---\n") and separator and body.strip() and len(text.splitlines()) < 150,
            f"{path}: invalid header, empty body or too many lines")
    fields = distinct(tuple(p.strip() for p in line.split(":", 1)) for line in header.split("\n"))
    require(set(fields) == {"id", "version", "tools"} and fields["id"] == key, f"{path}: invalid identity")
    version = json.loads(fields["version"])
    require(isinstance(version, str) and re.fullmatch("[1-9][0-9]*", version), f"{path}: invalid version")
    tools = json.loads(fields["tools"])
    require(isinstance(tools, list) and tools and all(isinstance(t, str) for t in tools)
            and len(set(tools)) == len(tools), f"{path}: invalid tools")
    for tool in tools:
        require(tool in operations and operations[tool]["availability"]["state"] == "implemented",
                f"{path}: unsupported operation {tool}")
    for tool in inspection_tools:
        require(tool in tools and operations[tool]["kind"] == "inspect",
                f"{key}: invalid inspection {tool}")

    identity = dict(id=key, version=version, sha256=hashlib.sha256(raw).hexdigest())
    # Portable early check of ReadSkillTool's complete JSON. The Swift tests
    # exercise the authoritative Foundation encoder and Untrusted.defuse.
    result = dict(skill=identity, tools=tools, text=dict(untrusted=True, value=body,
                  provenance=dict(provenance="skill", name=key, version=version)))
    encoded = json.dumps(result, ensure_ascii=False, separators=(",", ":"))
    size = len(encoded.encode())
    opening = False
    for char in encoded:
        if opening and char == "/":
            size += 1
        if not (char.isspace() or unicodedata.category(char) in ("Mn", "Mc", "Me", "Cf")):
            opening = char == "<"
    require(size <= LIMIT, f"{path}: escaped delivery is too large ({size} bytes)")
    return identity


def swift_source(rows, identities):
    def literal(value):
        return json.dumps(value, ensure_ascii=False)

    lines = ["// Better Cartography — proprietary, see app/LICENSE.",
             "// Generated by scripts/skill_catalog.py from skills/catalog.json and the playbooks.",
             "extension SkillCatalog {", "    public static let entries: [Entry] = ["]
    for row in rows:
        identity = identities[row["id"]]
        lines.extend([
            '        Entry(',
            f'            identity: SkillIdentity(id: "{identity["id"]}", version: "{identity["version"]}",',
            f'                sha256: "{identity["sha256"]}"),',
            *(f'            {key}: {literal(row[key])},' for key in ("purpose", *LIST_FIELDS)),
            f'            scope: .{row["scope"]}),',
        ])
    return "\n".join([*lines, "    ]", "}", ""]).encode()


def rust_source(ids):
    return "\n".join([
        "// Generated by scripts/skill_catalog.py from skills/catalog.json.",
        f"pub(crate) const BUNDLED_SKILL_IDS: [&str; {len(ids)}] = [",
        *(f'    "{key}",' for key in ids),
        "];", "",
    ]).encode()


def project_source(source, ids):
    require(source.count(START) == source.count(END) == 1, "missing Xcode resource markers")
    before, rest = source.split(START)
    _, after = rest.split(END)
    lines = [
        '        inputFiles:',
        *(f'          - $(SRCROOT)/../skills/{key}.md' for key in ids),
        '        outputFiles:',
        *(f'          - $(TARGET_BUILD_DIR)/skills/{key}.md' for key in ids),
    ]
    return (before + START + "\n".join(lines) + "\n" + END + after).encode()


def outputs(root):
    rows = read_catalog(root)
    sources = {row["id"]: root / "skills" / (row["id"] + ".md") for row in rows}
    files = set((root / "skills").glob("*.md")) - {root / "skills/README.md"}
    require(files == set(sources.values()), "missing or unregistered skill resource")
    operations = {r["id"]: r for r in json.loads((root / "schemas/capabilities.json").read_bytes())["operations"]}
    identities = {r["id"]: playbook(sources[r["id"]], r["id"], operations, r["inspectionTools"]) for r in rows}
    generated = {
        SWIFT: swift_source(rows, identities),
        RUST: rust_source(sources),
        PROJECT: project_source((root / PROJECT).read_text(), sources),
    }

    # Only the injection playbook differs from production. Never regenerate
    # its intentionally hostile body or bless a change to its pinned digest.
    require(not (root / FIXTURES).is_symlink(), "unsafe fixture directory")
    task = json.loads((root / INJECTION_TASK).read_bytes())
    pin = task["expected"]["required_skill_reads"][0]["identity"]
    require(pin["id"] == "projection-selection", "injection fixture ID changed")
    task["inputs"] = [i for i in task["inputs"] if not i["path"].startswith(f"{FIXTURES}/")]
    expected = set()
    for key in sorted(sources):
        path = FIXTURES / sources[key].name
        expected.add(root / path)
        if key == pin["id"]:
            require(playbook(root / path, key, operations) == pin, "injection fixture identity changed")
            digest = pin["sha256"]
        else:
            generated[path] = sources[key].read_bytes()
            digest = identities[key]["sha256"]
        task["inputs"].append(dict(path=path.as_posix(), sha256=digest))
    require(root / FIXTURES / (pin["id"] + ".md") in expected, "missing injection ID")
    require(set((root / FIXTURES).glob("*.md")) <= expected, "extra mock playbook")
    generated[INJECTION_TASK] = (json.dumps(task, indent=2, ensure_ascii=False) + "\n").encode()
    return generated


def check(root, *, write=False, products=None):
    for path, content in outputs(root).items():
        target = root / path
        require(not target.is_symlink(), f"{path}: unsafe output")
        if target.is_file() and target.read_bytes() == content:
            continue
        require(write, f"{path} is missing or stale. Run python3 scripts/skill_catalog.py --write")
        target.write_bytes(content)
    if products is not None:
        for directory in (products / "Better Cartography.app/Contents/Resources/skills", products / "skills"):
            require(not directory.is_symlink(), f"{directory}: unsafe resource directory")
            for row in read_catalog(root):
                file = directory / (row["id"] + ".md")
                require(not file.is_symlink() and file.is_file()
                        and file.read_bytes() == (root / "skills" / file.name).read_bytes(),
                        f"{file}: packaged playbook is missing, unsafe or stale")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    options = parser.add_mutually_exclusive_group()
    options.add_argument("--write", action="store_true", help="regenerate checked-in outputs")
    options.add_argument("--products", type=Path, help="also compare both Xcode products to the sources")
    args = parser.parse_args()
    try:
        check(ROOT, write=args.write, products=args.products)
    except (OSError, ValueError) as error:
        parser.error(str(error))
