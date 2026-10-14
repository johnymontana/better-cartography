// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Synchronization

/// One subscription per runner. Engine callbacks only enqueue; evidence is written
/// outside the engine/registry lock. Ended runs with unfinished jobs retain their
/// monitor until the real terminal answer, so cancellation never loses that evidence.
final class AgentJobRelay: JobObserver, Sendable {
    private let inbox: AsyncStream<JobEvent>.Continuation
    private let monitors = Mutex<[UUID: AgentRunMonitor]>([:])
    private let updated = Mutex<(@Sendable (UUID) async -> Void)?>(nil)
    private let bridge: EngineJobBridge?
    private let subscription = Mutex<UUID?>(nil)

    init(bridge: EngineJobBridge?) {
        self.bridge = bridge
        let (stream, inbox) = AsyncStream.makeStream(of: JobEvent.self)
        self.inbox = inbox
        if let bridge { subscription.withLock { $0 = bridge.add(observer: self) } }
        Task { [weak self] in
            for await event in stream {
                guard let self else { return }
                let targets = monitors.withLock { Array($0.values) }
                for monitor in targets where monitor.observeJob(event) {
                    if let update = updated.withLock({ $0 }) { await update(monitor.runID) }
                    retireIfQuiescent(monitor)
                }
            }
        }
    }

    func setUpdated(_ callback: @escaping @Sendable (UUID) async -> Void) { updated.withLock { $0 = callback } }
    func register(_ monitor: AgentRunMonitor) { monitors.withLock { $0[monitor.runID] = monitor } }
    func retireIfQuiescent(_ monitor: AgentRunMonitor) {
        if monitor.snapshot.stopped && monitor.snapshot.inFlight.isEmpty {
            _ = monitors.withLock { $0.removeValue(forKey: monitor.runID) }
        }
    }
    func jobChanged(event: JobEvent) { inbox.yield(event) }
    func close() {
        if let id = subscription.withLock({ value in let id = value; value = nil; return id }) { bridge?.removeObserver(id) }
        inbox.finish()
        monitors.withLock { $0.removeAll() }
    }
    deinit { inbox.finish() }
}
