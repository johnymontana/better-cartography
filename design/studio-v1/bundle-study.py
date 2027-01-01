"""Bundle both Studio studies into one offline HTML file, opening in 3D."""

import argparse
from html import escape
from pathlib import Path
import re

KIT = Path(__file__).resolve().parent
RESOURCES = KIT / "Studio/Sources/Studio/Resources"


def bundle():
    studies = (KIT / "studies.html").read_text(encoding="utf-8")
    scene = (RESOURCES / "scenes.html").read_text(encoding="utf-8")

    def inline(match):
        name = match.group(1)
        tag = "style" if name.endswith(".css") else "script"
        source = (RESOURCES / name).read_text(encoding="utf-8")
        if f"</{tag}" in source.lower():
            raise ValueError(f"Cannot embed a literal closing {tag} tag in {name}")
        return f"<{tag}>\n{source}\n</{tag}>"

    scene = re.sub(r'<link rel="stylesheet" href="([\w.-]+\.css)">', inline, scene)
    scene = re.sub(r'<script src="([\w.-]+\.js)"></script>', inline, scene)
    frame = 'src="Studio/Sources/Studio/Resources/scenes.html"'
    start = 'id="scene-template" data-start="a"'
    if studies.count(frame) != 1 or studies.count(start) != 1:
        raise ValueError("Expected one scene template in studies.html")
    studies = studies.replace(start, 'id="scene-template" data-start="scenes"')
    return studies.replace(frame, f'srcdoc="{escape(scene)}"')


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="Path to the standalone HTML file")
    args = parser.parse_args()
    args.output.write_text(bundle(), encoding="utf-8")
