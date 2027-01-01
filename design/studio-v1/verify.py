"""Offline structural checks for the Studio design kit."""

import json
import re
import runpy
from pathlib import Path

KIT = Path(__file__).resolve().parent
ROOT = KIT.parents[1]
DOCS = ROOT / "docs/design"
URL = "https://github.com/johnymontana/better-cartography/issues/"


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def check_tasks():
    graph, issues = {}, {}
    for line in (DOCS / "studio-roadmap.md").read_text().splitlines():
        if not line.startswith("| ["):
            continue
        _, link, _, dependencies, _, _ = (field.strip() for field in line.split("|"))
        match = re.fullmatch(r"\[([A-Z]?\d\d) · #(\d+)\]\(" + re.escape(URL) + r"\2\)", link)
        require(match, f"Invalid issue link {link}")
        code, number = match.groups()
        require(code not in graph and number not in issues.values(), f"Repeated issue {code}")
        needs = [] if dependencies == "None" else dependencies.split(", ")
        # Entries are printed in a valid execution order, so no edge can point forward.
        require(set(needs) <= graph.keys(), f"Missing or forward dependency in {code}")
        graph[code], issues[code] = needs, number
    require([c for c in graph if not graph[c]] == ["00"], "Expected a single handoff root")
    require(prerequisites(graph, "Q06") == graph.keys(), "Tasks outside cutover scope")
    return issues


def prerequisites(graph, target):
    visited, stack = set(), [target]
    while stack:
        code = stack.pop()
        require(code in graph, f"Missing task {code}")
        if code not in visited:
            visited.add(code)
            stack.extend(graph[code])
    return visited


def check_routes(issues):
    routes = (DOCS / "studio-routes.md").read_text().splitlines()
    count = 0
    for line in routes:
        if not line.startswith("| ") or " → " not in line:
            continue
        owners = re.findall(r"\[([A-Z]\d\d)\]\(" + re.escape(URL) + r"(\d+)\)", line)
        require(owners and all(issues.get(c) == n for c, n in owners), f"Check owners: {line}")
        count += 1
    require(count >= 88, "Incomplete menu inventory relative to 43ad539b and S01")
    for title in ("Workbench", "Drawing Board", "Proof Room"):
        require(any(f"View → {title} |" in row and "chooseStudioMode" in row for row in routes),
                f"Missing Studio mode route: {title}")
    return count


def check_kit():
    registry = json.loads((DOCS / "package-registry.json").read_text())["studio_replacement"]
    for key in ("path", "boards", "prototype_path", "run", "study", "adoption_plan",
                "dependencies", "parity"):
        require((ROOT / registry[key]).exists(), f"Missing {registry[key]}")
    boards = sorted((KIT / "boards").glob("*.png"))
    require([p.name[:2] for p in boards] == [f"{i:02}" for i in range(1, 20)], "Board sequence")
    guide = (KIT / "README.md").read_text()
    for board in boards:
        require(f"(boards/{board.name})" in guide, f"Missing board link for {board.name}")
        with board.open("rb") as fp:
            require(fp.read(8) == b"\x89PNG\r\n\x1a\n", f"Invalid PNG {board}")
    for page in [*KIT.glob("*.md"), *DOCS.glob("studio*.md")]:
        for target in re.findall(r"\]\(([^()\s]+)\)", page.read_text()):
            if target.startswith(("https://", "#")):
                continue
            require((page.parent / target.split("#")[0]).exists(), f"{page.name} → {target}")
    return len(boards)


def check_scene_backlog():
    record = json.loads((DOCS / "package-registry.json").read_text())["studio_scenes"]
    for key in ("study", "walkthrough", "discovery", "spec_path", "routes", "dependencies"):
        require((ROOT / record[key]).is_file(), f"Missing {record[key]}")
    contract = (ROOT / record["spec_path"]).read_text()
    for code in record["requirement_families"]:
        require(f"**{code} · " in contract, f"Missing scene requirement {code}")

    # The Studio replacement uses overlapping task codes. Verify this graph separately.
    graph = {"Handoff": [], "#89": []}
    issues = {"Handoff": "1223", "#89": "89"}
    link = r"\[([A-Z]\d\d) · #(\d+)\]\(" + re.escape(URL) + r"\2\)"
    for line in (ROOT / record["dependencies"]).read_text().splitlines():
        if not line.startswith("| ["):
            continue
        _, label, needs, outcome, check, _ = (part.strip() for part in line.split("|"))
        match = re.fullmatch(link + r"(?: · human)?", label)
        require(match and outcome and check, f"Invalid scene row {line}")
        code, number = match.groups()
        require(code not in graph and number not in issues.values() and number != "1229",
                f"Repeated task or acceptance index in {label}")
        dependencies = needs.split(", ")
        require(set(dependencies) <= graph.keys(), f"Missing or forward dependency in {code}")
        graph[code], issues[code] = dependencies, number
    require(len(graph) == 64 and graph.get("A01") == ["Handoff"], "Incomplete scene backlog")
    require(graph["S01"] == ["A01"] and "#89" in graph["W01"], "Missing selection or web baseline")
    require(prerequisites(graph, "Q06") == graph.keys() - {"G04", "G05"},
            "Expected all base tasks and no optional formats at Q06")
    routes = (ROOT / record["routes"]).read_text().split("## Proposed scene routes")[-1]
    owners = re.findall(link, routes)
    require(owners and all(issues.get(c) == n for c, n in owners), "Check scene route owners")
    return len(issues) - 2


def check_scene_study():
    studio = KIT / "Studio/Sources/Studio"
    scene = (studio / "Resources/scenes.js").read_text()
    bridge = (studio / "SceneStudy.swift").read_text()
    for name in ("studioMode", "studioAction"):
        require(f"window.{name}" in bridge and f"window.{name}=" in scene,
                f"Missing scene bridge {name}")
    bundle = runpy.run_path(str(KIT / "bundle-study.py"))["bundle"]()
    for marker in ('data-start="scenes"', 'id="scene-study"', 'srcdoc="',
                   "window.tetonsGrid =", "window.drawTerrain =", "window.studioMode="):
        require(marker in bundle, f"Missing bundle element {marker}")
    require("Studio/Sources/Studio/Resources/" not in bundle, "Unbundled scene asset")


if __name__ == "__main__":
    tasks = check_tasks()
    check_scene_study()
    print(f"Studio UI · {len(tasks)} tasks feed Q06, {check_routes(tasks)} menu routes, {check_kit()} boards")
    print(f"3D · {check_scene_backlog()} tasks, scene routes checked, offline study bundled")
