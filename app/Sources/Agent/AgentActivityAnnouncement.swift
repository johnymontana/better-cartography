// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Observation
import SwiftUI

/// A deterministic UI throttle, independent of run progress and Stop admission.
@MainActor
struct AgentActivityAnnouncementGate {
    private struct Key: Equatable {
        let kind: AgentActivityPresentation.Kind
        let title: String
        let canStop: Bool
        init(_ value: AgentActivityPresentation) {
            kind = value.kind; title = value.title; canStop = value.canStop
        }
    }
    private let minimumInterval: TimeInterval
    private var lastTime: TimeInterval?
    private var emitted: Key?
    private var offered: Key?
    private var pending: AgentActivityPresentation?

    init(minimumInterval: TimeInterval = 2) {
        self.minimumInterval = minimumInterval.isFinite ? max(0, minimumInterval) : 2
    }
    mutating func offer(_ presentation: AgentActivityPresentation, at now: TimeInterval) -> String? {
        guard now.isFinite else { return nil }
        let key = Key(presentation)
        if key == offered {
            // Keep the latest truthful detail without treating token/progress
            // churn as another transition or postponing the pending deadline.
            if pending != nil { pending = presentation }
            return takePending(at: now)
        }
        offered = key
        pending = key == emitted ? nil : presentation
        return takePending(at: now)
    }
    mutating func takePending(at now: TimeInterval) -> String? {
        guard now.isFinite, let pending, lastTime.map({ now - $0 >= minimumInterval }) ?? true else { return nil }
        self.pending = nil; emitted = Key(pending); lastTime = now
        return String((pending.title == pending.detail ? pending.title : "\(pending.title). \(pending.detail)").prefix(512))
    }
    mutating func reset() {
        lastTime = nil; emitted = nil; offered = nil; pending = nil
    }
}

/// Retained by the existing ShowAssistant toolbar item. Only this native sink
/// posts announcements; the SwiftUI view and the throttle own no run state.
@MainActor
final class AgentActivityToolbarHost: NSHostingView<AgentActivityToolbarView> {
    private weak var owner: MapDocument?
    private var incarnation: String?
    private var observation = UUID()
    private var pending: Task<Void, Never>?
    private var gate = AgentActivityAnnouncementGate()
    private var observingResults = false
    private var lastResult: StudioJob?

    func bind(to document: MapDocument) {
        owner = document
        incarnation = document.engine.documentLifecycleControl().incarnationId()
        setContentHuggingPriority(.defaultLow, for: .horizontal)
        setContentCompressionResistancePriority(.required, for: .horizontal)
        widthAnchor.constraint(greaterThanOrEqualToConstant: 94).isActive = true
        widthAnchor.constraint(lessThanOrEqualToConstant: 260).isActive = true
        heightAnchor.constraint(equalToConstant: 32).isActive = true
    }
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        NotificationCenter.default.removeObserver(self)
        reset()
        guard let window else { return }
        for name in [NSWindow.willCloseNotification, NSWindow.didResignKeyNotification,
                     NSWindow.didMiniaturizeNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(windowUnavailable(_:)), name: name, object: window)
        }
        NotificationCenter.default.addObserver(self, selector: #selector(windowAvailable(_:)), name: NSWindow.didBecomeKeyNotification, object: window)
        observe()
    }
    override func viewDidHide() {
        super.viewDidHide(); reset()
    }
    override func viewDidUnhide() {
        super.viewDidUnhide(); observe()
    }
    private func reset() {
        observation = UUID(); pending?.cancel(); pending = nil; gate.reset()
        observingResults = false
        lastResult = nil
    }
    @objc private func windowUnavailable(_ note: Notification) {
        reset()
        // Closing permanently detaches this sink. Resigning key may be followed
        // by becoming key again, at which point only the current state is read.
        if note.name == NSWindow.willCloseNotification { owner = nil }
    }
    @objc private func windowAvailable(_ note: Notification) { reset(); observe() }

    private func observe() {
        guard let owner, window != nil else { return }
        let token = observation
        let refresh: @MainActor @Sendable () -> Void = { [weak self] in
            guard let self, token == self.observation else { return }
            self.observe()
        }
        var latest: StudioJob?
        let activity = withObservationTracking {
            latest = owner.studioActivity.recent.first { $0.kind != .terrainRender || $0.needsReview }
            _ = owner.state.refreshGeneration
            _ = owner.chatModel.documentName
            return AgentActivityPresentation(document: owner)
        } onChange: {
            Task { @MainActor in refresh() }
        }
        // Lifecycle validation stays outside rendering, and retires queued speech
        // even when a Revert preserves the map UUID and visible activity text.
        let lifecycle = owner.engine.documentLifecycleControl()
        guard !lifecycle.isClosed() else { reset(); return }
        if incarnation != lifecycle.incarnationId() {
            pending?.cancel(); pending = nil; gate.reset(); incarnation = lifecycle.incarnationId()
            observingResults = false
        }
        guard let window, window.isVisible, window.isKeyWindow, !isHiddenOrHasHiddenAncestor else {
            pending?.cancel(); pending = nil; gate.reset(); return
        }
        // Ignore background history on bind, reactivation and Revert.
        if observingResults, let latest, latest != lastResult {
            announce("\(latest.title). \(latest.detail)")
        }
        lastResult = latest
        observingResults = true
        if let text = gate.offer(activity, at: ProcessInfo.processInfo.systemUptime),
           activity.kind != .idle || owner.studioActivity.active.isEmpty { announce(text) }
        // Detail/token churn must not postpone an already scheduled transition.
        guard pending == nil else { return }
        pending = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            guard let self, token == observation else { return }
            pending = nil
            guard let window = self.window, window.isVisible, window.isKeyWindow, !isHiddenOrHasHiddenAncestor,
                  let owner = self.owner, !owner.engine.documentLifecycleControl().isClosed(),
                  owner.engine.documentLifecycleControl().incarnationId() == incarnation else { gate.reset(); return }
            if let text = gate.takePending(at: ProcessInfo.processInfo.systemUptime),
               AgentActivityPresentation(document: owner).kind != .idle || owner.studioActivity.active.isEmpty { announce(text) }
        }
    }
    private func announce(_ text: String) {
        guard let owner, let window, window.isVisible, window.isKeyWindow else { return }
        let name = String(owner.chatModel.documentName.prefix(160))
        NSAccessibility.post(element: self, notification: .announcementRequested, userInfo: [
            .announcement: "\(name): \(text)", .priority: NSAccessibilityPriorityLevel.medium.rawValue,
        ])
    }
}
