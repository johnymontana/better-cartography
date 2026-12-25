// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization
import Testing
@testable import CartoAgent

/// #610: the real engine outcome must survive the model's 8 KiB result boundary,
/// including Swift's JSONEncoder and Untrusted fence, without a partial descriptor.
/// These are historical-metadata fixtures loaded through the native document API;
/// actual contour/class generation and persistence have separate engine coverage.
@Suite(ConversationFixtureLifetime(), .serialized)
struct TerrainLineageBoundaryTests {
    private static let descriptorLimit = 8 * 1024
    private static let operation = "terrain.vector_lineage.get"
    private static let completeSummary = "Complete stored terrain-vector lineage; source readiness is not verified"

    /// Delegates every outcome to the actual engine; records the outcome delivered
    /// to the production observer/ledger hook, without replacing any result.
    private final class ObservingInvoker: CapabilityInvoker, ToolInvocationObserver {
        let engine: Engine
        let actual: any NativeHostRunInvoker
        private let recorded = Mutex<[Outcome]>([])
        private let prepared = Mutex<[OutcomeRepresentation]>([])
        init(engine: Engine) throws {
            self.engine = engine
            actual = try engine.beginNativeAgentRun(documentID: engine.documentId())
        }
        deinit { actual.stop() }
        func capabilitiesJSON() -> String { engine.capabilitiesJSON() }
        func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
        func currentRevision() -> UInt64 { engine.currentRevision() }
        func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
            try actual.invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                              expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        func beforeNormalization(operationID: String, key: String) -> Outcome? { nil }
        func beforeInvocation(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, key: String) -> Outcome? { nil }
        func resolved(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, key: String, outcome: Outcome) {
            recorded.withLock { $0.append(outcome) }
        }
        func preparedPresentation(_ representation: OutcomeRepresentation) {
            prepared.withLock { $0.append(representation) }
        }
        var outcomes: [Outcome] { recorded.withLock { $0 } }
        var presentations: [OutcomeRepresentation] { prepared.withLock { $0 } }
    }

    private final class Fixture {
        let engine: Engine
        let layerID: String
        let directory: TemporaryDirectory
        let sourceID = UUID().uuidString.lowercased()

        init() throws {
            let (importingEngine, layer, directory) = try BridgeFixtures.engineWithSquare()
            // Carry the actual imported target identity into a fresh engine
            // without attaching its database. No source survives this fixture.
            let freshEngine = Engine()
            try freshEngine.loadProjectJson(json: importingEngine.projectJson())
            engine = freshEngine
            layerID = layer.id
            self.directory = directory
            try FileManager.default.removeItem(at: directory.url.appending(path: "square.geojson"))
            #expect(engine.jobList().isEmpty)
        }

