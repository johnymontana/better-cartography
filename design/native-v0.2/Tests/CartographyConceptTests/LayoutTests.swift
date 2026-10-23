import CoreGraphics
import Testing
@testable import CartographyConcept

@MainActor
struct LayoutTests {
    @Test func bleedErrorBlocksUntilFixed() {
        let model = ConceptModel(arguments: ["CartographyConcept"])
        let findings = Preflight.evaluate(model)
        #expect(findings.contains { $0.id == "BLEED-01" && $0.severity == .error })
        model.applyPreflightFix(findings.first { $0.id == "BLEED-01" }!)
        #expect(!Preflight.evaluate(model).contains { $0.severity == .error })
        // The fix is an ordinary undoable document edit (#382).
        #expect(model.canUndo)
        model.undo()
        #expect(Preflight.evaluate(model).contains { $0.id == "BLEED-01" })
    }

    @Test func acceptedWarningsStayInTheReport() {
        let model = ConceptModel(arguments: ["CartographyConcept"])
        model.acceptedFindings.insert("FONT-01")
        // Accepted warnings are not silently removed; the finding list still carries them.
        #expect(Preflight.evaluate(model).contains { $0.id == "FONT-01" })
    }

    @Test func scaleBarPhysicalWidth() {
        // 1 km at 1:25 000 is 40 mm = 40 * 72/25.4 points (#377 physical contract).
        let pt = LayoutMath.pointsPerKM(scaleDenominator: 25_000)
        #expect(abs(pt - 40 * 72 / 25.4) < 0.001)
    }

    @Test func legendOverridesAndOrphans() {
        var layout = LayoutState.poster
        var state = MapState()
        layout.legendOverrides = ["trail": "High Route (winter)"]
        var entries = LegendModel.entries(state: state, layoutState: layout)
        #expect(entries.first { $0.id == "trail" }?.label == "High Route (winter)")
        #expect(entries.allSatisfy { !$0.orphaned })
        // An override whose rule no longer exists is reported, not dropped (#60).
        layout.legendOverrides["steep"] = "Steep (guides' rule)"
        entries = LegendModel.entries(state: state, layoutState: layout)
        #expect(entries.contains { $0.id == "steep" && $0.orphaned })
        // Importing the derived layer revives the rule and the override reattaches.
        state.imported = [.steepness]
        entries = LegendModel.entries(state: state, layoutState: layout)
        #expect(entries.contains { $0.id == "steep" && $0.overridden && !$0.orphaned })
    }

    @Test func attributionDeduplicatesOvertureLayers() {
        let text = LayoutMath.attribution(imported: [.overturePlaces, .overtureBuildings, .overtureRoads])
        #expect(text.components(separatedBy: "Overture Maps Foundation").count - 1 == 1)
        #expect(text.contains("OpenStreetMap"))
    }

    @Test func layoutEditsUndoWithMapState() {
        let model = ConceptModel(arguments: ["CartographyConcept"])
        model.layoutEdit("Move Legend") { s in s.pages[0].items[3].rect.origin.x += 0.1 }
        model.edit("Route width") { $0.trailWidth = 5 }
        #expect(model.undoTitle == "Undo Route width")
        model.undo()
        #expect(model.undoTitle == "Undo Move Legend")
        model.undo()
        #expect(model.layoutState.pages[0].items[3].rect == LayoutState.poster.pages[0].items[3].rect)
    }

    @Test func extentIndicatorTracksReferencedFrame() {
        let fp = LayoutMath.footprint(extentOffset: .zero, contentZoom: 2.0)
        #expect(abs(fp.width - 0.5) < 1e-9 && abs(fp.midX - 0.5) < 1e-9)
        // Panning the referenced frame's contents moves the footprint (#378).
        let moved = LayoutMath.footprint(extentOffset: CGPoint(x: 0.1, y: -0.05), contentZoom: 2.0)
        #expect(abs(moved.midX - 0.6) < 1e-9 && abs(moved.midY - 0.45) < 1e-9)
    }

    @Test func addLocatorFrameSharesSnapshotAndUndoes() {
        let model = ConceptModel(arguments: ["CartographyConcept"])
        let before = model.layoutState.page.items.count
        model.addLocatorFrame()
        let locator = model.layoutState.page.items.first { $0.id.hasPrefix("locator-") }!
        #expect(locator.extentIndicatorFor == "main")
        #expect(locator.scaleDenominator == 250_000)
        #expect(locator.hiddenGroups.contains("Route artwork"))
        #expect(model.undoTitle == "Undo Add Locator Frame")
        model.undo()
        #expect(model.layoutState.page.items.count == before)
    }
}
