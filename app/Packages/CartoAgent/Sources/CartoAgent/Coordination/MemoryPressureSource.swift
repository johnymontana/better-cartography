// Better Cartography — proprietary, see app/LICENSE.
import Darwin
import Dispatch
import Foundation
import Synchronization

/// The system's memory pressure, as the kernel reports it (#325). The coordinator's
/// memory source is this level plus its declared reservations, never
/// `ProcessInfo.physicalMemory` read as "available" memory.
public enum MemoryPressureLevel: Int, Comparable, Codable, Sendable {
    case normal = 0, warning = 1, critical = 2

    public static func < (lhs: MemoryPressureLevel, rhs: MemoryPressureLevel) -> Bool {
        lhs.rawValue < rhs.rawValue
    }
}

/// Where the coordinator hears memory pressure.
public protocol MemoryPressureSource: Sendable {
    /// The latest level.
    var current: MemoryPressureLevel { get }
    /// A new stream of level changes on each access (not the current level).
    var levels: AsyncStream<MemoryPressureLevel> { get }
    /// This process's physical footprint (`task_info(TASK_VM_INFO).phys_footprint`, what
    /// Activity Monitor calls Memory), or nil when unknown. Reported, never budgeted on.
    func processFootprintBytes() -> Int64?
}

/// Fans values out to every open stream (the coordinator's and the sources').
final class Broadcaster<Value: Sendable>: Sendable {
    private let continuations = Mutex([UUID: AsyncStream<Value>.Continuation]())

    func stream(bufferingPolicy: AsyncStream<Value>.Continuation.BufferingPolicy = .unbounded) -> AsyncStream<Value> {
        let (stream, continuation) = AsyncStream.makeStream(of: Value.self, bufferingPolicy: bufferingPolicy)
        let key = UUID()
        continuation.onTermination = { [weak self] _ in
            _ = self?.continuations.withLock { $0.removeValue(forKey: key) }
        }
        continuations.withLock { $0[key] = continuation }
        return stream
    }

    func send(_ value: Value) {
        for continuation in continuations.withLock({ Array($0.values) }) {
            continuation.yield(value)
        }
    }

    func finish() {
        for continuation in continuations.withLock({ Array($0.values) }) {
            continuation.finish()
        }
    }
}

/// `DispatchSource.makeMemoryPressureSource` for normal, warning and critical, and the
/// process footprint from `task_info`.
public final class SystemMemoryPressureSource: MemoryPressureSource {
    private let level = Mutex(MemoryPressureLevel.normal)
    private let broadcaster = Broadcaster<MemoryPressureLevel>()
    /// Activated in init, cancelled in deinit.
    private let source: any DispatchSourceMemoryPressure

    public init(queue: DispatchQueue = DispatchQueue(label: "com.bettercartography.memory-pressure")) {
        source = DispatchSource.makeMemoryPressureSource(eventMask: [.normal, .warning, .critical], queue: queue)
        source.setEventHandler { [weak self] in
            guard let self else { return }
            let next = Self.level(of: source.data)
            let changed = level.withLock { current -> Bool in
                guard current != next else { return false }
                current = next
                return true
            }
            if changed { broadcaster.send(next) }
        }
        source.activate()
    }

    deinit {
        source.cancel()
        broadcaster.finish()
    }

    static func level(of event: DispatchSource.MemoryPressureEvent) -> MemoryPressureLevel {
        if event.contains(.critical) { return .critical }
        if event.contains(.warning) { return .warning }
        return .normal
    }

    public var current: MemoryPressureLevel { level.withLock { $0 } }

    public var levels: AsyncStream<MemoryPressureLevel> { broadcaster.stream() }

    public func processFootprintBytes() -> Int64? { Self.physicalFootprint() }

    /// `phys_footprint` of this task, or nil when `task_info` fails.
    public static func physicalFootprint() -> Int64? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let result = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return nil }
        return Int64(clamping: info.phys_footprint)
    }
}

/// A scripted source for tests and the coordinator probe: `set(_:)` changes the level
/// (and notifies the streams when it changed).
public final class FakeMemoryPressureSource: MemoryPressureSource {
    private struct State {
        var level: MemoryPressureLevel
        var footprint: Int64?
    }

    private let state: Mutex<State>
    private let broadcaster = Broadcaster<MemoryPressureLevel>()

    public init(_ level: MemoryPressureLevel = .normal, footprint: Int64? = nil) {
        state = Mutex(State(level: level, footprint: footprint))
    }

    public var current: MemoryPressureLevel { state.withLock { $0.level } }

    public var levels: AsyncStream<MemoryPressureLevel> { broadcaster.stream() }

    public func processFootprintBytes() -> Int64? { state.withLock { $0.footprint } }

    public func set(_ level: MemoryPressureLevel) {
        let changed = state.withLock { state -> Bool in
            guard state.level != level else { return false }
            state.level = level
            return true
        }
        if changed { broadcaster.send(level) }
    }

    public func setFootprint(_ bytes: Int64?) {
        state.withLock { $0.footprint = bytes }
    }
}
