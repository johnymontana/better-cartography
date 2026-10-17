// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite struct HeadlessMockBindingsTests {
    private func source(_ directory: TemporaryDirectory) throws -> URL {
        let url = directory.url.appending(path: "point.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#.utf8).write(to: url)
        return url
    }

    @Test func aliasesFollowActualIDsAcrossRenameAndDiscoverActualImports() async throws {
        let directory = try TemporaryDirectory()
        let engine = Engine()
        let path = try source(directory)
        let layer = try engine.importVector(path: path.path, name: "Original")
        let bindings = HeadlessMockBindings(engine: engine)
        _ = try engine.invoke(operationId: "layer.name.set", argumentsJson: JSONValue.object([
            "layer_id": .string(layer.id), "name": .string("Renamed")]).jsonText,
            expectedRevision: engine.revision(), idempotencyKey: nil)
        let added = try engine.importVector(path: path.path, name: "Added")
        let result = try JSONValue.parse(await bindings.resolve(#"{"old":"$layer:Original","new":"$layer:Added","doc":"$document","literal":"prefix $layer:Original","encoded":"{\"id\":\"$layer:Original\"}"}"#))
        #expect(result["old"] == .string(layer.id))
        #expect(result["new"] == .string(added.id))
        #expect(result["doc"] == .string(engine.documentId()))
        #expect(result["literal"] == .string("prefix $layer:Original"))
        #expect(result["encoded"] == .string(#"{"id":"$layer:Original"}"#))
        #expect(engine.listLayers().map(\.name) == ["Renamed", "Added"])
    }

    @Test func unknownAmbiguousAndDeletedAliasesCannotRetarget() async throws {
        let directory = try TemporaryDirectory()
        let engine = Engine()
        let path = try source(directory)
        let first = try engine.importVector(path: path.path, name: "Original")
        let bindings = HeadlessMockBindings(engine: engine)
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$layer:Missing"}"#) }
        _ = try engine.importVector(path: path.path, name: "Duplicate")
        _ = try engine.importVector(path: path.path, name: "Duplicate")
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$layer:Duplicate"}"#) }
        try engine.removeLayer(id: first.id)
        _ = try engine.importVector(path: path.path, name: "Original")
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$layer:Original"}"#) }
        _ = engine.forkDocumentIdentity()
        await #expect(throws: HeadlessMockBindings.BindingError.self) { try await bindings.resolve(#"{"id":"$document"}"#) }
    }
}
