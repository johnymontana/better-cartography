// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Testing

/// The Layout workspace (#841): the page vocabulary, the inspector's
/// patches, and pages added and edited through the engine.
@MainActor @Suite(.serialized)
struct LayoutWorkspaceTests {
    private let type = "com.bettercartography.bcarto.project"

    // MARK: Units and presets

    @Test func unitsMatchTheEngineConstantsExactly() {
        // carto_core::art::PT_PER_MM is `72.0 / 25.4`; the same f64.
        #expect(LayoutUnits.pointsPerMillimetre == 72.0 / 25.4)
        #expect(LayoutUnits.pointsPerMillimetre.bitPattern == (72.0 / 25.4).bitPattern)
        #expect(LayoutUnits.pointsPerInch == 72.0)
        #expect(LayoutLengthUnit.millimetres.points(12) == 12.0 * (72.0 / 25.4))
        #expect(LayoutLengthUnit.inches.points(1.5) == 108)
        #expect(LayoutLengthUnit.points.points(36) == 36)
        #expect(LayoutLengthUnit.millimetres.format(12 * 72.0 / 25.4) == "12")
        #expect(LayoutLengthUnit.millimetres.format(3 * 72.0 / 25.4) == "3")
        #expect(LayoutLengthUnit.millimetres.format(0) == "0")
        #expect(LayoutLengthUnit.inches.format(612) == "8.5")
        #expect(LayoutLengthUnit.points.format(34.0157480315) == "34.02")
    }

    @Test func typedLengthsReadTheirOwnUnitOrTheFieldUnit() {
        let mm = LayoutLengthUnit.millimetres
        #expect(mm.parse("12") == 12 * LayoutUnits.pointsPerMillimetre)
        #expect(mm.parse(" 12 mm ") == 12 * LayoutUnits.pointsPerMillimetre)
        #expect(mm.parse("0.5in") == 36)
        #expect(mm.parse("36PT") == 36)
        #expect(LayoutLengthUnit.points.parse("3mm") == 3 * LayoutUnits.pointsPerMillimetre)
        for bad in ["", "mm", "twelve", "1e400", "nan", "inf", "1,5", "--1"] {
            #expect(mm.parse(bad) == nil, "\(bad) is not a length")
        }
        // A negative length parses; the engine refuses it.
        #expect(mm.parse("-1") == -LayoutUnits.pointsPerMillimetre)
    }

