// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// A transport for tests: serves files from a local directory (`<root>/<path>`), and can
/// stop after a number of bytes, corrupt what it writes or wait between chunks. It counts
/// calls and the bytes it wrote, so tests can prove a resume fetched only the rest.
public final class FakeTransport: ModelTransport {
    public let root: URL
    public var source: InstallRecord.Source { .huggingFace }

    public struct Plan: Sendable {
        /// Stop each fetch of these files once the partial holds this many bytes.
        public var failAfterBytes: [String: Int64]
        /// Flip the first byte written for these files.
        public var corrupt: Set<String>
        /// Sleep before and after each fetch, so a test can cancel mid-install.
        public var delay: Duration

        public init(failAfterBytes: [String: Int64] = [:], corrupt: Set<String> = [], delay: Duration = .zero) {
            self.failAfterBytes = failAfterBytes
            self.corrupt = corrupt
            self.delay = delay
        }
    }

    private struct State {
        var plan: Plan
        var calls: [String] = []
        var bytesWritten: Int64 = 0
    }

    private let state: Mutex<State>

    public init(root: URL, plan: Plan = Plan()) {
        self.root = root
        state = Mutex(State(plan: plan))
    }

    public func setPlan(_ plan: Plan) { state.withLock { $0.plan = plan } }
    /// Paths fetched, in order (one per call).
    public var calls: [String] { state.withLock { $0.calls } }
    public var bytesWritten: Int64 { state.withLock { $0.bytesWritten } }

    public func fetch(_ file: CatalogFile, of entry: ModelCatalog.Entry, to partial: URL,
                      progress: @Sendable (Int64) -> Void) async throws {
        let plan = state.withLock { state -> Plan in
            state.calls.append(file.path)
            return state.plan
        }
        let start = Self.size(partial)
        defer {
            let written = max(0, Self.size(partial) - start)
            state.withLock { $0.bytesWritten += written }
        }
        if plan.delay > .zero { try await Task.sleep(for: plan.delay) }
        let transform: ((inout Data, Int64) -> Void)? = plan.corrupt.contains(file.path)
            ? { data, offset in if offset == 0, !data.isEmpty { data[data.startIndex] ^= 0xFF } }
            : nil
        try LocalCopy.resume(from: root.appending(path: file.path), to: partial, limit: plan.failAfterBytes[file.path],
                             transform: transform, progress: progress)
        if plan.delay > .zero { try await Task.sleep(for: plan.delay) }
    }

    static func size(_ url: URL) -> Int64 {
        ((try? FileManager.default.attributesOfItem(atPath: url.path)[.size]) as? NSNumber)?.int64Value ?? 0
    }
}
