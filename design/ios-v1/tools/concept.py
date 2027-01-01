"""Build and launch an isolated simulator concept, or capture every board."""
import argparse
import json
from pathlib import Path
import plistlib
import subprocess
import tempfile
import time

KIT = Path(__file__).resolve().parents[1]
PRODUCTS = {"reader": "Reader", "ipad": "Authoring"}
WIDTHS = (375, 678, 1024, 1366)


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def sim(*args):
    return command("xcrun", "simctl", *args)


def device(selector):
    devices = json.loads(sim("list", "devices", "booted", "--json"))["devices"]
    matches = [
        (entry["udid"], "iOS " + runtime.split("iOS-")[-1].replace("-", "."),
         entry["deviceTypeIdentifier"].split("SimDeviceType.")[-1])
        for runtime, entries in devices.items() if ".iOS-" in runtime
        for entry in entries if selector in ("booted", entry["udid"], entry["name"])
    ]
    if len(matches) != 1:
        raise SystemExit("Select one booted iOS Simulator by UDID using --device.")
    return matches[0]


def install(product, devices, build):
    source = KIT / PRODUCTS[product]
    app = build / "Concept.app"
    app.mkdir()
    bundle = "com.bettercartography.concept." + product
    pad = product == "ipad"
    info = {
        "CFBundleIdentifier": bundle, "CFBundleName": PRODUCTS[product],
        "CFBundleExecutable": "Concept", "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": "1.0", "CFBundleVersion": "1",
        "MinimumOSVersion": "26.0", "UIDeviceFamily": [2] if pad else [1, 2],
        "UILaunchScreen": {}, "UIUserInterfaceStyle": "Light",
        "UIApplicationSceneManifest": {"UIApplicationSupportsMultipleScenes": False},
        "UIRequiresFullScreen": True,
        "UISupportedInterfaceOrientations": [
            "UIInterfaceOrientationLandscapeRight" if pad else "UIInterfaceOrientationPortrait"
        ],
    }
    (app / "Info.plist").write_bytes(plistlib.dumps(info))
    sdk = command("xcrun", "--sdk", "iphonesimulator", "--show-sdk-path")
    subprocess.run(["xcrun", "--sdk", "iphonesimulator", "swiftc", "-swift-version", "6", "-parse-as-library",
                    "-target", "arm64-apple-ios26.0-simulator", "-sdk", sdk,
                    *sorted(source.glob("*.swift")), "-o", app / "Concept"], check=True)
    for udid, _, _ in devices:
        sim("install", udid, app)
    return bundle


def launch(target, bundle, key, width):
    args = ["--demo", key]
    if width:
        args += ["--width", str(width)]
    print(key, width or "", sim("launch", "--terminate-running-process", target, bundle, *args),
          flush=True)


def capture(args, boards, devices, bundle, build):
    product = args.capture
    if product == "reader":
        slots = [(devices[0], None), (devices[1], None)]
    else:
        slots = [(devices[0], w) for w in WIDTHS]
    samples = []
    for board in boards:
        key = board["key"]
        panels = []
        for i, ((udid, runtime, model), width) in enumerate(slots):
            launch(udid, bundle, key, width)
            time.sleep(args.settle)
            path = build / f"{key}-{i}.png"
            sim("io", udid, "screenshot", path)
            panels.append(dict(path=str(path), runtime=runtime, model=model, width=width))
        samples.append(dict(**board, panels=panels))
    destination = KIT / "boards"
    destination.mkdir(exist_ok=True)
    manifest = build / "capture.json"
    manifest.write_text(json.dumps(samples))
    subprocess.run(["swift", KIT / "tools/annotate.swift", manifest, destination, product],
                   check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--demo", help="board key or variant from the product's states.json")
    mode.add_argument("--capture", choices=PRODUCTS)
    parser.add_argument("--device", default="booted", help="booted device UDID")
    parser.add_argument("--ipad", help="second, regular-width iPad for Reader captures")
    parser.add_argument("--width", type=int, help="iPad authoring viewport in points")
    parser.add_argument("--settle", type=float, default=2.0, help="seconds before screenshot")
    args = parser.parse_args()
    product = args.capture or args.demo.partition("-")[0]
    source = KIT / PRODUCTS.get(product, "") / "states.json"
    if not source.exists():
        parser.error("No such concept in this checkout.")
    boards = json.loads(source.read_text())
    keys = {b["key"] for b in boards}
    keys.update(b["key"] + "-" + suffix for b in boards for suffix in b["variants"])
    if args.demo and args.demo not in keys:
        parser.error("Unknown demo. See " + str(source))
    if args.width is not None and (product != "ipad" or args.capture or not 375 <= args.width <= 2732):
        parser.error("--width requires an iPad authoring demo and a width of 375 to 2732 points.")
    devices = [device(args.device)]
    if args.capture == "reader":
        if not args.ipad or not devices[0][2].startswith("iPhone"):
            parser.error("Reader capture needs --device IPHONE_UDID --ipad IPAD_UDID.")
        devices.append(device(args.ipad))
    if (args.capture or product == "ipad") and not devices[-1][2].startswith("iPad"):
        parser.error("Select an iPad simulator for the tablet panels.")
    with tempfile.TemporaryDirectory(prefix="ios-concept-") as temp:
        build = Path(temp)
        bundle = install(product, devices, build)
        if args.demo:
            launch(devices[0][0], bundle, args.demo, args.width)
        else:
            capture(args, boards, devices, bundle, build)


if __name__ == "__main__":
    main()
