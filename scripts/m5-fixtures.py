#!/usr/bin/env python3
"""Generate the M5 seed fixture pack (testdata/m5, #839, #365 task 4).

Small, synthetic, deterministic inputs for M5 illustration, layout and print
tests. Every byte is generated here from literal values with the Python
standard library only, so the pack is identical on every machine. JSON is
written with sorted keys, two-space indentation and Python's shortest float
repr, which Rust's serde_json reads back exactly.

The expected result of each fixture (sizes, bounds, areas, lengths, refusal
reasons and the sha256 of its bytes) is a literal in SPEC below and is never
read back from the output. The generator checks its output against SPEC by an
independent computation (Gauss-Legendre areas, Simpson lengths, derivative
roots for bounds) and refuses to write or pass a check otherwise:
regenerating cannot silently approve a change. Changing a fixture means
changing its data and its SPEC entry together, in review.

The real-file corpus #365 asks for (customer files, AI/EPS samples,
commercial fonts) is the owner's decision D-3 and is not here. Fixtures that
need fetched, uncommitted data name it under `inputs` with its pinned sha256;
tests that use them skip with a reason when it is absent.

Usage (from the repository root):

    python3 scripts/m5-fixtures.py --check          # regenerate and compare with testdata/m5
    python3 scripts/m5-fixtures.py --write          # write testdata/m5
    python3 scripts/m5-fixtures.py --write --out D  # write into directory D
    python3 scripts/m5-fixtures.py --print-hashes   # sha256 of each output, unchecked

`testdata/fetch.sh --m5` runs --check after fetching the Natural Earth inputs.
UPDATE_GOLDEN does not apply to this pack.
"""
import argparse
import hashlib
import json
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PACK_DIR = ROOT / "testdata" / "m5"
NATURAL_EARTH_RECORD = ROOT / "testdata" / "natural-earth.sha256"
GENERATOR = "scripts/m5-fixtures.py"
LICENCE = "CC0-1.0 (synthetic)"
PACK = "m5-fixture-pack"
PACK_VERSION = 1
SIZE_CAP = 64 * 1024
# Files in the pack directory that are not generated outputs.
HAND_WRITTEN = {"README.md"}

PT_PER_MM = 72.0 / 25.4
# The four-cubic circle constant, 4(sqrt(2) - 1)/3.
KAPPA = 4.0 * (math.sqrt(2.0) - 1.0) / 3.0


def mm(value):
    return value * PT_PER_MM


# --- The frozen tolerances (#839) ---------------------------------------------
# The same values as carto_testkit::tolerance::Tolerance::bound; the Rust test
# `manifest_tolerances_are_the_frozen_ones` holds the two together.

TOLERANCES = {
    "geometry_analytic": {
        "bound": 0.01, "unit": "pt",
        "method": "Euclidean distance from the analytic value (points, bounds edges, lengths; "
                  "areas as the area difference over the outline length)",
    },
    "geometry_derived": {
        "bound": 0.05, "unit": "pt",
        "method": "as geometry_analytic, for geometry computed by a boolean or an offset",
    },
    "color_delta_e2000": {
        "bound": 1.0, "unit": "ΔE00",
        "method": "CIEDE2000 (kL = kC = kH = 1) between CIELAB values, the actual against the "
                  "reference transform's (sRGB: Bradford-adapted D50, the ICC PCS)",
    },
    "raster_dssim": {
        "bound": 0.02, "unit": "DSSIM",
        "method": "carto_testkit::golden::dssim, worst 64x64 tile, the golden-image threshold",
    },
    "hard_edge_alpha": {
        "bound": 2.0, "unit": "/255",
        "method": "largest 8-bit alpha difference on pixels whose 3x3 neighbourhood in the "
                  "reference is fully clear or fully opaque",
    },
    "text_position": {
        "bound": 0.1, "unit": "pt",
        "method": "Euclidean distance between glyph origins",
    },
    "effect_extent": {
        "bound": 0.5, "unit": "px at 300 dpi",
        "method": "measured effect extent minus the expected physical extent, in 300 dpi pixels "
                  "(0.12 pt) at every resolution",
    },
}

# --- Literal source data --------------------------------------------------------

A4_MM = (210, 297)
A2_MM = (420, 594)
BLANK_A4_PAGE_ID = "0b5e1f0c-4a2d-4c6e-9f3a-5d1b2c3a4a04"
DUPLICATE_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e5f"
SECOND_ART_PAGE_ID = "0b5e1f0c-4a2d-4c6e-9f3a-5d1b2c3a4a05"
UNKNOWN_KIND_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e60"
PATHS_PAGE_ID = "0b5e1f0c-4a2d-4c6e-9f3a-5d1b2c3a4a06"
S_CURVE_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e61"
RING_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e62"
TEXT_PAGE_ID = "0b5e1f0c-4a2d-4c6e-9f3a-5d1b2c3a4a07"
TITLE_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e63"
PLACES_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e64"
# Point text (#845). The multilingual line's code points, as literals: Latin
# with a decomposed A + combining ring (U+030A, not U+00C5), Greek with a
# combining psili and oxia (U+0313 U+0301) on its capital, and Japanese
# after an explicit line break. Never normalized.
TITLE_TEXT = "Larkspur Range"
PLACES_CODEPOINTS = [
    0x41, 0x30A, 0x6C, 0x65, 0x73, 0x75, 0x6E, 0x64, 0x20, 0xB7, 0x20,
    0x39F, 0x313, 0x301, 0x3BB, 0x3C5, 0x3BC, 0x3C0, 0x3BF, 0x3C2, 0x0A,
    0x69CD, 0x30F6, 0x5CB3,
]
PLACES_TEXT = "".join(map(chr, PLACES_CODEPOINTS))
# Area and path text (#851): a page of an arc, a curved title on it, a
# wrapped two-paragraph box, an overset box and a right-to-left line.
FRAMES_PAGE_ID = "0b5e1f0c-4a2d-4c6e-9f3a-5d1b2c3a4a08"
ARC_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e65"
CURVED_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e66"
WRAPPED_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e67"
OVERSET_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e68"
RTL_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e69"
WRAPPED_TEXT = ("Larkspur Range is a long ridge of granite peaks above the valley. Its passes "
                "are high and its lakes stay cold into summer.\n\nThe second paragraph wraps "
                "as well, on the words, inside the box's inset.")
OVERSET_TEXT = ("This box is one line high, so most of this sentence does not fit: it is "
                "overset, kept in full and not drawn.")
# Hebrew "Larkspur ridge" in logical order, as literals: right to left when
# set, the system's Hebrew face (SF Hebrew, Arial Hebrew) by fallback.
RTL_CODEPOINTS = [0x5E8, 0x5DB, 0x5E1, 0x20, 0x5D3, 0x5DC, 0x5E4, 0x5D9, 0x5E0, 0x5D9, 0x5D5, 0x5DD]
RTL_TEXT = "".join(map(chr, RTL_CODEPOINTS))
# Font substitution (#862): a title asking for a family no Mac has, and a
# Helvetica line whose Japanese takes a fallback face and whose last
# character (U+10FFFD, private use) no installed font has.
FONTS_PAGE_ID = "0b5e1f0c-4a2d-4c6e-9f3a-5d1b2c3a4a09"
AVENTA_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e6a"
FALLBACK_ART_ID = "7c1d2e3f-4a5b-4c6d-8e7f-0a1b2c3d4e6b"
FALLBACK_CODEPOINTS = [0x59, 0x61, 0x72, 0x69, 0x20, 0x69CD, 0x30F6, 0x5CB3, 0x20, 0x10FFFD]
FALLBACK_TEXT = "".join(map(chr, FALLBACK_CODEPOINTS))
NATURAL_EARTH_COUNTRIES = "ne_110m_admin_0_countries.geojson"
NATURAL_EARTH_COUNTRIES_SHA256 = "6866c877d39cba9c357620878839b336d569f8c662d3cfab4cb1dbe2d39c977f"


