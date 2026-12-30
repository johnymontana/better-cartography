"""Optional browser checks for the Studio scene study. All page requests stay in memory."""

import runpy
import shutil
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

KIT = Path(__file__).resolve().parent
URL = "http://studio.test/"


def exercise(page):
    scene = page.frame_locator("#scene-study")

    def button(action):
        return scene.locator(f'button[data-action="{action}"]:visible').first

    def click(action):
        button(action).click()

    def field(key):
        return scene.locator(f'[data-select="{key}"]:visible')

    def accept_sheet():
        scene.locator("#sheet button[type=submit]").click()

    def visible(text):
        expect(scene.locator("body")).to_contain_text(text)

    def resize(width, height):
        page.set_viewport_size({"width": width, "height": height})

    def review():
        scene.locator("#ack").check()
        click("build")

    # Source errors must preserve authored text. A mode switch cannot make a page.
    click("new")
    name = scene.locator("#name")
    name.fill("Guide study")
    field("source").select_option("missing")
    expect(scene.locator("#sheet button[type=submit]")).to_be_disabled()
    for width in (1100, 1099, 900, 899, 800, 1440):
        resize(width, 500 if width <= 900 else 900)
        expect(name).to_have_value("Guide study")
    field("source").select_option("tetons")
    field("preset").select_option("valley")
    accept_sheet()
    visible("4 of 4 lake markers")
    click("reverse")
    click("mode:drawing")
    visible("Unsaved pose")
    click("resetCamera")
    click("save")
    name.fill("East")
    accept_sheet()
    click("publish")
    visible("Full scene · No page required")
    click("compareProof")
    visible("Saved view · East")
    resize(800, 500)
    click("flip")
    click("right")
    review()
    click("stop")
    visible("No new receipt")
    resize(1440, 900)
    review()
    expect(scene.locator("#sheet[open]")).to_be_visible(timeout=7000)
    visible("Simulated receipt")
    click("dismiss")
    field("style").select_option("Relightable")
    visible("Stale")
    expect(button("build")).to_be_disabled()
    field("style").select_option("Baked relief")
    visible("Current")

    # Reverse one frame. The saved view, its sibling and the GLB must survive.
    click("output:print")
    visible("No page yet")
    click("place")
    accept_sheet()
    click("contents")
    click("reverse")
    visible("Local camera")
    click("undo")
    visible("Linked camera")
    click("redo")
    visible("Local camera")
    click("openView")
    click("place")
    accept_sheet()
    click("publish")
    visible("4 of 4 lake markers")
    scene.locator("#navigator button").filter(has_text="Guide 1").click()
    visible("Behind terrain · Leigh Lake, Phelps Lake")
    scene.locator("#ack").check()
    expect(button("build")).to_be_disabled()
    click("repair")
    click("resetCamera")
    click("publish")
    visible("4 of 4 lake markers")
    click("output:glb")
    visible("Current")
    click("output:solid")
    visible("Too long for the bed")
    field("size").select_option("140")
    visible("Fits the selected bed")
    click("output:web")
    field("labels").select_option("None")
    visible("Terrain only")
    click("map")
    page.locator('nav [data-go="scenes"]').click()
    expect(field("labels")).to_have_value("None")


def exercise_map(page):
    page.frame_locator("#scene-study").locator('[data-action="map"]').first.click()
    guide = page.locator('nav [data-go="guide"]')
    screens = page.locator('dialog[open] [data-go^="screen:"]')
    for index in range(19):
        guide.click()
        expect(screens).to_have_count(19)
        screen = screens.nth(index)
        target = screen.get_attribute("data-go").split(":")[1]
        screen.click()
        expect(page).to_have_url(URL + "#" + target)
    page.locator('nav [data-go="scenes"]').click()
    page.frame_locator("#scene-study").locator('[data-action="map"]').first.click()
    expect(page).to_have_url(URL + "#c-fix")


def exercise_bridge(page):
    # Drive just the JavaScript side of the Mac host interface. Swift and WebKit
    # still require the Mac handoff steps in SCENES.md.
    page.add_init_script("""
        window.messages = [];
        window.webkit = {messageHandlers: {studio: {
            postMessage: message => messages.push(message)
        }}};
    """)
    page.goto(URL + "scenes.html#native")
    page.evaluate("studioAction('new')")
    page.locator("#name").fill("Unfinished")
    page.evaluate("studioAction('map'); studioMode('proof')")
    expect(page.locator("#name")).to_have_value("Unfinished")
    expect(page.locator("body")).to_have_attribute("data-room", "workbench")
    page.evaluate("studioAction('escape'); studioMode('proof')")
    page.locator("#ack").check()
    page.locator('button[data-action="build"]:visible').first.click()
    page.evaluate("studioAction('map'); studioAction('stop')")
    expect(page.locator("body")).to_contain_text("No new receipt")
    if "map" in page.evaluate("messages"):
        raise AssertionError("Map switch allowed during active sheet or job")
    page.evaluate("studioAction('map')")
    if page.evaluate("messages.at(-1)") != "map":
        raise AssertionError("Map switch blocked after Stop")


def main():
    html = runpy.run_path(str(KIT / "bundle-study.py"))["bundle"]()
    errors, extra_requests = [], []
    resources = KIT / "Studio/Sources/Studio/Resources"
    files = {URL + p.name: p for p in resources.iterdir() if p.suffix in {".html", ".js", ".css"}}

    def offline(route):
        if route.request.url == URL:
            route.fulfill(body=html, content_type="text/html")
        elif route.request.url in files:
            route.fulfill(path=files[route.request.url])
        else:
            extra_requests.append(route.request.url)
            route.abort()

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=shutil.which("chromium"))
        page = browser.new_page(viewport={"width": 1440, "height": 900})
        page.on("pageerror", lambda error: errors.append(str(error)))
        page.route("**/*", offline)
        page.goto(URL)
        exercise(page)
        exercise_map(page)
        exercise_bridge(page)
        browser.close()
    if errors or extra_requests:
        raise AssertionError((errors, extra_requests))
    print("Studio scene workflows passed offline")


if __name__ == "__main__":
    main()
