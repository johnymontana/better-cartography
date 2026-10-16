import Foundation
import Testing
@testable import CartographyConcept

@Suite struct CompactLayoutTests {
    @Test(arguments: [899.0, 900, 901, 1099, 1100, 1101])
    func exactThresholds(width: Double) {
        let state = ConceptLayout.resolve(windowWidth: width, inspectorRequested: true,
                                          sidebarRequested: true, pendingInspectorEdit: false)
        #expect(state.inspectorDocked == (width >= 1100))
        #expect(state.sidebarDocked == (width >= 900))
        #expect(state.compactAssistant == (width < 1100))
        let hidden = ConceptLayout.resolve(windowWidth: width, inspectorRequested: false,
                                           sidebarRequested: false, pendingInspectorEdit: false)
        #expect(!hidden.inspectorDocked && !hidden.sidebarDocked)
    }

    @Test func sizeParsingAndDemoPrecedence() throws {
        for width in [800, 900, 1100] {
            let options = try ConceptLaunchOptions(arguments: ["concept", "--demo", "compact-\(width)"])
            #expect(options.windowSize == CGSize(width: width, height: 500))
        }
        #expect(try ConceptLaunchOptions(arguments: ["concept"]).windowSize == nil)
        #expect(try ConceptLaunchOptions(arguments: ["--size", "700x300"]).windowSize == CGSize(width: 800, height: 500))
        #expect(try ConceptLaunchOptions(arguments: ["--demo", "compact-800", "--size", "1280x800"]).windowSize == CGSize(width: 1280, height: 800))
        for bad in ["", "800", "800x", "x500", "800x500x1", "-1x500", "0x500", "nanx500", "infx500"] {
            #expect(throws: ConceptLaunchOptions.ArgumentError.self) { try ConceptLaunchOptions(arguments: ["--size", bad]) }
        }
        #expect(throws: ConceptLaunchOptions.ArgumentError.self) { try ConceptLaunchOptions(arguments: ["--size"]) }
        #expect(throws: ConceptLaunchOptions.ArgumentError.self) { try ConceptLaunchOptions(arguments: ["--size", "800x500", "--size", "900x500"]) }
    }

    @MainActor @Test func pendingDraftSurvivesResizeHideAndEscape() {
        let model = ConceptModel(arguments: ["concept", "--demo", "compact-edit"])
        model.pendingInspectorEdit = "invalid 3..5 pt — preserve exactly"
        let draft = model.pendingInspectorEdit
        let state = model.state
        let selection = model.selection
        for width in [1100.0, 900, 800, 1100] {
            model.windowWidth = width
            model.reconcilePanels()
            model.toggleInspector()
            model.dismissTransient()
            #expect(model.layout.inspectorDocked)
            #expect(model.layout.sidebarDocked == (width >= 1100))
            #expect(model.pendingInspectorEdit == draft)
            #expect(model.state == state && model.selection == selection)
            #expect(!model.canUndo)
        }
        model.finishInspectorEdit(discard: false)
        #expect(model.pendingInspectorEdit == nil)
        model.beginInspectorEdit()
        model.finishInspectorEdit(discard: true)
        #expect(model.pendingInspectorEdit == nil && model.state == state)
    }

    @MainActor @Test func overlaysAndEscapePreservePendingProposal() {
        let model = ConceptModel(arguments: ["concept", "--demo", "compact-800"])
        let proposalID = model.proposal?.id
        let state = model.state
        model.toggleInspector()
        #expect(model.panelOverlay == .inspector)
        model.toggleSidebar()
        #expect(model.panelOverlay == .sidebar)
        #expect(model.dismissTransient())
        #expect(model.panelOverlay == nil && !model.cardHidden)
        #expect(model.dismissTransient())
        #expect(model.cardHidden && model.proposal?.id == proposalID)
        #expect(model.state == state && !model.canUndo)
        let question = ConceptModel(arguments: ["concept", "--demo", "question"])
        #expect(question.dismissTransient())
        if case .question = question.phase {} else { Issue.record("Escape must leave permission pending") }
        let busy = ConceptModel(arguments: ["concept", "--demo", "thinking"])
        #expect(busy.dismissTransient() && busy.isBusy)
    }

    @MainActor @Test func dockingTransitionsRetireTemporaryOverlay() {
        let model = ConceptModel(arguments: ["concept", "--demo", "compact-edit"])
        model.windowWidth = 1100
        model.reconcilePanels()
        model.toggleSidebar()
        #expect(!model.showSidebar && model.panelOverlay == nil)
        model.toggleSidebar()
        #expect(model.layout.sidebarDocked && model.panelOverlay == nil)
        #expect(!model.dismissTransient(), "An invisible overlay must not consume Escape")
        model.windowWidth = 900
        model.reconcilePanels()
        model.toggleSidebar()
        #expect(model.panelOverlay == .sidebar && !model.layout.sidebarDocked)
        model.finishInspectorEdit(discard: true)
        #expect(model.layout.sidebarDocked && model.panelOverlay == nil)
        #expect(!model.dismissTransient())
    }
}
