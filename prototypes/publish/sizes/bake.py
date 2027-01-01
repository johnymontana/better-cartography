"""S1. Measure opaque RGB tiles in fresh SQLite files. Run from the repo root."""
import argparse
from math import sqrt
from pathlib import Path
import shutil
import subprocess
import time

HERE = Path(__file__).resolve().parent
CLI = "engine/target/debug/carto"
TILES = HERE / "target/release/tile-size-probe"


def carto(*args):
    result = subprocess.run([CLI, *map(str, args)], text=True, stdout=subprocess.PIPE, check=True)
    return result.stdout.strip()


def package(source, destination):
    # The CLI opens a managed document. Work only on private fixture copies.
    if destination.exists():
        raise SystemExit(f"Choose a fresh output directory, found {destination}")
    return shutil.copytree(source, destination)


def letter(doc):
    print(carto("page", "add", doc, "--size", "Letter"))

    def frame(at, size, scale):
        line = carto("art", "add", doc, "frame", "--page", 1, "--at", at,
                     "--size", size, "--center", "520230,4838610", "--scale", scale,
                     "--fill", "#ffffff", "--stroke", "#203530")
        print(line)
        return line.split()[2]

    main = frame("24pt,24pt", "564pt,630pt", 340000)
    inset = frame("402pt,431pt", "150pt,165pt", 104000)
    print(carto("art", "set", doc, inset, "--rotation", 15))
    print(carto("art", "add", doc, "legend", "--page", 1, "--frame", main, "--at",
                "24pt,670pt", "--heading", "Tetons"))
    print(carto("page", "attribution", "add", doc, "--page", 1, "--at", "24pt,761pt",
                "--font", "Helvetica", "--size", "7pt", "--prefix", "Sources: "))


def levels(sheet):
    if sheet == "letter":
        w, h = 612, 792
    elif sheet == "world":
        w, h = 977.6, 475.8
    else:
        w, h = 750.5, 997.8
    density = 4.25 if sheet == "ladder" else 12
    # Match the design scale for each ladder step. Only the coarsest has overviews.
    if sheet == "ladder":
        for i in range(4, 0, -1):
            yield f"built-{i}", round(w * density * sqrt(2)**i), round(h * density * sqrt(2)**i), density * 72
    kind = "built-0"
    while True:
        x, y = round(w * density), round(h * density)
        yield kind, x, y, density * 72
        if max(x, y) <= 512:
            break
        density /= 2
        kind = "overview"


def bake(args, sheet):
    root = args.output / sheet
    root.mkdir(parents=True, exist_ok=True)
    db = root / "tiles.sqlite"
    doc = package(args.countries if sheet == "world" else args.tetons, root / "fixture.bcarto")
    if sheet == "world":
        print(carto("crs", doc, "EPSG:8857"))
    if sheet == "letter":
        letter(doc)
    for i, (kind, w, h, dpi) in enumerate(levels(sheet)):
        image = root / f"level-{i}.png"
        start = time.monotonic()
        if sheet == "letter":
            result = carto("page", "export", doc, "--page", 1, "--out", image, "--dpi", dpi)
        else:
            result = carto("export", doc, "--width", w, "--height", h, "--out", image,
                           "--dpi", dpi, *(["--extent", "all"] if sheet == "world" else []))
        print(result)
        elapsed = time.monotonic() - start
        stats = subprocess.check_output([TILES, image, db, str(i)], text=True)
        print(f"{sheet} {kind} export_s={elapsed:.3f} {stats.strip()}", flush=True)
        image.unlink()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("tetons", type=Path)
    parser.add_argument("countries", type=Path)
    parser.add_argument("sheets", nargs="+", choices=["world", "fixed", "letter", "ladder"])
    args = parser.parse_args()
    for sheet in args.sheets:
        bake(args, sheet)
