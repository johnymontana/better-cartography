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
    }
}
