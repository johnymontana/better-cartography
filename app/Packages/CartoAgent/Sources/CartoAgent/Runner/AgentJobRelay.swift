// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization

/// One subscription per runner. Engine callbacks only enqueue; evidence is written
/// outside the engine/registry lock. Ended runs with unfinished jobs retain their
/// monitor until the real terminal answer, so cancellation never loses that evidence.
final class AgentJobRelay: JobObserver, Sendable {
    private enum Message: Sendable {
        case event(JobEvent)
        case physicalSettlement(UUID, JobPhysicalSettlementSnapshot)
    }
    private let inbox: AsyncStream<Message>.Continuation
    private let monitors = Mutex<[UUID: AgentRunMonitor]>([:])
    private let updated = Mutex<(@Sendable (UUID) async -> Void)?>(nil)
    private let bridge: EngineJobBridge?
    private let subscription = Mutex<UUID?>(nil)
    private let retirementPolls = Mutex<Set<UUID>>([])
    private let closing = Mutex(false)

    init(bridge: EngineJobBridge?) {
        self.bridge = bridge
        let (stream, inbox) = AsyncStream.makeStream(of: Message.self)
        self.inbox = inbox
        if let bridge { subscription.withLock { $0 = bridge.add(observer: self, retainUntilSettlement: true) } }
        // The inbox owns its consumer until explicit Close and reconciliation
        // drain it. Registry settlement may drop its observer before a queued
        // terminal message is consumed; a weak consumer would lose that fact.
        // AgentRunner.deinit closes the relay even when it has no pending jobs.
        Task { [self] in
            for await message in stream {
                switch message {
                case .event(let event):
                    let targets = monitors.withLock { Array($0.values) }
                    for monitor in targets where monitor.observeJob(event) {
                        if let update = updated.withLock({ $0 }) { await update(monitor.runID) }
                        retireIfQuiescent(monitor)
                    }
                case .physicalSettlement(let id, let proof):
                    guard proof.isQuiescent, let monitor = monitors.withLock({ $0[id] }),
                          monitor.snapshot.stopped, monitor.snapshot.inFlight.isEmpty else { continue }
                    _ = monitors.withLock { $0.removeValue(forKey: id) }
                    finishIfClosedAndEmpty()
                }
            }
        }
    }

    func setUpdated(_ callback: @escaping @Sendable (UUID) async -> Void) { updated.withLock { $0 = callback } }
    func register(_ monitor: AgentRunMonitor) { monitors.withLock { $0[monitor.runID] = monitor } }
    func retireIfQuiescent(_ monitor: AgentRunMonitor) {
        let snapshot = monitor.snapshot
        guard snapshot.stopped && snapshot.inFlight.isEmpty else { return }
        if snapshot.reconcilingJobIDs.isEmpty && (bridge == nil || snapshot.jobs.isEmpty) {
            _ = monitors.withLock { $0.removeValue(forKey: monitor.runID) }
            finishIfClosedAndEmpty()
            return
        }
        // Even a Completed callback precedes release of its physical lease.
        // Keep its history owner until the actual registry is quiescent.
        // Direct event clients without a bridge retain it until known evidence.
        guard let bridge, retirementPolls.withLock({ $0.insert(monitor.runID).inserted }) else { return }
        Task { [weak self] in
            defer { _ = self?.retirementPolls.withLock { $0.remove(monitor.runID) } }
            while let self, self.monitors.withLock({ $0[monitor.runID] != nil }) {
                let physical = await bridge.physicalSettlementSnapshot()
                if physical.isQuiescent {
                    // Native terminal callbacks are enqueued before their
                    // physical lease drops. This proof must follow those events
                    // on our same inbox, never remove a monitor ahead of them.
                    self.inbox.yield(.physicalSettlement(monitor.runID, physical))
                    return
                }
                do { try await Task.sleep(for: .milliseconds(250)) }
                catch { return }
            }
        }
    }
    func jobChanged(event: JobEvent) { inbox.yield(.event(event)) }
    func close() {
        closing.withLock { $0 = true }
        updated.withLock { $0 = nil }
        let retained = monitors.withLock { Array($0.values) }
        for monitor in retained {
            monitor.stop(reason: "The runner closed.")
            retireIfQuiescent(monitor)
        }
        finishIfClosedAndEmpty()
    }
    private func finishIfClosedAndEmpty() {
        guard closing.withLock({ $0 }), monitors.withLock({ $0.isEmpty }) else { return }
        if let id = subscription.withLock({ value in let id = value; value = nil; return id }) { bridge?.removeObserver(id) }
        inbox.finish()
    }
    deinit { inbox.finish() }
}
