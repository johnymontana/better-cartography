// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct ThematicInspectorTests {
    private func group<T>(_ undo: UndoManager, _ edit: () -> T) -> T {
        undo.beginUndoGrouping()
        defer { undo.endUndoGrouping() }
        return edit()
    }

    private func fixture(manualUndo: Bool = false) throws -> MapDocument {
        let source = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: source) }
        let features = [-4, 2, 2, 80].map { value in
            #"{"type":"Feature","properties":{"people":\#(value),"other amount":\#(value + 100)},"geometry":{"type":"Point","coordinates":[1,2]}}"#
        }
        try #"{"type":"FeatureCollection","features":[\#(features.joined(separator: ","))]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        if manualUndo {
            let undo = try #require(document.undoManager)
            undo.groupsByEvent = false
            group(undo) { document.importFile(at: source) }
        } else {
            document.importFile(at: source)
        }
        document.state.selectedLayerIDs = [try #require(document.state.layers.first?.id)]
        return document
    }

    @Test func portablePreviewCanSupplyAKeyButOnlyStudioCanAuthorizeApply() async throws {
        let document = try fixture(manualUndo: true)
        defer { document.close() }
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        model.draft.recipe.classes = 2
        let spec = try JSONValue.parse(model.draft.payload())
        let outcome = Outcome.decode(try document.engine.invoke(operationId: "style.thematic.preview",
            argumentsJson: JSONValue.object(["layer_id": .string(model.layerID), "spec": spec]).jsonText,
            expectedRevision: nil, idempotencyKey: nil))
        guard case .success(_, let result, _) = outcome else {
            Issue.record("Expected a portable classification preview")
            return
        }
        let portable = try CatalogJSON.decode(ThematicReport.self, from: result.jsonText)
        #expect(!portable.reconciles)
        #expect(portable.members == nil)
        #expect(!model.mayApply)
        await model.preview()?.value
        let studio = try #require(model.report)
        #expect(studio.reconciles)
        #expect(studio.legends.isEmpty)
        #expect(studio.summary.counts == portable.summary.counts)
        #expect(studio.classes.map(\.color) == portable.classes.map(\.color))
        #expect(studio.zeroValues == 0 && portable.zeroValues == 0)
        #expect(model.mayApply)
    }

    @Test func membersFollowTheReviewedBreaksAndARefusedDenominatorKeepsTheDraft() async throws {
        let document = try fixture(manualUndo: true)
        defer { document.close() }
        let model = ThematicInspectorModel(document: document)
        let before = try document.engine.projectJson()
        model.draft.recipe.valueSql = "people"
        model.draft.recipe.classes = 2
        await model.preview()?.value
        let quantile = try #require(model.report)
        #expect(quantile.summary.histogram.count == 10)
        #expect(quantile.summary.counts == [3, 1])
        #expect(quantile.members?.map(\.count) == [3, 1])
        #expect(quantile.members?.flatMap { $0 }.sorted() == [0, 1, 2, 3])
        #expect(quantile.reconciles)
        #expect(quantile.legends.isEmpty)
        model.highlighted = quantile.classes.first?.id
        model.draft.recipe.method = "manual"
        #expect(model.highlighted == nil)
        model.draft.cuts = "1"
        await model.preview()?.value
        let manual = try #require(model.report)
        #expect(manual.members == [[0], [1, 2, 3]])
        #expect(manual.summary.counts == [1, 3])
        #expect(manual.classes.map(\.color) == quantile.classes.map(\.color))
        model.draft.denominator = "missing_divisor"
        await model.preview()?.value
        #expect(model.report == nil)
        #expect(model.message?.localizedCaseInsensitiveContains("denominator") == true)
        #expect(model.draft.cuts == "1")
        #expect(!model.commit())
        model.draft.denominator = "CASE WHEN people = 2 THEN 0 ELSE 1 END"
        await model.preview()?.value
        let excluded = try #require(model.report)
        #expect(excluded.summary.zeroDenominators == 2)
        #expect(excluded.members == [[0], [3]])
        #expect(excluded.reconciles)
        #expect(try document.engine.projectJson() == before)
    }

    @Test func previewIsReadOnlyAndFixedClassesCanBeDetachedAndUndone() async throws {
        let document = try fixture(manualUndo: true)
        defer { document.close() }
        let undo = try #require(document.undoManager)
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 2
        model.draft.cuts = "3"
        let initial = try document.engine.projectJson()
        await model.preview()?.value
        let report = try #require(model.report)
        #expect(report.summary.counts == [3, 1])
        #expect(report.summary.negative == 1)
        #expect(try document.engine.projectJson() == initial)
        model.draft.recipe.reverse = true
        #expect(model.report == nil)
        let unreviewed = group(undo) { model.commit() }
        #expect(!unreviewed)
        await model.preview()?.value
        let applied = group(undo) { model.commit() }
        try #require(applied)
        #expect(model.saved?.counts == [3, 1])
        #expect(model.draft.recipe.reverse)
        let detached = group(undo) { model.commit(detach: true) }
        try #require(detached)
        #expect(undo.undoActionName == "Detach Classification")
        #expect(model.saved == nil)
        undo.undo()
        model.reload()
        #expect(model.saved?.counts == [3, 1])
        undo.redo()
        model.reload()
        #expect(model.saved == nil)
    }

    @Test func unchangedBindingsKeepTheInFlightAndCompletedClassification() async throws {
        let document = try fixture(manualUndo: true)
        defer { document.close() }
        let undo = try #require(document.undoManager)
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 2
        model.draft.recipe.units = "people"
        model.draft.cuts = "4"
        let revision = document.engine.revision()
        let pending = try #require(model.preview())
        model.draft.recipe.classes = 2
        model.draft.cuts = "4"
        #expect(model.request.isLoading)
        await pending.value
        model.draft.recipe.valueSql = "people"
        #expect(model.report?.summary.counts == [3, 1])
        #expect(model.message == nil)
        #expect(document.engine.revision() == revision)
        let applied = group(undo) { model.commit() }
        try #require(applied)
        #expect(model.saved?.counts == [3, 1])

        let obsolete = try #require(model.preview())
        model.draft.cuts = "5"
        #expect(!model.request.isLoading)
        await obsolete.value
        #expect(model.report == nil)
        #expect(model.message != nil)
    }

    @Test func stopAndStaleReviewNeverInstallGeneratedRules() async throws {
        let document = try fixture()
        defer { document.close() }
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        let pending = model.preview()
        model.cancel()
        await pending?.value
        #expect(model.report == nil)
        await model.preview()?.value
        #expect(model.report != nil)
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        let revision = document.engine.revision()
        #expect(!model.commit())
        #expect(model.message != nil)
        #expect(document.engine.revision() == revision)
    }

    @Test func bindFieldsAndSaveAnAppliedPaletteWithoutRunningPresetExpressions() async throws {
        let document = try fixture()
        defer { document.close() }
        let model = ThematicInspectorModel(document: document)
        await model.loadFields().value
        let catalog = try #require(model.catalog)
        #expect(catalog.fields.contains { $0.sql == "\"other amount\"" })
        let starter = try #require(catalog.starters.first { $0.id == "population-circles" })
        var spec = starter.spec
        spec.valueSql = "never_evaluate_this()"
        spec.classes = 2
        spec.units = "people"
        spec.palette = try #require(catalog.palettes.first { $0.name == "Tidewater" })
        #expect(throws: (any Error).self) {
            try model.bind(spec, field: "people", denominator: nil, policy: "fixed")
        }
        try model.bind(spec, field: "people", denominator: nil, policy: "recalculate")
        #expect(model.draft.recipe.valueSql == "\"people\"")
        await model.preview()?.value
        #expect(model.commit())
        let saved = try SavedThematicPreset.read(model.savedPresetData())
        #expect(saved.thematic.fixedDomain?.cuts == [80])
        #expect(saved.thematic.palette == spec.palette)
        let revision = document.engine.revision()
        try model.bind(saved.thematic, field: "other amount", denominator: nil, policy: "fixed")
        await model.preview()?.value
        #expect(model.report?.summary.counts == [0, 4])
        #expect(model.report?.sizes?.entries.first?.value == 2)
        try model.bind(saved.thematic, field: "other amount", denominator: nil, policy: "recalculate")
        #expect(model.report == nil)
        await model.preview()?.value
        #expect(model.report?.summary.counts == [3, 1])
        #expect(model.report?.sizes?.entries.first?.value == 102)
        #expect(document.engine.revision() == revision)
        #expect(throws: (any Error).self) {
            try model.bind(spec, field: "people / 2", denominator: nil, policy: "recalculate")
        }
        #expect(throws: (any Error).self) {
            _ = try SavedThematicPreset.read(Data(count: SavedThematicPreset.byteLimit + 1))
        }
        #expect(throws: (any Error).self) {
            _ = try SavedThematicPreset.read(Data(#"{"name":"No binding"}"#.utf8))
        }
    }

    @Test func staleInFlightPreviewCannotReplaceTheDisplayedResult() async throws {
        let document = try fixture()
        defer { document.close() }
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        let pending = model.preview()
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        await pending?.value
        #expect(model.report == nil)
        #expect(model.message != nil)
        #expect(!model.commit())
    }

    @Test func magnitudeShowsReviewedAndEffectiveDimensions() async throws {
        let document = try fixture(manualUndo: true)
        defer { document.close() }
        let undo = try #require(document.undoManager)
        let model = ThematicInspectorModel(document: document)
        model.draft.recipe.valueSql = "people"
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 2
        model.draft.cuts = "4"
        model.draft.magnitude.enabled = true
        model.draft.magnitude.samples = "2, 4"
        await model.preview()?.value
        let sizes = try #require(model.report?.sizes)
        #expect(sizes.entries[1].diameterPt == 12)
        #expect(!sizes.warnings.isEmpty)
        let applied = group(undo) { model.commit() }
        try #require(applied)
        #expect(model.savedSizes?.entries[1].diameterPt == 12)
        let revision = document.engine.revision()
        model.probe = "0, 1, 4, null, -1, 80"
        model.inspectSizes()
        try #require(model.measured.count == 6)
        #expect(model.measured[1].diameterPt == 6)
        #expect(model.measured[2].diameterPt == 12)
        #expect(model.measured[3].status == "omitted")
        #expect(model.measured[4].status == "omitted")
        #expect(model.measured[5].status == "capped")
        #expect(document.engine.revision() == revision)
        model.draft.magnitude.samples = "4, 8"
        await model.preview()?.value
        #expect(model.report == nil)
        #expect(model.message != nil)
        #expect(document.engine.revision() == revision)
        model.reload()
        model.draft.magnitude.mapping = "graduated"
        model.draft.magnitude.measure = "diameter"
        model.draft.magnitude.lengths = "5, 9"
        await model.preview()?.value
        #expect(model.report?.sizes?.entries[1].diameterPt == 9)
        let graduated = group(undo) { model.commit() }
        try #require(graduated)
        #expect(undo.undoActionName == "Apply Thematic Classification")
        undo.undo()
        model.reload()
        #expect(model.savedSizes?.entries[1].diameterPt == 12)
    }
}
