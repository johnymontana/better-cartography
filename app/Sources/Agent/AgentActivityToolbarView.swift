// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The same per-map Chat model used by the retained Assistant inspector.
@MainActor
struct AgentActivityToolbarView: View {
    // AppKit can retain the toolbar item beyond the life of its window.
    private weak var document: MapDocument?
    private let onShow: () -> Void

    private let onActivity: () -> Void

    init(document: MapDocument, onShow: @escaping () -> Void, onActivity: @escaping () -> Void = {}) {
        self.document = document
        self.onShow = onShow
        self.onActivity = onActivity
    }

    var body: some View {
        if let document { content(for: document) }
    }

    private func content(for document: MapDocument) -> some View {
        let activity = AgentActivityPresentation(document: document)
        let jobs = document.studioActivity
        let warning = jobs.recent.contains(where: \.needsReview)
        return HStack(spacing: 4) {
            if activity.kind == .idle, let job = jobs.active.first {
                let single = jobs.active.count == 1
                let preview = jobs.hasPreview(job)
                let title = single ? (preview ? "Review" : job.category) : "\(jobs.active.count) jobs"
                let stop: (() -> Void)? = single && job.canStop ? { _ = jobs.stop(job) } : nil
                let stopLabel = job.operation == NetworkJobPresentation.operationID
                    ? (job.network ? "Cancel Download" : "Cancel Import") : "Stop " + job.title
                CartoActivityPill(title: title, detail: single ? job.title + " · " + job.detail : "Show all activity",
                    systemImage: "checkmark.circle", progress: single ? job.fraction : nil, isBusy: !preview || !single,
                    onShow: onActivity, onStop: stop,
                    showAccessibilityLabel: single ? job.category + " job: " + job.title : "Show \(title)",
                    stopAccessibilityLabel: preview ? "Discard " + job.title : stopLabel,
                    showHelp: "Show Activity", stopHelp: (preview ? "Discard " : "Request Stop for ") + job.title)
                    .frame(width: single ? 147 : 102)
                icon("sparkles", title: "Show Assistant", action: onShow)
            } else if activity.kind == .idle && warning {
                CartoActivityPill(title: "Review", detail: "A job needs attention",
                    systemImage: "exclamationmark.triangle", onShow: onActivity,
                    showAccessibilityLabel: "Show Activity", showHelp: "Check recent job results")
                    .frame(width: 104)
                icon("sparkles", title: "Show Assistant", action: onShow)
            } else {
                assistantPill(activity)
                icon(warning ? "exclamationmark.triangle" : jobs.active.isEmpty ? "clock" : "waveform.path.ecg",
                     title: "Show Activity", action: onActivity)
                    .accessibilityValue("\(jobs.active.count) active, \(jobs.recent.filter(\.needsReview).count) need review")
            }
        }
        .frame(height: 32)
    }

    private func icon(_ image: String, title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: image).frame(width: 26, height: 26).contentShape(Rectangle())
        }
        .buttonStyle(.plain).help(title).accessibilityLabel(title)
    }

    @ViewBuilder
    private func assistantPill(_ activity: AgentActivityPresentation) -> some View {
        let status = AgentChatModel.bounded(activity.spokenStatus)
        let stopAction: (() -> Void)? = activity.showsStop ? { stop() } : nil
        CartoActivityPill(title: activity.title, detail: status,
                         systemImage: activity.systemImage, progress: activity.progress, isBusy: activity.isBusy,
                         onShow: onShow, onStop: stopAction,
                         showAccessibilityLabel: "Show Assistant", stopAccessibilityLabel: "Stop Assistant",
                         isStopEnabled: activity.canStop)
            .frame(minWidth: activity.kind == .idle ? 94 : 150,
                   idealWidth: activity.kind == .idle ? 94 : 190,
                   maxWidth: activity.kind == .idle ? 94 : 221)
            .frame(height: 32)
    }

    private func stop() {
        // Recheck the live owner as well as the rendered enablement. A retained
        // disabled action cannot issue Stop or target the current/key window.
        guard let model = document?.chatModel, model.canStop else { return }
        model.stop()
    }
}
