// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// Actual native generation precedes controlled metadata reads. These fixtures
/// never count the separately gated controlled terrain jobs as implemented.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(2)), .serialized)
struct TerrainLineageNativeTests {
    static let operation = "terrain.vector_lineage.get"

    /// Minimal uncompressed Float32 GeoTIFF: 16x16, EPSG:2056, 10m north-up.
    /// Author fixture bytes directly so native tests need no external GDAL CLI.
    static func elevationFixture() -> Data {
        var data = Data()
        func append<T: FixedWidthInteger>(_ value: T) {
            var encoded = value.littleEndian
            withUnsafeBytes(of: &encoded) { data.append(contentsOf: $0) }
        }
        func tag(_ id: UInt16, _ type: UInt16, _ count: UInt32, _ value: UInt32) {
            append(id); append(type); append(count); append(value)
        }
        data.append(contentsOf: [0x49, 0x49]); append(UInt16(42)); append(UInt32(8))
        append(UInt16(14))
        tag(256, 4, 1, 16); tag(257, 4, 1, 16); tag(258, 3, 1, 32)
        tag(259, 3, 1, 1); tag(262, 3, 1, 1); tag(273, 4, 1, 288)
        tag(277, 3, 1, 1); tag(278, 4, 1, 16); tag(279, 4, 1, 1024)
        tag(284, 3, 1, 1); tag(339, 3, 1, 3)
        tag(33550, 12, 3, 184); tag(33922, 12, 6, 208); tag(34735, 3, 16, 256)
        append(UInt32(0))
        data.append(Data(repeating: 0, count: 184 - data.count))
        let coordinates: [Double] = [10, 10, 0, 0, 0, 0, 2600000, 1200000, 0]
        for number in coordinates { append(number.bitPattern) }
        let keys: [UInt16] = [1, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, 2056]
        for word in keys { append(word) }
        for value in -50..<206 { append(Float(value).bitPattern) }
        return data
    }

    final class Generated {
        let directory: TemporaryDirectory
        let engine: Engine
        let source: URL
        let package: URL
        let ids: [String]
        let descriptors: [JSONValue]

        init() throws {
            directory = try TemporaryDirectory()
            engine = Engine()
            source = directory.url.appending(path: "gradient.tif")
            package = directory.url.appending(path: "Generated.bcarto")
            try TerrainLineageNativeTests.elevationFixture().write(to: source)
            _ = try engine.setCrs(crs: "EPSG:2056")
            let imported = try engine.beginTerrainImport(options: TerrainImportOptions(
                sources: [TerrainSourceSpec(location: .linkedFile(path: source.path), band: 1,
                    assumeHorizontalCrs: "EPSG:2056", assumeVerticalUnit: .metres,
                    attribution: "Owned synthetic 16 by 16 gradient")],
                copyIntoMap: true, processingCrs: "EPSG:2056", resolutionM: 10,
                mapScaleDenominator: 25_000, parentId: nil), control: TerrainOperationControl()).prepare()
            let terrain = try engine.commitPreparedTerrain(prepared: imported, name: "Relief")
            let contours = try engine.beginContours(options: ContourOptions(sourceLayerId: terrain.id,
                interval: 20, base: 0, feet: false, indexEvery: 5, indexOffset: 0,
                simplifyToleranceM: nil, aoi: nil, replaceLayerId: nil, parentId: nil),
                control: TerrainOperationControl()).prepare()
            try #require(contours.featureCount() > 0)
            var generated = [try engine.commitPreparedContours(prepared: contours, name: "Contours").id]
            let products: [(TerrainClassKind, [Double], String)] = [
                (.slope, [0, 5, 90], "Slope"), (.aspect, [0, 90, 180, 270], "Aspect"),
            ]
            for (kind, boundaries, name) in products {
                let classes = try engine.beginClasses(options: ClassOptions(sourceLayerId: terrain.id,
                    kind: kind, boundariesDeg: boundaries, aoi: nil, replaceLayerId: nil, parentId: nil),
                    control: TerrainOperationControl()).prepare()
                try #require(classes.featureCount() > 0)
                generated.append(try engine.commitPreparedClasses(prepared: classes, name: name).id)
            }
            ids = generated
            let layers = try #require(try JSONValue.parse(engine.projectJson())["layers"]?.arrayValue)
            descriptors = try generated.map { id in
                let layer = try #require(layers.first { $0["id"] == .string(id) })
                return try #require(layer["source"]?["derived"])
            }
            try engine.savePackage(path: package.path)
        }
    }

