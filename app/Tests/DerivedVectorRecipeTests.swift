// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct DerivedVectorRecipeTests {
    private func step<T>(_ manager: UndoManager, _ action: () -> T) -> T {
        manager.beginUndoGrouping()
        defer { manager.endUndoGrouping() }
        return action()
    }

    private func fixture(_ document: MapDocument, manager: UndoManager) async throws -> DerivedVectorRecipeModel {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data(#"""
        {"type":"FeatureCollection","features":[
         {"type":"Feature","properties":{"code":"B","name":"South"},"geometry":{"type":"Point","coordinates":[1,1]}},
         {"type":"Feature","properties":{"code":"C","name":"West"},"geometry":{"type":"Point","coordinates":[0,2]}},
         {"type":"Feature","properties":{"code":"A","name":"North"},"geometry":{"type":"Point","coordinates":[1,3]}}
        ]}
        """#.utf8).write(to: file)
        manager.groupsByEvent = false
        let imported = step(manager) {
            document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                _ = try engine.importVector(path: file.path, name: "Trailheads")
                return true
            }
        }
        try #require(imported)
        let source = try #require(document.state.layers.first?.id)
        let model = DerivedVectorRecipeModel(document: document)
        let ready = try #require(model.refresh(selecting: source))
        await ready.value
        try #require(model.sourceID == source, "\(model.listingError ?? "No vector source")")
        model.keyColumn = "code"
        model.name = "Trailhead extract"
        model.useKeys = true
        model.keys = "A\nB"
        return model
    }

    private func review(_ model: DerivedVectorRecipeModel) async throws -> DerivedVectorReport {
        let estimate = try #require(model.estimate(), "\(model.listingError ?? "Cannot estimate")")
        await estimate.value
        let plan = try #require(model.plan, "\(model.notice ?? "No estimate")")
        #expect(plan.sourceRows == 3 && plan.maximumRows >= 2 && plan.maxOutputBytes > 0)
        let prepared = try #require(model.run())
        await prepared.value
        return try #require(model.preview, "\(model.notice ?? "No preview")")
    }

    @Test func stagedExtractCommitsOnceAndRerunsWithNativeUndo() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        let model = try await fixture(document, manager: manager)
        let source = model.sourceID
        let engine = document.engine
        let initial = engine.revision()
        let first = try await review(model)
        #expect(first.rows == 2 && first.request.keys == ["A", "B"])
        #expect(engine.revision() == initial && engine.listLayers().count == 1)
        try #require(model.canApply)
        let added = step(manager) { model.apply() }
        try #require(added)
        let result = try #require(document.state.selectedLayerID)
        // Reports cover the whole review including previous and output data.
        // The saved layer retains the fingerprint of the source alone.
        func savedSource() throws -> DerivedVectorStatus {
            let rows = try CatalogJSON.decode([DerivedVectorStatus].self, from: engine.derivedResults())
            return try #require(rows.first { $0.layer == result })
        }
        let original = try savedSource()
        #expect(!original.stale && !original.snapshot.isEmpty)
        #expect(result != source && engine.revision() == initial + 1)
        #expect(!model.apply())
        #expect(manager.undoActionName == "Extract Vector")
        manager.undo()
        #expect(engine.listLayers().map(\.id) == [source])
        manager.redo()

        func count(_ engine: Engine, _ id: String, _ condition: String?) throws -> Int64 {
            try engine.queryTable(layerId: id, query: TableQuery(offset: 0, limit: 10, sort: nil, filter: condition)).total
        }
        #expect(try count(engine, source, nil) == 3)
        #expect(try count(engine, result, nil) == 2)
        #expect(try count(engine, result, "code = 'C'") == 0)
        let edited = step(manager) {
            document.performEngineEdit("Update trailheads", onError: { Issue.record($0) }) { engine in
                try engine.setColumn(layerId: source, name: "name", expr: "'Changed'")
                return true
            }
        }
        try #require(edited)
        let loaded = try #require(model.refresh(selecting: result))
        await loaded.value
        let prior = try #require(model.selected)
        #expect(prior.stale && prior.request.replace == result && prior.request.source == source)
        #expect(prior.snapshot == original.snapshot)
        let replacement = try await review(model)
        #expect(replacement.snapshot != first.snapshot)
        #expect(replacement.changed == 2 && replacement.added == 0 && replacement.removed == 0)
        #expect(try count(engine, result, "name = 'Changed'") == 0)
        model.discard()
        #expect(!model.apply())
        #expect(try count(engine, result, "name = 'Changed'") == 0)
        let reviewed = try await review(model)
        #expect(reviewed.snapshot == replacement.snapshot)
        let replaced = step(manager) { model.apply() }
        try #require(replaced)
        #expect(manager.undoActionName == "Replace Extract")
        #expect(document.state.selectedLayerID == result)
        #expect(try count(engine, result, "name = 'Changed'") == 2)
        let updated = try savedSource()
        #expect(!updated.stale && updated.snapshot != original.snapshot)
        manager.undo()
        let restored = try savedSource()
        #expect(restored.stale && restored.snapshot == original.snapshot)
        #expect(try count(engine, result, "name = 'Changed'") == 0)
        manager.redo()

        let package = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).bcarto")
        defer { try? FileManager.default.removeItem(at: package) }
        let type = "com.bettercartography.bcarto.project"
        try document.write(to: package, ofType: type, for: .saveOperation, originalContentsURL: nil)
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        reopened.changed()
        let saved = DerivedVectorRecipeModel(document: reopened)
        let refresh = try #require(saved.refresh(selecting: result))
        await refresh.value
        let status = try #require(saved.selected)
        #expect(!status.stale && status.snapshot == updated.snapshot && status.request.keys == ["A", "B"])
        #expect(try count(reopened.engine, result, "name = 'Changed'") == 2)
    }

    @Test func aLateHistoryRefreshKeepsAnEstimateOnlyAtTheSameRevision() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        let model = try await fixture(document, manager: manager)
        let estimate = try #require(model.estimate())
        document.changed()
        model.documentRefreshed()
        await estimate.value
        document.changed()
        model.documentRefreshed()
        try #require(model.plan != nil)
        let run = try #require(model.run())
        await run.value
        try #require(model.preview != nil)
        let changed = step(manager) {
            document.performEngineEdit("Lock", onError: { Issue.record($0) }) { engine in
                try engine.setLayerLocked(id: model.sourceID, locked: true)
            }
        }
        try #require(changed)
        model.documentRefreshed()
        #expect(model.plan == nil && model.preview == nil && !model.apply())
        #expect(model.listingError != nil)
    }

    @Test func cancelAndStaleInputsCannotPublish() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        let model = try await fixture(document, manager: manager)
        let revision = document.engine.revision()
        model.keys = ""
        #expect(!model.canEstimate)
        model.useKeys = false
        let estimate = try #require(model.estimate())
        await estimate.value
        let staged = try #require(model.run())
        model.discard()
        await staged.value
        #expect(model.preview == nil && !model.apply())

        let all = try await review(model)
        #expect(all.rows == 3 && all.request.keys == nil)
        model.name = "New title"
        model.name = "Trailhead extract"
        #expect(model.plan == nil && model.preview == nil && !model.apply())
        #expect(document.engine.revision() == revision && manager.undoActionName == "Import")

        _ = try await review(model)
        let locked = step(manager) {
            document.performEngineEdit("Lock", onError: { Issue.record($0) }) { engine in
                try engine.setLayerLocked(id: model.sourceID, locked: true)
            }
        }
        try #require(locked)
        #expect(!model.apply())
        #expect(model.preview == nil && model.listingError != nil)
        #expect(document.engine.listLayers().count == 1 && manager.undoActionName == "Lock")
    }

    @Test func invalidFeatureSelectionAndRepairUseTheReviewedRevision() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data(#"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"code":"b\u2028o\u2029w\u00e9"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[2,2],[2,0],[0,2],[0,0]]]}},
          {"type":"Feature","properties":{"code":"good"},"geometry":{"type":"Polygon","coordinates":[[[5,0],[6,0],[6,1],[5,0]]]}}
        ]}
        """#.utf8).write(to: file)
        let imported = step(undo) {
            document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                _ = try engine.importVector(path: file.path, name: "Parcels")
                return true
            }
        }
        try #require(imported)
        let layer = try #require(document.state.layers.first?.id)
        let model = DerivedVectorRecipeModel(document: document)
        model.setRepairMode(true)
        let refresh = try #require(model.refresh(selecting: layer))
        await refresh.value
        model.keyColumn = "code"
        model.coverage = true
        model.tolerance = "-1"
        #expect(model.checkGeometry() == nil)
        model.tolerance = "0"
        let original = document.engine.revision()
        let check = try #require(model.checkGeometry())
        await check.value
        let findings = try #require(model.inspection?.findings)
        #expect(findings.invalid == 1 && !findings.coverageChecked)
        let issue = try #require(findings.diagnostics.first)
        let key = "b\u{2028}o\u{2029}w\u{00e9}"
        #expect(issue.reason == "self_intersection" && issue.key == key)
        model.selectIssue(issue, zoom: false)
        #expect(document.state.selectedFeatureLayerID == layer)
        #expect(document.state.selectedFeatureIDs == [issue.rowId])
        #expect(document.engine.revision() == original)
        step(undo) { model.selectIssue(issue, zoom: true) }
        #expect(document.engine.revision() == original + 1)
        model.useIssue(issue)
        #expect(model.inspection == nil && !model.useKeys)

        let again = try #require(model.refresh(selecting: layer))
        await again.value
        model.keyColumn = "code"
        let inspect = try #require(model.checkGeometry())
        await inspect.value
        let current = try #require(model.inspection?.findings.diagnostics.first)
        model.useIssue(current)
        #expect(model.input?.keys == [key] && model.useKeys)
        let firstEstimate = try #require(model.estimate())
        await firstEstimate.value
        try #require(model.plan != nil)
        model.keys = "b\u{2028}o\u{2029}we\u{0301}"
        #expect(model.keys == key && model.plan == nil)
        model.keys = "first\r\(key)\r\nlast\n"
        #expect(model.input?.keys == ["first", key, "last"])
        model.keys = key
        let estimate = try #require(model.estimate())
        await estimate.value
        let run = try #require(model.run())
        await run.value
        let changes = try #require(model.preview?.repair, "\(model.notice ?? "No review")")
        #expect(changes.changed == 1 && changes.changes.first?.after?.pieces == 2)
        let committed = step(undo) { model.apply() }
        try #require(committed)
        #expect(document.engine.listLayers().count == 2)
        #expect(undo.undoActionName == "Repair Geometry")
        undo.undo()
        #expect(document.engine.listLayers().map(\.id) == [layer])
    }

    @Test func vectorOperationFiltersProjectsAndReopensTheSavedInputs() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let undo = try #require(document.undoManager)
        let model = try await fixture(document, manager: undo)
        let layer = model.sourceID
        model.setRepairMode(false, process: true)
        let refresh = try #require(model.refresh(selecting: layer))
        await refresh.value
        model.keyColumn = "code"
        #expect(!model.canEstimate)
        model.spatial.epsg = "3857"
        model.spatial.decimals = 3
        model.spatial.filterField = "code"
        model.spatial.literal = "B"
        let estimate = try #require(model.estimate())
        await estimate.value
        let run = try #require(model.run())
        await run.value
        let report = try #require(model.preview, "\(model.notice ?? "No result")")
        #expect(report.rows == 1 && report.crs == "EPSG:3857")
        #expect(report.process?.fields.contains(where: { $0.name == "bc_left_ids" }) == true)
        let added = step(undo) { model.apply() }
        try #require(added)
        let result = try #require(document.state.selectedLayerID)
        let list = try #require(model.refresh(selecting: result))
        await list.value
        #expect(model.selected?.request.process?.operation.filter?.value == "B")
        #expect(model.selected?.request.process?.processingEpsg == 3857)
        undo.undo()
        #expect(document.engine.listLayers().map(\.id) == [layer])
    }

    @Test func projectionSuggestionAndBufferReviewUseTheSelectedSource() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let undo = try #require(document.undoManager)
        let model = try await fixture(document, manager: undo)
        let layer = model.sourceID
        model.setRepairMode(false, process: true)
        let refresh = try #require(model.refresh(selecting: layer))
        await refresh.value
        model.keyColumn = "code"
        model.useKeys = true
        model.keys = "B"
        model.spatial.kind = "buffer"
        let suggestion = try #require(model.suggestProjection())
        await suggestion.value
        #expect(model.projection?.targetCrs == "EPSG:32631")
        #expect(!model.canEstimate)
        model.spatial.epsg = "32631"
        model.spatial.distance.segments = 64
        model.spatial.distance.radius = "10"
        model.spatial.distance.unit = "feet"
        let estimate = try #require(model.estimate())
        await estimate.value
        let run = try #require(model.run())
        await run.value
        let review = try #require(model.preview?.process?.distance, "\(model.notice ?? "No measurement")")
        #expect(review.samples.first?.distance == 10)
        #expect(review.unit == "feet" && review.method == "planar")
        #expect((review.maxChordError ?? 1) < 0.000754)
        let added = step(undo) { model.apply() }
        try #require(added)
        let result = try #require(document.state.selectedLayerID)
        let list = try #require(model.refresh(selecting: result))
        await list.value
        #expect(model.selected?.request.process?.operation.settings?.segments == 64)
        undo.undo()
        #expect(document.engine.listLayers().map(\.id) == [layer])
    }

    @Test func spatialJoinSelectsCurrentRowsAndSummarizesTheSharedStudyArea() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let undo = try #require(document.undoManager)
        undo.groupsByEvent = false
        let directory = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/m5.5").standardized
        for name in ["join-points", "join-zones"] {
            let file = directory.appending(path: name + ".geojson")
            let imported = step(undo) {
                document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                    _ = try engine.importVector(path: file.path, name: name)
                    return true
                }
            }
            try #require(imported)
        }
        let primary = try #require(document.state.layers.first { $0.name == "join-points" }?.id)
        let secondary = try #require(document.state.layers.first { $0.name == "join-zones" }?.id)
        let model = DerivedVectorRecipeModel(document: document)
        model.setRepairMode(false, process: true)
        let refresh = try #require(model.refresh(selecting: primary))
        await refresh.value
        model.keyColumn = "point_id"
        model.spatial.kind = "by_location"
        model.spatial.epsg = "3857"
        model.spatial.other = secondary
        model.spatial.otherKey = "area_id"
        model.spatial.location.predicate = "covered_by"
        model.spatial.location.mode = "summary"
        model.spatial.location.aggregates = [SpatialAggregate(field: "value", function: "sum", output: "zone_sum")]
        let estimate = try #require(model.estimate())
        await estimate.value
        let run = try #require(model.run())
        await run.value
        let review = try #require(model.preview?.process?.location, "\(model.notice ?? "No join preview")")
        #expect(review.selectedKeys == ["corner", "edge", "inside", "tie"])
        #expect(review.pairs == 6 && review.multiple == 2 && review.unmatched == 1)
        #expect(review.nulls.first?.excluded == 2 && model.preview?.rows == 5)
        model.selectMatches()
        #expect(document.state.selectedFeatureLayerID == primary)
        #expect(document.state.selectedFeatureIDs == Set(review.selectedRowIds))
        let added = step(undo) { model.apply() }
        try #require(added)
        let result = try #require(document.state.selectedLayerID)
        let query = TableQuery(offset: 0, limit: 10, sort: nil, filter: "bc_match_count = 2 AND zone_sum = 12")
        #expect(try document.engine.queryTable(layerId: result, query: query).total == 2)
        undo.undo()
        #expect(document.engine.listLayers().count == 2)
    }
}
