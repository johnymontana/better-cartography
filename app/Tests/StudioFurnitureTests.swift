// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite
struct StudioFurnitureTests {
    @Test func namedTargetsRemeasureAndUndoIndependently() throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let undo = try #require(doc.undoManager)
        undo.groupsByEvent = false
        func step<T>(_ action: () -> T) -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return action()
        }
        let model = LayoutWorkspaceModel(document: doc)
        _ = step { model.addPage(.a4, landscape: true) }
        let a = try #require(step { model.addMapFrame() })
        let b = try #require(step { model.addMapFrame() })
        #expect(step { model.setFrame(b, .init(center: [0, 0], scaleDenominator: 5000), actionName: "Scale") })
        model.selectItems([])
        #expect(model.defaultFurnitureTarget == nil)
        model.addLegend()
        #expect(model.pageItems.count == 2)
        let frame = try #require(model.furnitureTargets.first { $0.id == b })
        let bar = try #require(step { model.addFurniture(.scaleBar, to: frame) })
        let record = try model.readFurniture(bar)
        #expect(record.data.frame_id == b)
        #expect(record.data.unit == "m")
        #expect(step { model.patchFurniture(record, key: "units", value: "imperial") })
        #expect(!model.patchFurniture(record, key: "frame", value: a))
        let changed = try model.readFurniture(bar)
        #expect(changed.data.frame_id == b)
        #expect(changed.data.unit == "ft" || changed.data.unit == "mi")
        #expect(step { model.patchFurniture(changed, key: "style", value: "ticks") })
        #expect(try model.readFurniture(bar).data.node.kind.style == "ticks")
        undo.undo()
        #expect(try model.readFurniture(bar).data.node.kind.style == "alternating")
        let arrow = try #require(step { model.addFurniture(.northArrow, to: model.furnitureTargets.first { $0.id == b }) })
        let compass = try model.readFurniture(arrow)
        #expect(step { model.patchFurniture(compass, key: "mode", value: "grid") })
        model.selectItems([b])
        #expect(!model.deleteSelection())
        #expect(step { model.commitFrameRotation(b, text: "24") })
        #expect(step { model.setFrame(b, .init(scaleDenominator: 25000), actionName: "Scale") })
        let direction = try #require(model.readFurniture(arrow).data.drawn_deg)
        #expect(abs(abs(direction) - 24) < 0.001)
        #expect(try model.readFurniture(bar).data.ground_length_m != changed.data.ground_length_m)
        #expect(model.addFurniture(.legend, to: frame) == nil)
        model.selectItems([bar])
        let fresh = try model.readFurniture(bar)
        #expect(step { model.patchFurniture(fresh, key: "frame", value: a) })
        #expect(try model.readFurniture(bar).data.frame_id == a)
        #expect(try model.readFurniture(arrow).data.frame_id == b)
        undo.undo()
        #expect(try model.readFurniture(bar).data.frame_id == b)
    }
}
