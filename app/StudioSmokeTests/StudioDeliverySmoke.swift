// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
import SwiftUI
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioDelivery() async throws {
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
        XCTAssertTrue(doc.performEngineEdit("Add map key") { engine in
            _ = try engine.artAddRect(pageId: page.id, specJson: ##"{"at_pt":[48,72],"size_pt":[300,240],"fill":"#196672"}"##)
            return true
        })
        _ = try XCTUnwrap(m.addPage(.a4, landscape: false))
        let file = output.appending(path: "Delivery.bcarto")
        let type = "com.bettercartography.bcarto.project"
        doc.fileType = type
        try await withCheckedThrowingContinuation { (c: CheckedContinuation<Void, Error>) in
            doc.save(to: file, ofType: type, for: .saveOperation) { error in
                if let error { c.resume(throwing: error) } else { c.resume() }
            }
        }
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(30)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            guard ready() else { throw CocoaError(.userCancelled) }
        }
        XCTAssertTrue(host.switchStudio(to: .proof))
        let visit = try XCTUnwrap(host.studio.review)
        visit.printReview = true
        visit.showPreflight = true
        try await wait { visit.check?.report != nil }
        let check = try XCTUnwrap(visit.check)
        check.review.selected = "A2 Poster"
        try await wait { check.report != nil }
        let raw = try XCTUnwrap(check.review.raw)
        host.exportMap(nil)
        try await wait { window.attachedSheet != nil }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let view = try XCTUnwrap(sheet.contentViewController as? NSHostingController<PageExportSheet>)
        let runner = view.rootView.runner
        try await wait { runner.timing.firstPaint != nil }
        print("Export first paint", try XCTUnwrap(runner.timing.firstPaint))
        XCTAssertTrue(runner.review === check.review)
        XCTAssertEqual(runner.review.raw, raw)
        XCTAssertFalse(runner.canExport)
        try await ui.settle()
        func capture(_ name: String) async throws {
            let image = try await StudioWindowCapture.capture(window)
            try XCTUnwrap(image.representation(using: .png, properties: [:])).write(to: output.appending(path: "studio-\(name).png"))
        }
        try await capture("delivery-review")
        runner.editCopy(try XCTUnwrap(check.report).settings.preset)
        runner.choices.pdfx = false
        runner.choices.pages = "1"
        try await wait { runner.canExport }
        let single = try XCTUnwrap(runner.destinationAdmission)
        XCTAssertEqual(check.report?.page_ids, [page.id])
        let url = output.appending(path: "Reviewed.pdf")
        try Data("existing".utf8).write(to: url)
        await runner.destinationChosen(url, admission: single)
        runner.cancel()
        try await wait { !runner.isRunning }
        XCTAssertEqual(try Data(contentsOf: url), Data("existing".utf8))
        try await wait { runner.canExport }
        let next = try XCTUnwrap(runner.destinationAdmission)
        var saved: Result<Void, Error>?
        doc.printInspections.begin()
        doc.save(to: file, ofType: type, for: .autosaveInPlaceOperation) { error in
            saved = error.map { .failure($0) } ?? .success(())
        }
        try await ui.settle()
        XCTAssertNil(saved)
        doc.printInspections.finish()
        await runner.destinationChosen(url, admission: next)
        try await wait { !runner.isRunning && saved != nil }
        try XCTUnwrap(saved).get()
        guard case .finished = runner.phase else { return XCTFail("Delivery failed: \(runner.phase)") }
        let pdf = try XCTUnwrap(CGPDFDocument(url as CFURL))
        XCTAssertEqual(pdf.numberOfPages, 1)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path + ".manifest.json"))
        try await ui.settle()
        try await capture("delivered")
        runner.done()
        try await wait { window.attachedSheet == nil }
        XCTAssertFalse(check.delivering)
        XCTAssertEqual(check.choices.pages, "1")
    }
}
