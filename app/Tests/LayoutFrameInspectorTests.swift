// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// Map frames in the Layout workspace (#847): Add Map Frame, the Items on
/// This Page list, and the frame inspector's scale, centre, clip and box,
/// each one undo step through the engine, with the map view untouched.
@MainActor @Suite(.serialized)
struct LayoutFrameInspectorTests {
    private let type = "com.bettercartography.bcarto.project"

    private func defaults(_ name: String) throws -> UserDefaults {
        try #require(UserDefaults(suiteName: "847-\(name)-\(UUID().uuidString)"))
    }

    private func extent(_ e: ViewExtent) -> [Double] { [e.minX, e.minY, e.maxX, e.maxY] }

    // MARK: Typed values

    @Test func scalesAreTypedWithOrWithoutGroupingAndShownGrouped() {
        for text in ["25000", "25 000", "25,000", "1:25000", "1 : 25 000", " 25\u{202F}000 "] {
            #expect(LayoutFrameRecord.parseScale(text) == 25_000, "\(text)")
        }
        for bad in ["", "abc", "0", "-5", "2:25000", "1e400", "25 000 m"] {
            #expect(LayoutFrameRecord.parseScale(bad) == nil, "\(bad)")
        }
        #expect(LayoutFrameRecord.formatDenominator(25_000) == "25 000")
        #expect(LayoutFrameRecord.formatDenominator(200_000_000) == "200 000 000")
        #expect(LayoutFrameRecord.formatDenominator(500) == "500")
        #expect(LayoutFrameRecord.formatDenominator(2_500.5) == "2 500.5")
        #expect(LayoutFrameRecord.scaleText(25_000) == "1 : 25 000")
        #expect(LayoutFrameRecord.parseCoordinate("652049.037") == 652_049.037)
        #expect(LayoutFrameRecord.parseCoordinate("-11.5") == -11.5)
        #expect(LayoutFrameRecord.parseCoordinate("x") == nil)
        #expect(LayoutFrameRecord.formatCoordinate(652_049.0370) == "652049.037")
        #expect(LayoutFrameRecord.formatCoordinate(-0.0000001) == "0")
    }

    @Test func patchesAreTheEngineJSON() {
        #expect(LayoutFramePatch.scale(25_000).jsonText == #"{"scale_denominator":25000}"#)
        #expect(LayoutFramePatch(rotationDeg: -15.5).jsonText == #"{"rotation_deg":-15.5}"#)
        #expect(LayoutFramePatch.clip(false).jsonText == #"{"clip":false}"#)
        #expect(LayoutFramePatch().jsonText == nil)
        #expect(LayoutFrameBoxPatch(origin: [10, 20]).jsonText == #"{"transform":[1,0,0,1,10,20]}"#)
        #expect(LayoutFrameBoxPatch(size: [100, 50]).jsonText == #"{"size_pt":[100,50]}"#)
        #expect(LayoutFrameBoxPatch().jsonText == nil)
        // A box turned on the page (#895) keeps its turn when it moves.
        #expect(LayoutFrameBoxPatch(origin: [10, 20], linear: [0, 1, -1, 0]).jsonText
            == #"{"transform":[0,1,-1,0,10,20]}"#)
    }

    /// Layout ▸ Add Map Frame is in the main menu and goes with the
    /// workspace when Settings hides it.
    @Test func theLayoutMenuOffersAddMapFrameAndHidesWithTheWorkspace() throws {
        _ = NSApplication.shared
        let menu = MainMenu.build()
        let layout = try #require(menu.items.first { $0.submenu?.title == "Layout" })
        let add = try #require(layout.submenu?.items.first)
        #expect(add.title == "Add Map Frame" && add.action == #selector(MapWindowController.addMapFrame(_:)))
        let off = try defaults("menu-off")
        off.set(false, forKey: LayoutWorkspacePreference.key)
        LayoutWorkspacePreference.updateMenu(menu, defaults: off)
        #expect(layout.isHidden == !LayoutWorkspacePreference.isAlwaysOn)
        let on = try defaults("menu-on")
        LayoutWorkspacePreference.updateMenu(menu, defaults: on)
        #expect(!layout.isHidden)
    }

