// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct TerrainWorkspaceTests {
    @Test func switchingRecipesAndDraftingGoalsNeverCommits() throws {
        _ = NSApplication.shared
        let suite = "760-geoprocessing-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let document = MapDocument()
        defer { document.close() }
        let controller = MapWindowController(document: document, preferences: defaults)
        let workspace = try #require(controller.processingWorkspace)
        let revision = document.engine.revision()
        controller.toggleProcessing(nil)
        #expect(controller.isProcessingVisible)
        #expect(controller.catalogWorkspace?.sidebar?.workspace == .processing)
        #expect(controller.inspector?.workspaceOverride === workspace.results)
        #expect(workspace.recipe == .surface)
        workspace.goal = "Generate Contours"
        workspace.draftGoal()
        #expect(workspace.recipe == .contours)
        #expect(workspace.sourceID == nil)
        workspace.goal = "Generate Contours and compute viewshed"
        workspace.draftGoal()
        #expect(workspace.goalFeedback?.contains("No available recipe") == true)
        #expect(workspace.recipe == .contours)
        workspace.goal = "Extract Vector"
        workspace.draftGoal()
        #expect(workspace.recipe == .extract)
        #expect(!workspace.derived.canEstimate)
        workspace.goal = "Check and Repair Geometry"
        workspace.draftGoal()
        #expect(workspace.recipe == .repair && workspace.derived.repairMode)
        workspace.goal = "Prepare Vector Layer"
        workspace.draftGoal()
        #expect(workspace.recipe == .vectorTools && workspace.derived.processMode)
        let loading = workspace.derived.listing.isLoading
        let request = workspace.intake.request
        controller.showCatalog()
        #expect(controller.isCatalogVisible && !workspace.active && workspace.mounted)
        #expect(workspace.derived.listing.isLoading == loading)
        controller.showProcessing()
        #expect(workspace.active && workspace.intake.request === request)
        #expect(workspace.derived.listing.isLoading == loading)
        #expect(workspace.goal == "Prepare Vector Layer" && workspace.derived.processMode)
        controller.showMap()
        #expect(controller.inspector?.workspaceOverride == nil)
        #expect(document.engine.revision() == revision)
    }
}
