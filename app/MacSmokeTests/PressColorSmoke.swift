// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import XCTest
@testable import BetterCartography

extension Journey {
    func comparePressColors() async throws {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        let path = URL(filePath: "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc")
        let profile = try Data(contentsOf: path)
        // Two distinct references exercise both previews. The system ICC
        // is read locally, never bundled with the app or its screenshots.
        try engine.setAssets(files: [AssetFile(name: "source.icc", data: profile),
                                     AssetFile(name: "press.icc", data: profile)])
        let tile = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 16, pixelsHigh: 16,
            bitsPerSample: 8, samplesPerPixel: 3, hasAlpha: false, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        for x in 0..<16 { for y in 0..<16 { tile.setColor(.systemBlue, atX: x, y: y) } }
        tile.setProperty(.colorSyncProfileData, withValue: try XCTUnwrap(NSColorSpace.sRGB.iccProfileData))
        let file = root.appending(path: "press-key.png")
        try XCTUnwrap(tile.representation(using: .png, properties: [:])).write(to: file)
        func invoke(_ id: String, _ args: JSONValue) throws -> JSONValue {
            let raw = try engine.invoke(operationId: id, argumentsJson: args.jsonText,
                                        expectedRevision: engine.revision(), idempotencyKey: nil)
            guard case .success(_, let value, _) = Outcome.decode(raw) else { XCTFail("\(id) — \(raw.prefix(240))"); throw CocoaError(.coderInvalidValue) }
            return value
        }
        try nativeEdit(document) {
            let page = try invoke("page.tree.add", .object(["name": .string("Proof"), "size": .string("A4")]))
            let id = try XCTUnwrap(page["id"]?.stringValue)
            _ = try invoke("color.profile.set_assign", .object(["to": .string("asset:source.icc")]))
            let ink = #"{"model":"cmyk","c":60,"m":10,"y":0,"k":20}"#
            for (name, value) in [
                ("Rivers", ink), ("County line", #"{"model":"spot","name":"Boundary","tint":80,"alternate":\#(ink)}"#),
                ("Roads", #"{"model":"cmyk","c":5,"m":98,"y":0,"k":2,"profile":"asset:source.icc"}"#)
            ] {
                _ = try invoke("color.swatch.add", .object(["name": .string(name), "value": try JSONValue.parse(value)]))
            }
            _ = try engine.artAddImage(pageId: id, specJson: JSONValue.object(["path": .string(file.path), "width_pt": .integer(12)]).jsonText)
            document.consumeNativeHistory()
        }
        document.state.refresh(from: engine)
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        controller.showLayout()
        controller.showInspector(tab: .assistant)
        let chat = try checkChat(document, skill: "press-color-review")
        defer { chat.invalidate(closing: true) }
        let original = try engine.projectJson()
        chat.composer = "Compare CMYK profiles."
        chat.submitComposer()
        try await wait("Choose printer profile") { chat.question != nil || !chat.busy }
        let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing printer profile")
        XCTAssertTrue(question.options.contains("asset:press.icc"))
        AgentQuestionOptions(model: chat, question: question).choose("asset:press.icc")
        try await wait("Profile previews") { !chat.busy }
        let message = chat.rows.map(\.text).joined(separator: "\n")
        for fact in ["Rivers", "Roads", "spot alternate", "Own profile", "image pixels", "physical proof"] {
            XCTAssertTrue(message.contains(fact), message)
        }
        XCTAssertEqual(try engine.projectJson(), original)
        try await captureCheck(chat, document: document, window: window, name: "press-color-review")
    }
}
