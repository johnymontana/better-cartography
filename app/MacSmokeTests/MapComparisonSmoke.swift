// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    func compareDistrictMaps() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        func invoke(_ id: String, _ args: JSONValue) throws -> JSONValue {
            let raw = try engine.invoke(operationId: id, argumentsJson: args.jsonText,
                                        expectedRevision: engine.revision(), idempotencyKey: nil)
            guard case .success(_, let result, _) = Outcome.decode(raw) else {
                XCTFail("\(id) failed · \(raw.prefix(240))")
                throw CocoaError(.coderInvalidValue)
            }
            return result
        }
        func add(_ year: Int, cuts: [Int64]) throws -> String {
            let path = skillTasks.appending(path: "data/vacancy-\(year).geojson").path
            let layer = try engine.importVector(path: path, name: "Districts \(year)")
            let spec: JSONValue = .object([
                "value_sql": .string("vacancy_pct"), "method": .string("manual"),
                "breaks": .array(cuts.map(JSONValue.integer)), "classes": .integer(3), "units": .string("%"),
                "low": .string("#e6f4f2"), "high": .string("#133d60"),
                "null_color": .string("#d6d6d6"), "invalid_color": .string("#aa2489")
            ])
            let result = try invoke("style.thematic.preview", .object(["layer_id": .string(layer.id), "spec": spec]))
            let review = try XCTUnwrap(result["review"])
            _ = try invoke("style.thematic.apply", .object(["layer_id": .string(layer.id), "review": review]))
            return layer.id
        }
        // Open the group before the first write. Starting it after setup
        // can drain the pending receipts before Undo registration is ready.
        let (earlier, later, pageID) = try nativeEdit(document) {
            let earlier = try add(2010, cuts: [10, 20]), later = try add(2020, cuts: [12, 24])
            _ = try engine.setCrs(crs: "EPSG:3857")
            let page = try JSONValue.parse(engine.pageAdd(specJson: #"{"name":"District comparison","size_pt":[700,408]}"#))
            let pageID = try XCTUnwrap(page["id"]?.stringValue)
            for (year, hidden, x) in [(2010, later, 30), (2020, earlier, 370)] {
                let frame = try JSONValue.parse(engine.artAddFrame(pageId: pageID,
                    specJson: #"{"name":"Vacancy \#(year)","at_pt":[\#(x),22],"size_pt":[300,200],"center":[0,0],"scale_denominator":3600000}"#))
                let id = try XCTUnwrap(frame["node"]?["id"]?.stringValue)
                _ = try engine.artFrameOverrideSet(artId: id, layerId: hidden, overrideJson: #"{"visible":false}"#)
                _ = try engine.pageLegendAdd(pageId: pageID, specJson:
                    #"{"name":"Key \#(year)","frame":"\#(id)","at_pt":[\#(x),236],"heading":"Vacancy in \#(year) (%)","entries_policy":"visible_in_frame","font":{"family":"Helvetica","size_pt":12}}"#)
                // District 002 occupies the centre of the southern row in both
                // fixtures. Mark the identical observation at the same page point.
                _ = try engine.artAddText(pageId: pageID,
                    specJson: #"{"at_pt":[\#(x + 123),169],"content":"002 · 10%","font":{"family":"Helvetica","size_pt":11}}"#)
            }
            document.consumeNativeHistory()
            return (earlier, later, pageID)
        }
        document.state.refresh(from: engine)
        let original = try engine.projectJson(), revision = engine.revision()
        let earlierStyle = try engine.getStyle(layerId: earlier), laterStyle = try engine.getStyle(layerId: later)
        var evidenceLine = ""
        let task = "sk1463a-periods"
        let rows = try await colorConversation(task, document: document, aliases: [:],
                                               replies: ["Sources verified", "Keep both maps"]) { question in
            if question.options.contains("Apply to later year") {
                XCTAssertTrue(question.question.contains("Both legends list"), question.question)
                evidenceLine = question.question.components(separatedBy: "\n").first { $0.contains("False color change") } ?? ""
            }
        }
        XCTAssertTrue(evidenceLine.contains("002"))
        XCTAssertEqual(try engine.projectJson(), original)
        let keys = rows.compactMap(\.thematicKey)
        XCTAssertEqual(keys.map { $0.classes.map(\.count) }, [[2, 1, 1], [2, 1, 1], [1, 2, 1]])
        XCTAssertTrue(keys.allSatisfy { $0.missing.count == 1 && $0.invalid.count == 1 })
        try await pageProof(document, pageID: pageID, name: "comparison-current")
        // The assistant is an engine agent run. Its classification change
        // waits for the exact approval card after the reader's choice.
        _ = try await colorConversation(task, document: document, aliases: [:],
                                        replies: ["Sources verified", "Apply to later year"],
                                        approvingLayer: later)
        XCTAssertEqual(engine.revision(), revision + 1)
        XCTAssertNotEqual(try engine.getStyle(layerId: later), laterStyle)
        XCTAssertEqual(try engine.getStyle(layerId: earlier), earlierStyle)
        let after = try await colorConversation(task, document: document, aliases: [:], replies: ["Sources verified"])
        let fixed = after.compactMap(\.thematicKey)
        XCTAssertEqual(fixed.map { $0.classes.map(\.count) }, [[2, 1, 1], [1, 2, 1], [1, 2, 1]])
        XCTAssertEqual(engine.revision(), revision + 1)
        try await pageProof(document, pageID: pageID, name: "comparison-shared")
        let current = try XCTUnwrap(NSImage(contentsOf: evidence.appending(path: "comparison-current.png")))
        let shared = try XCTUnwrap(NSImage(contentsOf: evidence.appending(path: "comparison-shared.png")))
        try await captureColorReview("map-comparison") {
            VStack(alignment: .leading, spacing: 12) {
                Text("Assistant · District vacancy").font(.title2.bold())
                Text(verbatim: evidenceLine)
                HStack(alignment: .top, spacing: 20) {
                    VStack(alignment: .leading) {
                        Text("Original keys · fixed 10/20 and 12/24").bold()
                        Image(nsImage: current).resizable().scaledToFit().frame(width: 536)
                    }
                    VStack(alignment: .leading) {
                        Text("Shared key · fixed 10/20 in both years").bold()
                        Image(nsImage: shared).resizable().scaledToFit().frame(width: 536)
                    }
                }
                Text("Scripted review of fictional districts · recorded previews before applying the shared key").font(.caption)
                HStack(alignment: .top, spacing: 16) {
                    ForEach(keys.indices, id: \.self) { i in
                        AgentThematicKeyView(key: keys[i]).frame(width: 352)
                    }
                }
            }.padding(24)
        }
    }
}
