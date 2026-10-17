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
        let status = AgentChatModel.bounded(activity.title == activity.detail ? activity.title : "\(activity.title). \(activity.detail)")
        let stopAction: (() -> Void)? = activity.showsStop ? { stop() } : nil
        CartoActivityPill(title: activity.title, detail: status,
                         systemImage: activity.systemImage, progress: activity.progress, isBusy: activity.isBusy,
                         onShow: onShow, onStop: stopAction,
                         showAccessibilityLabel: "Show Assistant", stopAccessibilityLabel: "Stop Assistant",
                         isStopEnabled: activity.canStop)
            .frame(minWidth: 150, idealWidth: 220, maxWidth: 260)
            .frame(height: 32)
    }

    private func stop() {
        // Recheck the live owner as well as the rendered enablement. A retained
        // disabled action cannot issue Stop or target the current/key window.
        let model = document.chatModel
        guard model.canStop else { return }
        model.stop()
    }
}
