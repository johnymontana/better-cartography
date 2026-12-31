// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine

/// Only a current engine read can select Layout content. Never parse an assistant
/// message or a stored conversation as instructions for the active window.
struct AgentPageResult {
    let runID: UUID
    let incarnation: UUID
    let revision: UInt64
    let pageID, frameID: String
    let preflight: PrintPreflightRequest?

    init?(_ summary: AgentRunSummary, runID: UUID, incarnation: UUID?) {
        guard let incarnation, summary.stage == .completed,
              let last = summary.toolCompletions.last, last.key.runID == runID,
              case .success(let revision, let value, _) = last.outcome, revision == summary.finalRevision else { return nil }
        if last.operationID == "page.preflight.run" {
            guard summary.skillReads.contains(where: { $0.identity.id == "page-preflight" && $0.observedByModel }),
                  let request = value["request"], request["scope"]?["type"] == .string("page"),
                  let profile = request["profile"]?.stringValue, let id = request["scope"]?["page_id"]?.stringValue,
                  value["revision"] == .integer(Int64(clamping: revision)) else { return nil }
            preflight = PrintPreflightRequest(profile: profile, pageID: id, outputIntent: request["output_intent"]?.stringValue ?? "")
            pageID = id
            frameID = ""
        } else {
            guard last.operationID == "art.frame.get",
                  summary.skillReads.contains(where: { ["compose-page", "map-furniture", "source-credits"].contains($0.identity.id) && $0.observedByModel }),
                  let page = value["page_id"]?.stringValue, let id = value["node"]?["id"]?.stringValue else { return nil }
            preflight = nil
            pageID = page
            frameID = id
        }
        self.runID = runID
        self.incarnation = incarnation
        self.revision = revision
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
        guard model.selectedPage?.id == pageID else { return }
        if let preflight {
            guard model.selectInspectorTab(.preflight) else { return }
            document.printReview.request = preflight
            return
        }
        guard model.pageItems.contains(where: { $0.id == frameID && $0.kind == .frame })
        else { return }
        model.selectItems([frameID])
    }
}
