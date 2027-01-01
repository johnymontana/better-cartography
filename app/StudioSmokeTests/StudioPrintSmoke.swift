// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioPrintReview() async throws {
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
        try await ui.resize(1280, 780)
        host.showLayout()
        let groups = try XCTUnwrap(doc.undoManager)
        XCTAssertEqual(groups.groupingLevel, 0)
        groups.groupsByEvent = false
        groups.beginUndoGrouping()
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        let inputs = try fixtureDirectory(in: output)
        let source = inputs.appending(path: "Watershed.geojson")
        try #"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[{"type":"Feature","properties":{"name":"North"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[310,60],[420,0],[595,40],[570,355],[420,260],[290,435],[190,362],[0,420],[0,0]]]}},{"type":"Feature","properties":{"name":"South"},"geometry":{"type":"Polygon","coordinates":[[[160,532],[380,440],[445,540],[595,425],[570,685],[290,735],[0,674],[0,460],[160,532]]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true) { engine in
            let river = try engine.importVector(path: source.path, name: "Watershed")
            _ = try engine.setCrs(crs: "EPSG:3857")
            _ = try engine.setSimpleStyle(layerId: river.id, style: .init(
                fill: .init(r: 198, g: 223, b: 214, a: 255), stroke: .init(r: 42, g: 119, b: 120, a: 255), strokeWidth: 1.5))
            return true
        })
        do {
            let channel = inputs.appending(path: "Channel.geojson")
            try #"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[{"type":"Feature","properties":{"name":"Marsh Creek"},"geometry":{"type":"LineString","coordinates":[[18,410],[95,396],[164,365],[220,378],[251,392],[296,386],[322,365],[355,360],[388,371],[469,364],[580,321]]}}]}"#
                .write(to: channel, atomically: true, encoding: .utf8)
            XCTAssertTrue(doc.performEngineEdit("Add channel", changesSchema: true) { engine in
                let river = try engine.importVector(path: channel.path, name: "Marsh Creek")
                _ = try engine.setSimpleStyle(layerId: river.id, style: .init(
                    fill: nil, stroke: .init(r: 17, g: 98, b: 156, a: 255), strokeWidth: 1.25))
                return true
            })
        }
        let page = try XCTUnwrap(model.addPage(.a4, landscape: false))
        let frame = try XCTUnwrap(model.addMapFrame())
        XCTAssertTrue(model.setFrameBox(frame, .init(origin: [36, 145], size: [520, 619]), actionName: "Move Frame"))
        XCTAssertTrue(model.setFrame(frame, .init(center: [305, 365], scaleDenominator: 3600, clip: true),
                                     actionName: "Frame View"))
        func text(_ json: String) throws -> String {
            var id: String?
            XCTAssertTrue(doc.performEngineEdit("Add Text") { engine in
                id = try JSONValue.parse(engine.artAddText(pageId: page.id, specJson: json))["node"]?["id"]?.stringValue
                return id != nil
            })
            return try XCTUnwrap(id)
        }
        do {
            _ = try text(#"{"at_pt":[235,429],"name":"River label","content":"Marsh Creek","font":{"family":"Georgia","size_pt":11}}"#)
        }
        _ = try text(#"{"at_pt":[36,91],"name":"Heading","content":"Harbor Inlet","font":{"family":"Georgia","size_pt":18}}"#)
        let note = try text(#"{"at_pt":[36,44],"name":"Folio","content":"WATERSHED    /    FIELD SERIES     01","font":{"family":"Helvetica","size_pt":11}}"#)
        _ = try text(#"{"at_pt":[36,121],"name":"Subtitle","content":"A study of the tidal channels and coastal marsh.","font":{"family":"Georgia","size_pt":14}}"#)
        XCTAssertTrue(doc.performEngineEdit("Lock Folio") { try $0.artSetLocked(artId: note, locked: true) })
        groups.endUndoGrouping()
        groups.groupsByEvent = true
        defer { UserDefaults.standard.removeObject(forKey: "LayoutProof.v1." + doc.engine.documentId()) }
        let patch = ##"{"name":"Depth key","at_pt":[36,781],"size_pt":[290,20],"fill":"#214577"}"##
        let key = ##"{"name":"Overprint","at_pt":[260,781],"size_pt":[110,20],"fill":"#E17955"}"##
        for (index, spec) in [patch, key].enumerated() {
            var id = ""
            XCTAssertTrue(doc.performEngineEdit("Color key") { engine in
                let json = try engine.artAddRect(pageId: page.id, specJson: spec)
                id = try JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)).id
                return true
            })
            try await ui.settle()
            model.selectItems([id])
            let color = LayoutColorModel(layout: model)
            color.select(nil)
            if index == 0 {
                color.name = "Soundings"
                color.ink.mode = "Spot"
                color.ink.ink = "Marine"
                color.ink.hex = "#236475"
                color.ink.tint = 86
            } else {
                color.name = "Safety"
                color.ink.mode = "CMYK"
                color.ink.m = 62
                color.ink.y = 84
            }
            color.save()
            color.apply()
            XCTAssertNil(color.error)
            if index == 1 {
                let slot = try XCTUnwrap(LayoutColorModel(layout: model).slot)
                var draft = ArtworkSlotDraft(slot: slot)
                draft.overprint = true
                let edit = try draft.patch(stroke: false)
                XCTAssertTrue(doc.applyArtworkAppearanceEdit(["action": "set", "slot_id": slot.id, "patch": edit],
                    label: "Overprint key", artID: id, revision: doc.engine.revision(),
                    owner: doc.engine.documentLifecycleControl(), onError: { XCTFail(String(describing: $0)) }))
            }
        }
        let engine = doc.engine
        let original = try engine.projectJson()
        let revision = engine.revision()
        let proof = doc.proof
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(30)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            guard ready() else { throw CocoaError(.userCancelled) }
        }
        XCTAssertTrue(host.switchStudio(to: .proof))
        let session = try XCTUnwrap(host.studio.review)
        session.printReview = true
        try await wait { session.proofPair && !session.plates.info.isEmpty }
        let spot = try XCTUnwrap(session.plates.info.first(where: { $0.spot }))
        XCTAssertTrue(spot.name.contains("Marine"))
        let actual = try engine.pageSeparations(pageId: page.id, overprint: false, control: TerrainOperationControl.forPrintPreview())
        XCTAssertEqual(session.plates.info, actual.plates())
        proof.change(\.enabled, to: true)
        proof.change(\.intent, to: "perceptual")
        proof.change(\.paper, to: true)
        let profile = try XCTUnwrap(proof.profiles.first(where: { $0.id == proof.settings.profile }))
        XCTAssertEqual(proof.cube, try engine.pageProofCube(profile: profile.bytes, intent: "perceptual", paper: true, black: true))
        try await ui.settle()
        try await ui.capture("print-pair")
        // Compare the composited CAMetalDrawable, not just the offscreen texture.
        // An inverted proof can still have the correct ICC values and ink totals.
        let pair = try XCTUnwrap(NSBitmapImageRep(data: Data(contentsOf: output.appending(path: "studio-print-pair.png"))))
        func keyRow(_ interval: Range<Int>) throws -> Int {
            var rows: [Int] = []
            for y in stride(from: pair.pixelsHigh / 6, to: pair.pixelsHigh * 94 / 100, by: 3) {
                for x in stride(from: interval.lowerBound, to: interval.upperBound, by: 4) {
                    guard let pixel = pair.colorAt(x: x, y: y)?.usingColorSpace(.sRGB),
                          pixel.redComponent - pixel.greenComponent > 0.18,
                          pixel.redComponent - pixel.blueComponent > 0.25 else { continue }
                    rows.append(y)
                    break
                }
            }
            return try XCTUnwrap(rows.dropFirst(rows.count / 2).first, "Expected the orange overprint key")
        }
        let width = pair.pixelsWide
        let originalKey = try keyRow(0..<(width * 38 / 100))
        XCTAssertGreaterThan(originalKey, pair.pixelsHigh * 3 / 4)
        XCTAssertEqual(try keyRow((width * 40 / 100)..<(width * 76 / 100)), originalKey, accuracy: 4)
        proof.change(\.profile, to: "missing")
        XCTAssertNotNil(proof.problem)
        XCTAssertNil(proof.cube)
        try await ui.capture("print-unavailable")
        proof.change(\.profile, to: profile.id)
        session.vision = .gray
        try await ui.capture("print-gray")
        session.vision = .normal
        session.plates.overprint = true
        session.plates.isolate(spot.id)
        try await wait { !session.plates.loading && session.plates.info.contains(where: { $0.id == spot.id }) }
        try await ui.settle()
        XCTAssertEqual(session.plates.info, try engine.pageSeparations(pageId: page.id, overprint: true, control: TerrainOperationControl.forPrintPreview()).plates())
        XCTAssertNil(model.proofRequest(page: page, camera: session.pageCamera, plates: session.plates).plates)
        try await ui.capture("print-marine")
        try await ui.resize(800, 500)
        try await wait { !session.proofPair }
        session.inspectDocument = true
        try await ui.capture("print-document")
        session.endPrintReview()
        proof.change(\.enabled, to: false)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(try engine.projectJson(), original)
        XCTAssertFalse(proof.plates.enabled)
        XCTAssertNil(proof.cube)
    }
}
