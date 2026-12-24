// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
@testable import CartoAgent

/// An invoker whose outcomes are scripted, for outcomes main's engine cannot produce yet
/// (`denied`, `job_started`, `job_progress`, `cancelled`, `needs_input`: no implemented
/// row returns them) and for every ADR example. The manifest and schemas are the real
/// engine's unless `manifestJSON` replaces them. Nothing it returns is engine evidence.
final class ScriptedInvoker: CapabilityInvoker {
    struct Call: Equatable {
        let operationID: String
        let argumentsJSON: String
        let expectedRevision: UInt64?
        let idempotencyKey: String?
    }

    private let engine = Engine()
    private let manifestJSON: String?
    private let schemas: [String: String]
    private let state: Mutex<(outcomes: [String: [String]], calls: [Call], revision: UInt64)>

    init(manifestJSON: String? = nil, schemas: [String: String] = [:], outcomes: [String: [String]] = [:],
         revision: UInt64 = 0) {
        self.manifestJSON = manifestJSON
        self.schemas = schemas
        state = Mutex((outcomes, [], revision))
    }

    func capabilitiesJSON() -> String { manifestJSON ?? engine.capabilitiesJson() }

    func describeCapability(id: String) throws -> String {
        if let schema = schemas[id] { return schema }
        if manifestJSON != nil { return #"{"argument_schema": {"type": "object", "properties": {}}}"# }
        return try engine.describeCapability(id: id)
    }

    /// The next scripted outcome of `operationID`, else the real engine's.
    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        let scripted: String? = state.withLock { state in
            state.calls.append(Call(operationID: operationID, argumentsJSON: argumentsJSON,
                                    expectedRevision: expectedRevision, idempotencyKey: idempotencyKey))
            guard var queue = state.outcomes[operationID], !queue.isEmpty else { return nil }
            let next = queue.removeFirst()
            state.outcomes[operationID] = queue
            return next
        }
        if let scripted { return scripted }
        return try engine.invoke(operationId: operationID, argumentsJson: argumentsJSON, expectedRevision: expectedRevision,
                                 idempotencyKey: idempotencyKey)
    }

    func currentRevision() -> UInt64 { state.withLock { $0.revision } }

    var calls: [Call] { state.withLock { $0.calls } }
}

enum BridgeFixtures {
    /// One square polygon, as carto-ffi's capability test writes it.
    static let squareGeoJSON = #"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}
        """#

    /// An engine with one imported square layer (revision 1) and the directory holding it.
    static func engineWithSquare() throws -> (Engine, LayerSummary, TemporaryDirectory) {
        let directory = try TemporaryDirectory()
        let url = directory.url.appending(path: "square.geojson")
        try squareGeoJSON.write(to: url, atomically: true, encoding: .utf8)
        let engine = Engine()
        let layer = try engine.importVector(path: url.path, name: nil)
        return (engine, layer, directory)
    }

    /// Invocation tests can bridge just the operations they call. Keep the real
    /// manifest order and a fresh turn. Catalog and routing tests use every row.
    static func catalog(invoker: any CapabilityInvoker, run: UUID = UUID(),
                        operationIDs: Set<String>? = nil) throws -> (ToolCatalog, TurnContext) {
        let turn = TurnContext(runID: run, startingRevision: invoker.currentRevision())
        var manifest = try CapabilityManifest.load(from: invoker)
        if let operationIDs {
            let rows = manifest.rows.filter { operationIDs.contains($0.id) }
            if let missing = operationIDs.subtracting(rows.map(\.id)).sorted().first {
                throw ToolCatalogError.unknownOperation(missing)
            }
            manifest = CapabilityManifest(rows: rows)
        }
        return (try ToolCatalog(manifest: manifest, invoker: invoker, turn: turn), turn)
    }
}
