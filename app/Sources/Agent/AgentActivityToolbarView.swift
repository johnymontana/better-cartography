// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The same per-map Chat model used by the retained Assistant inspector.
@MainActor
struct AgentActivityToolbarView: View {
    let document: MapDocument
    private let onShow: () -> Void

    init(document: MapDocument, onShow: @escaping () -> Void) {
        self.document = document
        self.onShow = onShow
    }

    var body: some View {
        let activity = AgentActivityPresentation(document: document)
        // #336: a catalog download shows here while the assistant is idle,
        // labelled as a network job, never as Assistant activity.
        if activity.kind == .idle, let live = document.catalogJobs.live,
           let job = NetworkJobPresentation(record: live, stages: []) {
            CartoActivityPill(title: job.title, detail: "Network · " + job.detail, systemImage: job.systemImage,
                              progress: job.progress, isBusy: true, onShow: onShow,
                              onStop: { document.catalogJobs.cancel() },
                              showAccessibilityLabel: "Network job: " + job.title,
                              stopAccessibilityLabel: "Cancel Download", isStopEnabled: job.canCancel,
                              showHelp: "Network job, not the assistant",
                              stopHelp: "Cancel Download. Nothing is added to the map.")
                .frame(minWidth: 150, idealWidth: 220, maxWidth: 260)
                .frame(height: 32)
        } else {
            assistantPill(activity)
        }
    }

    @ViewBuilder
    private func assistantPill(_ activity: AgentActivityPresentation) -> some View {
        let status = AgentChatModel.bounded(activity.title == activity.detail ? activity.title : "\(activity.title). \(activity.detail)")
        let stopAction: (() -> Void)? = activity.showsStop ? { stop() } : nil
        CartoActivityPill(title: activity.title, detail: status,
                         systemImage: activity.systemImage, progress: activity.progress, isBusy: activity.isBusy,
                         onShow: onShow, onStop: stopAction,
                         showAccessibilityLabel: "Show Assistant", stopAccessibilityLabel: "Stop Assistant",
                         isStopEnabled: activity.canStop)
            .frame(minWidth: activity.kind == .idle ? 94 : 150,
                   idealWidth: activity.kind == .idle ? 94 : 220,
                   maxWidth: activity.kind == .idle ? 94 : 260)
            .frame(height: 32)
            .onAppear { document.catalogJobs.attach() }
    }

    private func stop() {
        // Recheck the live owner as well as the rendered enablement. A retained
        // disabled action cannot issue Stop or target the current/key window.
        let model = document.chatModel
        guard model.canStop else { return }
        model.stop()
    }
}
