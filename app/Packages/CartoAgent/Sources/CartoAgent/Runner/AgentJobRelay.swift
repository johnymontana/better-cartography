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
        case barrier(CheckedContinuation<Void, Never>)
        case physicalSettlement(UUID, JobPhysicalSettlementSnapshot)
    }
    private let inbox: AsyncStream<Message>.Continuation
    private let monitors = Mutex<[UUID: AgentRunMonitor]>([:])
    private let updated = Mutex<(@Sendable (UUID) async -> Void)?>(nil)
    private let bridge: EngineJobBridge?
    private let subscription = Mutex<UUID?>(nil)
    private let retirementPolls = Mutex<Set<UUID>>([])

    init(bridge: EngineJobBridge?) {
        self.bridge = bridge
        let (stream, inbox) = AsyncStream.makeStream(of: Message.self)
        self.inbox = inbox
        if let bridge { subscription.withLock { $0 = bridge.add(observer: self, retainUntilSettlement: true) } }
        Task { [weak self] in
            for await message in stream {
                switch message {
                case .barrier(let continuation):
                    continuation.resume()
                case .event(let event):
                    guard let self else { continue }
                    let targets = monitors.withLock { Array($0.values) }
                    for monitor in targets where monitor.observeJob(event) {
                        if let update = updated.withLock({ $0 }) { await update(monitor.runID) }
                        retireIfQuiescent(monitor)
                    }
                case .physicalSettlement(let id, let proof):
                    guard let self, proof.isQuiescent, let monitor = monitors.withLock({ $0[id] }),
                          monitor.snapshot.stopped, monitor.snapshot.inFlight.isEmpty else { continue }
                    _ = monitors.withLock { $0.removeValue(forKey: id) }
                }
            }
        }
    }

    func setUpdated(_ callback: @escaping @Sendable (UUID) async -> Void) { updated.withLock { $0 = callback } }
    func register(_ monitor: AgentRunMonitor) { monitors.withLock { $0[monitor.runID] = monitor } }
    func retireIfQuiescent(_ monitor: AgentRunMonitor) {
        let snapshot = monitor.snapshot
        guard snapshot.stopped && snapshot.inFlight.isEmpty else { return }
        if snapshot.reconcilingJobIDs.isEmpty {
            _ = monitors.withLock { $0.removeValue(forKey: monitor.runID) }
            return
        }
        // Unknown is logical terminal evidence, not physical completion. Keep
        // the exact monitor for an original callback until actual settlement.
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
    /// Wait only for callbacks already enqueued by an inline operation.
    /// The relay awaits its update callback, so never wait from that callback.
    func drainEnqueued() async {
        await withCheckedContinuation { continuation in
            if case .terminated = inbox.yield(.barrier(continuation)) { continuation.resume() }
        }
    }

    func jobChanged(event: JobEvent) { inbox.yield(.event(event)) }
    func close() {
        if let id = subscription.withLock({ value in let id = value; value = nil; return id }) { bridge?.removeObserver(id) }
        inbox.finish()
        monitors.withLock { $0.removeAll() }
    }
    deinit { inbox.finish() }
}
