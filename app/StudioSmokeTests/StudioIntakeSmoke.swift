// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioIntake() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        try await sample.resize(1120, 740)
        let canvas = try XCTUnwrap(sample.controller.canvas?.view as? MapCanvasView)
        let drop = try XCTUnwrap(canvas.onDropFiles)
        XCTAssertTrue(canvas.registeredDraggedTypes.contains(.fileURL))
        let root = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../testdata/intake").standardized
        let revision = doc.engine.revision()
        for (name, output) in [("layers.gpkg", "intake"), ("counts.xlsx", "workbook")] {
            let board = NSPasteboard.withUniqueName()
            defer { board.releaseGlobally() }
            XCTAssertTrue(board.writeObjects([root.appending(path: name) as NSURL]))
            XCTAssertTrue(drop(StudioLocalInput.files(on: board)))
            try await sample.settle()
            let sheet = try XCTUnwrap(sample.window.attachedSheet)
            let host = try XCTUnwrap(sheet.contentViewController as? NSHostingController<LocalIntakeView>)
            let model = host.rootView.model
            for _ in 0..<35 where model.request.isLoading { try await sample.settle() }
            XCTAssertFalse(model.canImport)
            XCTAssertNotNil(model.report)
            XCTAssertFalse(drop([root.appending(path: name)]))
            if model.isWorkbook {
                model.table.worksheet = "Corrections"
                model.table.header = "2"
                await model.inspect().value
                XCTAssertEqual(model.report?.sheet?.options.worksheet, "Corrections")
            } else {
                let layer = try XCTUnwrap(model.drafts.first(where: { $0.layer.geometry != nil }))
                layer.include = true
                layer.accepted = true
            }
            try await sample.settle()
            let image = try await StudioWindowCapture.capture(sheet)
            let data = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try data.write(to: sample.output.appending(path: "studio-\(output).png"), options: .withoutOverwriting)
            host.dismiss(nil)
            try await sample.settle()
            XCTAssertEqual(doc.engine.revision(), revision)
            XCTAssertEqual(doc.state.selectedLayerID, sample.rivers)
        }
    }
}
