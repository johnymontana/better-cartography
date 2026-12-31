// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import XCTest
@testable import BetterCartography

extension Journey {
    /// A separate visitor map keeps the synthetic route and the real sample
    /// independent. Check the endpoints in the exported pixels, not chat.
    func visitorPage() async throws {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        func add(_ name: String, geometry: String, style: String) throws -> String {
            let file = root.appending(path: name + ".geojson")
            let data = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":\#(geometry)}]}"#
            try Data(data.utf8).write(to: file, options: .withoutOverwriting)
            let id = try engine.importVector(path: file.path, name: name).id
            _ = try engine.setStyle(layerId: id, json: style)
            return id
        }
        let route = try nativeEdit(document) {
            _ = try add("Park", geometry: #"{"type":"Polygon","coordinates":[[[-0.31,0.17],[0.17,0.24],[0.08,-0.19],[-0.19,-0.14],[-0.31,0.17]]]}"#,
                        style: ##"{"rules":[{"name":"Park","symbol":{"layers":[{"type":"fill","color":"#D5E7D1"}]}}]}"##)
            let route = try add("Route", geometry: #"{"type":"LineString","coordinates":[[-0.06,0.12],[0.015,0.042],[-0.025,-0.018],[0.06,-0.12]]}"#,
                                style: ##"{"rules":[{"name":"Summit route","symbol":{"layers":[{"type":"stroke","color":"#BD301E","width":3}]}}]}"##)
            _ = try engine.setCrs(crs: "EPSG:3857")
            document.consumeNativeHistory()
            return route
        }
        document.state.refresh(from: engine)
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1260))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        controller.showLayout()
        let layout = try XCTUnwrap(controller.layoutWorkspace?.model)
        let (pageID, main, inset, key, scale) = try nativeEdit(document) {
            let page = try XCTUnwrap(layout.addPage(LayoutPageSpec(sizePt: [612, 842], marginsPt: [36, 36, 36, 36])))
            let pageID = page.id
            func art(_ json: String) throws -> String { try XCTUnwrap(JSONValue.parse(json)["node"]?["id"]?.stringValue) }
            let main = try art(engine.artAddFrame(pageId: pageID,
                specJson: #"{"name":"Detail","at_pt":[44,85],"size_pt":[352,398],"center":[0,0],"scale_denominator":250000}"#))
            let inset = try art(engine.artAddLocatorFrame(pageId: pageID, mainArtId: main))
            _ = try engine.artFrameOverrideSet(artId: inset, layerId: route, overrideJson: #"{"visible":true}"#)
            let key = try art(engine.pageLegendAdd(pageId: pageID, specJson:
                #"{"name":"Key","frame":"\#(main)","at_pt":[92,115],"heading":"Visitor guide","entries_policy":"visible_in_frame"}"#))
            let scale = try art(engine.pageScaleBarAdd(pageId: pageID, specJson:
                #"{"frame":"\#(main)","at_pt":[44,502],"units":"metric","segments":2}"#))
            _ = try engine.artAddText(pageId: pageID,
                specJson: #"{"at_pt":[44,64],"content":"Summit walk","font":{"family":"Helvetica","size_pt":24}}"#)
            _ = try engine.artAddText(pageId: pageID,
                specJson: #"{"at_pt":[44,560],"content":"Illustrative visitor map · Synthetic data","font":{"family":"Helvetica","size_pt":10}}"#)
            document.consumeNativeHistory()
            return (pageID, main, inset, key, scale)
        }
        document.state.refresh(from: engine)
        let mainFrame = try engine.artFrameGet(artId: main)
        let source = try engine.getStyle(layerId: route)
        let model = document.proposalModel
        for (orientation, column) in [("portrait", 425), ("landscape", 510)] {
            if orientation == "landscape" {
                try nativeEdit(document) {
                    XCTAssertTrue(layout.apply(.init(sizePt: [842, 612]), to: pageID, actionName: "Rotate page"))
                }
            }
            layout.setSelection([main])
            controller.showInspector(tab: .assistant)
            var script: [FakeTurn] = []
            func call(_ name: String, _ json: String = "{}") {
                script.append(.init(steps: [.toolCall(name: name, argumentsJSON: json)]))
            }
            call("read_skill", #"{"id":"page-composition"}"#)
            call("page_tree_list")
            call("host_selection_get")
            call("art_tree_list", #"{"page_id":"\#(pageID)"}"#)
            for (id, object) in [("art.frame.get", main), ("art.frame.get", inset),
                                 ("page.legend.get", key), ("page.scale_bar.get", scale)] {
                call("switch_phase", #"{"phase":"output","reason":"\#(id)"}"#)
                call(id.replacingOccurrences(of: ".", with: "_"), #"{"art_id":"\#(object)"}"#)
            }
            call("switch_phase", #"{"phase":"output","reason":"page.preflight.run"}"#)
            call("page_preflight_run", #"{"profile":"proof"}"#)
            let before = engine.revision()
            call("agent_proposal_begin", """
            {"title":"Visitor map side column","rationale":"Align the overview with the main frame and the key below it. Keep the route and both ends clear. Review at trim.",
             "base_revision":\(before),"steps":[
                {"operation":"art.node.set","arguments":{"art_id":"\(inset)","transform":[1,0,0,1,\(column),85]}},
                {"operation":"art.node.set","arguments":{"art_id":"\(key)","transform":[1,0,0,1,\(column),286]}}]}
            """)
            try await reviewLayout("Fit this legend and locator on the visitor map without hiding the route",
                skill: "page-composition", script: script, targets: ["art:" + inset, "art:" + key],
                document: document, controller: controller, window: window, variant: "A",
                captureName: orientation == "portrait" ? "page-composition" : nil)
            try await nativeAsyncEdit(document) { await model.apply() }
            XCTAssertEqual(engine.revision(), before + 1)
            XCTAssertEqual(try engine.artFrameGet(artId: main), mainFrame)
            XCTAssertEqual(try engine.getStyle(layerId: route), source)
            let legend = try JSONValue.parse(engine.pageLegendGet(artId: key))
            XCTAssertEqual(legend["overflow"], .array([]))
            XCTAssertEqual(legend["frame_id"], .string(main))
            XCTAssertEqual(try JSONValue.parse(engine.pageScaleBarGet(artId: scale))["frame_id"], .string(main))
            let overview = try JSONValue.parse(engine.artFrameGet(artId: inset))
            XCTAssertEqual(overview["scale_denominator"]?.doubleValue, 2_500_000)
            let preflight = try JSONValue.parse(engine.preflightRun(requestJson: #"{"profile":"proof"}"#))
            XCTAssertFalse(try XCTUnwrap(preflight["findings"]?.arrayValue).contains { $0["code"] == .string("TXT-01") })
            let proof = evidence.appending(path: "route-\(orientation).png")
            _ = try await Task.detached {
                let job = try engine.preparePageExport(pageId: pageID, svg: false, dpi: 144, includeBleed: false, svgUnit: .mm)
                return try job.run(path: proof.path, listener: nil)
            }.value
            let image = try XCTUnwrap(NSBitmapImageRep(data: Data(contentsOf: proof)))
            // EPSG:3857 at 1:250,000 and 144 dpi. Project both ends of
            // the fixture into the fixed detail frame centred at (220,284).
            for sign in [-1.0, 1.0] {
                let x = Int(2 * (220 + sign * 6679.17 / 88.1944))
                let y = Int(2 * (284 + sign * 13358.35 / 88.1944))
                XCTAssertTrue(routeInk(image, x: x, y: y) || routeInk(image, x: x, y: image.pixelsHigh - y),
                              "Route end hidden on \(orientation)")
            }
            document.undoManager?.undo()
            try await wait("Undo layout translation") { engine.revision() == before + 2 }
        }
    }

    private func routeInk(_ image: NSBitmapImageRep, x: Int, y: Int) -> Bool {
        for i in (x - 5)...(x + 5) {
            for j in (y - 5)...(y + 5) {
                guard let c = image.colorAt(x: i, y: j)?.usingColorSpace(.sRGB) else { continue }
                if c.redComponent > 0.5, c.redComponent > c.greenComponent * 2, c.redComponent > c.blueComponent * 2 { return true }
            }
        }
        return false
    }
}
