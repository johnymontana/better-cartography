// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import XCTest
@testable import BetterCartography

extension Journey {
    /// A real layout and exported route proof. Only the skill request is scripted.
    func orientationPage() async throws {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        let file = root.appending(path: "grid-walk.geojson")
        let data = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[-0.008,0.012],[-0.002,0.003],[0.005,0.004],[0,-0.002],[0.007,-0.011]]}}]}"#
        try Data(data.utf8).write(to: file, options: .withoutOverwriting)
        try nativeEdit(document) {
            let route = try engine.importVector(path: file.path, name: "Walk").id
            _ = try engine.setStyle(layerId: route, json:
                ##"{"rules":[{"name":"Walk","symbol":{"layers":[{"type":"stroke","color":"#A43021","width":3}]}}]}"##)
            _ = try engine.setCrs(crs: "EPSG:3857")
            document.consumeNativeHistory()
        }
        document.state.refresh(from: engine)
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        document.showWindows()
        controller.showLayout()
        let layout = try XCTUnwrap(controller.layoutWorkspace?.model)
        let (page, frame) = try nativeEdit(document) {
            let page = try XCTUnwrap(layout.addPage(LayoutPageSpec(sizePt: [450, 560], marginsPt: [36, 36, 36, 36])))
            let added = try engine.artAddFrame(pageId: page.id, specJson:
                #"{"name":"Trail","at_pt":[36,60],"size_pt":[378,418],"center":[0,0],"scale_denominator":25000,"rotation_deg":25}"#)
            let id = try XCTUnwrap(JSONValue.parse(added)["node"]?["id"]?.stringValue)
            _ = try engine.pageScaleBarAdd(pageId: page.id, specJson:
                #"{"frame":"\#(id)","at_pt":[36,494],"units":"metric","segments":2}"#)
            _ = try engine.pageNorthArrowAdd(pageId: page.id, specJson:
                #"{"frame":"\#(id)","at_pt":[374,14],"mode":"true","size_pt":30}"#)
            _ = try engine.artAddText(pageId: page.id, specJson:
                #"{"at_pt":[36,40],"content":"Ridge walk","font":{"family":"Helvetica","size_pt":20}}"#)
            _ = try engine.artAddText(pageId: page.id, specJson:
                #"{"at_pt":[36,538],"content":"Synthetic route   /   1 km projected grid   /   True north at centre","font":{"family":"Helvetica","size_pt":10}}"#)
            document.consumeNativeHistory()
            return (page.id, id)
        }
        document.state.refresh(from: engine)
        layout.setSelection([frame])
        controller.showInspector(tab: .assistant)
        let before = engine.revision()
        let chat = try checkChat(document, skill: "frame-orientation")
        chat.newConversation()
        chat.composer = "Add a 1 km grid"
        chat.submitComposer()
        try await wait("Grid review") { chat.question != nil || !chat.busy }
        let pending = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing grid review")
        XCTAssertTrue(pending.question.contains("Grid north 25°"))
        XCTAssertTrue(pending.question.contains("Linked arrow"))
        XCTAssertEqual(engine.revision(), before)
        AgentQuestionOptions(model: chat, question: pending).choose("Add grid")
        try await wait("Approved grid") { !chat.busy }
        XCTAssertEqual(engine.revision(), before + 1)
        let grid = try JSONValue.parse(engine.artFrameGrids(artId: frame))["grids"]?.arrayValue?.first
        XCTAssertEqual(grid?["resolved_interval"]?.doubleValue, 1000)
        XCTAssertGreaterThan(grid?["placed_labels"]?.doubleValue ?? 0, 0)
        try await pageProof(document, pageID: page, name: "frame-orientation")
        // Opening Assistant returned to the map. Return to Layout for the capture.
        controller.showLayout()
        let model = try XCTUnwrap(controller.layoutWorkspace?.model)
        model.setSelection([frame])
        try await wait("Reviewed grid in Layout") {
            controller.isLayoutVisible && model.selectedPage?.id == page && model.selectedFrameItem?.id == frame
        }
        try await Task.sleep(for: .milliseconds(500))
        try capture(try XCTUnwrap(controller.window), "frame-orientation-layout")
    }
}