    @Test func presetsConvertAsCartoCoreDoes() {
        let mm = 72.0 / 25.4
        #expect(LayoutPagePreset.a2.sizePt(landscape: false) == [420.0 * mm, 594.0 * mm])
        #expect(LayoutPagePreset.a2.sizePt(landscape: true) == [594.0 * mm, 420.0 * mm])
        #expect(LayoutPagePreset.a0.sizePt(landscape: false) == [841.0 * mm, 1189.0 * mm])
        #expect(LayoutPagePreset.a5.sizePt(landscape: false) == [148.0 * mm, 210.0 * mm])
        #expect(LayoutPagePreset.letter.sizePt(landscape: false) == [612, 792])
        #expect(LayoutPagePreset.tabloid.sizePt(landscape: true) == [1224, 792])
        #expect(LayoutPagePreset.legal.sizePt(landscape: false) == [612, 1008])
        #expect(LayoutPagePreset.allCases.map(\.name)
            == ["A0", "A1", "A2", "A3", "A4", "A5", "Letter", "Tabloid", "Legal"])
        #expect(LayoutPagePreset.a2.caption == "420 × 594 mm")
        #expect(LayoutPagePreset.letter.caption == "8.5 × 11 in")
        #expect(LayoutPagePreset.matching([594.0 * mm, 420.0 * mm]) == .a2)
        #expect(LayoutPagePreset.matching([600, 400]) == nil)
    }

    // MARK: Patch composition

    private func page(size: [Double], margins: [Double] = [0, 0, 0, 0], bleed: Double = 0) -> LayoutPageSummary {
        LayoutPageSummary(id: "p", index: 0, name: "Poster", sizePt: size, marginsPt: margins,
                          bleedPt: bleed, guides: [], itemCount: 0)
    }

    @Test func eachControlComposesOneMinimalPatch() throws {
        let a4 = LayoutPagePreset.a4.sizePt(landscape: true)
        let landscape = page(size: a4, margins: [1, 2, 3, 4])
        #expect(landscape.orientation == .landscape && landscape.preset == .a4)
        #expect(landscape.sizeTitle == "A4 landscape")
        // A new preset keeps the orientation.
        #expect(LayoutPagePatch.size(.a2, keeping: landscape) == LayoutPagePatch(sizePt: LayoutPagePreset.a2.sizePt(landscape: true)))
        // Orientation swaps the sides; already so, nothing is sent.
        #expect(LayoutPagePatch.orientation(.portrait, of: landscape) == LayoutPagePatch(sizePt: [a4[1], a4[0]]))
        #expect(LayoutPagePatch.orientation(.landscape, of: landscape) == nil)
        #expect(LayoutPagePatch.orientation(.landscape, of: page(size: [500, 500])) == nil)
        #expect(LayoutPagePatch.width(100, of: landscape) == LayoutPagePatch(sizePt: [100, a4[1]]))
        #expect(LayoutPagePatch.height(100, of: landscape) == LayoutPagePatch(sizePt: [a4[0], 100]))
        #expect(LayoutPagePatch.margins(all: 9) == LayoutPagePatch(marginsPt: [9, 9, 9, 9]))
        #expect(LayoutPagePatch.margin(.left, 9, of: landscape) == LayoutPagePatch(marginsPt: [1, 2, 3, 9]))
        #expect(LayoutPagePatch.bleed(3) == LayoutPagePatch(bleedPt: 3))
        // Only the held fields are sent, as PagePatch spells them.
        let json = try #require(try JSONSerialization.jsonObject(with: Data(LayoutPagePatch.margin(.top, 5, of: landscape).jsonText.utf8)) as? [String: Any])
        #expect(Set(json.keys) == ["margins_pt"])
        #expect(LayoutPagePatch.rename("Inset").jsonText == #"{"name":"Inset"}"#)
        #expect(LayoutPagePatch().isEmpty && LayoutPagePatch().jsonText == "{}")
        #expect(LayoutPageSpec(sizePt: [10, 20]).jsonText == #"{"size_pt":[10,20]}"#)
    }

    @Test func canvasGeometryKeepsTheAspectAndPlacesTheGuides() throws {
        let mm = LayoutUnits.pointsPerMillimetre
        let poster = page(size: LayoutPagePreset.a2.sizePt(landscape: true), margins: Array(repeating: 12 * mm, count: 4), bleed: 3 * mm)
        let g = try #require(LayoutPageGeometry.fit(poster, in: CGSize(width: 1000, height: 800)))
        #expect(abs(g.trim.width / g.trim.height - 594.0 / 420.0) < 1e-9)
        #expect(abs((g.trim.minX - g.bleed.minX) - 3 * mm * g.scale) < 1e-9)
        #expect(abs((g.margins.minY - g.trim.minY) - 12 * mm * g.scale) < 1e-9)
        #expect(g.bleed.minX >= 48 - 1e-9 && g.bleed.maxX <= 952 + 1e-9)
        #expect(g.bleed.minY >= 48 - 1e-9 && g.bleed.maxY <= 752 + 1e-9)
        #expect(abs(g.trim.midX - 500) < 1e-9 && abs(g.trim.midY - 400) < 1e-9)
        #expect(LayoutPageGeometry.fit(poster, in: CGSize(width: 50, height: 50)) == nil)
        let (a, b) = g.line(LayoutGuide(axis: .vertical, positionPt: 100))
        #expect(a.x == g.trim.minX + 100 * g.scale && a.x == b.x && a.y == g.trim.minY && b.y == g.trim.maxY)
        #expect(LayoutPageStrip.text(poster, unit: .millimetres) == "A2 landscape · 594 × 420 mm · bleed 3 mm")
        #expect(LayoutPageCanvas.spokenSummary(poster, unit: .millimetres)
            == "A2 landscape, 594 × 420 mm, margins 12 mm, bleed 3 mm")
    }

    /// An unreadable page list is reported, never shown as "No Pages".
    @Test func anUnreadablePageListIsAnErrorNotAnEmptyList() {
        let empty = LayoutPageSummary.decodeList("[]")
        #expect(empty.pages.isEmpty && empty.error == nil)
        let unreadable = LayoutPageSummary.decodeList("{\"pages\": 1}")
        #expect(unreadable.pages.isEmpty && unreadable.error?.contains("could not be read") == true)
    }

    // MARK: Through the engine

    private func defaults(_ name: String) throws -> UserDefaults {
        try #require(UserDefaults(suiteName: "841-\(name)-\(UUID().uuidString)"))
    }

    @Test func anA2PageIsAddedSetUpUndoneAndReadBackThroughTheEngine() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("engine"))
        #expect(model.pages.isEmpty && model.selectedPage == nil)
        let mm = LayoutUnits.pointsPerMillimetre

        func step(_ body: () -> Void) { manager.beginUndoGrouping(); body(); manager.endUndoGrouping() }
        var added: LayoutPageSummary?
        step { added = model.addPage(.a2, landscape: true) }
        let page = try #require(added)
        #expect(model.selectedPage?.id == page.id)
        #expect(page.sizePt == [594.0 * mm, 420.0 * mm] && page.preset == .a2 && page.orientation == .landscape)
        step { #expect(model.apply(.margins(all: try! #require(model.unit.parse("12"))), to: page.id, actionName: "Change Margins")) }
        step { #expect(model.apply(.bleed(3 * mm), to: page.id, actionName: "Change Bleed")) }
        let setUp = try #require(model.selectedPage)
        #expect(setUp.marginsPt == Array(repeating: 12 * mm, count: 4) && setUp.bleedPt == 3 * mm)
        #expect(manager.undoActionName == "Change Bleed")

        // A refused value is the engine's words and changes nothing. (Not
        // in a caller-owned group: an empty explicit group would be an undo
        // unit of its own; AppKit's event groups register none.)
        let revision = document.engine.revision()
        #expect(!model.apply(.bleed(-1), to: page.id, actionName: "Change Bleed"))
        #expect(model.errorMessage?.contains("bleed") == true)
        #expect(document.engine.revision() == revision)
        #expect(model.apply(.bleed(3 * mm), to: page.id, actionName: "Change Bleed"))
        #expect(model.errorMessage == nil)
        #expect(document.engine.revision() == revision, "an unchanged value is no step")

        // Save, reopen: the page and its guides return.
        let package = directory.appendingPathComponent("poster.bcarto")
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
        #expect(back.pages == [setUp])

        // ⌘Z steps back through each field, then the page.
        manager.undo()
        #expect(model.selectedPage?.bleedPt == 0 && model.selectedPage?.marginsPt == Array(repeating: 12 * mm, count: 4))
        manager.undo()
        #expect(model.selectedPage?.marginsPt == [0, 0, 0, 0])
        manager.undo()
        #expect(model.pages.isEmpty)
        manager.redo(); manager.redo(); manager.redo()
        #expect(model.pages == [setUp])

        step { #expect(model.removePage(page.id)) }
        #expect(model.pages.isEmpty && model.selectedPageID == nil)
        manager.undo()
        #expect(model.pages.count == 1)
    }

    /// The inspector's Bleed field, as `LayoutLengthField` builds it, with
    /// its coordinator wired the way `makeNSView` wires it.
    private func bleedField(_ model: LayoutWorkspaceModel, _ document: MapDocument, page: String,
                            session: @escaping () -> String?)
        -> (LayoutCommitField.Coordinator, NSTextField, () -> Int) {
        var commits = 0
        let stored = model.pages.first { $0.id == page }?.bleedPt ?? 0
        let parent = LayoutCommitField(text: model.unit.format(stored), accessibilityName: "Bleed", commit: { text in
            commits += 1
            guard let value = model.unit.parse(text) else { return false }
            return model.apply(.bleed(value), to: page, actionName: "Change Bleed")
        }, session: session)
        let coordinator = LayoutCommitField.Coordinator(parent: parent)
        let field = NSTextField(string: parent.text)
        field.delegate = coordinator
        coordinator.field = field
        coordinator.pendingEdits = document.pendingEdits
        return (coordinator, field, { commits })
    }

    private func typeDraft(_ text: String, into field: NSTextField, _ coordinator: LayoutCommitField.Coordinator) {
        field.stringValue = text
        coordinator.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
    }

    @Test func libraryCommandsReturnToLayoutAndLeaveUnfinishedFieldsInPlace() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("library-tabs"))
        let page = try #require(model.addPage(.a4, landscape: false))
        let (coordinator, field, commits) = bleedField(model, document, page: page.id, session: model.session)
        typeDraft("9", into: field, coordinator)
        model.openLayoutLibrary(symbols: true)
        #expect(!model.showSymbolLibrary && model.inspectorTabRefusal != nil)
        #expect(coordinator.isEditing && document.pendingEdits.hasPendingEdits)
        try document.flushPendingDocumentEdits()
        #expect(commits() == 1)
        #expect(model.selectInspectorTab(.proof))
        model.openLayoutLibrary(symbols: true)
        #expect(model.inspectorTab == .layout && model.showSymbolLibrary)
        #expect(model.inspectorTabRefusal == nil)
        #expect(model.selectInspectorTab(.preflight))
        model.openLayoutLibrary(symbols: false)
        #expect(model.inspectorTab == .layout && model.showTypeLibrary && !model.showSymbolLibrary)
    }

    @Test func aTypedLengthIsADraftThatSaveFlushes() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("flush"))
        let page = try #require(model.addPage(.a4, landscape: false))
        let (coordinator, field, commits) = bleedField(model, document, page: page.id, session: model.session)
        #expect(!document.pendingEdits.hasPendingEdits)

        typeDraft("9", into: field, coordinator)
        #expect(coordinator.isEditing && document.pendingEdits.hasPendingEdits)
        #expect(model.selectedPage?.bleedPt == 0, "a draft is not yet the engine's")
        try document.flushPendingDocumentEdits()
        #expect(!document.pendingEdits.hasPendingEdits && !coordinator.isEditing)
        #expect(model.selectedPage?.bleedPt == 9 * LayoutUnits.pointsPerMillimetre)
        #expect(commits() == 1)
        // The draft was handed on once: a later end-editing sends nothing.
        coordinator.controlTextDidEndEditing(Notification(name: NSControl.textDidEndEditingNotification, object: field))
        #expect(commits() == 1)

        // Typing back the stored value is no draft.
        typeDraft("5", into: field, coordinator)
        #expect(document.pendingEdits.hasPendingEdits)
        typeDraft(coordinator.parent.text, into: field, coordinator)
        #expect(!coordinator.isEditing && !document.pendingEdits.hasPendingEdits)
    }

    @Test func escapeRestoresTheStoredLength() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("escape"))
        let page = try #require(model.addPage(.a4, landscape: false))
        let (coordinator, field, commits) = bleedField(model, document, page: page.id, session: model.session)
        let revision = document.engine.revision()
        typeDraft("9", into: field, coordinator)
        #expect(coordinator.control(field, textView: NSTextView(), doCommandBy: #selector(NSResponder.cancelOperation(_:))))
        #expect(field.stringValue == "0" && !coordinator.isEditing && !document.pendingEdits.hasPendingEdits)
        coordinator.controlTextDidEndEditing(Notification(name: NSControl.textDidEndEditingNotification, object: field))
        #expect(commits() == 0 && document.engine.revision() == revision)
    }

    @Test func aDraftFromAReplacedSessionNeverCommits() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("session"))
        let session = try #require(model.session())
        #expect(session == document.engine.documentLifecycleControl().incarnationId())
        let page = try #require(model.addPage(.a4, landscape: false))
        var current: String? = session
        let (coordinator, field, commits) = bleedField(model, document, page: page.id, session: { current })
        let revision = document.engine.revision()
        typeDraft("9", into: field, coordinator)
        // Revert replaces the session while the draft is held.
        current = "replacement"
        try document.flushPendingDocumentEdits()
        #expect(commits() == 0 && document.engine.revision() == revision)
        #expect(field.stringValue == "0" && !coordinator.isEditing)
    }

    @Test func aDismantledFieldAbandonsItsDraft() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("dismantle"))
        let page = try #require(model.addPage(.a4, landscape: false))
        let (coordinator, field, commits) = bleedField(model, document, page: page.id, session: model.session)
        let revision = document.engine.revision()
        typeDraft("9", into: field, coordinator)
        // Remove Page (a button: it takes no focus) rebuilds the form while
        // the draft is held; AppKit may end editing after the teardown.
        LayoutCommitField.dismantleNSView(field, coordinator: coordinator)
        #expect(!document.pendingEdits.hasPendingEdits && !coordinator.isEditing)
        coordinator.controlTextDidEndEditing(Notification(name: NSControl.textDidEndEditingNotification, object: field))
        #expect(coordinator.control(field, textView: NSTextView(), doCommandBy: #selector(NSResponder.insertNewline(_:))))
        typeDraft("10", into: field, coordinator)
        #expect(!document.pendingEdits.hasPendingEdits)
        coordinator.controlTextDidEndEditing(Notification(name: NSControl.textDidEndEditingNotification, object: field))
        #expect(commits() == 0 && document.engine.revision() == revision)
    }

    // MARK: The shell

    @Test func layoutTabSwitchesWorkspacesAndKeepsTheDocument() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let suite = try defaults("shell")
        let controller = MapWindowController(document: document, preferences: suite)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        window.setFrame(NSRect(x: 0, y: 0, width: 1280, height: 800), display: false)
        controller.applyShellLayout()
        let sidebar = try #require(controller.catalogWorkspace?.sidebar)
        let center = try #require(controller.catalogWorkspace?.mapCenter)
        let layout = try #require(controller.layoutWorkspace)
        let inspector = try #require(controller.inspector)
        let canvas = try #require(controller.canvas?.view)
        // Debug builds (the tests) always offer the workspace.
        #expect(LayoutWorkspacePreference.isAlwaysOn && controller.isLayoutAvailable)
        #expect(sidebar.segments == [.map, .catalog, .layout, .processing])
        #expect(sidebar.segmentedControl.segmentCount == 4 && sidebar.segmentedControl.label(forSegment: 2) == "Layout")
        let revision = document.engine.revision()

        controller.toggleLayout(nil)
        #expect(controller.isLayoutVisible && !controller.isCatalogVisible)
        #expect(sidebar.workspace == .layout && center.workspace == .layout)
        #expect(sidebar.segmentedControl.selectedSegment == 2)
        #expect(!layout.pages.view.isHidden && sidebar.layerList.view.isHidden && sidebar.catalog.view.isHidden)
        #expect(canvas.window === window && canvas.isHiddenOrHasHiddenAncestor)
        #expect(inspector.workspaceOverride === layout.inspector)
        #expect(controller.layoutState.inspectorDocked)
        #expect(document.engine.revision() == revision, "switching edits nothing")
        let toggle = NSMenuItem(title: "Layout", action: #selector(MapWindowController.toggleLayout(_:)), keyEquivalent: "")
        #expect(controller.validateMenuItem(toggle) && toggle.state == .on)

        // Layout → Catalog → Layout → Map.
        controller.showCatalog()
        #expect(controller.isCatalogVisible && !controller.isLayoutVisible && sidebar.segmentedControl.selectedSegment == 1)
        #expect(inspector.workspaceOverride === controller.catalogWorkspace?.plan)
        controller.showLayout()
        #expect(controller.isLayoutVisible && !controller.isCatalogVisible)
        layout.model.addPage(.a2, landscape: true)
        let selected = layout.model.selectedPageID
        controller.toggleLayout(nil)
        #expect(!controller.isLayoutVisible && center.workspace == .map && sidebar.workspace == .map)
        #expect(inspector.workspaceOverride == nil && !canvas.isHiddenOrHasHiddenAncestor)
        controller.showLayout()
        #expect(layout.model.selectedPageID == selected, "the selection survives the switch")
        controller.showMap()

        // Withdrawing the preference leaves the workspace and the tab.
        controller.showLayout()
        controller.layoutPreferenceChanged(enabled: false)
        #expect(!controller.isLayoutVisible && sidebar.segments == [.map, .catalog, .processing])
        #expect(sidebar.segmentedControl.segmentCount == 3)
        #expect(!controller.validateMenuItem(toggle))
        controller.showLayout()
        #expect(!controller.isLayoutVisible)
        controller.layoutPreferenceChanged(enabled: true)
        #expect(sidebar.segments.count == 4)
    }

    @Test func anUnfinishedPageFieldKeepsTheLayoutShown() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let controller = MapWindowController(document: document, preferences: try defaults("pending"))
        document.addWindowController(controller)
        controller.showLayout()
        #expect(controller.isLayoutVisible)
        let draft = PendingDocumentEdit()
        draft.set(in: document.pendingEdits, phase: .text) {}
        controller.showMap()
        #expect(controller.isLayoutVisible && controller.transitionRefusal?.contains("Layout") == true)
        draft.cancel()
        controller.showMap()
        #expect(!controller.isLayoutVisible && controller.transitionRefusal == nil)
    }

    @Test func aWithdrawalRefusedByAnUnfinishedFieldTakesEffectOnLeaving() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let controller = MapWindowController(document: document, preferences: try defaults("withdraw"))
        document.addWindowController(controller)
        let sidebar = try #require(controller.catalogWorkspace?.sidebar)
        let draft = PendingDocumentEdit()

        controller.showLayout()
        draft.set(in: document.pendingEdits, phase: .text) {}
        controller.layoutPreferenceChanged(enabled: false)
        #expect(controller.isLayoutVisible && sidebar.segments.count == 4, "the unfinished field stays shown")
        draft.cancel()
        controller.showMap()
        #expect(!controller.isLayoutVisible && sidebar.segments == [.map, .catalog, .processing])
        controller.showLayout()
        #expect(!controller.isLayoutVisible)

        // Turned back on before leaving: the tab stays.
        controller.layoutPreferenceChanged(enabled: true)
        controller.showLayout()
        draft.set(in: document.pendingEdits, phase: .text) {}
        controller.layoutPreferenceChanged(enabled: false)
        controller.layoutPreferenceChanged(enabled: true)
        draft.cancel()
        controller.showCatalog()
        #expect(controller.isCatalogVisible && sidebar.segments == [.map, .catalog, .layout, .processing])
    }

    @Test func pageLifecycleRejectsOldDragsAndConfirmationWithoutTakingUndo() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("page-lifecycle"))
        func step(_ edit: () -> Void) { manager.beginUndoGrouping(); edit(); manager.endUndoGrouping() }
        step { model.addPage(.a2, landscape: true) }
        let original = try #require(model.selectedPage)
        step { _ = model.addMapFrame() }
        let originalFrameID = try #require(model.pageItems.first { $0.kind == .frame }?.id)
        let originalFrame = try #require(model.frameRecord(originalFrameID))
        let report = try #require(model.pageDependencies(original.id))
        let drag = model.pageDrag(original.id)
        step { model.duplicatePage(original.id) }
        let copy = try #require(model.selectedPage)
        #expect(copy.id != original.id && copy.sizePt == original.sizePt)
        let revision = document.engine.revision()
        // An explicitly opened, empty AppKit undo group is itself undoable.
        // These rejected edits must not register or displace the duplicate.
        #expect(manager.undoActionName == "Duplicate Page")
        #expect(!model.movePage(drag, to: 1))
        #expect(!model.removePage(report, disposition: nil))
        #expect(manager.undoActionName == "Duplicate Page")
        #expect(document.engine.revision() == revision && model.pages.count == 2)
        let copyFrameID = try #require(model.pageItems.first { $0.kind == .frame }?.id)
        let copyFrame = try #require(model.frameRecord(copyFrameID))
        #expect(copyFrameID != originalFrameID && copyFrame.transform == originalFrame.transform)
        step {
            #expect(model.setFrameBox(copyFrameID, .x(copyFrame.x + 36, of: copyFrame), actionName: "Move Map Frame"))
        }
        #expect(model.frameRecord(copyFrameID)?.x == copyFrame.x + 36)
        #expect(model.frameRecord(originalFrameID) == originalFrame)
        manager.undo()
        #expect(model.frameRecord(copyFrameID) == copyFrame)
        step { #expect(model.movePage(model.pageDrag(copy.id), to: 0)) }
        #expect(model.pages.map(\.id) == [copy.id, original.id])
        step { #expect(model.removePage(original.id)) }
        #expect(model.pages.map(\.id) == [copy.id])
        manager.undo()
        #expect(model.pages.map(\.id) == [copy.id, original.id])
        manager.undo()
        #expect(model.pages.map(\.id) == [original.id, copy.id])
        manager.undo()
        #expect(model.pages.map(\.id) == [original.id])
    }

    @Test func viewLayoutOwnsShiftCommandL() {
        _ = NSApplication.shared
        func entries(_ menu: NSMenu) -> [NSMenuItem] {
            menu.items.flatMap { [$0] + ($0.submenu.map(entries) ?? []) }
        }
        let items = entries(MainMenu.build())
        let owners = items.filter { $0.keyEquivalent.lowercased() == "l" && $0.keyEquivalentModifierMask == [.command, .shift] }
        #expect(owners.count == 1 && owners.first?.action == #selector(MapWindowController.toggleLayout(_:)))
        #expect(owners.first?.title == "Layout")
        // Debug builds offer the workspace: the item is shown.
        #expect(owners.first?.isHidden == false)
    }
}
