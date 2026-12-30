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
    /// Entries being re-hashed by `verify`. Set before its hashing suspends the actor,
    /// so an install, import or removal of the entry cannot swap or delete the snapshot
    /// (or write its record) while it is read.
    private var verifying: Set<String> = []
    /// The file hash `verify` uses (tests substitute one they can hold).
    private let hashFile: @Sendable (URL) throws -> String

    /// - Parameter unload: unloads the app's loaded provider for a reference before its
    ///   files are deleted (a no-op when nothing is loaded).
    public init(store: LocalModelStore, catalog: ModelCatalog, installer: ModelInstaller,
                unload: @escaping @Sendable (ModelReference) async -> Void) {
        self.init(store: store, catalog: catalog, installer: installer, unload: unload,
                  hashFile: { try ModelInstaller.sha256(of: $0) })
    }

    init(store: LocalModelStore, catalog: ModelCatalog, installer: ModelInstaller,
         unload: @escaping @Sendable (ModelReference) async -> Void,
         hashFile: @escaping @Sendable (URL) throws -> String) {
        self.store = store
        self.catalog = catalog
        self.installer = installer
        self.unload = unload
        self.hashFile = hashFile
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
        /// Staged bytes alone do not identify an active installation.
        public var installingNow = false
    }

    /// Every catalog entry with its state; a running install reports live progress.
    public func list() -> [CatalogStatus] {
        catalog.entries.map { entry in
            if let progress = installer.progress(entryID: entry.id) {
                return CatalogStatus(entry: entry, state: .installing(progress), installingNow: true)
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

    /// One install, import, verification or removal per entry at a time: they share the
    /// entry's staging directory, blobs, snapshot and record.
    private func refuseIfBusy(_ entryID: String) throws(InstallError) {
        if removing.contains(entryID) || verifying.contains(entryID) || installer.progress(entryID: entryID) != nil {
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
    ///
    /// The entry is held for the whole run (an install, import, removal or second
    /// verification of it fails with `.busy`), and the hashing runs off the actor, so
    /// `list`, `cancel` and other entries' operations answer while gigabytes are read.
    /// A record written for a snapshot that had none says `.unknown` as its source.
    public func verify(entryID: String, admitPublication: @Sendable () -> Bool = { true }) async throws -> VerificationReport {
        guard let entry = catalog.entry(id: entryID) else { throw InstallError.notInCatalog(entryID) }
        try refuseIfBusy(entry.id)
        verifying.insert(entry.id)
        defer { verifying.remove(entry.id) }
        let snapshot = store.snapshotDirectory(repo: entry.repo, commit: entry.commit)
        let start = ContinuousClock.now
        let results = try await Self.hash(entry.files, in: snapshot, with: hashFile)
        let duration = (ContinuousClock.now - start).milliseconds
        var report = VerificationReport(entryID: entry.id, commit: entry.commit, files: results, durationMs: duration)
        try Task.checkCancellation()
        let existing = store.installRecord(repo: entry.repo, commit: entry.commit)
        guard admitPublication() else { throw CancellationError() }
        if report.allOK {
            let record = InstallRecord(repo: entry.repo, commit: entry.commit, entryID: entry.id, files: entry.files,
                                       source: existing?.source ?? .unknown,
                                       timings: .init(downloadMs: nil, verificationMs: duration))
            try store.writeInstallRecord(record)
            report.record = record
        } else if existing != nil {
            try store.removeInstallRecord(repo: entry.repo, commit: entry.commit)
        }
        return report
    }

    /// Hashes each file of the snapshot on a detached task (never on the actor's
    /// executor); cancelling the caller cancels the hashing between chunks.
    private static func hash(_ files: [CatalogFile], in snapshot: URL,
                             with hashFile: @escaping @Sendable (URL) throws -> String) async throws -> [VerificationReport.FileResult] {
        let work = Task.detached(priority: .utility) { () throws -> [VerificationReport.FileResult] in
            var results: [VerificationReport.FileResult] = []
            for file in files {
                try Task.checkCancellation()
                let url = snapshot.appending(path: file.path).resolvingSymlinksInPath()
                guard FileManager.default.fileExists(atPath: url.path) else {
                    results.append(.init(path: file.path, ok: false, actualSha256: nil))
                    continue
                }
                let actual = try hashFile(url)
                let size = ModelInstaller.size(of: url)
                results.append(.init(path: file.path, ok: actual == file.sha256 && size == file.bytes, actualSha256: actual))
            }
            return results
        }
        return try await withTaskCancellationHandler { try await work.value } onCancel: { work.cancel() }
    }

    /// What deleting `entryID` would reclaim and whether the active profile uses it:
    /// the values a `DeleteConsent` must carry.
    public func deletionImpact(entryID: String) throws(InstallError) -> DeleteConsent {
        guard let entry = catalog.entry(id: entryID) else { throw .notInCatalog(entryID) }
        let superseded = supersededCommits(entry)
        return DeleteConsent(entryID: entry.id, commit: entry.commit,
                             bytesReclaimed: reclaimable(entry, commits: Set(superseded + [entry.commit])),
                             affectsActiveProfile: profile().references.contains { $0.reference.repo == entry.repo },
                             supersededCommits: superseded)
    }

    /// Snapshots of the entry's repository other than its pinned commit that no catalog
    /// entry pins: left by a catalog update (the installer keeps the old commit until the
    /// new one verifies). Removing the entry removes them too.
    private func supersededCommits(_ entry: ModelCatalog.Entry) -> [String] {
        let snapshots = store.repoDirectory(repo: entry.repo).appending(path: "snapshots", directoryHint: .isDirectory)
        let pinned = Set(catalog.entries.filter { $0.repo == entry.repo }.map(\.commit))
        let names = (try? FileManager.default.contentsOfDirectory(atPath: snapshots.path)) ?? []
        return names.filter { !$0.hasPrefix(".") && !pinned.contains($0) }.sorted()
    }

    /// Delete the entry's snapshot at its commit, the snapshots of its repository that
    /// an update superseded (`DeleteConsent.supersededCommits`), their records and the
    /// blobs nothing else links to. Every snapshot being deleted is unloaded
    /// first, even after a saved-profile change left its generation in flight.
    /// The profile is left as it was and never switches silently.
    public func remove(entryID: String, consent: DeleteConsent) async throws {
        let impact = try deletionImpact(entryID: entryID)
        guard consent == impact else { throw InstallError.consentMismatch }
        guard let entry = catalog.entry(id: entryID) else { throw InstallError.notInCatalog(entryID) }
        try refuseIfBusy(entryID)
        // Reserve the entry before the first suspension: `unload` may let an install
        // or import of it reach this actor, and `refuseIfBusy` refuses it.
        removing.insert(entryID)
        defer { removing.remove(entryID) }
        let commits = [entry.commit] + consent.supersededCommits
        for commit in commits {
            await unload(ModelReference(kind: entry.reference.kind, repo: entry.repo, revision: commit))
        }
        let fileManager = FileManager.default
        let repoDir = store.repoDirectory(repo: entry.repo)
        for commit in commits {
            let snapshot = store.snapshotDirectory(repo: entry.repo, commit: commit)
            if fileManager.fileExists(atPath: snapshot.path) { try fileManager.removeItem(at: snapshot) }
            try store.removeInstallRecord(repo: entry.repo, commit: commit)
            try store.removeMeasuredTimings(repo: entry.repo, commit: commit)
        }
        if let ref = store.resolveRef(repo: entry.repo), commits.contains(ref) {
            try? fileManager.removeItem(at: repoDir.appending(path: "refs").appending(path: "main"))
        }
        ModelInstaller.collectGarbage(repoDirectory: repoDir)
        let remaining = (try? fileManager.contentsOfDirectory(atPath: repoDir.appending(path: "snapshots").path)) ?? []
        if remaining.filter({ !$0.hasPrefix(".") }).isEmpty { try? fileManager.removeItem(at: repoDir) }
        for commit in commits {
            let staging = store.stagingDirectory(repo: entry.repo, commit: commit)
            if fileManager.fileExists(atPath: staging.path) { try? fileManager.removeItem(at: staging) }
        }
    }

    /// Bytes of blobs the snapshots at `commits` link to that no other snapshot uses.
    private func reclaimable(_ entry: ModelCatalog.Entry, commits: Set<String>) -> Int64 {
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
        var mine = Set<String>()
        var others = Set<String>()
        for name in (try? fileManager.contentsOfDirectory(atPath: snapshots.path)) ?? [] {
            let linked = targets(of: snapshots.appending(path: name, directoryHint: .isDirectory))
            if commits.contains(name) { mine.formUnion(linked) } else { others.formUnion(linked) }
        }
        let blobs = store.repoDirectory(repo: entry.repo).appending(path: "blobs", directoryHint: .isDirectory)
        return mine.subtracting(others).reduce(Int64(0)) { $0 + ModelInstaller.size(of: blobs.appending(path: $1)) }
    }

    // MARK: - Profile

    /// Publish an actual completed measurement only while its pinned snapshot is
    /// still verified. Sharing the delete actor prevents a late timing write
    /// from recreating a record after removal.
    public func recordMeasuredTimings(_ timings: MeasuredStageTimings) throws {
        guard let entry = catalog.entry(repo: timings.repo), entry.commit == timings.commit else {
            throw InstallError.notInCatalog(timings.repo)
        }
        try refuseIfBusy(entry.id)
        guard store.installState(for: entry).isVerified else {
            throw ProfileError.notVerified(repo: entry.repo)
        }
        try store.writeMeasuredTimings(timings)
    }

    public enum ProfileError: Error, Sendable, Equatable {
        case unknownProfile(String)
        /// The profile names a model that is not installed and verified at its pinned commit.
        case notVerified(repo: String)
    }

    /// The selected profile, or the catalog's default candidate when none was chosen.
    public func profile() -> ModelProfile {
        if let stored = try? storedProfile() { return stored }
        return catalog.profile(id: ModelProfile.defaultID) ?? catalog.profiles.first
            ?? ModelProfile(id: "system", name: "System model", text: ModelProfile.system, vision: nil)
    }

    /// The saved choice, with run limits merged by one rule: when this build's catalog
    /// declares run limits for a profile with the saved id and exactly the saved pinned
    /// text and vision references, the catalog's limits win and replace whatever the
    /// saved copy holds (absent or older). Otherwise the saved copy's limits, or their
    /// absence, are kept. `profile.json` is a snapshot taken at selection, so without
    /// this a choice saved before the catalog set limits (#731's 32k context) would
    /// keep the runner fallback. Only the limits are merged: the references stay
    /// exactly what was chosen and verified, and the saved file is not rewritten.
    private func storedProfile() throws -> ModelProfile? {
        guard var stored = try ProfileStore(url: store.profileURL).load() else { return nil }
        if let shipped = catalog.profile(id: stored.id), shipped.text == stored.text, shipped.vision == stored.vision,
           let limits = shipped.runLimits {
            stored.runLimits = limits
        }
        return stored
    }

    /// Select a catalog profile. Every MLX model it names must be verified at its pinned
    /// commit; Apple's system model needs no install.
    @discardableResult
    public func setProfile(id: String, admitPublication: @Sendable () -> Bool = { true }) throws -> ModelProfile {
        guard let profile = catalog.profile(id: id) else { throw ProfileError.unknownProfile(id) }
        for (_, reference) in profile.references where reference.kind == .mlx {
            guard let entry = catalog.entry(repo: reference.repo), entry.reference == reference,
                  store.installState(for: entry).isVerified else {
                throw ProfileError.notVerified(repo: reference.repo)
            }
        }
        guard admitPublication() else { throw CancellationError() }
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

    public enum ProviderPreparationError: Error, Sendable, Equatable, LocalizedError {
        case noSelectedProfile

        public var errorDescription: String? {
            "Choose a local model profile in Models before starting a run."
        }
    }

    /// One provider per role of the active profile, with its local availability (no
    /// load, no network): what `model.provider.list` reports. A model the catalog pins
    /// at this commit whose files are present but carry no install record (never
    /// verified, or `verify` found corrupt bytes and withdrew it) reports
    /// `.unavailable(.unverified)`, not available: callers that build a provider to
    /// run (#502, #503) must not load it until it is reinstalled or re-verified.
    public func providers() async -> [ProviderStatus] {
        await providers(for: profile())
    }

    private func providers(for profile: ModelProfile) async -> [ProviderStatus] {
        var statuses: [ProviderStatus] = []
        for (role, reference) in profile.references {
            let provider: any AgentModelProvider = switch reference.kind {
            case .system: SystemModelProvider()
            case .mlx: MLXModelProvider(reference: reference, role: role, store: store)
            }
            var availability = await provider.availability()
            if reference.kind == .mlx, case .installedUnverified = pinnedState(reference) {
                availability = .unavailable(.unverified(repo: reference.repo))
            }
            statuses.append(ProviderStatus(role: role, identity: provider.identity, availability: availability,
                                           report: await provider.capabilityReport()))
        }
        return statuses
    }

    /// Configure the selected local profile without changing it, downloading, or
    /// replacing another document's active provider. Availability is checked for the
    /// captured exact references, not whichever profile is selected after an await.
    /// The default candidate is for discovery only: inference needs an explicit saved
    /// choice. An unreadable saved choice fails rather than selecting that candidate.
    public func prepareSelectedProviders(on coordinator: ResourceCoordinator) async throws -> ModelProfile {
        let selected = try await checkSelectedProfile()
        for (role, reference) in selected.references {
            let provider: any AgentModelProvider = switch reference.kind {
            case .system: SystemModelProvider()
            case .mlx: MLXModelProvider(reference: reference, role: role, store: store)
            }
            try await coordinator.ensureProvider(provider, role: role)
        }
        return selected
    }

    /// Non-loading preflight shared by the Models window and the runner.
    /// The runner always repeats it and owns actual resource admission.
    public func checkSelectedProfile() async throws -> ModelProfile {
        guard let selected = try storedProfile() else {
            throw ProviderPreparationError.noSelectedProfile
        }
        for (_, reference) in selected.references where reference.kind == .mlx {
            guard let entry = catalog.entry(repo: reference.repo), entry.reference == reference else {
                throw ResourceRefusal(reason: .providerUnavailable(.unverified(repo: reference.repo)), choices: [.retry])
            }
            try refuseIfBusy(entry.id)
            // Preserve the actionable structural failure before the coarser
            // installation state can collapse a partial snapshot to missing.
            do {
                _ = try store.installedSnapshot(for: reference, role: entry.role)
            } catch {
                switch error {
                case .assetsMissing(let repo, let path):
                    throw ResourceRefusal(reason: .providerUnavailable(.assetsMissing(repo: repo, expectedPath: path)), choices: [.retry])
                case .assetsIncomplete(let repo, let missing):
                    throw ResourceRefusal(reason: .providerUnavailable(.assetsIncomplete(repo: repo, missing: missing)), choices: [.retry])
                default: throw error
                }
            }
            switch store.installState(for: entry) {
            case .verified: break
            case .missing:
                throw ResourceRefusal(reason: .providerUnavailable(.assetsMissing(repo: reference.repo,
                    expectedPath: store.snapshotDirectory(repo: entry.repo, commit: entry.commit).path)), choices: [.retry])
            case .installedUnverified:
                throw ResourceRefusal(reason: .providerUnavailable(.unverified(repo: reference.repo)), choices: [.retry])
            case .installing: throw InstallError.busy(entryID: entry.id)
            }
        }
        for status in await providers(for: selected) {
            switch status.availability {
            case .available: break
            case .busy: throw ResourceRefusal(reason: .busy(holder: .userRequest, role: status.role), choices: [.retry])
            case .unavailable(let reason):
                throw ResourceRefusal(reason: .providerUnavailable(reason), choices: [.retry])
            }
        }
        // Availability can suspend. Verification or removal may have begun.
        for (_, reference) in selected.references where reference.kind == .mlx {
            if let entry = catalog.entry(repo: reference.repo) { try refuseIfBusy(entry.id) }
        }
        return selected
    }

    /// The install state of `reference` when a catalog entry pins exactly it, else nil
    /// (a reference outside the catalog has no record to consult).
    private func pinnedState(_ reference: ModelReference) -> InstallState? {
        guard let entry = catalog.entry(repo: reference.repo), entry.reference == reference else { return nil }
        return store.installState(for: entry)
    }
}
