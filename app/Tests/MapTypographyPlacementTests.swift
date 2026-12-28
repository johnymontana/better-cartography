// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Testing

@MainActor struct MapTypographyPlacementTests {
    @Test func sameMultilingualSpellingSurvivesATypePatchAtFinalSize() throws {
        let engine = Engine()
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let path = root.appending(path: "names.geojson")
        let text = "São Tomé · Αθήνα · Ålesund"
        let input = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"\#(text)"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#
        try input.write(to: path, atomically: true, encoding: .utf8)
        let layer = try engine.importVector(path: path.path, name: "Towns")
        _ = try engine.setStyle(layerId: layer.id, json: #"{"rules":[{"name":"Town","symbol":{"layers":[{"type":"label","text":{"sql":"name"},"size":9}]}}]}"#)
        func names() throws -> [String] {
            let run = try engine.beginAgentRun(documentId: engine.documentId())
            defer { run.stop() }
            func inspect(_ operation: String, _ arguments: String) throws -> JSONValue {
                let reply = Outcome.decode(try engine.invokeAgentControlled(control: run, operationId: operation,
                    argumentsJson: arguments, expectedRevision: engine.revision(), idempotencyKey: nil))
                guard case .success(_, let result, _) = reply else { throw CocoaError(.fileReadCorruptFile) }
                return result
            }
            let preview = try inspect("label.preview.render", #"{"width":640,"height":480,"extent":{"min_x":-10,"min_y":-10,"max_x":10,"max_y":10}}"#)
            let id = try #require(preview["preview"]?["preview_id"])
            let placement = try inspect("label.placed.list", JSONValue.object(["preview_id": id]).jsonText)
            return try #require(placement["labels"]?.arrayValue).compactMap { $0["text"]?.stringValue }
        }
        #expect(try names() == [text])
        let patch = #"{"layer_id":"\#(layer.id)","patch":[{"op":"replace","path":"/rules/0/symbol/layers/0/size","value":11},{"op":"add","path":"/rules/0/symbol/layers/0/font","value":{"weight":600,"italic":false}}]}"#
        let outcome = Outcome.decode(try engine.invoke(operationId: "layer.style.set_patch", argumentsJson: patch,
                                                       expectedRevision: engine.revision(), idempotencyKey: nil))
        #expect(outcome.tag == "success")
        #expect(try names() == [text])
    }
}
