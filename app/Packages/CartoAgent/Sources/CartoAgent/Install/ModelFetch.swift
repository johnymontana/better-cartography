// Better Cartography — proprietary, see app/LICENSE.
// Debug builds only: the probe's `-AgentProbePrepare YES` is the one caller, and its
// launch argument stands for the user's consent (`InstallConsent.probe`).
#if DEBUG
import Foundation

/// Explicit test preparation for the debug probe: install catalog entries through
/// `ModelManagement` (pinned commit, per-file SHA-256, atomic install), exactly the path
/// the app's install flow takes. An entry already verified is not fetched again.
/// Inference never calls this.
public enum ModelFetch {
    /// The outcome for one reference.
    public struct Prepared: Sendable {
        public var reference: ModelReference
        public var entryID: String?
        /// The terminal install event, or nil when the entry was already verified.
        public var terminal: InstallEvent?
        public var record: InstallRecord?
        public var bytes: Int64
        public var files: Int
        public var totalMs: Double
    }

    public static func prepare(_ references: [ModelReference], management: ModelManagement) async -> [Prepared] {
        var prepared: [Prepared] = []
        for reference in references where reference.kind == .mlx {
            let start = ContinuousClock.now
            guard let entry = management.catalog.entry(repo: reference.repo) else {
                prepared.append(Prepared(reference: reference, entryID: nil, terminal: .failed(.notInCatalog(reference.repo)),
                                         record: nil, bytes: 0, files: 0, totalMs: 0))
                continue
            }
            if case .verified(let record) = management.store.installState(for: entry) {
                prepared.append(Prepared(reference: entry.reference, entryID: entry.id, terminal: nil, record: record,
                                         bytes: entry.totalBytes, files: entry.files.count, totalMs: 0))
                continue
            }
            var terminal: InstallEvent = .failed(.transport("no terminal event"))
            do {
                let handle = try await management.install(entryID: entry.id, consent: .probe(entry))
                for await event in handle.events where event.isTerminal { terminal = event }
            } catch {
                terminal = .failed(error)
            }
            var record: InstallRecord?
            if case .installed(let installed) = terminal { record = installed }
            prepared.append(Prepared(reference: entry.reference, entryID: entry.id, terminal: terminal, record: record,
                                     bytes: entry.totalBytes, files: entry.files.count,
                                     totalMs: (ContinuousClock.now - start).milliseconds))
        }
        return prepared
    }
}
#endif