def circle(cx, cy, r, reverse=False):
    """Four cubics from (cx + r, cy), turning towards +y (clockwise on a
    y-down page); `reverse` runs the other way round."""
    k = KAPPA * r
    segments = [
        ((cx + r, cy), (cx + r, cy + k), (cx + k, cy + r), (cx, cy + r)),
        ((cx, cy + r), (cx - k, cy + r), (cx - r, cy + k), (cx - r, cy)),
        ((cx - r, cy), (cx - r, cy - k), (cx - k, cy - r), (cx, cy - r)),
        ((cx, cy - r), (cx + k, cy - r), (cx + r, cy - k), (cx + r, cy)),
    ]
    if reverse:
        segments = [tuple(reversed(s)) for s in reversed(segments)]
    commands = [["M", *segments[0][0]]]
    for s in segments:
        commands.append(["C", *s[1], *s[2], *s[3]])
    commands.append(["Z"])
    return commands


def square(x0, y0, x1, y1):
    return [["M", x0, y0], ["L", x1, y0], ["L", x1, y1], ["L", x0, y1], ["Z"]]


# Analytic shapes in page points (y down). Their expected values are in SPEC.
SHAPES = [
    {"id": "circle-r50", "fill_rule": "nonzero", "subpaths": [circle(400.0, 200.0, 50.0)]},
    {"id": "ring-r60-r25", "fill_rule": "nonzero",
     "subpaths": [circle(200.0, 500.0, 60.0), circle(200.0, 500.0, 25.0, reverse=True)]},
    {"id": "square-same-direction-hole", "fill_rule": "evenodd",
     "subpaths": [square(60.0, 620.0, 180.0, 740.0), square(90.0, 650.0, 150.0, 710.0)]},
    {"id": "s-curve-open", "fill_rule": "nonzero",
     "subpaths": [[["M", 300.0, 700.0], ["C", 350.0, 600.0, 450.0, 800.0, 500.0, 700.0]]]},
]

# Main map and locator of the A2 poster recipe, in millimetres from the trim
# box's top-left corner.
A2_MARGIN_MM = 15
A2_BLEED_MM = 3
FRAMES = [
    {"name": "Main map", "at_mm": (15, 15), "size_mm": (390, 450),
     "center_lonlat": (10.0, 50.0), "scale_denominator": 15000000},
    {"name": "Locator", "at_mm": (15, 480), "size_mm": (120, 90),
     "center_lonlat": (0.0, 0.0), "scale_denominator": 300000000},
]

# The two-page recipe (#863): the A2 poster, then an A4 page with one frame
# over the committed 8 x 8 DEM of the catalog fixture pack (EPSG:3857, 250 m
# cells, feet), centred on the DEM: (1114000, 6449000) in Web Mercator.
CATALOG_MANIFEST = ROOT / "testdata" / "catalog-fixtures" / "manifest.json"
CATALOG_DEM = "raster/dem-3857-ft.tif"
CATALOG_DEM_SHA256 = "2aec49c6936979d649f8811949a25bbe57ac725810922ead74d5bf445e8e14aa"
RELIEF_FRAME = {"name": "Relief map", "at_mm": (15, 15), "size_mm": (180, 180),
                "center_lonlat": (10.007232265091469, 50.01572742723426),
                "scale_denominator": 50000}
RELIEF_SCALE = 50000

# --- Writers --------------------------------------------------------------------


def dumps(value):
    return (json.dumps(value, sort_keys=True, indent=2, ensure_ascii=False) + "\n").encode()


def page(page_id, name, size_mm, items=(), margins_mm=0, bleed_mm=0):
    """A page as `carto_core::art::Page` serializes it (schema 6, #837)."""
    m = mm(margins_mm)
    return {
        "id": page_id,
        "name": name,
        "size_pt": [mm(size_mm[0]), mm(size_mm[1])],
        "margins_pt": [m, m, m, m],
        "bleed_pt": mm(bleed_mm),
        "guides": [],
        "items": list(items),
    }


def rect_node(art_id, name, at_mm, size_mm, kind=None):
    """An ArtNode (#837): a rectangle placed by its transform."""
    return {
        "id": art_id,
        "name": name,
        "visible": True,
        "locked": False,
        "transform": [1.0, 0.0, 0.0, 1.0, mm(at_mm[0]), mm(at_mm[1])],
        "appearance": {"fill": {"type": "solid", "color": "#cc3333"}, "stroke": None},
        "kind": kind or {"type": "rect", "w": mm(size_mm[0]), "h": mm(size_mm[1]), "corner": 0.0},
    }


def path_node(node_id, p, in_handle=None, out_handle=None, mode="corner"):
    """A PathNode (#842): an anchor and absolute handles in the node's space."""
    node = {"id": node_id, "p": list(p), "mode": mode}
    if in_handle is not None:
        node["in"] = list(in_handle)
    if out_handle is not None:
        node["out"] = list(out_handle)
    return node


def circle_nodes(first_id, cx, cy, r, reverse=False):
    """The four symmetric nodes of `circle()`'s cubics, as one subpath's
    nodes: each node's `in` is the previous cubic's second control point."""
    k = KAPPA * r
    anchors = [
        ((cx + r, cy), (cx + r, cy - k), (cx + r, cy + k)),
        ((cx, cy + r), (cx + k, cy + r), (cx - k, cy + r)),
        ((cx - r, cy), (cx - r, cy + k), (cx - r, cy - k)),
        ((cx, cy - r), (cx - k, cy - r), (cx + k, cy - r)),
    ]
    if reverse:
        anchors = [(a, o, i) for a, i, o in reversed(anchors)]
    return [path_node(first_id + n, a, i, o, "symmetric") for n, (a, i, o) in enumerate(anchors)]


def path_art(art_id, name, at_pt, subpaths, fill_rule, fill, stroke):
    """An ArtNode (#842) of kind path, placed by its transform's translation."""
    return {
        "id": art_id,
        "name": name,
        "visible": True,
        "locked": False,
        "transform": [1.0, 0.0, 0.0, 1.0, at_pt[0], at_pt[1]],
        "appearance": {"fill": fill and {"type": "solid", "color": fill},
                       "stroke": {"paint": {"type": "solid", "color": stroke}, "width_pt": 2.0}},
        "kind": {"type": "path", "fill_rule": fill_rule, "subpaths": subpaths},
    }


def paths_a4():
    """An A4 page with the open S-curve and the ring of `analytic_shapes()` as
    path artwork: local nodes, translated onto the page where the analytic
    shapes are."""
    s_curve = [{"closed": False, "nodes": [
        path_node(1, (0.0, 0.0), out_handle=(50.0, -100.0)),
        path_node(2, (200.0, 0.0), in_handle=(150.0, 100.0)),
    ]}]
    ring = [
        {"closed": True, "nodes": circle_nodes(1, 60.0, 60.0, 60.0)},
        {"closed": True, "nodes": circle_nodes(5, 60.0, 60.0, 25.0, reverse=True)},
    ]
    items = [
        path_art(S_CURVE_ART_ID, "S-curve", (300.0, 700.0), s_curve, "nonzero", None, "#000000"),
        path_art(RING_ART_ID, "Ring", (140.0, 440.0), ring, "nonzero", "#336699", "#000000"),
    ]
    return dumps(page(PATHS_PAGE_ID, "Paths", A4_MM, items))


def text_art(art_id, name, at_mm, content, family, size_pt, align, fill):
    """An ArtNode (#845) of kind text, its anchor placed by its transform."""
    return {
        "id": art_id,
        "name": name,
        "visible": True,
        "locked": False,
        "transform": [1.0, 0.0, 0.0, 1.0, mm(at_mm[0]), mm(at_mm[1])],
        "appearance": {"fill": {"type": "solid", "color": fill}, "stroke": None},
        "kind": {"type": "text", "content": content,
                 "font": {"family": family, "size_pt": size_pt, "weight": 400, "italic": False},
                 "align": align, "tracking_pt": 0.0, "anchor": [0.0, 0.0]},
    }