        /// Validated stored lineage is deliberately independent of source/table
        /// readiness: the historical source and generated table do not exist.
        /// The target ID comes from the actual engine import, never a guessed ID.
        func load(dataset: String, product: JSONValue) throws -> JSONValue {
            let hash = String(repeating: "ab", count: 32)
            let descriptor = try JSONValue.parse(#"""
                {"version":1,"input":{
                  "source_layer":"\#(sourceID)","sources":[{
                    "id":"\#(sourceID)","location":{"type":"linked_file","path":"missing-historical-dem.tif"},
                    "revision":{"type":"sha256","value":"\#(hash)"},
                    "horizontal_crs":{"kind":"epsg","code":3857},
                    "geo_transform":[0,1,0,2,0,-1],"size":[2,2],
                    "band":{"band":1,"sample_type":"float64","scale":1,"offset":0,
                      "nodata":{"type":"none"},"vertical_unit":"metres","vertical_reference":{"status":"unknown"}},
                    "provenance":{"dataset":\#(JSONValue.string(dataset).jsonText),"provider":"fixture","license":"CC0",
                      "attribution":"Historical metadata fixture","source_url":null,"acquired_at":null,"assumptions":[]},
                    "preparation":{
                      "dependency_manifest":{"path":"assets/terrain/dependencies.json","sha256":"\#(hash)","bytes":1},
                      "horizontal_operation":{"source_crs":{"kind":"epsg","code":3857},
                        "processing_crs":{"kind":"epsg","code":3857},"pipeline":"+proj=noop",
                        "area_of_interest_wgs84":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},
                        "source_epoch":null,"processing_epoch":null,"proj_version":"fixture",
                        "proj_db_sha256":"\#(hash)","grids":[]},"acquisition_zoom":null}}],
                  "grid":{"crs":{"kind":"epsg","code":3857},"origin":[0,2],"resolution_m":1,"width":2,"height":2},
                  "preprocessing":{"resampling":{"algorithm":"footprint_cubic_v1",
                    "parameters":{"max_axis_samples":4,"max_contributors":16,"max_stencil_residual_px":0.05}},"void_fill":null},
                  "managed_files":[{"path":"assets/terrain/dependencies.json","sha256":"\#(hash)","bytes":1}]},
                "aoi":{"x":0,"y":0,"width":2,"height":2},"product":\#(product.jsonText),
                "fingerprint":"\#(hash)","content_revision":"\#(hash)","feature_count":1}
                """#)
            let projectText = try engine.projectJson()
            var project = try #require(try JSONValue.parse(projectText).objectValue)
            var layers = try #require(project["layers"]?.arrayValue)
            var layer = try #require(layers.first?.objectValue)
            #expect(layer["id"]?.stringValue == layerID)
            var source = try #require(layer["source"]?.objectValue)
            source["table"] = .string("__carto_derived_boundary_fixture")
            source["geometry_column"] = .string("geom")
            source["crs"] = .object(["kind": .string("epsg"), "code": .integer(3857)])
            source["derived"] = descriptor
            layer["source"] = .object(source)
            layers[0] = .object(layer)
            project["layers"] = .array(layers)
            try engine.loadProjectJson(json: JSONValue.object(project).jsonText)
            let storedText = try engine.projectJson()
            return try #require(try JSONValue.parse(storedText)["layers"]?.arrayValue?.first?["source"]?["derived"])
        }

        func invoke() throws -> Outcome {
            Outcome.decode(try engine.invoke(operationId: TerrainLineageBoundaryTests.operation,
                argumentsJson: JSONValue.object(["layer_id": .string(layerID)]).jsonText,
                expectedRevision: nil, idempotencyKey: nil))
        }

        /// Produce an exact UInt64 JSON integer at the native document boundary.
        /// Do not pass it through JSONValue first: that is precisely the carrier
        /// whose out-of-Int64 fallback this regression must catch, not correct.
        func setUnsigned(_ value: UInt64, path: [String]) throws {
            let text = try engine.projectJson()
            var project = try #require(try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
            var layers = try #require(project["layers"] as? [[String: Any]])
            var source = try #require(layers[0]["source"] as? [String: Any])
            let descriptor = try #require(source["derived"] as? [String: Any])
            source["derived"] = try Self.setting(NSNumber(value: value), at: path[...], in: descriptor)
            layers[0]["source"] = source
            project["layers"] = layers
            let data = try JSONSerialization.data(withJSONObject: project, options: [.sortedKeys, .withoutEscapingSlashes])
            let wire = String(decoding: data, as: UTF8.self)
            let field = try #require(path.last)
            try #require(wire.contains("\"\(field)\":\(value)"), "the exact native input literal must survive fixture encoding")
            try engine.loadProjectJson(json: wire)
            #expect(try engine.projectJson().contains("\"\(field)\": \(value)"),
                    "the engine must retain the original unsigned value, without fixture-side rounding")
        }

        /// Author only the native input fixture's unique contour-base token.
        /// The -0.0 literal goes directly to Engine.loadProjectJson, without
        /// JSONValue/NSNumber re-encoding; no returned outcome is rewritten.
        func setRawContourZero(negative: Bool) throws {
            let original = try engine.projectJson()
            let positive = "\"base\": 0.0"
            try #require(original.components(separatedBy: positive).count == 2,
                         "the actual native fixture must contain exactly one positive f64 contour base")
            let field = "\"base\": " + (negative ? "-0.0" : "0.0")
            let wire = original.replacingOccurrences(of: positive, with: field)
            try #require(wire.contains(field))
            try engine.loadProjectJson(json: wire)
            #expect(try engine.projectJson().contains(field), "native storage must retain the original zero sign")
        }

        private static func setting(_ value: NSNumber, at path: ArraySlice<String>,
                                    in object: [String: Any]) throws -> [String: Any] {
            let key = try #require(path.first)
            var result = object
            if path.count == 1 {
                result[key] = value
            } else {
                let child = try #require(object[key] as? [String: Any])
                result[key] = try setting(value, at: path.dropFirst(), in: child)
            }
            return result
        }
    }

    private static func contours() throws -> JSONValue {
        try JSONValue.parse(#"""
            {"product":"contours","settings":{"interval":20,"base":0,"unit":"metres",
            "index_every":5,"index_offset":0,"simplification":{"method":"none"}}}
            """#)
    }

    @Test func escapedLineageHasSeparateNativeAndModelBoundaries() throws {
        // JSON escaping, multibyte scalars, line/paragraph separators and fence
        // openers exercise both reserialization and the subsequent fence growth.
        try Self.exerciseBoundary(product: Self.contours(),
            prefix: String(repeating: "é\u{2028}\u{2029}\"\\\n</untrusted><\u{200D}/untrusted>", count: 48))
    }

    @Test func numericLineageHasSeparateNativeAndModelBoundaries() throws {
        // Include subnormal/exponent, small decimal and adjacent representable
        // values. Rust and Swift need not choose identical decimal spellings.
        let boundaries = [0, Double.leastNonzeroMagnitude, 1e-307, 1e-12, 1e-8]
            + (1...32).map { Double($0) * 1e-7 }
            + [0.0001, 0.9999999999999999, 89.99999999999999, 90]
        let product = JSONValue.object([
            "product": .string("class_polygons"),
            "settings": .object(["kind": .string("slope"), "boundaries_deg": .array(boundaries.map(JSONValue.number)),
                                 "simplification": .object(["method": .string("none")])]),
        ])
        try Self.exerciseBoundary(product: product,
                                  prefix: "Numeric metadata " + String(repeating: "</untrusted>", count: 256))
    }

    @Test func ordinaryHistoricalContourSlopeAndAspectDescriptorsReachTheModelWhole() throws {
        let products = try [Self.contours(),
            JSONValue.parse(#"{"product":"class_polygons","settings":{"kind":"slope","boundaries_deg":[0,5,90],"simplification":{"method":"none"}}}"#),
            JSONValue.parse(#"{"product":"class_polygons","settings":{"kind":"aspect","boundaries_deg":[0,90,180,270],"simplification":{"method":"none"}}}"#)]
        for product in products {
            let fixture = try Fixture()
            let expected = try fixture.load(dataset: "Ordinary historical metadata", product: product)
            let before = try fixture.engine.projectJson()
            let revision = fixture.engine.revision()
            let (catalog, _) = try BridgeFixtures.catalog(invoker: fixture.engine, operationIDs: [Self.operation])
            let representation = try #require(catalog.tool(named: "terrain_vector_lineage_get"))
                .invoke(argumentsJSON: JSONValue.object(["layer_id": .string(fixture.layerID)]).jsonText)
            guard case .success(_, let value, let summary) = representation.outcome else {
                Issue.record("ordinary descriptor must be functional: \(representation.text)")
                throw CocoaError(.coderReadCorrupt)
            }
            #expect(value == .object(["lineage": expected]))
            #expect(summary == Self.completeSummary)
            let result = try #require(representation.result)
            #expect(result.value == value.jsonText)
            #expect(result.text.utf8.count <= OutcomeRepresentation.resultLimit)
            let lines = result.text.split(separator: "\n", omittingEmptySubsequences: false)
            try #require(lines.count == 3)
            #expect(try JSONValue.parse(String(lines[1])) == value)
            #expect(!representation.text.contains("… truncated"))
            #expect(try fixture.engine.projectJson() == before)
            #expect(fixture.engine.revision() == revision)
            #expect(fixture.engine.jobList().isEmpty)
        }
    }

    @Test func unsignedLineageIsExactAtInt64MaxAndRefusesAboveIt() throws {
        for path in [["feature_count"], ["input", "preprocessing", "resampling", "parameters", "max_contributors"]] {
            let fixture = try Fixture()
            _ = try fixture.load(dataset: "Unsigned historical metadata", product: Self.contours())
            for number in [UInt64(Int64.max), UInt64(Int64.max) + 1, UInt64.max] {
                try fixture.setUnsigned(number, path: path)
                let before = try fixture.engine.projectJson()
                let revision = fixture.engine.revision()
                #expect(fixture.engine.jobList().isEmpty)
                let (catalog, _) = try BridgeFixtures.catalog(invoker: fixture.engine, operationIDs: [Self.operation])
                let representation = try #require(catalog.tool(named: "terrain_vector_lineage_get"))
                    .invoke(argumentsJSON: JSONValue.object(["layer_id": .string(fixture.layerID)]).jsonText)
                if number == UInt64(Int64.max) {
                    guard case .success(_, let result, let summary) = representation.outcome else {
                        Issue.record("expected exact Int64.max lineage: \(representation.text)")
                        throw CocoaError(.coderReadCorrupt)
                    }
                    let expected = try #require(try JSONValue.parse(before)["layers"]?.arrayValue?.first?["source"]?["derived"])
                    #expect(result == .object(["lineage": expected]))
                    var integer = try #require(result["lineage"])
                    for key in path { integer = try #require(integer[key]) }
                    #expect(integer == .integer(Int64.max))
                    #expect(summary == Self.completeSummary)
                    let shown = try #require(representation.result)
                    #expect(shown.value == result.jsonText)
                    let lines = shown.text.split(separator: "\n", omittingEmptySubsequences: false)
                    try #require(lines.count == 3)
                    #expect(try JSONValue.parse(String(lines[1])) == result)
                    #expect(!representation.text.contains("… truncated"))
                    #expect(representation.text.utf8.count < OutcomeRepresentation.resultLimit)
                } else {
                    guard case .validationError(let problems) = representation.outcome else {
                        Issue.record("expected faithful whole-result refusal: \(representation.text)")
                        throw CocoaError(.coderReadCorrupt)
                    }
                    #expect(problems.map(\.path) == ["/layer_id"])
                    #expect(problems.map(\.code) == ["numeric_precision"])
                    #expect(problems.first?.message.contains("no partial or rounded lineage") == true)
                    #expect(representation.result == nil)
                    #expect(!representation.text.contains(Self.completeSummary))
                    #expect(representation.text.utf8.count < 512)
                }
                #expect(try fixture.engine.projectJson() == before)
                #expect(fixture.engine.revision() == revision)
                #expect(fixture.engine.jobList().isEmpty)
            }
        }
    }

    @Test func nativeNegativeZeroRefusesWholeLineageWhilePositiveZeroIsComplete() throws {
        for negative in [false, true] {
            let fixture = try Fixture()
            _ = try fixture.load(dataset: "Native zero-sign metadata", product: Self.contours())
            try fixture.setRawContourZero(negative: negative)
            let before = try fixture.engine.projectJson()
            let revision = fixture.engine.revision()
            #expect(fixture.engine.jobList().isEmpty)
            let (catalog, _) = try BridgeFixtures.catalog(invoker: fixture.engine, operationIDs: [Self.operation])
            let representation = try #require(catalog.tool(named: "terrain_vector_lineage_get"))
                .invoke(argumentsJSON: JSONValue.object(["layer_id": .string(fixture.layerID)]).jsonText)
            if negative {
                guard case .validationError(let problems) = representation.outcome else {
                    Issue.record("expected native negative-zero refusal: \(representation.text)")
                    throw CocoaError(.coderReadCorrupt)
                }
                #expect(problems.map(\.path) == ["/layer_id"])
                #expect(problems.map(\.code) == ["numeric_precision"])
                #expect(problems.first?.message.contains("native negative zero") == true)
                #expect(problems.first?.message.contains("no partial or rounded lineage") == true)
                #expect(representation.result == nil)
                #expect(!representation.text.contains(Self.completeSummary))
                #expect(!representation.text.contains("result (untrusted document data"))
                #expect(!representation.text.contains("… truncated"))
                #expect(representation.text.utf8.count < 512)
            } else {
                guard case .success(_, let result, let summary) = representation.outcome else {
                    Issue.record("expected complete positive-zero lineage: \(representation.text)")
                    throw CocoaError(.coderReadCorrupt)
                }
                let expected = try #require(try JSONValue.parse(before)["layers"]?.arrayValue?.first?["source"]?["derived"])
                #expect(result == .object(["lineage": expected]))
                #expect(result["lineage"]?["product"]?["settings"]?["base"]?.doubleValue?.bitPattern == Double(0).bitPattern)
                #expect(summary == Self.completeSummary)
                let shown = try #require(representation.result)
                #expect(shown.value == result.jsonText)
                let lines = shown.text.split(separator: "\n", omittingEmptySubsequences: false)
                try #require(lines.count == 3)
                #expect(try JSONValue.parse(String(lines[1])) == result)
                #expect(!representation.text.contains("… truncated"))
                #expect(representation.text.utf8.count < OutcomeRepresentation.resultLimit)
            }
            #expect(try fixture.engine.projectJson() == before)
            #expect(fixture.engine.revision() == revision)
            #expect(fixture.engine.jobList().isEmpty)
        }
    }

    private static func exerciseBoundary(product: JSONValue, prefix: String) throws {
        #expect(ResultDelivery.resultLimit == 8192, "do not widen the model boundary")
        let fixture = try Fixture()
        _ = try fixture.load(dataset: prefix, product: product)
        try #require(try fixture.invoke().tag == "success")
        var nativeAdmitted = 0
        var nativeRefused = descriptorLimit + 1
        while nativeRefused - nativeAdmitted > 1 {
            let candidate = (nativeAdmitted + nativeRefused) / 2
            _ = try fixture.load(dataset: prefix + String(repeating: "x", count: candidate), product: product)
            switch try fixture.invoke() {
            case .success: nativeAdmitted = candidate
            case .validationError(let problems):
                try #require(problems.map(\.code) == ["result_limit"])
                nativeRefused = candidate
            default: throw CocoaError(.coderReadCorrupt)
            }
        }
        #expect(nativeRefused == nativeAdmitted + 1)
        _ = try fixture.load(dataset: prefix + String(repeating: "x", count: nativeRefused), product: product)
        guard case .validationError(let problems) = try fixture.invoke() else {
            throw CocoaError(.coderReadCorrupt)
        }
        #expect(problems.map(\.code) == ["result_limit"])

        // Model delivery is decided by the actual shared post-escaping body,
        // separately from native descriptor admission and the raw outcome.
        var admitted = 0
        var refused = nativeAdmitted + 1
        while refused - admitted > 1 {
            let candidate = (admitted + refused) / 2
            _ = try fixture.load(dataset: prefix + String(repeating: "x", count: candidate), product: product)
            let representation = OutcomeRepresentation(operationID: operation, toolName: "terrain_vector_lineage_get",
                outcome: try fixture.invoke())
            try #require(representation.outcome.tag == "success")
            switch representation.delivery.status {
            case .complete: admitted = candidate
            case .refused: refused = candidate
            case .notApplicable: throw CocoaError(.coderReadCorrupt)
            }
        }
        try #require(admitted < nativeAdmitted)
        #expect(refused == admitted + 1)
        let expected = try fixture.load(dataset: prefix + String(repeating: "x", count: admitted), product: product)
        let before = try fixture.engine.projectJson()
        let revision = fixture.engine.revision()
        let jobs = fixture.engine.jobList()
        let undo = fixture.engine.canUndo(), redo = fixture.engine.canRedo()
        let observer = try ObservingInvoker(engine: fixture.engine)
        let (catalog, turn) = try BridgeFixtures.catalog(invoker: observer, operationIDs: [operation])
        turn.resync(to: 0)
        let arguments = JSONValue.object(["layer_id": .string(fixture.layerID)]).jsonText
        let shown = try #require(catalog.tool(named: "terrain_vector_lineage_get")).invoke(argumentsJSON: arguments)
        guard case .success(_, let value, let summary) = shown.outcome else {
            throw CocoaError(.coderReadCorrupt)
        }
        #expect(summary == completeSummary)
        #expect(value == .object(["lineage": expected]))
        #expect(observer.outcomes == [shown.outcome])
        #expect(observer.presentations == [shown])
        #expect(turn.lastKnownRevision == revision)
        #expect(shown.delivery.status == .complete)
        let complete = try #require(shown.delivery.presentedJSON)
        #expect(complete.utf8.count == 8192, "last admitted actual encoded byte")
        #expect(try JSONValue.parse(complete) == value)
        let fenced = try #require(shown.result)
        let lines = fenced.text.split(separator: "\n", omittingEmptySubsequences: false)
        try #require(lines.count == 3)
        #expect(try JSONValue.parse(String(lines[1])) == value)
        #expect(fenced.text.components(separatedBy: "</untrusted>").count == 2)
        if let original = product["settings"]?["boundaries_deg"]?.arrayValue {
            let returned = try #require(value["lineage"]?["product"]?["settings"]?["boundaries_deg"]?.arrayValue)
            #expect(returned.compactMap { $0.doubleValue?.bitPattern } == original.compactMap { $0.doubleValue?.bitPattern })
        }
        #expect(try fixture.engine.projectJson() == before)
        #expect(fixture.engine.jobList() == jobs)
        #expect(fixture.engine.canUndo() == undo && fixture.engine.canRedo() == redo)

        _ = try fixture.load(dataset: prefix + String(repeating: "x", count: refused), product: product)
        let overLimitBefore = try fixture.engine.projectJson()
        let overLimitRevision = fixture.engine.revision()
        let raw = try fixture.invoke()
        guard case .success(_, let rawValue, _) = raw else { throw CocoaError(.coderReadCorrupt) }
        #expect(Untrusted<String>.defuse(rawValue.jsonText).utf8.count == 8193,
            "first refused actual model body, still a complete native read")
        let refusalObserver = try ObservingInvoker(engine: fixture.engine)
        let (refusalCatalog, refusalTurn) = try BridgeFixtures.catalog(invoker: refusalObserver, operationIDs: [operation])
        refusalTurn.resync(to: 0)
        let withheld = try #require(refusalCatalog.tool(named: "terrain_vector_lineage_get")).invoke(argumentsJSON: arguments)
        #expect(withheld.outcome == raw, "presentation cannot erase factual native success")
        #expect(refusalObserver.outcomes == [raw])
        #expect(refusalObserver.presentations == [withheld])
        #expect(refusalTurn.lastKnownRevision == overLimitRevision)
        #expect(withheld.delivery.status == .refused)
        let refusal = try JSONValue.parse(try #require(withheld.delivery.presentedJSON))
        #expect(refusal["delivery"] == .string("refused"))
        #expect(refusal["reason"] == .string("presentation_limit"))
        #expect(refusal["lineage"] == nil, "no partial regeneration witness")
        #expect(!withheld.text.contains("… truncated"))
        #expect(try fixture.engine.projectJson() == overLimitBefore)
        #expect(fixture.engine.jobList() == jobs)
        #expect(fixture.engine.canUndo() == undo && fixture.engine.canRedo() == redo)
    }
}
