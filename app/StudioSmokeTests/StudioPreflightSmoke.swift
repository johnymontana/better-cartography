// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Undo advances the revision. Compare every other project field.
    @MainActor
    func artwork(in document: MapDocument) throws -> Data {
        let data = Data(try document.engine.projectJson().utf8)
        var fields = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        fields.removeValue(forKey: "revision")
        return try JSONSerialization.data(withJSONObject: fields, options: .sortedKeys)
    }

    @MainActor
    func testStudioPreflight() async throws {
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
        let history = try XCTUnwrap(doc.undoManager)
        history.groupsByEvent = false
        history.beginUndoGrouping()
        let page = try XCTUnwrap(m.addPage(.a4, landscape: true))
        let linked = try studioSurface("Inlet.png", true, in: output)
        let moved = output.appending(path: "MovedInlet.png")
        let store = LinkedImageGrantStore(directory: output.appending(path: "PreflightGrants"))
        doc.linkedImages.stop()
        doc.linkedImages = LinkedImageCoordinator(document: doc, store: store)
        let grant = try LinkedImageGrant(url: linked, portability: "permitted", documentID: doc.engine.documentId())
        let token = try store.register(grant)
        let data = try Data(contentsOf: linked)
        var item = ""
        XCTAssertTrue(doc.performScopedEngineEdit("Place Linked Image") { engine, admission in
            let record = try engine.artAddLinkedImage(admission: admission, documentId: engine.documentId(),
                expectedRevision: engine.revision(), pageId: page.id, specJson: #"{"path":"","at_pt":[150,120]}"#,
                bookmark: token, sourceName: "Inlet.png", bytes: data, portability: "permitted")
            item = try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)).id
            return true
        })
        try await ui.settle()
        m.selectItems([item])
        let ready = try await doc.linkedImages.refresh(force: true)
        XCTAssertEqual(ready.links.first?.hasReadableCopyPermission, true)

        let notes = try XCTUnwrap(m.addPage(.a4, landscape: false))
        let spec = #"{"at_pt":[36,45],"content":"Harbor Inlet\nSurveyed at high water\nChart 02","font":{"family":"Helvetica","size_pt":12},"frame":{"type":"area","w":180,"h":16}}"#
        XCTAssertTrue(doc.performEngineEdit("Add survey note") { engine in
            _ = try engine.artAddText(pageId: notes.id, specJson: spec)
            return true
        })
        try await ui.settle()
        history.endUndoGrouping()
        try FileManager.default.moveItem(at: linked, to: moved)
        _ = try await doc.linkedImages.refresh(force: true)
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(30)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            guard ready() else { throw CocoaError(.userCancelled) }
        }
        XCTAssertTrue(host.switchStudio(to: .proof))
        let session = try XCTUnwrap(host.studio.review)
        session.printReview = true
        session.showPreflight = true
        try await wait { session.check?.report != nil }
        let check = try XCTUnwrap(session.check)
        let key = check.key
        let report = try XCTUnwrap(check.report)
        XCTAssertEqual(report.page_ids, [page.id, notes.id])
        let row = try XCTUnwrap(report.preflight.findings.firstIndex { $0.code == "ASSET-01" })
        check.select(row)
        XCTAssertNotNil(report.gate)
        XCTAssertEqual(check.finding?.target.artID, item)
        try await ui.settle()
        try await ui.capture("preflight")
        m.locateForPrint(session, source: false)
        XCTAssertEqual(doc.state.selectedArtIDs, [item])
        XCTAssertEqual(m.selectedPage?.id, page.id)
        try await ui.settle()
        try await ui.capture("located")
        XCTAssertTrue(host.switchStudio(to: .proof))
        XCTAssertEqual(host.studio.review?.pageID, page.id)
        XCTAssertNil(host.studio.review?.check)
        XCTAssertTrue(host.switchStudio(to: .workbench))
        m.resumePreflight()
        let returned = try XCTUnwrap(host.studio.review)
        XCTAssertTrue(returned.check === check)
        XCTAssertEqual(returned.pageID, notes.id)
        XCTAssertEqual(check.index, row)
        try await wait { check.finding?.target.artID == item }
        try FileManager.default.moveItem(at: moved, to: linked)
        await check.refresh(force: true)
        try await wait { check.report != nil && check.key != key }
        XCTAssertEqual(check.key.documentRevision, key.documentRevision)
        XCTAssertFalse(try XCTUnwrap(check.report).preflight.findings.contains { $0.code == "ASSET-01" })
        let note = try XCTUnwrap(check.report?.preflight.findings.firstIndex { $0.code == "TXT-01" })
        check.select(note)
        try await ui.resize(800, 500)
        try await ui.capture("preflight-compact")
        let before = check.key
        let saved = try artwork(in: doc)
        history.beginUndoGrouping()
        await check.repair(0, row: note, key: before, in: m)
        history.endUndoGrouping()
        try await wait { check.report != nil && check.key != before }
        XCTAssertFalse(try XCTUnwrap(check.report).preflight.findings.contains { $0.code == "TXT-01" })
        try await ui.capture("preflight-repaired")
        XCTAssertTrue(history.canUndo)
        history.undo()
        XCTAssertEqual(try artwork(in: doc), saved)
        XCTAssertEqual(doc.engine.revision(), before.documentRevision + 2)
        try await wait { check.report?.preflight.findings.contains { $0.code == "TXT-01" } == true }
    }
}
