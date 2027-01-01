// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// Thermal scheduling is independent of memory pressure (#562).
public enum ThermalStateLevel: Int, Comparable, Codable, Sendable {
    case nominal, fair, serious, critical

    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }

    static func level(of state: ProcessInfo.ThermalState) -> Self {
        switch state {
        case .nominal: .nominal
        case .fair: .fair
        case .serious: .serious
        case .critical: .critical
        @unknown default: .serious
        }
    }
}

public protocol ThermalStateSource: Sendable {
    var current: ThermalStateLevel { get }
    /// A new stream of changes on each access; current is read separately.
    var levels: AsyncStream<ThermalStateLevel> { get }
}

/// Notification observer ownership changes only during init/deinit. The level and
/// stream continuations are mutex-protected; callbacks may arrive on any thread.
public final class SystemThermalStateSource: ThermalStateSource, @unchecked Sendable {
    private let level: Mutex<ThermalStateLevel>
    private let broadcaster = Broadcaster<ThermalStateLevel>()
    private let center: NotificationCenter
    private let read: @Sendable () -> ThermalStateLevel
    private var observer: (any NSObjectProtocol)?

    public convenience init() {
        self.init(center: .default, read: { ThermalStateLevel.level(of: ProcessInfo.processInfo.thermalState) })
    }

    /// Inject a private center and reader to test notification delivery without
    /// manipulating the device's actual thermal state.
    init(center: NotificationCenter, read: @escaping @Sendable () -> ThermalStateLevel) {
        self.center = center
        self.read = read
        self.level = Mutex(read())
        observer = center.addObserver(forName: ProcessInfo.thermalStateDidChangeNotification,
                                      object: nil, queue: nil) { [weak self] _ in
            self?.refresh()
        }
        // A change between the initial read and observer registration is not lost.
        refresh()
    }

    deinit {
        if let observer { center.removeObserver(observer) }
        broadcaster.finish()
    }

    public var current: ThermalStateLevel { level.withLock { $0 } }
    public var levels: AsyncStream<ThermalStateLevel> { broadcaster.stream() }

    private func refresh() {
        // queue:nil notifications may arrive concurrently. Read, update and publish
        // in one transaction so neither stale reads nor reversed stream events can
        // leave the coordinator at an older, less restrictive level.
        level.withLock { current in
            let next = read()
            guard current != next else { return }
            current = next
            broadcaster.send(next)
        }
    }
}

/// Deterministic input for tests/probes, never evidence of measured hardware behavior.
public final class FakeThermalStateSource: ThermalStateSource {
    private let level: Mutex<ThermalStateLevel>
    private let broadcaster = Broadcaster<ThermalStateLevel>()

    public init(_ initial: ThermalStateLevel = .nominal) { level = Mutex(initial) }
    public var current: ThermalStateLevel { level.withLock { $0 } }
    public var levels: AsyncStream<ThermalStateLevel> { broadcaster.stream() }

    public func set(_ next: ThermalStateLevel) {
        level.withLock { current in
            guard current != next else { return }
            current = next
            broadcaster.send(next)
        }
    }
}
