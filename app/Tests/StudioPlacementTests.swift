// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioPlacementTests {
    private func row(_ key: String, _ feature: Int64, _ rule: Int, _ name: String,
                     reason: String = "label_collision") -> CanvasLabelReport.Decision {
        CanvasLabelReport.Decision(id: key, layerId: "roads", featureId: feature, text: name, rule: rule,
            symbol: 0, state: "unplaced", reason: reason, overridden: false, placed: 0, candidates: 2,
            otherLabel: nil, obstacle: nil, obstacleLayer: nil)
    }

    @Test func retainClassAndFeatureAcrossTwoScalesIncludingTemporaryAbsence() throws {
        let long = String(repeating: "École de la Vallée ", count: 6)
        let first = row("a", 1, 0, long)
        let sameName = row("b", 2, 0, long)
        let alternate = row("c", 2, 1, "ممر الجبل")
        let selection = PlacementSelection()
        let target = SelectedLabel(layerID: "roads", featureID: 2)
        selection.reconcile([first, sameName, alternate], target: target)
        #expect(selection.current == nil)
        selection.choose(alternate)
        selection.reconcile([sameName, first], target: target)
        #expect(selection.current == nil)
        #expect(selection.missing)
        let next = row("c", 2, 1, "École · وادي")
        selection.reconcile([next, first, sameName], target: target)
        #expect(selection.current == next)
        #expect(!selection.missing)
        selection.reconcile([next, first, sameName], target: SelectedLabel(layerID: "roads", featureID: 1))
        #expect(selection.current == first)
    }

    @Test func resetReplacesOnlyOneLabelSymbolAndRejectsAChangedStyle() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let file = root.appending(path: "names.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[3,8]},"properties":{"name":"Lac"}}]}"#.write(to: file, atomically: true, encoding: .utf8)
        let engine = Engine()
        _ = try engine.importVector(path: file.path, name: "Names")
        let id = try #require(engine.listLayers().first?.id)
        let normal = try engine.newSymbolLayer(layerId: id, kind: .label)
        guard case var .label(spec) = normal else { Issue.record("No default name"); return }
        var style = try engine.styleRules(layerId: id)
        spec.size = .constant(23)
        style.rules[0].layers = [normal, .label(label: spec)]
        style.rules[0].minScale = 125
        let action = LabelClassReset(style: style, rule: 0, symbol: 1, replacement: normal)
        var expected = style
        expected.rules[0].layers[1] = normal
        #expect(action.applying(to: style) == expected)
        #expect(action.applying(to: expected) == nil)
        var swapped = style
        swapped.rules[0].layers.swapAt(0, 1)
        #expect(!LabelPlacementTarget.sameSlot(in: style, and: swapped, rule: 0, symbol: 1))
        #expect(LabelPlacementTarget.sameSlot(in: style, and: expected, rule: 0, symbol: 1))
        let selection = PlacementSelection()
        selection.checkStyle(style)
        selection.choose(row("a", 7, 0, "Lac"))
        selection.checkStyle(swapped)
        selection.reconcile([row("a", 7, 0, "Lac")], target: nil)
        #expect(selection.changedClass && selection.current == nil)
        let owner = engine.documentLifecycleControl().incarnationId()
        let included = LabelRuleScope(incarnation: owner, revision: engine.revision(), layer: id, filter: "name = 'Lac'")
        let excluded = LabelRuleScope(incarnation: owner, revision: engine.revision(), layer: id, filter: "name = 'Mer'")
        #expect(try included.count(in: engine) == 1)
        #expect(try excluded.count(in: engine) == 0)
        #expect(!included.current(in: Engine()))
    }

    @Test func handoffLooksUpTheDrawnClassAndReviewCannotCrossDocuments() {
        let one = Engine(), two = Engine()
        let a = row("a", 1, 0, "Hill")
        let b = row("b", 1, 1, "Hill")
        let target = SelectedLabel(layerID: "roads", featureID: 1)
        let selection = PlacementSelection()
        let incarnation = one.documentLifecycleControl().incarnationId()
        selection.handoff(LabelClassRequest(target: target, rule: 1, symbol: 0,
            incarnation: incarnation, revision: Int(clamping: one.revision())))
        selection.reconcile([a, b], target: target)
        #expect(selection.current == b)
        let report = CanvasLabelReport(decisions: [a, b], truncated: false, evidenceLimited: false)
        let snapshot = LabelReview(revision: one.revision(), report: report, incarnation: incarnation)
        #expect(snapshot.valid(in: one))
        #expect(!snapshot.valid(in: two))
    }

    @Test func unknownDiagnosticHasNoInventedReasonOrImplicitFirstRow() {
        let selection = PlacementSelection()
        let unknown = row("a", 9, 3, "Río", reason: "future_reason")
        selection.reconcile([unknown], target: nil)
        #expect(selection.current == nil)
        #expect(unknown.explanation == "Reason unavailable")
        #expect(row("b", 10, 0, "طريق", reason: "no_free_position").explanation == "No free position found")
    }
}