    private final class ObservingInvoker: CapabilityInvoker, ToolInvocationObserver {
        let actual: any NativeHostRunInvoker
        let engine: Engine
        private let resolvedValues = Mutex<[Outcome]>([])
        private let preparedValues = Mutex<[OutcomeRepresentation]>([])
        init(actual: any NativeHostRunInvoker, engine: Engine) { self.actual = actual; self.engine = engine }
        func capabilitiesJSON() -> String { engine.capabilitiesJson() }
        func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
        func currentRevision() -> UInt64 { engine.revision() }
        func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
            try actual.invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        func beforeNormalization(operationID: String, key: String) -> Outcome? { nil }
        func beforeInvocation(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, key: String) -> Outcome? { nil }
        func resolved(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, key: String, outcome: Outcome) {
            resolvedValues.withLock { $0.append(outcome) }
        }
        func preparedPresentation(_ representation: OutcomeRepresentation) {
            preparedValues.withLock { $0.append(representation) }
        }
        var outcomes: [Outcome] { resolvedValues.withLock { $0 } }
        var presentations: [OutcomeRepresentation] { preparedValues.withLock { $0 } }
    }

    @Test func actualContoursSlopeAndAspectReachTheControlledManifestAndFencedValue() throws {
        let generated = try Generated()
        // A new engine has the actual persisted descriptors but no geometry
        // database or managed source owners. Delete the original source too.
        // Metadata lookup must not acquire or verify any of those inputs.
        let engine = Engine()
        try engine.loadProjectJson(json: generated.engine.projectJson())
        try FileManager.default.removeItem(at: generated.source)
        let before = try engine.projectJson()
        let beforeJobs = engine.jobList()
        let beforeUndo = engine.canUndo(), beforeRedo = engine.canRedo()
        let actual = try engine.beginNativeAgentRun(documentID: engine.documentId(),
            allowedOperationIDs: nil, refuseConstrainedMutations: false)
        defer { actual.stop() }
        let observed = ObservingInvoker(actual: actual, engine: engine)
        let (catalog, _) = try BridgeFixtures.catalog(invoker: observed)
        let tool = try #require(catalog.tool(named: "terrain_vector_lineage_get"))
        for (index, id) in generated.ids.enumerated() {
            let representation = tool.invoke(argumentsJSON: JSONValue.object(["layer_id": .string(id)]).jsonText)
            guard case .success(let revision, let value, _) = representation.outcome else {
                Issue.record("Actual generated lineage refused: \(representation.outcome)")
                throw CocoaError(.coderReadCorrupt)
            }
            let expected: JSONValue = .object(["lineage": generated.descriptors[index]])
            #expect(value == expected)
            #expect(revision == engine.revision())
            #expect(representation.delivery.status == .complete)
            let presentation = try #require(representation.delivery.presentedJSON)
            #expect(presentation.utf8.count <= ResultDelivery.resultLimit)
            #expect(try JSONValue.parse(presentation) == expected)
            let fenced = try #require(representation.result)
            #expect(try JSONValue.parse(fenced.value) == expected)
            let lines = fenced.text.split(separator: "\n", omittingEmptySubsequences: false)
            try #require(lines.count == 3)
            #expect(try JSONValue.parse(String(lines[1])) == expected)
            #expect(observed.outcomes.last == representation.outcome)
            #expect(observed.presentations.last == representation)
            #expect(try engine.projectJson() == before)
            #expect(engine.jobList() == beforeJobs)
            #expect(engine.canUndo() == beforeUndo && engine.canRedo() == beforeRedo)
        }
        #expect(observed.outcomes.count == 3 && observed.presentations.count == 3)
    }
}
