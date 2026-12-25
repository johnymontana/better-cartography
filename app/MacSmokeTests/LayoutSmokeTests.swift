// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import XCTest
@testable import BetterCartography

final class LayoutSmokeTests: XCTestCase {
    @MainActor
    func testParametricShapes() async throws {
        let scene = try LayoutCapture()
        defer { scene.close() }
        try await scene.shapes()
    }

    @MainActor
    func testRotatedGridAndLocator() async throws {
        let scene = try LayoutCapture()
        defer { scene.close() }
        try await scene.frames()
    }

    @MainActor
    func testSwatchesAndPlates() async throws {
        let scene = try LayoutCapture()
        defer { scene.close() }
        try await scene.colors()
    }

    @MainActor
    func testLibrary() async throws {
        let scene = try LayoutCapture()
        defer { scene.close() }
        try await scene.library()
    }

    @MainActor
    func testEmbeddedSymbolTransfer() async throws {
        let scene = try LayoutCapture()
        defer { scene.close() }
        try await scene.transfer()
    }

    @MainActor
    func testSVGAndClipboard() async throws {
        let scene = try LayoutCapture()
        defer { scene.close() }
        try await scene.svgAndClipboard()
    }
}

extension LayoutCapture {
    /// Supply real page objects through the same native history boundary
    /// as a document edit. The fixture files never leave temporary storage.
    @discardableResult
    private func art(_ properties: [String: Any], text: Bool) throws -> String {
        let json = try JSONSerialization.data(withJSONObject: properties)
        let spec = String(decoding: json, as: UTF8.self)
        var id: String?
        let changed = try edit {
            document.performEngineEdit(text ? "Add Text" : "Add Rectangle") { engine in
                let raw: String
                if text { raw = try engine.artAddText(pageId: page.id, specJson: spec) }
                else { raw = try engine.artAddRect(pageId: page.id, specJson: spec) }
                let root = try JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any]
                id = (root?["node"] as? [String: Any])?["id"] as? String
                return true
            }
        }
        XCTAssertTrue(changed)
        return try XCTUnwrap(id)
    }

    @discardableResult
    private func type(_ content: String, x: Int, y: Int, size: Int) throws -> String {
        try art(["name": content, "at_pt": [x,y], "content": content,
                 "font": ["family":"Helvetica", "size_pt":size, "weight":700]], text: true)
    }

    @discardableResult
    private func block(_ name: String, _ hex: String, _ x: Int, _ y: Int, _ w: Int, _ h: Int) throws -> String {
        try art(["name":name, "at_pt":[x,y], "size_pt":[w,h], "fill":hex], text: false)
    }

    func frames() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        let water = #"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"Inlet"},"geometry":{"type":"Polygon",
           "coordinates":[[[-2.2,1.2],[-1.1,0.9],[-0.6,1.1],[0.5,0.5],[1.5,0.4],[0.7,-0.2],
           [-0.3,0.1],[-0.7,-0.3],[-1.2,0.2],[-2,0.4],[-2.2,1.2]]]}},
          {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon",
           "coordinates":[[[-0.5,-0.5],[0.4,-0.35],[0.7,-0.55],[1.1,-0.85],[0.8,-1.3],[-0.4,-0.85],[-0.5,-0.5]]]}}
        ]}
        """#
        try Data(water.utf8).write(to: file)
        try edit {
            XCTAssertTrue(document.performEngineEdit("Import Lakes") { engine in
                _ = try engine.importVector(path: file.path, name: "Lakes")
                return true
            })
        }
        let main = try edit { try XCTUnwrap(layout.addMapFrame()) }
        try edit {
            XCTAssertTrue(layout.setFrame(main, .init(center: [0, 0], scaleDenominator: 2_200_000),
                                          actionName: "Set Map Scale"))
        }
        try edit { XCTAssertTrue(layout.commitFrameRotation(main, text: "27")) }
        var draft = try layout.gridDraft(frameID: main, rows: [], row: nil, projected: false)
        draft.labels.precision = 1
        draft.labels.font.sizePt = 10
        try edit { XCTAssertTrue(layout.applyGridDraft(draft)) }
        let grid = try XCTUnwrap(layout.gridRows(for: main).first)
        XCTAssertGreaterThan(grid.placedLabels, 0)
        let current = try XCTUnwrap(layout.frameRecord(main))
        XCTAssertEqual(current.rotationDeg, 27)
        try await capture("rotated-grid", inspector: Form {
            LayoutFrameInspector(model: layout, frame: current)
        }.formStyle(.grouped))

        try edit {
            XCTAssertTrue(layout.setFrameBox(main, .init(origin: [58,100], size: [436,400]), actionName: "Move Map"))
        }
        let locator = try edit { try XCTUnwrap(layout.addLocatorFrame()) }
        try edit {
            XCTAssertTrue(layout.setFrameBox(locator, .init(origin: [540,100], size: [240,222]), actionName: "Move Locator"))
        }
        try edit { XCTAssertTrue(layout.commitFrameScale(locator, text: "7500000")) }
        let target = try XCTUnwrap(layout.frameRecord(locator))
        try edit { XCTAssertTrue(layout.setIndicators(target, [.init(of: main)])) }
        let linked = try XCTUnwrap(layout.frameRecord(locator))
        XCTAssertEqual(linked.indicators.first?.of, main)
        try await capture("locator", inspector: Form {
            LayoutFrameInspector(model: layout, frame: linked)
        }.formStyle(.grouped))
    }

    func colors() async throws {
        let title = try type("Larkspur Range", x: 68, y: 142, size: 58)
        let palette = ["#19544e", "#4c9183", "#a0cbb4", "#f5cb7e", "#cb5b30"]
        for (i, color) in palette.enumerated() {
            try block("Band \(i + 1)", color, 68 + i * 142, 197, 133, 256)
        }
        layout.setSelection([title])
        let swatches = LayoutColorModel(layout: layout)
        swatches.select(nil)
        swatches.name = "Ridgeline"
        swatches.ink.mode = "Spot"
        swatches.ink.hex = "#1a4268"
        try edit { swatches.save() }
        let spot = try XCTUnwrap(swatches.current, swatches.error ?? "Missing spot")
        XCTAssertTrue(spot.global)
        try edit { swatches.apply() }
        XCTAssertEqual(swatches.linked, ["Larkspur Range"])
        for (i, name) in ["Fir", "Creek", "Meadow", "Slope", "Trail"].enumerated() {
            swatches.select(nil)
            swatches.name = name
            swatches.ink.hex = palette[i]
            try edit { swatches.save() }
            XCTAssertNil(swatches.error)
        }
        try await capturePanel(LayoutSwatches(layout: layout), name: "swatches")
        layout.setSelection([])
        let proof = document.proof
        let revision = document.engine.revision()
        proof.change(\.enabled, to: true)
        proof.change(\.paper, to: true)
        XCTAssertNil(proof.problem)
        XCTAssertNotNil(proof.cube)
        proof.plates.visible = true
        proof.plates.overprint = true
        proof.plates.hidden = ["process:Magenta"]
        try await capture("proof-plates", inspector: LayoutProofInspector(proof: proof))
        XCTAssertTrue(proof.plates.info.contains { $0.spot && $0.coverage > 0 })
        XCTAssertEqual(document.engine.revision(), revision)
    }

    func library() async throws {
        try type("Trail markers", x: 88, y: 145, size: 46)
        let line = try block("Trail", "#e0953d", 97, 308, 641, 9)
        let first = try XCTUnwrap(layout.artworkLibrary())
        try edit {
            XCTAssertTrue(layout.applyLibraryEdit(["type":"new_style", "name":"Approach", "art_id":line],
                                                  "New Graphic Style", snapshot: first))
        }
        let back = try block("Shelter", "#17514e", 113, 263, 100, 100)
        let inset = try block("Field", "#f9edcd", 134, 284, 58, 58)
        let center = try block("Point", "#b44b31", 148, 298, 30, 30)
        let selected = [back, inset, center]
        layout.setSelection(selected)
        let second = try XCTUnwrap(layout.artworkLibrary())
        try edit {
            XCTAssertTrue(layout.applyLibraryEdit(["type":"new_symbol", "name":"Shelter", "art_ids":selected],
                                                  "New Symbol", snapshot: second))
        }
        for x in [374, 634] {
            let snapshot = try XCTUnwrap(layout.artworkLibrary())
            let symbol = try XCTUnwrap(snapshot.symbols.first)
            try edit {
                XCTAssertTrue(layout.placeSymbol(snapshot.drag(symbol), on: page.id,
                                                 at: CGPoint(x: CGFloat(x), y: 263)))
            }
        }
        let library = try XCTUnwrap(layout.artworkLibrary())
        XCTAssertEqual(library.symbols.first?.users.count, 3)
        XCTAssertEqual(library.graphicStyles.first?.name, "Approach")
        layout.showSymbolLibrary = true
        try await capture("symbols")
    }

    func transfer() async throws {
        let imageFile = folder.deletingLastPathComponent().appendingPathComponent("Relief.png")
        let id = try edit {
            try XCTUnwrap(layout.placeImages([imageFile], at: CGPoint(x: 266, y: 189)).first)
        }
        let original = try XCTUnwrap(layout.imageRecord(id))
        try edit { XCTAssertTrue(layout.setImageBox(id, .width(309, of: original), actionName: "Resize Image")) }
        let empty = try XCTUnwrap(layout.artworkLibrary())
        try edit {
            XCTAssertTrue(layout.applyLibraryEdit(["type":"new_symbol", "name":"Relief", "art_ids":[id]],
                                                   "New Symbol", snapshot: empty))
        }
        // Transfer a linked symbol with its embedded image, never using the
        // general pasteboard. Detach to check the bytes in the destination.
        let source = try XCTUnwrap(layout.selection.items.first)
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let copy = try XCTUnwrap(layout.copyArtwork(cut: false, to: board))
        let copied = await copy.value
        XCTAssertTrue(copied)
        let destination = try LayoutCapture()
        defer { destination.close() }
        try destination.type("Relief reference", x: 78, y: 122, size: 41)
        try destination.block("Rule", "#19736a", 78, 144, 686, 6)
        let previous = destination.document.engine.revision()
        let target = destination.layout
        try destination.edit { XCTAssertTrue(target.pasteArtwork(inPlace: true, from: board)) }
        let pasted = try XCTUnwrap(target.selection.items.first)
        XCTAssertNotEqual(pasted.id, source.id)
        XCTAssertEqual(pasted.kind, .symbolInstance)
        XCTAssertEqual(pasted.boundsPt, source.boundsPt)
        XCTAssertEqual(destination.document.engine.revision(), previous + 1)
        let imported = try XCTUnwrap(target.artworkLibrary()?.symbols.first)
        XCTAssertEqual(imported.name, "Relief")
        XCTAssertEqual(imported.users, [pasted.id])
        target.showSymbolLibrary = true
        try await destination.capture("clipboard-transfer")
        destination.manager.undo()
        destination.document.consumeNativeHistory()
        XCTAssertEqual(target.artworkLibrary()?.symbols.count, 0)
        XCTAssertEqual(layout.artworkLibrary()?.symbols.first?.users.count, 1)
        destination.manager.redo()
        destination.document.consumeNativeHistory()
        let library = try XCTUnwrap(target.artworkLibrary())
        try destination.edit {
            XCTAssertTrue(target.applyLibraryEdit(["type": "detach", "art_id": pasted.id],
                                                   "Detach Artwork", snapshot: library))
        }
        let child = try XCTUnwrap(target.pageItems.first { $0.parentID == pasted.id })
        let image = try XCTUnwrap(target.imageRecord(child.id))
        XCTAssertTrue(image.assetPresent)
        XCTAssertEqual(image.sha256, original.sha256)
        XCTAssertEqual(image.px, original.px)
        XCTAssertEqual(image.cropPx, original.cropPx)
        target.showSymbolLibrary = false
        target.isolatedGroupID = pasted.id
        target.setSelection([child.id])
        try await destination.capture("detached-image", inspector: Form {
            LayoutImageInspector(model: target, image: image)
        }.formStyle(.grouped))
    }

    func svgAndClipboard() async throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("Trailhead-\(UUID()).svg")
        defer { try? FileManager.default.removeItem(at: file) }
        let svg = ##"""
        <svg xmlns="http://www.w3.org/2000/svg" width="370" height="248" viewBox="0 0 370 248">
          <rect x="0" y="0" width="370" height="248" fill="#e1eee6"/>
          <path d="M0 180 L93 39 L207 180 Z" fill="#438e88"/>
          <path d="M96 180 L238 23 L370 180 Z" fill="#163d57"/>
          <path d="M193 72 L238 23 L283 77 L254 72 L239 83 L224 66 Z" fill="#fffdf6"/>
          <rect x="0" y="180" width="370" height="68" fill="#f8d69a"/>
          <text x="24" y="224" font-size="28" font-family="Helvetica">Larkspur Range</text>
        </svg>
        """##
        try Data(svg.utf8).write(to: file)
        let origin = try XCTUnwrap(layout.gestureOrigin())
        let task = try XCTUnwrap(layout.importSVG(file, origin: origin) { report in
            XCTAssertTrue(report.externalRefs.isEmpty)
            XCTAssertGreaterThan(report.artNodes, 5)
            return true
        })
        manager.beginUndoGrouping()
        let applied = await task.value
        manager.endUndoGrouping()
        XCTAssertTrue(applied, layout.errorMessage ?? "SVG refused")
        let group = try XCTUnwrap(layout.selection.items.first)
        try edit { XCTAssertTrue(layout.nudge(dx: 82 - group.bounds.minX, dy: 200 - group.bounds.minY)) }
        try await capture("svg-import")
        let board = NSPasteboard.withUniqueName()
        defer { board.releaseGlobally() }
        let copy = try XCTUnwrap(layout.copyArtwork(cut: false, to: board))
        let copied = await copy.value
        XCTAssertTrue(copied)
        XCTAssertNotNil(board.data(forType: LayoutClipboard.artwork))
        XCTAssertNotNil(board.data(forType: LayoutClipboard.svg))
        let png = try XCTUnwrap(board.data(forType: .png))
        XCTAssertNotNil(NSImage(data: png))
        try png.write(to: folder.appendingPathComponent("clipboard-payload.png"))
        try edit { XCTAssertTrue(layout.pasteArtwork(inPlace: false, from: board)) }
        let pasted = try XCTUnwrap(layout.selection.items.first)
        XCTAssertNotEqual(pasted.id, group.id)
        try edit { XCTAssertTrue(layout.nudge(dx: 454 - pasted.bounds.minX, dy: 200 - pasted.bounds.minY)) }
        try await capture("clipboard")
    }
}
