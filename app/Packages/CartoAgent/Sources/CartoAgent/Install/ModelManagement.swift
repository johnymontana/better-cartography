// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The one place model management behaves (#42): the native UI (#503) and the agent's
/// Model-domain tools (#502, through the manifest rows that cite these members) both
/// call this actor, so they share consent checks, verification and profile rules.
///
/// Consent is the caller's job to obtain and this actor's job to check: an install
/// needs an `InstallConsent` equal to the entry (id, commit, size), a removal a
/// `DeleteConsent` equal to what deleting reclaims and whether the active profile uses
/// it. Inference never reaches here.
public actor ModelManagement {
    public let store: LocalModelStore
    public let catalog: ModelCatalog
    public let installer: ModelInstaller
    private let unload: @Sendable (ModelReference) async -> Void
    /// Entries whose removal is in progress. Set before `remove`'s first suspension and
    /// cleared when it returns, so an install or import that arrives while `unload`
    /// runs (actor reentrancy) is refused instead of racing the deletion.
    private var removing: Set<String> = []

    /// - Parameter unload: unloads the app's loaded provider for a reference before its
    ///   files are deleted (a no-op when nothing is loaded).
    public init(store: LocalModelStore, catalog: ModelCatalog, installer: ModelInstaller,
                unload: @escaping @Sendable (ModelReference) async -> Void) {
        self.store = store
        self.catalog = catalog
        self.installer = installer
        self.unload = unload
    }

    /// The shipped catalog, the default store and Hugging Face downloads at pinned commits.
    public static func live(store: LocalModelStore = LocalModelStore(),
                            unload: @escaping @Sendable (ModelReference) async -> Void) throws -> ModelManagement {
        ModelManagement(store: store, catalog: try ModelCatalog.shipped(),
                        installer: ModelInstaller(store: store, transport: HubTransport(store: store)), unload: unload)
    }

    // MARK: - Catalog and install

    public struct CatalogStatus: Sendable, Equatable {
        public var entry: ModelCatalog.Entry
        public var state: InstallState
    }

    /// Every catalog entry with its state; a running install reports live progress.
    public func list() -> [CatalogStatus] {
        catalog.entries.map { entry in
            if let progress = installer.progress(entryID: entry.id) {
                return CatalogStatus(entry: entry, state: .installing(progress))
            }
            return CatalogStatus(entry: entry, state: store.installState(for: entry))
        }
    }

    public func install(entryID: String, consent: InstallConsent) throws(InstallError) -> InstallHandle {
        guard let entry = catalog.entry(id: entryID) else { throw .notInCatalog(entryID) }
        guard consent.matches(entry) else { throw .consentMismatch }
        try refuseIfBusy(entry.id)
        return installer.install(entry, consent: consent)
    }

    public func cancel(_ id: InstallHandle.ID) {
        installer.cancel(id)
    }

    /// One install, import or removal per entry at a time: they share the entry's
    /// staging directory, blobs and snapshot.
    private func refuseIfBusy(_ entryID: String) throws(InstallError) {
        if removing.contains(entryID) || installer.progress(entryID: entryID) != nil {
            throw .busy(entryID: entryID)
        }
    }

    /// Install `consent.entryID` from an offline bundle directory, verified against the
    /// catalog before and after the copy.
    public func importBundle(at directory: URL, consent: InstallConsent) throws(InstallError) -> InstallHandle {
        let importer = try OfflineBundleImporter(directory: directory)
        let entry = try importer.entry(consent.entryID, in: catalog)
        guard consent.matches(entry) else { throw .consentMismatch }
        try refuseIfBusy(entry.id)
        // The shared installer, so its one-install-per-entry table covers imports too.
        return installer.install(entry, consent: consent, transport: importer.transport)
    }

    // MARK: - Verify and remove

    public struct VerificationReport: Sendable, Equatable {
        public struct FileResult: Sendable, Equatable {
            public var path: String
            public var ok: Bool
            /// nil when the file is absent.
            public var actualSha256: String?
        }

        public var entryID: String
        public var commit: String
        public var files: [FileResult]
        public var durationMs: Double
        /// The record written (or confirmed) when every file verified.
        public var record: InstallRecord?
        public var allOK: Bool { files.allSatisfy(\.ok) }
    }

    /// Re-hash the live snapshot of `entryID` against the catalog. When every file
    /// matches, the install record is written (repairing a missing one); otherwise any
    /// record is withdrawn so the state reads unverified, and the report names the bad
    /// files. Model files are never deleted here; reinstalling repairs them.
    public func verify(entryID: String) async throws -> VerificationReport {
        guard let entry = catalog.entry(id: entryID) else { throw InstallError.notInCatalog(entryID) }
        let snapshot = store.snapshotDirectory(repo: entry.repo, commit: entry.commit)
        let start = ContinuousClock.now
        var results: [VerificationReport.FileResult] = []
        for file in entry.files {
            let url = snapshot.appending(path: file.path).resolvingSymlinksInPath()
            guard FileManager.default.fileExists(atPath: url.path) else {
                results.append(.init(path: file.path, ok: false, actualSha256: nil))
                continue
            }
            let actual = try ModelInstaller.sha256(of: url)
            let size = ModelInstaller.size(of: url)
            results.append(.init(path: file.path, ok: actual == file.sha256 && size == file.bytes, actualSha256: actual))
        }
        let duration = (ContinuousClock.now - start).milliseconds
        var report = VerificationReport(entryID: entry.id, commit: entry.commit, files: results, durationMs: duration)
        let existing = store.installRecord(repo: entry.repo, commit: entry.commit)
        if report.allOK {
            let record = InstallRecord(repo: entry.repo, commit: entry.commit, entryID: entry.id, files: entry.files,
                                       source: existing?.source ?? .huggingFace,
                                       timings: .init(downloadMs: nil, verificationMs: duration))
            try store.writeInstallRecord(record)
            report.record = record
        } else if existing != nil {
            try store.removeInstallRecord(repo: entry.repo, commit: entry.commit)
        }
        return report
    }

    /// What deleting `entryID` would reclaim and whether the active profile uses it:
    /// the values a `DeleteConsent` must carry.
    public func deletionImpact(entryID: String) throws(InstallError) -> DeleteConsent {
        guard let entry = catalog.entry(id: entryID) else { throw .notInCatalog(entryID) }
        return DeleteConsent(entryID: entry.id, commit: entry.commit, bytesReclaimed: reclaimable(entry),
                             affectsActiveProfile: profile().references.contains { $0.reference.repo == entry.repo })
    }

    /// Delete the entry's snapshot at its commit, its record and the blobs nothing else
    /// links to. When the active profile uses it, `unload` runs first; the profile is
    /// left as it was, so it reports the model missing rather than switching silently.
    public func remove(entryID: String, consent: DeleteConsent) async throws {
        let impact = try deletionImpact(entryID: entryID)
        guard consent == impact else { throw InstallError.consentMismatch }
        guard let entry = catalog.entry(id: entryID) else { throw InstallError.notInCatalog(entryID) }
        try refuseIfBusy(entryID)
        // Reserve the entry before the first suspension: `unload` may let an install
        // or import of it reach this actor, and `refuseIfBusy` refuses it.
        removing.insert(entryID)
        defer { removing.remove(entryID) }
        for (_, reference) in profile().references where reference.repo == entry.repo {
            await unload(reference)
        }
        let fileManager = FileManager.default
        let repoDir = store.repoDirectory(repo: entry.repo)
        let snapshot = store.snapshotDirectory(repo: entry.repo, commit: entry.commit)
        if fileManager.fileExists(atPath: snapshot.path) { try fileManager.removeItem(at: snapshot) }
        try store.removeInstallRecord(repo: entry.repo, commit: entry.commit)
        if store.resolveRef(repo: entry.repo) == entry.commit {
            try? fileManager.removeItem(at: repoDir.appending(path: "refs").appending(path: "main"))
        }
        ModelInstaller.collectGarbage(repoDirectory: repoDir)
        let remaining = (try? fileManager.contentsOfDirectory(atPath: repoDir.appending(path: "snapshots").path)) ?? []
        if remaining.filter({ !$0.hasPrefix(".") }).isEmpty { try? fileManager.removeItem(at: repoDir) }
        let staging = store.stagingDirectory(repo: entry.repo, commit: entry.commit)
        if fileManager.fileExists(atPath: staging.path) { try? fileManager.removeItem(at: staging) }
    }

    /// Bytes of blobs the entry's snapshot links to that no other snapshot uses.
    private func reclaimable(_ entry: ModelCatalog.Entry) -> Int64 {
        let fileManager = FileManager.default
        let snapshots = store.repoDirectory(repo: entry.repo).appending(path: "snapshots", directoryHint: .isDirectory)
        func targets(of snapshot: URL) -> Set<String> {
            var names = Set<String>()
            guard let walker = fileManager.enumerator(atPath: snapshot.path) else { return names }
            for case let relative as String in walker {
                if let target = try? fileManager.destinationOfSymbolicLink(atPath: snapshot.appending(path: relative).path) {
                    names.insert((target as NSString).lastPathComponent)
                }
            }
            return names
        }
        let mine = targets(of: snapshots.appending(path: entry.commit, directoryHint: .isDirectory))
        var others = Set<String>()
        for name in (try? fileManager.contentsOfDirectory(atPath: snapshots.path)) ?? [] where name != entry.commit {
            others.formUnion(targets(of: snapshots.appending(path: name, directoryHint: .isDirectory)))
        }
        let blobs = store.repoDirectory(repo: entry.repo).appending(path: "blobs", directoryHint: .isDirectory)
        return mine.subtracting(others).reduce(Int64(0)) { $0 + ModelInstaller.size(of: blobs.appending(path: $1)) }
    }

    // MARK: - Profile

    public enum ProfileError: Error, Sendable, Equatable {
        case unknownProfile(String)
        /// The profile names a model that is not installed and verified at its pinned commit.
        case notVerified(repo: String)
    }

    /// The selected profile, or the catalog's default candidate when none was chosen.
    public func profile() -> ModelProfile {
        if let stored = try? ProfileStore(url: store.profileURL).load() { return stored }
        return catalog.profile(id: ModelProfile.defaultID) ?? catalog.profiles.first
            ?? ModelProfile(id: "system", name: "System model", text: ModelProfile.system, vision: nil)
    }

    /// Select a catalog profile. Every MLX model it names must be verified at its pinned
    /// commit; Apple's system model needs no install.
    @discardableResult
    public func setProfile(id: String) throws -> ModelProfile {
        guard let profile = catalog.profile(id: id) else { throw ProfileError.unknownProfile(id) }
        for (_, reference) in profile.references where reference.kind == .mlx {
            guard let entry = catalog.entry(repo: reference.repo), entry.reference == reference,
                  store.installState(for: entry).isVerified else {
                throw ProfileError.notVerified(repo: reference.repo)
            }
        }
        try ProfileStore(url: store.profileURL).save(profile)
        return profile
    }

    // MARK: - Providers

    public struct ProviderStatus: Sendable {
        public var role: ModelRole
        public var identity: ModelIdentity
        public var availability: ProviderAvailability
        public var report: CapabilityReport
    }

    /// One provider per role of the active profile, with its local availability (no
    /// load, no network): what `model.provider.list` reports.
    public func providers() async -> [ProviderStatus] {
        var statuses: [ProviderStatus] = []
        for (role, reference) in profile().references {
            let provider: any AgentModelProvider = switch reference.kind {
            case .system: SystemModelProvider()
            case .mlx: MLXModelProvider(reference: reference, role: role, store: store)
            }
            statuses.append(ProviderStatus(role: role, identity: provider.identity, availability: await provider.availability(),
                                           report: await provider.capabilityReport()))
        }
        return statuses
    }
}
