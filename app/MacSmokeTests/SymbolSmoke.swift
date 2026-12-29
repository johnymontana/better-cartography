// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import XCTest
@testable import BetterCartography

extension Journey {
    func mapSymbols() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let source = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../evals/skills/data").standardized
        func install(_ file: String, _ name: String, marks: [(String, String)]) throws -> String {
            let layer = try engine.importVector(path: source.appending(path: "symbols-\(file).geojson").path, name: name)
            let rules = marks.map { key, symbols in
                #"{"name":"\#(key)","filter":"category = '\#(key)'","symbol":{"layers":[\#(symbols)]}}"#
            }
            _ = try engine.setStyle(layerId: layer.id, json: #"{"rules":[\#(rules.joined(separator: ","))]}"#)
            return layer.id
        }
        let trail = ##"{"type":"stroke","width":1.6,"color":"#266653"}"##
        let road = ##"{"type":"stroke","width":2.4,"color":"#493834"},{"type":"stroke","width":1.5,"color":"#edb854"}"##
        let site = ##"{"type":"marker","size":7,"shape":"circle","fill":"#43346f","stroke":{"color":"#ffffff","width":0.9}}"##
        let (roads, paths, camps, pageID, key, previous) = try nativeEdit(document) {
            let roads = try install("roads", "Road", marks: [("Primary",road),("Local",road)])
            let paths = try install("trails", "Trails", marks: [("Open",trail),("Seasonal",trail)])
            let camps = try install("sites", "Campsites", marks: [("Camp",site),("Shelter",site)])
            let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"Key","size_pt":[612,792]}"#))
            let pageID = try XCTUnwrap(page["id"]?.stringValue)
            let frame = try JSONValue.parse(engine.artAddFrame(pageId: pageID,
                specJson: #"{"name":"Main","at_pt":[46,36],"size_pt":[520,495],"center":[0,0],"scale_denominator":6000}"#))
            let frameID = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
            let legend = try JSONValue.parse(engine.pageLegendAdd(pageId: pageID,
                specJson: #"{"name":"Routes","frame":"\#(frameID)","columns":2,"at_pt":[46,555],"heading":"Fictional trail network","font":{"family":"Helvetica","size_pt":14}}"#))
            let key = try XCTUnwrap(legend["node"]?["id"]?.stringValue)
            let open = try XCTUnwrap(legend["entries"]?.arrayValue?.first { $0["label"] == .string("Open") }?["id"])
            do {
                let admission = try engine.documentLifecycleControl().beginNativeEdit()
                defer { admission.finish() }
                let edit = #"{"op":"set","entry_id":\#(open.jsonText),"label":"Open year-round"}"#
                XCTAssertTrue(try engine.pageLegendEditOverride(admission: admission, artId: key,
                                                                expectedRevision: engine.revision(), actionJson: edit))
            }
            let previous = try JSONValue.parse(engine.pageLegendGet(artId: key))
            document.consumeNativeHistory()
            return (roads, paths, camps, pageID, key, previous)
        }
        document.makeWindowControllers()
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1320, height: 1100))
        document.showWindows()
        window.makeKeyAndOrderFront(nil)
        try await pageProof(document, pageID: pageID, name: "symbols-key-before")
        let revision = engine.revision()
        var script: [FakeTurn] = [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"map-symbols"}"#)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")])
        ]
        for layer in [roads,paths,camps] {
            script.append(.init(steps: [.toolCall(name: "layer_style_get", argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]))
        }
        // The SDK represents untyped patch values as JSON text, including quoted strings.
        let proposal = #"""
        {"title":"Status and road importance","rationale":"Keep paths solid or dashed by existing status. Strengthen the cased primary road and distinguish shelter diamonds. Verify the crossing and point cluster in the key.","base_revision":\#(revision),"steps":[
          {"operation":"layer.style.set_patch","arguments":{"layer_id":"\#(paths)","patch":[{"op":"add","path":"/rules/1/symbol/layers/0/dash","value":"[6,4]"}]}},
          {"operation":"layer.style.set_patch","arguments":{"layer_id":"\#(roads)","patch":[{"op":"replace","path":"/rules/0/symbol/layers/0/width","value":"4"},{"op":"replace","path":"/rules/0/symbol/layers/1/width","value":"2.8"}]}},
          {"operation":"layer.style.set_patch","arguments":{"layer_id":"\#(camps)","patch":[{"op":"replace","path":"/rules/1/symbol/layers/0/shape","value":"\"diamond\""},{"op":"replace","path":"/rules/1/symbol/layers/0/size","value":"10"}]}}
        ]}
        """#
        script += [
            .init(steps: [.toolCall(name: "style_preset_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "style_symbol_default_get", argumentsJSON: #"{"layer_id":"\#(camps)","kind":"marker"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"output","reason":"art.tree.list"}"#)]),
            .init(steps: [.toolCall(name: "art_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"output","reason":"page.legend.get"}"#)]),
            .init(steps: [.toolCall(name: "page_legend_get", argumentsJSON: #"{"art_id":"\#(key)"}"#)]),
            .init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal)])
        ]
        try await reviewStyle("Distinguish open and seasonal trails, road classes and campsites", skill: "map-symbols",
                              script: script, targets: [paths,roads,camps], document: document, controller: controller,
                              window: window, captureName: "map-symbols")
        try await nativeAsyncEdit(document) { await document.proposalModel.apply() }
        XCTAssertEqual(engine.revision(), revision + 1)
        let linked = try JSONValue.parse(engine.pageLegendGet(artId: key))
        let entries = try XCTUnwrap(linked["entries"]?.arrayValue)
        XCTAssertEqual(entries.compactMap { $0["id"] }, previous["entries"]?.arrayValue?.compactMap { $0["id"] })
        XCTAssertEqual(Set(entries.compactMap { $0["label"]?.stringValue }), ["Primary","Local","Open year-round","Seasonal","Camp","Shelter"])
        XCTAssertEqual(entries.compactMap { $0["sample_kind"]?.stringValue }.sorted(), ["line","line","line","line","marker","marker"])
        XCTAssertEqual(linked["overflow"], .array([]))
        try await pageProof(document, pageID: pageID, name: "symbols-key-after")
        // Inspect status without hue in both the printed map and its key.
        let data = try Data(contentsOf: evidence.appending(path: "symbols-key-after.png"))
        let printed = try XCTUnwrap(NSBitmapImageRep(data: data)?.cgImage)
        let gray = try XCTUnwrap(AgentColorProof.simulate(printed)[.gray])
        try write(NSBitmapImageRep(cgImage: gray), "symbols-key-grayscale")
    }
}