    // MARK: Through the engine

    @Test func locatorPointsAtAnotherFrameAndRejectsACycle() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("locator"))
        manager.beginUndoGrouping()
        _ = model.addPage(.a4, landscape: false)
        let source = try #require(model.addMapFrame())
        let locator = try #require(model.addMapFrame())
        manager.endUndoGrouping()
        let box = try #require(model.frameRecord(locator))
        manager.beginUndoGrouping()
        #expect(model.setIndicators(box, [.init(of: source)]))
        manager.endUndoGrouping()
        #expect(model.frameRecord(locator)?.indicators.first?.of == source)
        let detail = try #require(model.frameRecord(source))
        let revision = document.engine.revision()
        // Don't add an empty group around a rejected cycle. The previous
        // accepted link must still be the next operation to undo.
        #expect(!model.setIndicators(detail, [.init(of: locator)]))
        #expect(document.engine.revision() == revision)
        #expect(manager.undoActionName == "Change Extent Indicators")
        manager.undo()
        document.consumeNativeHistory()
        #expect(model.frameRecord(locator)?.indicators.isEmpty == true)
        manager.redo()
        document.consumeNativeHistory()
        #expect(model.frameRecord(locator)?.indicators.first?.of == source)
    }

    @Test func aFrameIsAddedSelectedScaledUndoneSavedAndReopened() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        func step(_ body: () -> Void) { manager.beginUndoGrouping(); body(); manager.endUndoGrouping() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("engine"))
        #expect(model.addMapFrame() == nil, "no page, no frame")
        var page: LayoutPageSummary?
        step { page = model.addPage(.a4, landscape: false) }
        let a4 = try #require(page)
        let view = extent(document.engine.viewExtent())

        // Add: one step, the frame selected, on the margin box, showing the
        // view's centre at a round scale that fits it.
        let revision = document.engine.revision()
        var added: String?
        step { added = model.addMapFrame() }
        let id = try #require(added)
        #expect(document.engine.revision() == revision + 1)
        #expect(manager.undoActionName == "Add Map Frame")
        #expect(document.state.selectedArtIDs == [id])
        #expect(model.selectedFrameItem?.id == id && model.pageItems.first?.kind == .frame)
        let frame = try #require(model.frameRecord(id))
        let margins = a4.marginsPt
        #expect(frame.x == margins[3] && frame.y == margins[0])
        #expect(frame.width == a4.width - margins[1] - margins[3])
        #expect(frame.center == [(view[0] + view[2]) / 2, (view[1] + view[3]) / 2])
        let fitted = frame.scaleDenominator
        #expect(frame.extent[0] <= view[0] && frame.extent[2] >= view[2])
        #expect(frame.rotationDeg == 0 && frame.clip)

        // Scale 25 000: one step named for it; the same again is none.
        step { #expect(model.commitFrameScale(id, text: "25 000")) }
        #expect(document.engine.revision() == revision + 2)
        #expect(manager.undoActionName == "Change Frame Scale")
        #expect(model.frameRecord(id)?.scaleDenominator == 25_000)
        #expect(model.commitFrameScale(id, text: "25,000"))
        #expect(document.engine.revision() == revision + 2, "an unchanged value is no step")
        // A scale that is not a number never reaches the engine.
        #expect(!model.commitFrameScale(id, text: "big"))
        #expect(model.errorMessage?.contains("not a scale") == true)
        #expect(document.engine.revision() == revision + 2)
        // Undo restores the fitted scale; redo 1 : 25 000.
        manager.undo(); document.consumeNativeHistory()
        #expect(model.frameRecord(id)?.scaleDenominator == fitted)
        manager.redo(); document.consumeNativeHistory()
        #expect(model.frameRecord(id)?.scaleDenominator == 25_000)

        // Centre, clip and box: one named step each.
        let center = try #require(model.frameRecord(id)?.center)
        step { #expect(model.commitFrameCenter(id, axis: 0, text: "1000")) }
        #expect(manager.undoActionName == "Change Frame Centre")
        #expect(model.frameRecord(id)?.center == [1000, center[1]])
        step { #expect(model.setFrame(id, .clip(false), actionName: "Toggle Frame Clip")) }
        #expect(model.frameRecord(id)?.clip == false && manager.undoActionName == "Toggle Frame Clip")
        let boxed = try #require(model.frameRecord(id))
        step { #expect(model.setFrameBox(id, .x(100, of: boxed), actionName: "Move Map Frame")) }
        #expect(model.frameRecord(id)?.x == 100 && manager.undoActionName == "Move Map Frame")
        let moved = try #require(model.frameRecord(id))
        step { #expect(model.setFrameBox(id, .width(200, of: moved), actionName: "Resize Map Frame")) }
        #expect(model.frameRecord(id)?.width == 200 && model.frameRecord(id)?.x == 100)
        #expect(manager.undoActionName == "Resize Map Frame")
        // A refused size changes nothing and shows the engine's words.
        #expect(!model.setFrameBox(id, LayoutFrameBoxPatch(origin: nil, size: [0, 10]), actionName: "Resize Map Frame"))
        #expect(model.errorMessage != nil)
        // Rotation turns only the contents and preserves the original angle.
        let unturned = try #require(model.frameRecord(id))
        let beforeRotation = document.engine.revision()
        for invalid in ["", "NaN", "1e400", "bad"] {
            #expect(!model.commitFrameRotation(id, text: invalid))
        }
        #expect(document.engine.revision() == beforeRotation)
        step { #expect(model.commitFrameRotation(id, text: " 390 ")) }
        #expect(document.engine.revision() == beforeRotation + 1)
        #expect(manager.undoActionName == "Rotate Map Contents")
        let rotated = try #require(model.frameRecord(id))
        #expect(rotated.rotationDeg == 390 && rotated.transform == unturned.transform)
        #expect(rotated.center == unturned.center && rotated.scaleDenominator == unturned.scaleDenominator)
        manager.undo(); document.consumeNativeHistory()
        #expect(model.frameRecord(id) == unturned)
        manager.redo(); document.consumeNativeHistory()
        #expect(model.frameRecord(id) == rotated)

        // A box turned on the page (#895) keeps its turn when X or Y moves it.
        let quarter: [Double] = [0, 1, -1, 0]
        step {
            #expect(model.setFrameBox(id, LayoutFrameBoxPatch(origin: [unturned.x, unturned.y], linear: quarter),
                                      actionName: "Turn Map Frame"))
        }
        let turned = try #require(model.frameRecord(id))
        #expect(turned.linear == quarter)
        step { #expect(model.setFrameBox(id, .y(150, of: turned), actionName: "Move Map Frame")) }
        #expect(model.frameRecord(id)?.y == 150 && model.frameRecord(id)?.linear == quarter)

        // The Map workspace's view never moved.
        #expect(extent(document.engine.viewExtent()) == view)

        // Save, reopen: 1 : 25 000 is kept.
        let package = directory.appendingPathComponent("frame.bcarto")
        document.fileType = type
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        let back = LayoutWorkspaceModel(document: reopened, defaults: try defaults("reopen"))
        reopened.changed()
        let item = try #require(back.pageItems.first)
        #expect(item.kind == .frame && item.id == id)
        #expect(back.frameRecord(id)?.scaleDenominator == 25_000)
        #expect(back.frameRecord(id)?.rotationDeg == 390 && back.frameRecord(id)?.linear == quarter)
        #expect(extent(reopened.engine.viewExtent()) == view)
    }

    @Test func choosingAnItemInTheListSelectsItOnThePage() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("list"))
        _ = try #require(model.addPage(.a4, landscape: false))
        let frame = try #require(model.addMapFrame())
        #expect(model.addRectangle())
        model.deselectAll()
        #expect(document.state.selectedArtIDs.isEmpty && model.selectedFrameItem == nil)
        let items = model.pageItems
        #expect(items.map(\.kind) == [.frame, .rect])
        let frameTitle = LayoutItemsSection.title(items[0], scale: model.frameRecord(frame)?.scaleDenominator)
        #expect(frameTitle.hasPrefix("Map 1 · 1 : "), "\(frameTitle)")
        #expect(LayoutItemsSection.title(items[1], scale: nil) == items[1].name)
        model.selectItems([frame])
        #expect(document.state.selectedArtIDs == [frame])
        #expect(model.selection.items.map(\.id) == [frame] && model.selectedFrameItem?.id == frame)
        // Two items selected: no frame inspector.
        model.selectItems([frame, items[1].id])
        #expect(model.selectedFrameItem == nil)
        #expect(LayoutArtKind.frame.symbol == "map" && LayoutArtKind(rawValue: "group") == .group)
        #expect(LayoutArtKind(rawValue: "ellipse") == .ellipse)
        #expect(LayoutArtKind(rawValue: "unknown_future_kind") == nil, "a kind this build does not know")
    }

    @Test func aTypedScaleIsADraftThatSaveFlushes() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("flush"))
        _ = try #require(model.addPage(.a4, landscape: false))
        let id = try #require(model.addMapFrame())
        let stored = try #require(model.frameRecord(id))
        let revision = document.engine.revision()
        // The Scale field, as LayoutFrameInspector builds it.
        let parent = LayoutCommitField(text: LayoutFrameRecord.formatDenominator(stored.scaleDenominator),
                                       accessibilityName: "Scale denominator",
                                       commit: { model.commitFrameScale(id, text: $0) }, session: model.session)
        let coordinator = LayoutCommitField.Coordinator(parent: parent)
        let field = NSTextField(string: parent.text)
        field.delegate = coordinator
        coordinator.field = field
        coordinator.pendingEdits = document.pendingEdits
        field.stringValue = "25000"
        coordinator.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
        #expect(coordinator.isEditing && document.pendingEdits.hasPendingEdits)
        #expect(model.frameRecord(id)?.scaleDenominator == stored.scaleDenominator, "a draft is not the engine's")
        // ⌘S flushes the draft first.
        try document.flushPendingDocumentEdits()
        #expect(!document.pendingEdits.hasPendingEdits && !coordinator.isEditing)
        #expect(model.frameRecord(id)?.scaleDenominator == 25_000)
        #expect(document.engine.revision() == revision + 1)
    }

    /// A frame #850 fitted to an extent (through the engine, as the CLI or
    /// the assistant would) shows its policy and resolved scale; typing a
    /// centre makes it a fixed scale at that scale, one step.
    @Test func aFittedFrameShowsItsPolicyAndACentreFixesItsScale() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("fit"))
        _ = try #require(model.addPage(.a4, landscape: false))
        let id = try #require(model.addMapFrame())
        #expect(model.frameRecord(id)?.scalePolicyTitle == "Fixed scale")
        #expect(document.performEngineEdit("Fit") {
            try $0.artFrameSet(artId: id, patchJson: #"{"fit_extent":[-1000000,-1000000,1000000,1000000]}"#)
        })
        let fitted = try #require(model.frameRecord(id))
        #expect(fitted.scalePolicy == "fit_extent" && fitted.scalePolicyTitle == "Fit to extent")
        #expect(fitted.center == [0, 0])
        let revision = document.engine.revision()
        #expect(model.commitFrameCenter(id, axis: 0, text: "5000"))
        #expect(document.engine.revision() == revision + 1)
        let fixed = try #require(model.frameRecord(id))
        #expect(fixed.scalePolicy == "fixed" && fixed.center == [5000, 0])
        #expect(fixed.scaleDenominator == fitted.scaleDenominator)
    }

    @Test func aLockedFrameRefusesEditsWithTheEnginesWords() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("locked"))
        _ = try #require(model.addPage(.a4, landscape: false))
        let id = try #require(model.addMapFrame())
        #expect(document.performEngineEdit("Lock") { try $0.artSetLocked(artId: id, locked: true) })
        let revision = document.engine.revision()
        #expect(model.frameRecord(id)?.locked == true)
        #expect(!model.commitFrameScale(id, text: "25000"))
        #expect(model.errorMessage?.isEmpty == false)
        #expect(document.engine.revision() == revision)
    }
}
