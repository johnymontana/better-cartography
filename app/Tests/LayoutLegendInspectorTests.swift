// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite
struct LayoutLegendInspectorTests {
    @Test func addingAndRenamingUseEngineHistoryAndRejectAStaleRow() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        func step(_ action: () -> Void) {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            action()
        }
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#.utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        step {
            #expect(document.performEngineEdit("Import") { engine in
                _ = try engine.importVector(path: file.path, name: "Places")
                return true
            })
        }
        let model = LayoutWorkspaceModel(document: document)
        step { _ = model.addPage(.a4, landscape: false) }
        step { _ = model.addMapFrame() }
        step { model.addLegend() }
        let legend = try #require(model.selectedLegend)
        func entries() throws -> LayoutLegendEntries {
            try JSONDecoder().decode(LayoutLegendEntries.self, from: Data(document.engine.pageLegendOverrides(artId: legend.id).utf8))
        }
        let before = try entries()
        let row = try #require(before.entries.first)
        let id = row.id
        let action: [String: Any] = ["op": "set", "entry_id": ["layer_id": id.layer_id, "rule_index": id.rule_index, "rule_name": id.rule_name] as [String: Any], "label": "Lookouts"]
        step { #expect(model.editLegend(legend.id, revision: before.revision, action: action, name: "Rename Legend Entry")) }
        #expect(try entries().entries.first?.label == "Lookouts")
        // An explicitly opened empty NSUndoManager group would itself become
        // the next Undo target. A rejected edit must register nothing.
        #expect(!model.editLegend(legend.id, revision: before.revision, action: action, name: "Stale"))
        #expect(manager.undoActionName == "Rename Legend Entry")
        manager.undo()
        #expect(try entries().entries.first?.label == row.source_label)

        let source = id.layer_id
        var rules = try document.engine.styleRules(layerId: source)
        var second = try #require(rules.rules.first)
        second.name = "Unsurveyed"
        rules.rules.append(second)
        step {
            #expect(document.performEngineEdit("Add class") { try $0.setStyleRules(layerId: source, rules: rules) })
        }
        let pair = try entries()
        let last = try #require(pair.entries.last?.id)
        step {
            #expect(model.editLegend(legend.id, revision: pair.revision, action: [
                "op": "reorder", "entry_ids": [last.object, id.object]
            ], name: "Order"))
        }
        let ordered = try entries()
        #expect(ordered.entries.first?.id == last)
        step {
            #expect(model.editLegend(legend.id, revision: ordered.revision, action: [
                "op": "set", "entry_id": last.object, "hidden": true, "label": "Pending"
            ], name: "Exclude"))
        }
        let frame = try #require(model.furnitureTargets.first?.id)
        step { #expect(model.setFrame(frame, .init(scaleDenominator: 6500), actionName: "Rescale")) }
        let refreshed = try entries()
        #expect(refreshed.entries.first?.hidden == true)
        #expect(refreshed.entries.first?.label == "Pending")
        #expect(refreshed.entries.last?.id == id)
        rules.rules.removeLast()
        step {
            #expect(document.performEngineEdit("Remove class") { try $0.setStyleRules(layerId: source, rules: rules) })
        }
        let orphaned = try entries()
        let pending = try #require(orphaned.orphans.values.first)
        #expect(pending.label == "Pending")
        #expect(pending.originalRule == "Unsurveyed")
        #expect(pending.retainedChanges == "Custom label · Excluded · Position 1")
        manager.undo()
        #expect(try entries().entries.first?.hidden == true)
        manager.undo()
        manager.undo()
        #expect(try entries().entries.first?.hidden == false)
        manager.undo()
        #expect(try entries().entries.first?.id == id)
    }
}
