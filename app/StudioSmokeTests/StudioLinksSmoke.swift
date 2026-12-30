// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioLinks() async throws {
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
        func surface(_ name: String, _ inverted: Bool) throws -> URL {
            let w = 600, h = 400
            let context = try XCTUnwrap(CGContext(data: nil, width: w, height: h, bitsPerComponent: 8,
                bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
            let sea = CGColor(srgbRed: 0.16, green: 0.42, blue: 0.49, alpha: 1)
            let land = CGColor(srgbRed: 0.88, green: 0.79, blue: 0.57, alpha: 1)
            context.setFillColor(inverted ? sea : land)
            context.fill(CGRect(x: 0, y: 0, width: w, height: h))
            context.setStrokeColor(inverted ? land : sea)
            context.setLineWidth(9)
            for i in 0..<21 {
                let y = CGFloat(i * 26 - 70)
                context.move(to: CGPoint(x: 0, y: y))
                context.addCurve(to: CGPoint(x: 600, y: y - 10), control1: CGPoint(x: 240, y: y + 190),
                                 control2: CGPoint(x: 370, y: y - 150))
                context.strokePath()
            }
            let image = try XCTUnwrap(context.makeImage())
            let data = try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]))
            let url = output.appending(path: name)
            try data.write(to: url)
            return url
        }
        let embedded = try surface("Ridge.png", false)
        let linked = try surface("Channel.png", true)
        let store = LinkedImageGrantStore(directory: output.appending(path: "SampleGrants"))
        doc.linkedImages.stop()
        doc.linkedImages = LinkedImageCoordinator(document: doc, store: store)
        XCTAssertEqual(m.placeImages([embedded], at: CGPoint(x: 90, y: 140)).count, 1)
        let grant = try LinkedImageGrant(url: linked, portability: "permitted", documentID: doc.engine.documentId())
        let token = try store.register(grant)
        let data = try Data(contentsOf: linked)
        var item = ""
        XCTAssertTrue(doc.performScopedEngineEdit("Place Linked Image") { engine, admission in
            let record = try engine.artAddLinkedImage(admission: admission, documentId: engine.documentId(),
                expectedRevision: engine.revision(), pageId: page.id, specJson: #"{"path":"","at_pt":[440,140]}"#,
                bookmark: token, sourceName: "Channel.png", bytes: data, portability: "permitted")
            item = try JSONDecoder().decode(LayoutArtItem.self, from: Data(record.utf8)).id
            return true
        })
        try await ui.settle()
        m.selectItems([item])
        let ready = try await doc.linkedImages.refresh(force: true)
        XCTAssertEqual(ready.links.first?.hasReadableCopyPermission, true)
        try doc.engine.savePackage(path: output.appending(path: "Images.bcarto").path)
        try await ui.settle()
        try await ui.capture("links")
        try FileManager.default.moveItem(at: linked, to: output.appending(path: "Relocated.png"))
        let missing = try await doc.linkedImages.refresh(force: true)
        XCTAssertEqual(missing.links.first?.hasReadableCopyPermission, false)
        try await ui.settle()
        try await ui.capture("missing")
        host.manageLinkedImages(nil)
        try await ui.settle()
        let sheet = try XCTUnwrap(window.attachedSheet)
        let shot = try await StudioWindowCapture.capture(sheet)
        try XCTUnwrap(shot.representation(using: .png, properties: [:])).write(to: output.appending(path: "studio-link-sheet.png"))
        window.endSheet(sheet)
    }
}
