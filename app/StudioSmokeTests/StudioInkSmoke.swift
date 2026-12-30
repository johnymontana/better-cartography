// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioInks() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: output)
        try await ui.resize(1340, 850)
        let m = try XCTUnwrap(host.layoutWorkspace?.model)
        host.showLayout()
        let page = try XCTUnwrap(m.addPage(.a4, landscape: true))
        m.fitPage()
        m.unit = .points
        var ids: [String] = []
        for (index, name) in ["Bay", "Shoal"].enumerated() {
            let spec: [String: Any] = ["name": name, "at_pt": [116 + 320 * index, 192], "size_pt": [265, 185], "fill": "#CBD3D1"]
            let json = String(decoding: try JSONSerialization.data(withJSONObject: spec), as: UTF8.self)
            XCTAssertTrue(doc.performEngineEdit("Place artwork") { engine in
                let record = try engine.artAddRect(pageId: page.id, specJson: json)
                ids.append(try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)).id)
                return true
            })
            try await ui.settle()
            m.selectItems([ids[index]])
            let colors = LayoutColorModel(layout: m)
            if index == 0 {
                colors.select(nil)
                colors.name = "Soundings"
                colors.ink.mode = "Spot"
                colors.ink.hex = "#236475"
                colors.ink.ink = "Marine"
                colors.ink.tint = 86
                colors.save()
            }
            colors.apply()
            XCTAssertNil(colors.error)
            XCTAssertEqual(colors.linked.count, index + 1)
        }
        try await ui.settle()
        try doc.engine.savePackage(path: output.appending(path: "Inks.bcarto").path)
        try await ui.capture("ink")
        func captureSheet(_ sheet: NSWindow, _ name: String) async throws {
            try await ui.settle()
            let shot = try await StudioWindowCapture.capture(sheet)
            let data = try XCTUnwrap(shot.representation(using: .png, properties: [:]))
            try data.write(to: output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
            window.endSheet(sheet)
            try await ui.settle()
        }
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: LayoutSwatches(layout: m)))
        window.beginSheet(sheet, completionHandler: nil)
        try await captureSheet(sheet, "ink-uses")
        let owner = doc.engine.documentLifecycleControl()
        let colors = LayoutColorModel(layout: m)
        let slot = try XCTUnwrap(colors.slot)
        var draft = ArtworkSlotDraft(slot: slot)
        draft.overprint = true
        let patch = try draft.patch(stroke: false)
        XCTAssertTrue(doc.applyArtworkAppearanceEdit(["action": "set", "slot_id": slot.id, "patch": patch],
            label: "Edit Appearance Slot", artID: ids[1], revision: doc.engine.revision(), owner: owner, onError: { XCTFail(String(describing: $0)) }))
        let revision = doc.engine.revision()
        let effects = EffectsTarget.artwork(ids[1])
        XCTAssertTrue(doc.performScopedEngineEdit("Change Effects", expectedHistory: owner) { engine, admission in
            let edit = ##"{"op":"add","spec":{"kind":"inner_glow","size_pt":12,"opacity":0.6,"color":"#e5f1ee"}}"##
            return try effects.apply(edit, engine: engine, revision: revision, admission: admission)
        })
        try await ui.settle()
        try await ui.capture("ink-effect")
        host.editArtworkEffects(nil)
        try await captureSheet(try XCTUnwrap(window.attachedSheet), "ink-glow")
        try doc.engine.savePackage(path: output.appending(path: "Overprint.bcarto").path)
    }
}
