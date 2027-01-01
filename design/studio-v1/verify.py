"""Offline structural checks for the Studio design kit."""

import json
import re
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
    visited, stack = set(), ["Q06"]
    while stack:
        code = stack.pop()
        require(code in graph, f"Missing task {code}")
        if code not in visited:
            visited.add(code)
            stack.extend(graph[code])
    require(visited == graph.keys(), f"Outside cutover scope: {graph.keys() - visited}")
    return issues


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
    require([p.name[:2] for p in boards] == [f"{i:02}" for i in range(1, 22)], "Board sequence")
    require([p.stem for p in boards[-2:]] == ["20-publish", "21-field-import"],
            "Reader board names")
    guide = (KIT / "README.md").read_text()
    for board in boards:
        require(f"(boards/{board.name})" in guide, f"Missing board link for {board.name}")
        with board.open("rb") as fp:
            require(fp.read(8) == b"\x89PNG\r\n\x1a\n", f"Invalid PNG {board}")
    for page in [KIT / "README.md", KIT / "TOUR.md", *DOCS.glob("studio*.md")]:
        for target in re.findall(r"\]\(([^()\s]+)\)", page.read_text()):
            if target.startswith(("https://", "#")):
                continue
            require((page.parent / target.split("#")[0]).exists(), f"{page.name} → {target}")
    return len(boards)


if __name__ == "__main__":
    tasks = check_tasks()
    print(f"{len(tasks)} tasks feed Q06, {check_routes(tasks)} menu routes, {check_kit()} boards")
