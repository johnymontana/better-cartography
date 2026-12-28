// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine

/// Only a current engine read can select a frame. Never parse an assistant
/// message or a stored conversation as instructions for the active window.
struct AgentPageResult {
    let runID: UUID
    let incarnation: UUID
    let revision: UInt64
    let pageID, frameID: String

    init?(_ summary: AgentRunSummary, runID: UUID, incarnation: UUID?) {
        guard let incarnation, summary.stage == .completed,
              summary.skillReads.contains(where: { ["compose-page", "map-furniture", "source-credits"].contains($0.identity.id) && $0.observedByModel }),
              let last = summary.toolCompletions.last, last.key.runID == runID, last.operationID == "art.frame.get",
              case .success(let revision, let frame, _) = last.outcome, revision == summary.finalRevision,
              let page = frame["page_id"]?.stringValue, let id = frame["node"]?["id"]?.stringValue else { return nil }
        self.runID = runID
        self.incarnation = incarnation
        self.revision = revision
        pageID = page
        frameID = id
    }

    @MainActor func isCurrent(_ document: MapDocument) -> Bool {
        let owner = document.engine.documentLifecycleControl()
        return !owner.isClosed() && UUID(uuidString: owner.incarnationId()) == incarnation &&
            UInt64(clamping: document.state.revision) == revision
    }

    @MainActor func open(_ document: MapDocument) {
        guard isCurrent(document), let controller = document.windowForSheet?.windowController as? MapWindowController,
              controller.isLayoutAvailable else { return }
        controller.showLayout()
        guard controller.isLayoutVisible, let model = controller.layoutWorkspace?.model,
              isCurrent(document), model.pages.contains(where: { $0.id == pageID }) else { return }
        model.select(pageID)
        guard model.selectedPage?.id == pageID, model.pageItems.contains(where: { $0.id == frameID && $0.kind == .frame })
        else { return }
        model.selectItems([frameID])
    }
}