def text_a4():
    """An A4 page with point text (#845): the issue's title at (30, 25) mm in
    Georgia 48 pt, and a two-line multilingual caption centred at (105, 120)
    mm in Helvetica 18 pt."""
    items = [
        text_art(TITLE_ART_ID, "Title", (30, 25), TITLE_TEXT, "Georgia", 48.0, "left",
                 "#1a2b3c"),
        text_art(PLACES_ART_ID, "Places", (105, 120), PLACES_TEXT, "Helvetica", 18.0, "center",
                 "#000000"),
    ]
    return dumps(page(TEXT_PAGE_ID, "Text", A4_MM, items))


def framed_text_art(art_id, name, at_pt, content, family, size_pt, align, frame):
    """An ArtNode of kind text (#851) with a frame, placed by its transform."""
    node = text_art(art_id, name, (0, 0), content, family, size_pt, align, "#1a2b3c")
    node["transform"] = [1.0, 0.0, 0.0, 1.0, at_pt[0], at_pt[1]]
    node["kind"]["frame"] = frame
    return node


def area(w, h, inset, valign):
    return {"type": "area", "w": w, "h": h, "inset": inset, "valign": valign}


def text_frames_a4():
    """An A4 page with area and path text (#851): an open arc path, a title
    set along it, a wrapped two-paragraph box, an overset one-line box and a
    right-to-left Hebrew line in a box."""
    arc = [{"closed": False, "nodes": [
        path_node(1, (0.0, 120.0), out_handle=(150.0, 0.0)),
        path_node(2, (420.0, 120.0), in_handle=(270.0, 0.0)),
    ]}]
    items = [
        path_art(ARC_ART_ID, "Arc", (85.0, 120.0), arc, "nonzero", None, "#888888"),
        framed_text_art(CURVED_ART_ID, "Curved title", (0.0, 0.0), TITLE_TEXT, "Georgia", 36.0,
                        "center", {"type": "on_path", "path": ARC_ART_ID, "offset": 220.0}),
        framed_text_art(WRAPPED_ART_ID, "Wrapped", (85.0, 300.0), WRAPPED_TEXT, "Helvetica",
                        12.0, "left", area(220.0, 200.0, 6.0, "top")),
        framed_text_art(OVERSET_ART_ID, "Overset", (330.0, 300.0), OVERSET_TEXT, "Helvetica",
                        12.0, "left", area(180.0, 24.0, 4.0, "top")),
        framed_text_art(RTL_ART_ID, "Hebrew", (330.0, 360.0), RTL_TEXT, "Arial Hebrew", 18.0,
                        "right", area(180.0, 40.0, 4.0, "center")),
    ]
    return dumps(page(FRAMES_PAGE_ID, "Text frames", A4_MM, items))


def font_substitution_a4():
    """An A4 page for the font report (#862): the title 'Larkspur Range' in
    'Aventa Next', which is not installed, at (30, 25) mm in 36 pt, and a
    Helvetica 18 pt line at (30, 60) mm with a Japanese fallback run and a
    character no font has."""
    items = [
        text_art(AVENTA_ART_ID, "Aventa title", (30, 25), TITLE_TEXT, "Aventa Next", 36.0,
                 "left", "#1a2b3c"),
        text_art(FALLBACK_ART_ID, "Fallback line", (30, 60), FALLBACK_TEXT, "Helvetica", 18.0,
                 "left", "#000000"),
    ]
    return dumps(page(FONTS_PAGE_ID, "Fonts", A4_MM, items))


def blank_a4():
    return dumps(page(BLANK_A4_PAGE_ID, "A4", A4_MM))


def analytic_shapes():
    return dumps({
        "coordinates": "page points, y down, origin at the trim box's top-left corner",
        "commands": "M x y | L x y | C x1 y1 x2 y2 x y | Z (carto_core::display_list::PathCmd)",
        "shapes": SHAPES,
    })


def two_frame_a2():
    margin = mm(A2_MARGIN_MM)
    steps = [
        {"op": "document.project.open_blank", "args": {"name": "Two frames", "crs": "EPSG:8857"}},
        {"op": "data.vector.import", "args": {"path": "$input:countries", "name": "Countries"}},
        {"op": "page.tree.add", "args": {
            "name": "Poster", "size": "A2", "margins_pt": [margin] * 4, "bleed_pt": mm(A2_BLEED_MM)}},
    ]
    for frame in FRAMES:
        steps.append({"op": "art.frame.create", "args": {
            "page_id": "$page:1",
            "name": frame["name"],
            "at_pt": [mm(v) for v in frame["at_mm"]],
            "size_pt": [mm(v) for v in frame["size_mm"]],
            "center_lonlat": list(frame["center_lonlat"]),
            "scale_denominator": frame["scale_denominator"],
        }})
    return dumps({
        "recipe": "two-frame-a2",
        "description": "An A2 portrait poster with a main map and a locator frame over the same "
                       "Natural Earth countries layer, in Equal Earth (EPSG:8857).",
        "inputs": {"countries": {
            "path": f"testdata/natural-earth/{NATURAL_EARTH_COUNTRIES}",
            "sha256": NATURAL_EARTH_COUNTRIES_SHA256,
            "fetched_by": "testdata/fetch.sh",
            "licence": "public domain (Natural Earth)",
        }},
        "placeholders": {"$input:<name>": "the absolute path of a fetched input",
                         "$page:<n>": "the id of the recipe's n-th page (1-based)"},
        "steps": steps,
    })


def two_page_a2_a4():
    margin = mm(A2_MARGIN_MM)
    steps = [
        {"op": "document.project.open_blank", "args": {"name": "Two pages", "crs": "EPSG:8857"}},
        {"op": "data.vector.import", "args": {"path": "$input:countries", "name": "Countries"}},
        {"op": "terrain.layer.import", "args": {
            "sources": [{"location": {"type": "linked_file", "path": "$input:dem"},
                         "band": 1, "vertical_unit": "international_feet"}],
            "copy_into_map": True, "processing_crs": "EPSG:3857", "resolution": 250.0,
            "map_scale_denominator": RELIEF_SCALE, "name": "Relief"}},
        {"op": "page.tree.add", "args": {
            "name": "Poster", "size": "A2", "margins_pt": [margin] * 4, "bleed_pt": mm(A2_BLEED_MM)}},
    ]
    pages = [("$page:1", frame) for frame in FRAMES]
    pages.append(None)
    pages.append(("$page:2", RELIEF_FRAME))
    for entry in pages:
        if entry is None:
            steps.append({"op": "page.tree.add", "args": {
                "name": "Relief", "size": "A4", "margins_pt": [margin] * 4, "bleed_pt": 0.0}})
            continue
        page_id, frame = entry
        steps.append({"op": "art.frame.create", "args": {
            "page_id": page_id,
            "name": frame["name"],
            "at_pt": [mm(v) for v in frame["at_mm"]],
            "size_pt": [mm(v) for v in frame["size_mm"]],
            "center_lonlat": list(frame["center_lonlat"]),
            "scale_denominator": frame["scale_denominator"],
        }})
    steps.append({"op": "export.pages.run", "args": {
        "path": "$output:pdf", "page_ids": ["$page:1", "$page:2"], "include_bleed": False}})
    return dumps({
        "recipe": "two-page-a2-a4",
        "description": "The A2 poster of two-frame-a2 and an A4 page with a relief frame over a "
                       "small committed DEM, exported as one PDF with a layer per frame layer.",
        "inputs": {
            "countries": {
                "path": f"testdata/natural-earth/{NATURAL_EARTH_COUNTRIES}",
                "sha256": NATURAL_EARTH_COUNTRIES_SHA256,
                "fetched_by": "testdata/fetch.sh",
                "licence": "public domain (Natural Earth)",
            },
            "dem": {
                "path": f"testdata/catalog-fixtures/{CATALOG_DEM}",
                "sha256": CATALOG_DEM_SHA256,
                "fetched_by": "committed (scripts/catalog-fixtures.py)",
                "licence": "CC0-1.0 (synthetic)",
            },
        },
        "placeholders": {"$input:<name>": "the absolute path of an input",
                         "$page:<n>": "the id of the recipe's n-th page (1-based)",
                         "$output:pdf": "the absolute path of the PDF to write"},
        "steps": steps,
    })


