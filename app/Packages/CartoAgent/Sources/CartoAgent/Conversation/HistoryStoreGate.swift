// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// Serializes deletion with every connection to the same history file, including
/// connections opened by another service. An old handle cannot write into an
/// unlinked SQLite file after removal. The lock is recursive only so the removal
/// owner can inspect/close its existing stores while holding this file's gate.
final class HistoryStoreGate: @unchecked Sendable {
    private static let gates = Mutex<[String: HistoryStoreGate]>([:])
    private let lock = NSRecursiveLock()
    private var epoch: UInt64 = 0
    private var owners: [UUID: Int] = [:]
    private var handles: [WeakStore] = []

    /// resolvingSymlinksInPath alone preserves input case on a case-insensitive
    /// volume. Use the filesystem's actual spelling, including the existing
    /// parent of a not-yet-created file, so aliases share one lifecycle gate.
    static func canonicalURL(_ url: URL) -> URL {
        let resolved = url.standardizedFileURL.resolvingSymlinksInPath()
        if let values = try? resolved.resourceValues(forKeys: [.canonicalPathKey]), let path = values.canonicalPath {
            return URL(fileURLWithPath: path, isDirectory: resolved.hasDirectoryPath)
        }
        let parent = resolved.deletingLastPathComponent()
        if let values = try? parent.resourceValues(forKeys: [.canonicalPathKey]), let path = values.canonicalPath {
            return URL(fileURLWithPath: path, isDirectory: true)
                .appendingPathComponent(resolved.lastPathComponent, isDirectory: resolved.hasDirectoryPath)
        }
        return resolved
    }

    static func file(_ url: URL) -> HistoryStoreGate {
        let path = canonicalURL(url).path
        return gates.withLock { values in
            if let existing = values[path] { return existing }
            let gate = HistoryStoreGate()
            values[path] = gate
            return gate
        }
    }

    var generation: UInt64 {
        lock.lock(); defer { lock.unlock() }
        return epoch
    }

    func access<T>(generation: UInt64? = nil,
                   _ body: () throws(ConversationStoreError) -> T) throws(ConversationStoreError) -> T {
        lock.lock(); defer { lock.unlock() }
        if let generation, generation != epoch { throw .notFound("removed history handle") }
        return try body()
    }

    /// Called inside an exclusive access, after checking the actual stores and
    /// final operation admission, before any file is unlinked.
    func invalidate() {
        lock.lock(); defer { lock.unlock() }
        epoch &+= 1
    }

    func hasOwners(conversation: UUID? = nil) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return conversation.map { (owners[$0] ?? 0) > 0 } ?? !owners.isEmpty
    }

    func retain(conversation: UUID, generation: UInt64) throws(ConversationStoreError) -> HistoryActivityLease {
        try access(generation: generation) { () throws(ConversationStoreError) -> HistoryActivityLease in
            owners[conversation, default: 0] += 1
            return HistoryActivityLease { [self] in
                lock.lock(); defer { lock.unlock() }
                let count = (owners[conversation] ?? 0) - 1
                if count > 0 { owners[conversation] = count } else { owners[conversation] = nil }
            }
        }
    }

    func register(_ store: ConversationStore, generation: UInt64) throws(ConversationStoreError) {
        try access(generation: generation) { () throws(ConversationStoreError) in
            handles.removeAll { $0.store == nil }
            handles.append(WeakStore(store))
        }
    }

    func openHandles() -> [ConversationStore] {
        lock.lock(); defer { lock.unlock() }
        return handles.compactMap(\.store).filter { $0.isCurrent && $0.hasOpenConnection }
    }
}

/// Held by the real run monitor, including its physical-job reconciliation
/// lifetime after a visible Stop/Close. This is process state, never persisted.
final class HistoryActivityLease: Sendable {
    private let release: @Sendable () -> Void
    init(release: @escaping @Sendable () -> Void) { self.release = release }
    deinit { release() }
}