def malformed_negative_size():
    p = page(BLANK_A4_PAGE_ID, "Negative width", A4_MM)
    p["size_pt"][0] = -p["size_pt"][0]
    return dumps(p)


def malformed_duplicate_art_id():
    items = [
        rect_node(DUPLICATE_ART_ID, "First", (20, 20), (50, 30)),
        rect_node(DUPLICATE_ART_ID, "Second", (20, 60), (50, 30)),
    ]
    return dumps(page(SECOND_ART_PAGE_ID, "Duplicate artwork id", A4_MM, items))


def malformed_unknown_kind():
    items = [rect_node(UNKNOWN_KIND_ART_ID, "Hexagon", (20, 20), (50, 30),
                       kind={"type": "hexagon", "r": mm(25)})]
    return dumps(page(SECOND_ART_PAGE_ID, "Unknown artwork kind", A4_MM, items))


def malformed_truncated():
    data = blank_a4()
    return data[: len(data) // 2]


def outputs():
    """Every generated file, by pack-relative path."""
    files = {
        "pages/blank-a4.json": blank_a4(),
        "geometry/analytic-shapes.json": analytic_shapes(),
        "recipes/two-frame-a2.json": two_frame_a2(),
        "recipes/two-page-a2-a4.json": two_page_a2_a4(),
        "pages/malformed-negative-size.json": malformed_negative_size(),
        "pages/malformed-duplicate-art-id.json": malformed_duplicate_art_id(),
        "pages/malformed-unknown-kind.json": malformed_unknown_kind(),
        "pages/malformed-truncated.json": malformed_truncated(),
        "pages/paths-a4.json": paths_a4(),
        "pages/text-a4.json": text_a4(),
        "pages/text-frames-a4.json": text_frames_a4(),
        "pages/font-substitution-a4.json": font_substitution_a4(),
    }
    return dict(sorted(files.items()))


# --- SPEC: what each fixture must be, as literals ----------------------------------

REFUSED = "refused"

SPEC = {
    "page.blank-a4": {
        "path": "pages/blank-a4.json",
        "kind": "page",
        "recipe": "blank_a4(): ISO A4 portrait, 210 x 297 mm at 72/25.4 pt per mm, no margins, "
                  "no bleed, no guides, no items, a fixed page id",
        "sha256": "0a31e51bdb5815a362d3188de5f901bfce84385687a6acadb9a34e5ad5cb7b23",
        "inputs": [],
        "expected": {
            "outcome": "loads",
            "size_mm": [210, 297],
            "size_pt": [595.2755905511812, 841.8897637795277],
            "margins_pt": [0.0, 0.0, 0.0, 0.0],
            "bleed_pt": 0.0,
            "item_count": 0,
            "tolerance": "geometry_analytic",
        },
    },
    "geometry.analytic-shapes": {
        "path": "geometry/analytic-shapes.json",
        "kind": "geometry",
        "recipe": "analytic_shapes(): a four-cubic circle (k = 4(sqrt 2 - 1)/3) of radius 50 pt, "
                  "a ring of radii 60 and 25 pt with opposite windings, a square with a "
                  "same-direction square hole (fills under nonzero, a hole under evenodd) and an "
                  "open cubic S-curve",
        "sha256": "ded3b51fcb38cbd17e458cea659c46ebad4ed0604afde1ac0c25660718f02452",
        "inputs": [],
        "expected": {
            "tolerance": "geometry_analytic",
            "shapes": {
                "circle-r50": {
                    "bounds_pt": [350.0, 150.0, 450.0, 250.0],
                    # 4 r^2 (1/2 + 3k/5 - 3k^2/20), the exact area of the four cubics.
                    "area_pt2": 7856.180831641268,
                    "length_pt": 314.2033396147709,
                    "inside_pt": [[400.0, 200.0]],
                    "outside_pt": [[449.0, 249.0]],
                    # Against the true circle of radius 50: 2.7253e-4 r. Inside
                    # geometry_derived, outside geometry_analytic; compare with the
                    # cubics' own analytic values, not with the circle.
                    "true_circle": {"center_pt": [400.0, 200.0], "radius_pt": 50.0,
                                    "max_radial_deviation_pt": 0.013627},
                },
                "ring-r60-r25": {
                    "bounds_pt": [140.0, 440.0, 260.0, 560.0],
                    "area_pt2": 9348.855189653112,
                    "length_pt": 534.1456773451126,
                    "inside_pt": [[242.0, 500.0], [158.0, 500.0]],
                    "outside_pt": [[200.0, 500.0], [200.0, 520.0]],
                },
                "square-same-direction-hole": {
                    "bounds_pt": [60.0, 620.0, 180.0, 740.0],
                    "area_pt2": 10800.0,
                    "area_pt2_nonzero": 14400.0,
                    "length_pt": 720.0,
                    "inside_pt": [[70.0, 680.0]],
                    "outside_pt": [[120.0, 680.0]],
                    "inside_pt_nonzero": [[120.0, 680.0]],
                },
                "s-curve-open": {
                    # y extremes at t = (3 -+ sqrt 3)/6: 700 -+ 50/sqrt 3.
                    "bounds_pt": [300.0, 671.1324865405187, 500.0, 728.8675134594812],
                    "length_pt": 239.69826328233071,
                    "midpoint_pt": [400.0, 700.0],
                },
            },
        },
    },
    "recipe.two-frame-a2": {
        "path": "recipes/two-frame-a2.json",
        "kind": "recipe",
        "recipe": "two_frame_a2(): open a blank Equal Earth project, import the fetched Natural "
                  "Earth countries, add an A2 portrait page with 15 mm margins and 3 mm bleed, "
                  "then a 390 x 450 mm main map at 1:15,000,000 and a 120 x 90 mm locator at "
                  "1:300,000,000",
        "sha256": "07fdb7ba1feb26015a379039e31b72ae38006d690aa6d7bf360996543b2d502a",
        "inputs": [{
            "path": "testdata/natural-earth/ne_110m_admin_0_countries.geojson",
            "sha256": NATURAL_EARTH_COUNTRIES_SHA256,
            "fetched_by": "testdata/fetch.sh",
        }],
        "expected": {
            "outcome": "renders",
            "page_size_pt": [1190.5511811023623, 1683.7795275590554],
            "frame_count": 2,
            "frames": [
                {"name": "Main map", "at_pt": [42.51968503937008, 42.51968503937008],
                 "size_pt": [1105.5118110236222, 1275.5905511811025],
                 "scale_denominator": 15000000},
                {"name": "Locator", "at_pt": [42.51968503937008, 1360.6299212598426],
                 "size_pt": [340.15748031496065, 255.1181102362205],
                 "scale_denominator": 300000000},
            ],
            "frames_independent": True,
            "global_view_unchanged": True,
            "tolerance": "geometry_analytic",
            # Map frames are #844; until a row for each step exists the recipe
            # reports unqualified rather than passing.
            "qualified_after": "#844",
        },
    },
    "page.paths-a4": {
        "path": "pages/paths-a4.json",
        "kind": "page",
        "recipe": "paths_a4(): an A4 page with two path items (#842): the open cubic S-curve "
                  "(two corner nodes) translated to (300, 700) pt and a closed nonzero ring of "
                  "two four-node symmetric subpaths (r 60 and 25 pt, opposite windings) "
                  "translated to (140, 440) pt, the analytic shapes' positions",
        "sha256": "56fdc0bdabdfca452c95a56f584f15b9aa34b4dbe755964335b47802cd28e743",
        "inputs": [],
        "expected": {
            "outcome": "loads",
            "size_mm": [210, 297],
            "size_pt": [595.2755905511812, 841.8897637795277],
            "margins_pt": [0.0, 0.0, 0.0, 0.0],
            "bleed_pt": 0.0,
            "item_count": 2,
            # Page bounds through each node's transform, the analytic
            # shapes' bounds: y extremes of the S-curve at 700 -+ 50/sqrt 3.
            "items": [
                {"name": "S-curve", "kind": "path", "closed": [False], "node_count": 2,
                 "bounds_pt": [300.0, 671.1324865405187, 500.0, 728.8675134594812]},
                {"name": "Ring", "kind": "path", "closed": [True, True], "node_count": 8,
                 "bounds_pt": [140.0, 440.0, 260.0, 560.0]},
            ],
            "tolerance": "geometry_analytic",
        },
    },
    "page.font-substitution-a4": {
        "path": "pages/font-substitution-a4.json",
        "kind": "page",
        "recipe": "font_substitution_a4(): an A4 page for the font report (#862): the title "
                  "'Larkspur Range' in 'Aventa Next' (installed on no Mac, so substituted) "
                  "anchored at (30, 25) mm in 36 pt, and a Helvetica 18 pt line at (30, 60) mm, "
                  "'Yari', Japanese set in a fallback face, and U+10FFFD, which no font has",
        "sha256": "59c683fb308c07e77d2ad00ac20cc86fc3e31c61c0632b0b20fad626aa5ea2fe",
        "inputs": [],
        "expected": {
            "outcome": "loads",
            "size_mm": [210, 297],
            "size_pt": [595.2755905511812, 841.8897637795277],
            "margins_pt": [0.0, 0.0, 0.0, 0.0],
            "bleed_pt": 0.0,
            "item_count": 2,
            # Substitution, fallback runs and missing glyphs are font
            # results, which the Rust tests check against the shaper.
            "items": [
                {"name": "Aventa title", "kind": "text", "family": "Aventa Next",
                 "size_pt": 36.0, "align": "left", "lines": 1,
                 "codepoints": [ord(c) for c in TITLE_TEXT],
                 "anchor_pt": [85.03937007874016, 70.86614173228347]},
                {"name": "Fallback line", "kind": "text", "family": "Helvetica",
                 "size_pt": 18.0, "align": "left", "lines": 1,
                 "codepoints": FALLBACK_CODEPOINTS,
                 "anchor_pt": [85.03937007874016, 170.07874015748033]},
            ],
            "tolerance": "text_position",
        },
    },
    "page.text-a4": {
        "path": "pages/text-a4.json",
        "kind": "page",
        "recipe": "text_a4(): an A4 page with two point-text items (#845): the title "
                  "'Larkspur Range' in Georgia 48 pt anchored at (30, 25) mm, left-aligned, and a "
                  "two-line caption centred at (105, 120) mm in Helvetica 18 pt mixing Latin with "
                  "a decomposed A + U+030A, Greek with combining U+0313 U+0301 and Japanese",
        "sha256": "a9f4951cead4925cf7b9dafbf921ad7d9b64f036b957f74bae886931e60c7645",
        "inputs": [],
        "expected": {
            "outcome": "loads",
            "size_mm": [210, 297],
            "size_pt": [595.2755905511812, 841.8897637795277],
            "margins_pt": [0.0, 0.0, 0.0, 0.0],
            "bleed_pt": 0.0,
            "item_count": 2,
            # The content as code points, never normalized; the anchor on the
            # page from the transform's translation, in points.
            "items": [
                {"name": "Title", "kind": "text", "family": "Georgia", "size_pt": 48.0,
                 "align": "left", "lines": 1,
                 "codepoints": [0x4C, 0x61, 0x72, 0x6B, 0x73, 0x70, 0x75, 0x72, 0x20, 0x52,
                                0x61, 0x6E, 0x67, 0x65],
                 "anchor_pt": [85.03937007874016, 70.86614173228347]},
                {"name": "Places", "kind": "text", "family": "Helvetica", "size_pt": 18.0,
                 "align": "center", "lines": 2,
                 "codepoints": [0x41, 0x30A, 0x6C, 0x65, 0x73, 0x75, 0x6E, 0x64, 0x20, 0xB7, 0x20,
                                0x39F, 0x313, 0x301, 0x3BB, 0x3C5, 0x3BC, 0x3C0, 0x3BF, 0x3C2,
                                0x0A, 0x69CD, 0x30F6, 0x5CB3],
                 "anchor_pt": [297.6377952755906, 340.15748031496065]},
            ],
            "tolerance": "text_position",
        },
    },
    "page.text-frames-a4": {
        "path": "pages/text-frames-a4.json",
        "kind": "page",
        "recipe": "text_frames_a4(): an A4 page with area and path text (#851): an open cubic "
                  "arc path at (85, 120) pt; the title 'Larkspur Range' in Georgia 36 pt set "
                  "centred 220 pt along it; a two-paragraph Helvetica 12 pt box 220 x 200 pt "
                  "(inset 6) that wraps; a one-line-high 180 x 24 pt box whose sentence is "
                  "overset; and a right-to-left Hebrew line, right-aligned and vertically "
                  "centred in a 180 x 40 pt box",
        "sha256": "d25438c8b39c2aa8a495f51e1729321696e6e7049f253eb9ea820326215c795f",
        "inputs": [],
        "expected": {
            "outcome": "loads",
            "size_mm": [210, 297],
            "size_pt": [595.2755905511812, 841.8897637795277],
            "margins_pt": [0.0, 0.0, 0.0, 0.0],
            "bleed_pt": 0.0,
            "item_count": 5,
            # The frames as literals; overset is a layout result, which the
            # Rust tests check against the shaper (it is never stored).
            "items": [
                {"name": "Arc", "kind": "path", "closed": [False], "node_count": 2,
                 "bounds_pt": [85.0, 150.0, 505.0, 240.0]},
                {"name": "Curved title", "kind": "text", "family": "Georgia", "size_pt": 36.0,
                 "align": "center", "lines": 1, "frame": "on_path", "on_path": "Arc",
                 "offset": 220.0, "codepoints": [ord(c) for c in TITLE_TEXT],
                 "anchor_pt": [0.0, 0.0], "overset": False},
                {"name": "Wrapped", "kind": "text", "family": "Helvetica", "size_pt": 12.0,
                 "align": "left", "lines": 3, "frame": "area", "box_pt": [220.0, 200.0],
                 "inset": 6.0, "valign": "top", "anchor_pt": [85.0, 300.0], "overset": False},
                {"name": "Overset", "kind": "text", "family": "Helvetica", "size_pt": 12.0,
                 "align": "left", "lines": 1, "frame": "area", "box_pt": [180.0, 24.0],
                 "inset": 4.0, "valign": "top", "anchor_pt": [330.0, 300.0], "overset": True},
                {"name": "Hebrew", "kind": "text", "family": "Arial Hebrew", "size_pt": 18.0,
                 "align": "right", "lines": 1, "frame": "area", "box_pt": [180.0, 40.0],
                 "inset": 4.0, "valign": "center", "codepoints": RTL_CODEPOINTS,
                 "anchor_pt": [330.0, 360.0], "overset": False},
            ],
            "tolerance": "text_position",
        },
    },
    "page.malformed-negative-size": {
        "path": "pages/malformed-negative-size.json",
        "kind": "page",
        "recipe": "malformed_negative_size(): blank A4 with a negative width",
        "sha256": "5c81666498687fdfb046c3bcc8eb7224b201c9c7b56c70bfdb0ef2b3ce2dbab1",
        "inputs": [],
        "expected": {"outcome": REFUSED, "defect": "non_positive_size", "pointer": "/size_pt/0"},
    },
    "page.malformed-duplicate-art-id": {
        "path": "pages/malformed-duplicate-art-id.json",
        "kind": "page",
        "recipe": "malformed_duplicate_art_id(): an A4 page with two rectangles sharing one id",
        "sha256": "2974c3af076a518f8ac4f5feb9e199205f060b491ff70540ee8346ac3283efac",
        "inputs": [],
        "expected": {"outcome": REFUSED, "defect": "duplicate_art_id", "pointer": "/items/1/id",
                     "art_id": DUPLICATE_ART_ID},
    },
    "page.malformed-unknown-kind": {
        "path": "pages/malformed-unknown-kind.json",
        "kind": "page",
        "recipe": "malformed_unknown_kind(): an A4 page with an item of the unknown kind hexagon",
        "sha256": "7e225d8122913981cc857808f3ce505395e4178f697fd075ef404fd1de1d8671",
        "inputs": [],
        "expected": {"outcome": REFUSED, "defect": "unknown_art_kind",
                     "pointer": "/items/0/kind/type", "value": "hexagon"},
    },
    "page.malformed-truncated": {
        "path": "pages/malformed-truncated.json",
        "kind": "page",
        "recipe": "malformed_truncated(): the first half of the blank A4 bytes",
        "sha256": "e1c2303c4169c87e727842c4376cc980cef05518286b9a5ee7790a453804f626",
        "inputs": [],
        "expected": {"outcome": REFUSED, "defect": "invalid_json"},
    },
    "recipe.two-page-a2-a4": {
        "path": "recipes/two-page-a2-a4.json",
        "kind": "recipe",
        "recipe": "two_page_a2_a4(): two-frame-a2's Equal Earth poster with the Natural Earth "
                  "countries, plus a terrain layer from the committed 8 x 8 DEM of the catalog "
                  "fixture pack and an A4 page with 15 mm margins holding a 180 x 180 mm relief "
                  "frame at 1:50,000 centred on the DEM; both pages exported as one PDF (#863)",
        "sha256": "6aa8a6b7b0e32135f17c4c1ef99a6b5b899e953f7e34fe10b8bbcccfb6b9f40c",
        "inputs": [
            {
                "path": "testdata/natural-earth/ne_110m_admin_0_countries.geojson",
                "sha256": NATURAL_EARTH_COUNTRIES_SHA256,
                "fetched_by": "testdata/fetch.sh",
            },
            {
                "path": "testdata/catalog-fixtures/raster/dem-3857-ft.tif",
                "sha256": CATALOG_DEM_SHA256,
                "fetched_by": "committed (scripts/catalog-fixtures.py)",
            },
        ],
        "expected": {
            "outcome": "exports",
            "pages": [
                {"name": "Poster", "size": "A2", "size_pt": [1190.5511811023623, 1683.7795275590554],
                 "frames": ["Main map", "Locator"]},
                {"name": "Relief", "size": "A4", "size_pt": [595.2755905511812, 841.8897637795277],
                 "frames": ["Relief map"]},
            ],
            # One optional content group per frame per drawn layer, in
            # document order: what the PDF's Layers panel lists.
            "pdf_layers": [
                "Main map / Countries", "Main map / Relief",
                "Locator / Countries", "Locator / Relief",
                "Relief map / Countries", "Relief map / Relief",
            ],
            # The relief page rasterized by poppler against its PNG export.
            "tolerance": "raster_dssim",
            "qualified_after": "#844",
        },
    },
}

KINDS = {"page", "geometry", "recipe"}

# --- Self-checks: generated bytes against SPEC ------------------------------------


class SpecMismatch(ValueError):
    pass


def require(condition, name, message):
    if not condition:
        raise SpecMismatch(f"{name}: {message}")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def close(a, b, eps=1e-9):
    if isinstance(a, (list, tuple)):
        return len(a) == len(b) and all(close(x, y, eps) for x, y in zip(a, b))
    return abs(a - b) <= eps


def segments(subpath):
    """Cubic segments (lines as degenerate cubics) of one subpath, closed."""
    out, start, at = [], None, None
    for command in subpath:
        op, values = command[0], command[1:]
        if op == "M":
            start = at = (values[0], values[1])
        elif op == "L":
            end = (values[0], values[1])
            out.append((at, at, end, end))
            at = end
        elif op == "C":
            p1, p2, end = (values[0], values[1]), (values[2], values[3]), (values[4], values[5])
            out.append((at, p1, p2, end))
            at = end
        elif op == "Z":
            if at != start:
                out.append((at, at, start, start))
            at = start
    return out


def point_at(s, t):
    m = 1 - t
    w = (m * m * m, 3 * m * m * t, 3 * m * t * t, t * t * t)
    return tuple(sum(w[j] * s[j][c] for j in range(4)) for c in range(2))


def velocity(s, t):
    m = 1 - t
    return tuple(3 * (m * m * (s[1][c] - s[0][c]) + 2 * m * t * (s[2][c] - s[1][c])
                      + t * t * (s[3][c] - s[2][c])) for c in range(2))


def signed_area(subpath):
    """1/2 the integral of x dy - y dx: Gauss-Legendre with three nodes is
    exact for a cubic's degree-5 integrand."""
    nodes = ((-math.sqrt(0.6), 5 / 9), (0.0, 8 / 9), (math.sqrt(0.6), 5 / 9))
    total = 0.0
    for s in segments(subpath):
        for x, w in nodes:
            t = (x + 1) / 2
            p, v = point_at(s, t), velocity(s, t)
            total += w * (p[0] * v[1] - p[1] * v[0]) / 4
    return total


def length(subpath, n=20000):
    total = 0.0
    for s in segments(subpath):
        h = 1 / n
        acc = 0.0
        for i in range(n + 1):
            weight = 1 if i in (0, n) else (4 if i % 2 else 2)
            acc += weight * math.hypot(*velocity(s, i * h))
        total += acc * h / 3
    return total


def bounds(subpaths):
    xs, ys = [], []
    for subpath in subpaths:
        for s in segments(subpath):
            ts = [0.0, 1.0]
            for c in range(2):
                a = -s[0][c] + 3 * s[1][c] - 3 * s[2][c] + s[3][c]
                b = 2 * (s[0][c] - 2 * s[1][c] + s[2][c])
                d = s[1][c] - s[0][c]
                if abs(a) > 1e-12:
                    disc = b * b - 4 * a * d
                    if disc >= 0:
                        ts += [(-b + sign * math.sqrt(disc)) / (2 * a) for sign in (1, -1)]
                elif abs(b) > 1e-12:
                    ts.append(-d / b)
            for t in ts:
                if 0 <= t <= 1:
                    x, y = point_at(s, t)
                    xs.append(x)
                    ys.append(y)
    return [min(xs), min(ys), max(xs), max(ys)]


def winding(subpath, p, steps=4000):
    """Winding number of a closed subpath around p, by summed angles."""
    total = 0.0
    for s in segments(subpath):
        prev = point_at(s, 0.0)
        for i in range(1, steps + 1):
            cur = point_at(s, i / steps)
            a0 = math.atan2(prev[1] - p[1], prev[0] - p[0])
            a1 = math.atan2(cur[1] - p[1], cur[0] - p[0])
            d = a1 - a0
            while d > math.pi:
                d -= 2 * math.pi
            while d < -math.pi:
                d += 2 * math.pi
            total += d
            prev = cur
    return round(total / (2 * math.pi))


def nested_area(subpaths, rule):
    """Filled area of an outer outline and holes nested directly inside it
    (the only arrangement these fixtures use): each hole is subtracted when
    the winding inside it does not fill under `rule`."""
    areas = [signed_area(sp) for sp in subpaths]
    outer = areas[0]
    total = abs(outer)
    for inner in areas[1:]:
        inside = (1 if outer > 0 else -1) + (1 if inner > 0 else -1)
        fills = inside != 0 if rule == "nonzero" else inside % 2 == 1
        if not fills:
            total -= abs(inner)
    return total


def filled(shape, p, rule):
    w = [winding(sp, p) for sp in shape["subpaths"]]
    return sum(w) != 0 if rule == "nonzero" else sum(abs(x) for x in w) % 2 == 1


def check_shapes(name, data, expected):
    doc = json.loads(data)
    shapes = {s["id"]: s for s in doc["shapes"]}
    require(sorted(shapes) == sorted(expected["shapes"]), name, "shape ids")
    for sid, want in expected["shapes"].items():
        shape = shapes[sid]
        where = f"{name} {sid}"
        require(close(bounds(shape["subpaths"]), want["bounds_pt"]), where,
                f"bounds {bounds(shape['subpaths'])}")
        got = sum(length(sp) for sp in shape["subpaths"])
        require(close(got, want["length_pt"], 1e-7), where, f"length {got!r}")
        closed = all(sp[-1] == ["Z"] for sp in shape["subpaths"])
        if "area_pt2" in want:
            require(closed, where, "an area needs closed subpaths")
            rule = shape["fill_rule"]
            got = nested_area(shape["subpaths"], rule)
            require(close(got, want["area_pt2"], 1e-7), where, f"area {got!r}")
            if "area_pt2_nonzero" in want:
                got = nested_area(shape["subpaths"], "nonzero")
                require(close(got, want["area_pt2_nonzero"], 1e-7), where, f"nonzero area {got!r}")
            for p in want.get("inside_pt", []):
                require(filled(shape, p, rule), where, f"{p} is filled under {rule}")
            for p in want.get("outside_pt", []):
                require(not filled(shape, p, rule), where, f"{p} is not filled under {rule}")
            for p in want.get("inside_pt_nonzero", []):
                require(filled(shape, p, "nonzero"), where, f"{p} is filled under nonzero")
        if "midpoint_pt" in want:
            s = segments(shape["subpaths"][0])[0]
            require(close(point_at(s, 0.5), want["midpoint_pt"]), where, "midpoint")
        if "true_circle" in want:
            c = want["true_circle"]
            worst = 0.0
            for s in segments(shape["subpaths"][0]):
                for i in range(1001):
                    x, y = point_at(s, i / 1000)
                    r = math.hypot(x - c["center_pt"][0], y - c["center_pt"][1])
                    worst = max(worst, abs(r - c["radius_pt"]))
            require(close(worst, c["max_radial_deviation_pt"], 1e-6), where,
                    f"radial deviation {worst!r}")


def node_commands(subpath):
    """A path subpath's nodes (#842) as M/L/C/Z commands: a cubic from each
    node's `out` to the next one's `in` (a missing handle on its anchor), a
    line when both are missing, and the closing segment of a closed one."""
    nodes = subpath["nodes"]
    commands = [["M", *nodes[0]["p"]]]
    pairs = list(zip(nodes, nodes[1:]))
    if subpath["closed"]:
        pairs.append((nodes[-1], nodes[0]))
    for a, b in pairs:
        if "out" not in a and "in" not in b:
            commands.append(["L", *b["p"]])
        else:
            commands.append(["C", *a.get("out", a["p"]), *b.get("in", b["p"]), *b["p"]])
    if subpath["closed"]:
        commands.append(["Z"])
    return commands


def check_path_item(name, item, want):
    kind = item["kind"]
    require(kind["type"] == want["kind"], name, "kind")
    require([sp["closed"] for sp in kind["subpaths"]] == want["closed"], name, "closed flags")
    ids = [n["id"] for sp in kind["subpaths"] for n in sp["nodes"]]
    require(len(ids) == want["node_count"] and len(set(ids)) == len(ids), name, "node ids")
    a, b, c, d, e, f = item["transform"]
    require((a, b, c, d) == (1.0, 0.0, 0.0, 1.0), name, "a translation-only transform")
    local = bounds([node_commands(sp) for sp in kind["subpaths"]])
    got = [local[0] + e, local[1] + f, local[2] + e, local[3] + f]
    require(close(got, want["bounds_pt"]), name, f"bounds {got}")


def check_text_frame(name, item, want, by_name):
    """A text's frame (#851) against SPEC: absent for point text."""
    frame = item["kind"].get("frame")
    if "frame" not in want:
        require(frame is None, name, "point text writes no frame")
        return
    require(frame is not None and frame["type"] == want["frame"], name, "frame type")
    if want["frame"] == "area":
        require([frame["w"], frame["h"]] == want["box_pt"], name, f"box {frame}")
        require(frame["inset"] == want["inset"] and frame["valign"] == want["valign"], name,
                "inset and valign")
        require(2 * frame["inset"] < min(frame["w"], frame["h"]), name, "the inset leaves room")
    else:
        target = by_name[want["on_path"]]
        require(frame["path"] == target["id"] and target["kind"]["type"] == "path", name,
                "the path is a path on the page")
        require(frame["offset"] == want["offset"], name, "offset")


def check_text_item(name, item, want):
    kind = item["kind"]
    require(kind["type"] == want["kind"], name, "kind")
    if "codepoints" in want:
        require([ord(c) for c in kind["content"]] == want["codepoints"], name,
                "content code points (never normalized)")
    require(kind["content"].count("\n") + 1 == want["lines"], name, "line count")
    font = kind["font"]
    require((font["family"], font["size_pt"]) == (want["family"], want["size_pt"]), name, "font")
    require(kind["align"] == want["align"], name, "align")
    a, b, c, d, e, f = item["transform"]
    require((a, b, c, d) == (1.0, 0.0, 0.0, 1.0), name, "a translation-only transform")
    require(kind["anchor"] == [0.0, 0.0], name, "the anchor at the node's origin")
    require(close([e, f], want["anchor_pt"]), name, f"anchor {[e, f]}")
    require(item["appearance"]["stroke"] is None, name, "text has no stroke")


def check_page(name, data, expected):
    if expected["outcome"] == REFUSED and expected["defect"] == "invalid_json":
        try:
            json.loads(data)
        except ValueError:
            return
        raise SpecMismatch(f"{name}: parses, but SPEC says invalid JSON")
    doc = json.loads(data)
    for key in ("id", "name", "size_pt", "margins_pt", "bleed_pt", "guides", "items"):
        require(key in doc, name, f"no {key}")
    if expected["outcome"] == "loads":
        require(close(doc["size_pt"], [mm(v) for v in expected["size_mm"]]), name, "size from mm")
        require(doc["size_pt"] == expected["size_pt"], name, f"size_pt {doc['size_pt']}")
        require(doc["margins_pt"] == expected["margins_pt"], name, "margins")
        require(doc["bleed_pt"] == expected["bleed_pt"], name, "bleed")
        require(len(doc["items"]) == expected["item_count"], name, "item count")
        by_name = {item["name"]: item for item in doc["items"]}
        for item, want in zip(doc["items"], expected.get("items", [])):
            check = check_text_item if want["kind"] == "text" else check_path_item
            check(f"{name} {want['name']}", item, want)
            if want["kind"] == "text":
                check_text_frame(f"{name} {want['name']}", item, want, by_name)
        return
    defect = expected["defect"]
    if defect == "non_positive_size":
        require(doc["size_pt"][0] <= 0 and doc["size_pt"][1] > 0, name, "only the width is bad")
    elif defect == "duplicate_art_id":
        ids = [item["id"] for item in doc["items"]]
        require(ids.count(expected["art_id"]) == 2 and len(ids) == 2, name, "one duplicated id")
    elif defect == "unknown_art_kind":
        require(doc["items"][0]["kind"]["type"] == expected["value"], name, "kind")
    else:
        raise SpecMismatch(f"{name}: unknown defect {defect}")


def natural_earth_pins():
    record = NATURAL_EARTH_RECORD.read_text().split()
    return dict(zip(record[1::2], record[0::2]))


def catalog_pins():
    outputs = json.loads(CATALOG_MANIFEST.read_text())["outputs"]
    return {f"testdata/catalog-fixtures/{path}": entry["sha256"] for path, entry in outputs.items()}


def check_inputs(name, inputs):
    """Every fetched input is pinned by testdata/natural-earth.sha256, every
    committed catalog fixture by testdata/catalog-fixtures/manifest.json."""
    pinned = natural_earth_pins()
    for entry in inputs:
        if entry["path"].startswith("testdata/catalog-fixtures/"):
            require(catalog_pins().get(entry["path"]) == entry["sha256"], name,
                    f"input {entry['path']} sha256 is not the catalog fixture manifest's")
            continue
        file = entry["path"].rsplit("/", 1)[-1]
        require(entry["path"].startswith("testdata/natural-earth/"), name,
                f"input {entry['path']} is not a fetched Natural Earth file")
        require(pinned.get(file) == entry["sha256"], name,
                f"input {entry['path']} sha256 is not the testdata/natural-earth.sha256 pin")


def check_recipe(name, data, expected, inputs):
    doc = json.loads(data)
    if doc["recipe"] == "two-page-a2-a4":
        return check_two_page_recipe(name, doc, expected, inputs)
    pages = [s for s in doc["steps"] if s["op"] == "page.tree.add"]
    frames = [s["args"] for s in doc["steps"] if s["op"] == "art.frame.create"]
    require(len(pages) == 1 and pages[0]["args"]["size"] == "A2", name, "one A2 page")
    require(close([mm(v) for v in A2_MM], expected["page_size_pt"]), name, "A2 in points")
    require(len(frames) == expected["frame_count"], name, "frame count")
    for got, want in zip(frames, expected["frames"]):
        for key in ("name", "at_pt", "size_pt", "scale_denominator"):
            require(got[key] == want[key], name, f"{want['name']} {key} {got[key]}")
        x, y = got["at_pt"]
        w, h = got["size_pt"]
        size = expected["page_size_pt"]
        margin = mm(A2_MARGIN_MM)
        require(x >= margin - 1e-9 and y >= margin - 1e-9 and x + w <= size[0] - margin + 1e-9
                and y + h <= size[1] - margin + 1e-9, name, f"{want['name']} inside the margins")
    a, b = frames[0], frames[1]
    require(b["at_pt"][1] >= a["at_pt"][1] + a["size_pt"][1], name, "frames do not overlap")
    check_inputs(name, list(doc["inputs"].values()))
    listed = sorted((e["path"], e["sha256"]) for e in doc["inputs"].values())
    require(listed == sorted((e["path"], e["sha256"]) for e in inputs), name,
            "the recipe's inputs and SPEC's inputs differ")


def check_two_page_recipe(name, doc, expected, inputs):
    """The two-page recipe (#863): its pages and their frames as SPEC says,
    every frame inside its page's margins, the poster's frames those of
    two-frame-a2, one optional content layer per frame per layer, and the
    export naming both pages."""
    steps = doc["steps"]
    pages = [s["args"] for s in steps if s["op"] == "page.tree.add"]
    want = expected["pages"]
    require([p["name"] for p in pages] == [p["name"] for p in want], name, "page names")
    require([p["size"] for p in pages] == [p["size"] for p in want], name, "page sizes")
    sizes = {"A2": A2_MM, "A4": A4_MM}
    for page in want:
        require(close([mm(v) for v in sizes[page["size"]]], page["size_pt"]), name,
                f"{page['name']} in points")
    frames = [s["args"] for s in steps if s["op"] == "art.frame.create"]
    by_page = {}
    for frame in frames:
        by_page.setdefault(frame["page_id"], []).append(frame)
    for n, page in enumerate(want, start=1):
        on_page = by_page.get(f"$page:{n}", [])
        require([f["name"] for f in on_page] == page["frames"], name, f"frames of page {n}")
        margin = pages[n - 1]["margins_pt"][0]
        for f in on_page:
            x, y = f["at_pt"]
            w, h = f["size_pt"]
            size = page["size_pt"]
            require(x >= margin - 1e-9 and y >= margin - 1e-9 and x + w <= size[0] - margin + 1e-9
                    and y + h <= size[1] - margin + 1e-9, name, f"{f['name']} inside the margins")
    poster = json.loads(two_frame_a2())
    require(by_page["$page:1"] == [s["args"] for s in poster["steps"]
                                    if s["op"] == "art.frame.create"], name,
            "the poster's frames are two-frame-a2's")
    layers = [s["args"]["name"] for s in steps
              if s["op"] in ("data.vector.import", "terrain.layer.import")]
    require(expected["pdf_layers"] == [f"{f} / {layer}" for p in want for f in p["frames"]
                                       for layer in layers], name,
            "one optional content layer per frame per layer, in order")
    export = steps[-1]
    require(export["op"] == "export.pages.run" and export["args"]["page_ids"] == [
        f"$page:{n}" for n in range(1, len(want) + 1)], name, "the export names every page")
    check_inputs(name, list(doc["inputs"].values()))
    listed = sorted((e["path"], e["sha256"]) for e in doc["inputs"].values())
    require(listed == sorted((e["path"], e["sha256"]) for e in inputs), name,
            "the recipe's inputs and SPEC's inputs differ")


def verify(files, check_hashes=True):
    """Raise SpecMismatch unless every output matches its SPEC entry."""
    by_path = {spec["path"]: fid for fid, spec in SPEC.items()}
    require(sorted(files) == sorted(by_path), "pack", "outputs and SPEC name the same files")
    for path, data in files.items():
        fid = by_path[path]
        spec = SPEC[fid]
        require(spec["kind"] in KINDS, fid, f"kind {spec['kind']}")
        require(fid.split(".", 1)[0] == spec["kind"], fid, "id starts with its kind")
        require(spec["recipe"].strip(), fid, "a recipe")
        tolerance = spec["expected"].get("tolerance")
        require(tolerance is None or tolerance in TOLERANCES, fid, f"tolerance {tolerance}")
        if spec["kind"] == "geometry":
            check_shapes(fid, data, spec["expected"])
        elif spec["kind"] == "page":
            check_page(fid, data, spec["expected"])
        else:
            check_recipe(fid, data, spec["expected"], spec["inputs"])
        check_inputs(fid, spec["inputs"])
        if check_hashes:
            require(spec["sha256"] == sha256(data), fid,
                    f"bytes (sha256 {sha256(data)}) differ from SPEC's sha256; review the "
                    "change and update SPEC deliberately")
    total = sum(len(d) for d in files.values())
    require(total < SIZE_CAP, "pack", f"{total} bytes exceeds {SIZE_CAP}")


def manifest(files):
    by_path = {spec["path"]: fid for fid, spec in SPEC.items()}
    fixtures = {}
    for path, data in files.items():
        fid = by_path[path]
        spec = SPEC[fid]
        fixtures[fid] = {
            "path": path,
            "kind": spec["kind"],
            "recipe": spec["recipe"],
            "licence": LICENCE,
            "bytes": len(data),
            "sha256": sha256(data),
            "inputs": spec["inputs"],
            "expected": spec["expected"],
        }
    return dumps({
        "pack": PACK,
        "pack_version": PACK_VERSION,
        "generator": GENERATOR,
        "licence": LICENCE,
        "corpus": "synthetic seed fixtures only; the permissioned real-file corpus of #365 is "
                  "owner decision D-3 and is never committed here",
        "tolerances": TOLERANCES,
        "fixtures": fixtures,
    })


def generate(check_hashes=True):
    """Every file of the pack (outputs plus manifest.json), verified."""
    files = outputs()
    verify(files, check_hashes)
    return {**files, "manifest.json": manifest(files)}


def check(directory):
    """Differences between `directory` and freshly generated bytes."""
    problems = []
    expected = generate()
    for name, data in expected.items():
        path = directory / name
        if not path.is_file():
            problems.append(f"missing {name}")
        elif path.read_bytes() != data:
            problems.append(f"differs {name} (sha256 {sha256(path.read_bytes())}, "
                            f"generated {sha256(data)})")
    allowed = set(expected) | HAND_WRITTEN
    for path in sorted(directory.rglob("*")):
        if path.is_file() and path.relative_to(directory).as_posix() not in allowed:
            problems.append(f"unexpected {path.relative_to(directory).as_posix()}")
    for name in HAND_WRITTEN:
        if not (directory / name).is_file():
            problems.append(f"missing {name}")
    return problems


def write(directory):
    for name, data in generate().items():
        path = directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="compare with the pack directory")
    mode.add_argument("--write", action="store_true", help="write the pack directory")
    mode.add_argument("--print-hashes", action="store_true",
                      help="print each output's sha256 without checking SPEC hashes")
    parser.add_argument("--out", type=Path, default=PACK_DIR, help="pack directory")
    args = parser.parse_args(argv)
    try:
        if args.print_hashes:
            files = outputs()
            verify(files, check_hashes=False)
            by_path = {spec["path"]: fid for fid, spec in SPEC.items()}
            for name, data in files.items():
                print(f"{sha256(data)}  {by_path[name]}  {name}")
            return 0
        if args.write:
            write(args.out)
            print(f"wrote {len(SPEC)} fixtures and manifest.json to {args.out}")
            return 0
        problems = check(args.out)
    except SpecMismatch as error:
        print(f"m5 fixtures: {error}", file=sys.stderr)
        return 1
    for problem in problems:
        print(f"m5 fixtures: {problem}", file=sys.stderr)
    if not problems:
        print(f"m5 fixtures: {len(SPEC)} fixtures reproduce their manifest sha256 in {args.out}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
