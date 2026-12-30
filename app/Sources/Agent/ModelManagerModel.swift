// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

// The model manager window's state (#503), free of CartoAgent so the hostless test bundle
// compiles it on its own. `ModelManagerController` (ModelManagerSheet.swift) adapts
// CartoAgent's one `ModelManagement` actor (#42) to `ModelManagerBackend`; every install,
// cancel, verify, delete and profile change goes through it, so the window and the
// agent's model tools share #42's consent, verification and profile rules. Nothing here
// installs, hashes or loads a model itself.

/// Stage durations of one installed model. nil = not measured: shown as such, never
/// filled from an estimate. Download and verification come from the install record
/// (`InstallRecord.timings`, or `VerificationReport.durationMs` after Verify); cold load,
/// shader warm-up and warm reply from the explicit Measure run (`MeasuredStageTimings`),
/// with the hardware and build it ran on in `measuredOn`.
struct VerifiedTimings: Equatable, Sendable {
    var downloadMs: Double?
    var verificationMs: Double
    var coldLoadMs: Double?
    var shaderCompileMs: Double?
    var warmResponseMs: Double?
    /// "Apple M3 Max · 64 GB · macOS … · app …" of the Measure run; nil until measured.
    var measuredOn: String?
}

enum ModelRowState: Equatable, Sendable {
    case missing
    /// A snapshot exists but cannot be used by its catalog role.
    case assetsIncomplete(missing: [String])
    /// Bytes kept from an interrupted or cancelled install; Install resumes from them.
    case staged(bytesDone: Int64, bytesTotal: Int64)
    /// A running install. `elapsedMs` is measured from its first download event.
    case installing(bytesDone: Int64, bytesTotal: Int64, elapsedMs: Double?)
    /// Files present at the pinned commit without an install record (never verified, or
    /// Verify found a corrupt file and withdrew it). Not loaded until reinstalled or verified.
    case installedUnverified
    case verified(VerifiedTimings)
}

/// One catalog entry as the window lists it.
struct ModelRow: Identifiable, Equatable, Sendable {
    var id: String
    var name: String
    var repo: String
    var commit: String
    /// "text" or "vision".
    var role: String
    var totalBytes: Int64
    var licenceSPDX: String
    /// Files of the entry that state the licence (the model card).
    var licenceFiles: [String]
    var state: ModelRowState
}

/// Apple's on-device model, one to one with CartoAgent's `SystemModelProvider` availability.
enum SystemModelStatus: Equatable, Sendable {
    case available, deviceNotEligible, appleIntelligenceNotEnabled, modelNotReady, unsupportedLocale
}

/// One catalog profile (a text/vision pairing).
struct ProfileRow: Identifiable, Equatable, Sendable {
    var id: String
    var name: String
    /// nil when the text role is Apple's system model.
    var textEntryID: String?
    var visionEntryID: String?
    var recommended: Bool
    /// Every local model it names is verified (`ModelManagement.setProfile` accepts it).
    var selectable: Bool
    /// Entries it names that are not verified yet.
    var blockingEntryIDs: [String]

    var entryIDs: [String] { [textEntryID, visionEntryID].compactMap(\.self) }
}

/// The first-run answer, as CartoAgent's `ModelSetupChoice.Kind` records it.
enum SetupChoice: Equatable, Sendable {
    case system, profile(id: String), none
}

struct ModelManagerSnapshot: Equatable, Sendable {
    var rows: [ModelRow]
    var profiles: [ProfileRow]
    /// The active profile: the stored one, else the catalog's default candidate.
    var selectedProfileID: String?
    /// False while no profile was ever chosen (the default candidate is shown).
    var profileChosen: Bool
    var systemModel: SystemModelStatus
    /// nil until the first-run question is answered.
    var setupChoice: SetupChoice?
    /// Keep the manager usable when a saved choice needs repair.
    var profileProblem: String? = nil
    var providerProblem: String? = nil
}

/// One to one with CartoAgent's `InstallEvent`; `message` is `InstallError.errorDescription`.
enum InstallProgressEvent: Equatable, Sendable {
    case queued
    case downloading(file: String, bytesDone: Int64, bytesTotal: Int64, totalDone: Int64, total: Int64)
    case verifying(file: String)
    case installing
    case installed(VerifiedTimings)
    case cancelled(partialBytesKept: Int64)
    case failed(message: String)
}

/// What deleting an entry reclaims and whether the active profile uses it: a mirror of
/// CartoAgent's `DeleteConsent`, passed back unchanged so the removal is refused when it
/// no longer describes what would be deleted.
struct DeletionImpact: Equatable, Sendable {
    var entryID: String
    var commit: String
    var bytesReclaimed: Int64
    var affectsActiveProfile: Bool
    var supersededCommits: [String]
}

/// An error whose text the window shows verbatim (the controller's wording for a
/// CartoAgent error that is not already a `LocalizedError`).
struct ModelManagerMessage: LocalizedError, Equatable {
    var text: String
    var errorDescription: String? { text }
}

/// The CartoAgent side of the window. `deletionImpact` and `setProfile` are `async`
/// because the `ModelManagement` actor they reach is.
@MainActor
protocol ModelManagerBackend: AnyObject {
    func load() async throws -> ModelManagerSnapshot
    func install(entryID: String) throws -> AsyncStream<InstallProgressEvent>
    func importBundle(at: URL, entryID: String) throws -> AsyncStream<InstallProgressEvent>
    func cancel(entryID: String)
    func verify(entryID: String) async throws -> VerifiedTimings
    func deletionImpact(entryID: String) async throws -> DeletionImpact
    func remove(entryID: String, impact: DeletionImpact) async throws
    func setProfile(id: String) async throws
    func measure(entryID: String) async throws -> VerifiedTimings
    func recordSetupChoice(_ choice: SetupChoice) throws
}

/// Better Cartography › Models…: the catalog's models with install, progress, cancel,
/// verify, delete, profile choice and measured stage timings, and the first-run question.
/// The app is fully usable without any model; nothing here blocks a map.
@MainActor @Observable
final class ModelManagerModel {
    struct LiveInstall: Equatable {
        var bytesDone: Int64 = 0
        var bytesTotal: Int64
        /// The first `.downloading` event's instant; elapsed time is measured from it.
        var started: ContinuousClock.Instant?
        var elapsedMs: Double?
        var phase: String = "Waiting to start…"
    }

    private(set) var snapshot: ModelManagerSnapshot?
    private(set) var selectingSystemProfile = false
    @ObservationIgnored private var profileChoiceGeneration = UUID()
    @ObservationIgnored private var refreshGeneration = UUID()
    @ObservationIgnored private var profileWriteTail: (id: UUID, task: Task<Void, Never>)?
    /// Set when the catalog or store cannot be read: maps are unaffected.
    private(set) var unavailable: String?
    /// The outcome of the last action, verbatim.
    private(set) var status: String?
    /// The last outcome per entry.
    private(set) var notes: [String: String] = [:]
    private(set) var live: [String: LiveInstall] = [:]
    /// Entries with a verify, delete or measure in flight.
    private(set) var busy: Set<String> = []
    var selection: String?

    @ObservationIgnored private let backend: any ModelManagerBackend
    @ObservationIgnored private let now: () -> ContinuousClock.Instant

    init(backend: any ModelManagerBackend, now: @escaping () -> ContinuousClock.Instant = { ContinuousClock.now }) {
        self.backend = backend
        self.now = now
    }

    // MARK: - Reading

    var rows: [ModelRow] {
        (snapshot?.rows ?? []).map { row in
            guard let install = live[row.id] else { return row }
            var row = row
            row.state = .installing(bytesDone: install.bytesDone, bytesTotal: install.bytesTotal, elapsedMs: install.elapsedMs)
            return row
        }
    }

    var profiles: [ProfileRow] { snapshot?.profiles ?? [] }
    var selectedRow: ModelRow? { rows.first { $0.id == selection } }
    var selectedProfile: ProfileRow? { profiles.first { $0.id == snapshot?.selectedProfileID } }
    var systemModel: SystemModelStatus? { snapshot?.systemModel }
    /// The first-run question shows until it is answered (and never blocks the app).
    var isFirstRun: Bool { snapshot != nil && snapshot?.setupChoice == nil }

    /// Entries of the active profile that are not verified: the profile stays selected
    /// and the agent reports them missing (deleting one never switches profiles).
    var selectedProfileMissing: [String] { selectedProfile?.blockingEntryIDs ?? [] }

    func reload() {
        Task { await refresh() }
    }

    func refresh() async {
        let request = UUID()
        refreshGeneration = request
        let choice = profileChoiceGeneration
        do {
            let result = try await backend.load()
            guard refreshGeneration == request, profileChoiceGeneration == choice else { return }
            let changed = result != snapshot
            snapshot = result
            unavailable = nil
            if changed { NotificationCenter.default.post(name: .localProfilesUpdated, object: self) }
            if let selection, !rows.contains(where: { $0.id == selection }) { self.selection = nil }
        } catch {
            guard refreshGeneration == request, profileChoiceGeneration == choice else { return }
            snapshot = nil
            unavailable = Self.unavailableText(error)
        }
    }

    func canInstall(_ row: ModelRow) -> Bool {
        guard live[row.id] == nil, !busy.contains(row.id) else { return false }
        switch row.state {
        case .missing, .assetsIncomplete, .staged, .installedUnverified: return true
        case .installing, .verified: return false
        }
    }

    func canCancel(_ row: ModelRow) -> Bool { live[row.id] != nil }

    func canVerify(_ row: ModelRow) -> Bool {
        guard live[row.id] == nil, !busy.contains(row.id) else { return false }
        switch row.state {
        case .verified, .installedUnverified: return true
        default: return false
        }
    }

    func canDelete(_ row: ModelRow) -> Bool {
        guard live[row.id] == nil, !busy.contains(row.id) else { return false }
        return row.state != .missing
    }

    /// Measured only for a verified model of the active profile (the coordinator loads
    /// the active profile's providers; an unverified one is never loaded).
    func canMeasure(_ row: ModelRow) -> Bool {
        guard live[row.id] == nil, busy.isEmpty, case .verified = row.state else { return false }
        return selectedProfile?.entryIDs.contains(row.id) ?? false
    }

    // MARK: - Install and cancel

    /// Install (or resume, or repair) `id` from Hugging Face. The caller has shown the
    /// consent (`installConsent`). Returns the task following the install's events.
    @discardableResult
    func install(_ id: String) -> Task<Void, Never>? {
        start(id) { try self.backend.install(entryID: id) }
    }

    /// Install `id` from an offline bundle directory the user chose.
    @discardableResult
    func importBundle(at url: URL, entryID id: String) -> Task<Void, Never>? {
        start(id) { try self.backend.importBundle(at: url, entryID: id) }
    }

    func cancel(_ id: String) {
        guard live[id] != nil else { return }
        live[id]?.phase = "Cancelling…"
        backend.cancel(entryID: id)
    }

    private func start(_ id: String, _ open: () throws -> AsyncStream<InstallProgressEvent>) -> Task<Void, Never>? {
        guard live[id] == nil else { return nil }
        let stream: AsyncStream<InstallProgressEvent>
        do {
            stream = try open()
        } catch {
            note(id, Self.message(error))
            return nil
        }
        let total = snapshot?.rows.first { $0.id == id }?.totalBytes ?? 0
        let staged: Int64 = if case .staged(let done, _) = snapshot?.rows.first(where: { $0.id == id })?.state { done } else { 0 }
        live[id] = LiveInstall(bytesDone: staged, bytesTotal: total)
        return Task {
            for await event in stream { self.apply(event, to: id) }
            self.live[id] = nil
            await self.refresh()
        }
    }

    /// One install event, applied as it arrives.
    func apply(_ event: InstallProgressEvent, to id: String) {
        switch event {
        case .queued:
            live[id]?.phase = "Waiting to start…"
        case .downloading(let file, _, _, let totalDone, let total):
            let instant = now()
            if live[id]?.started == nil { live[id]?.started = instant }
            live[id]?.bytesDone = totalDone
            live[id]?.bytesTotal = total
            if let started = live[id]?.started { live[id]?.elapsedMs = Self.milliseconds(instant - started) }
            live[id]?.phase = "Downloading \(file)"
        case .verifying(let file):
            if let started = live[id]?.started { live[id]?.elapsedMs = Self.milliseconds(now() - started) }
            live[id]?.phase = "Verifying \(file)"
        case .installing:
            live[id]?.phase = "Moving into place"
        case .installed:
            note(id, "Installed \(id); every file matches the catalog.")
        case .cancelled(let kept):
            note(id, Self.cancelledText(kept))
        case .failed(let message):
            note(id, message)
        }
    }

    // MARK: - Verify, delete, measure

    func verify(_ id: String) async {
        await run(id) {
            _ = try await self.backend.verify(entryID: id)
            return "Verified \(id): every file matches the catalog."
        }
    }

    /// What deleting `id` would do, for the confirmation; nil (with the reason in
    /// `status`) when it cannot be determined.
    func deletionImpact(_ id: String) async -> DeletionImpact? {
        do {
            return try await backend.deletionImpact(entryID: id)
        } catch {
            note(id, Self.message(error))
            return nil
        }
    }

    /// Delete after the user confirmed `impact` (`deleteConsequence`).
    func delete(_ id: String, impact: DeletionImpact) async {
        await run(id) {
            try await self.backend.remove(entryID: id, impact: impact)
            return "Deleted \(id) and reclaimed \(Self.sizeText(impact.bytesReclaimed))."
                + (impact.affectsActiveProfile ? " " + Self.profileKeptAfterDelete : "")
        }
    }

    /// Explicit only (the Measure button): loads the model, warms it and runs one reply.
    func measure(_ id: String) async {
        await run(id) {
            let timings = try await self.backend.measure(entryID: id)
            return "Measured \(id): cold load \(Self.timingText(timings.coldLoadMs)), shader warm-up \(Self.timingText(timings.shaderCompileMs)), warm reply \(Self.timingText(timings.warmResponseMs))."
        }
    }

    private func run(_ id: String, _ action: () async throws -> String) async {
        guard !busy.contains(id), live[id] == nil else { return }
        busy.insert(id)
        do { note(id, try await action()) } catch { note(id, Self.message(error)) }
        busy.remove(id)
        await refresh()
    }

    // MARK: - Profiles and the first-run choice

    func select(profile id: String) async {
        let generation = beginProfileChoice()
        await persistProfileChoice(id: id, setup: nil,
            done: "Selected \(profiles.first { $0.id == id }?.name ?? id).", generation: generation)
    }

    @discardableResult
    func continueWithoutModel() -> Task<Void, Never>? {
        let generation = beginProfileChoice()
        if profileWriteTail == nil {
            record(.none, done: Self.withoutModelText)
            return nil
        }
        return Task {
            await persistProfileChoice(id: nil, setup: SetupChoice.none, done: Self.withoutModelText, generation: generation)
        }
    }

    /// Apple's on-device model needs no install; when it is unavailable the precondition
    /// is shown and nothing is recorded (never retried on its own).
    @discardableResult
    func chooseSystemModel() -> Task<Void, Never>? {
        let generation = beginProfileChoice()
        guard let system = snapshot?.systemModel else { return nil }
        guard system == .available else {
            status = Self.systemText(system)
            return nil
        }
        guard let profile = profiles.first(where: { $0.textEntryID == nil && $0.visionEntryID == nil && $0.selectable }) else {
            status = "Apple’s on-device model is missing from this app’s catalog."
            return nil
        }
        selectingSystemProfile = true
        return Task {
            defer { if profileChoiceGeneration == generation { selectingSystemProfile = false } }
            await persistProfileChoice(id: profile.id, setup: .system,
                done: "Apple’s on-device model is selected. You can install a local model later in this window.", generation: generation)
        }
    }

    /// Install every model the profile names that is not verified yet (the caller showed
    /// each consent), one after another, then select the profile and record the choice.
    /// Stops at the first install that does not finish, leaving the profile unselected.
    @discardableResult
    func chooseProfile(_ id: String) -> Task<Void, Never> {
        let generation = beginProfileChoice()
        return Task {
            for entry in profiles.first(where: { $0.id == id })?.blockingEntryIDs ?? [] {
                guard profileChoiceGeneration == generation else { return }
                if let follow = install(entry) { await follow.value }
                guard profileChoiceGeneration == generation else { return }
                guard case .verified = rows.first(where: { $0.id == entry })?.state else {
                    status = notes[entry] ?? "\(entry) was not installed."
                    return
                }
            }
            await persistProfileChoice(id: id, setup: .profile(id: id),
                done: "Selected \(profiles.first { $0.id == id }?.name ?? id).", generation: generation)
        }
    }

    private func beginProfileChoice() -> UUID {
        profileChoiceGeneration = UUID()
        selectingSystemProfile = false
        return profileChoiceGeneration
    }

    /// A newer choice retires waiting installs. An already issued profile write
    /// may finish, so the newest write waits for it rather than being overwritten.
    private func persistProfileChoice(id: String?, setup: SetupChoice?, done: String, generation: UUID) async {
        let previous = profileWriteTail?.task
        let writeID = UUID()
        let task = Task {
            await previous?.value
            guard profileChoiceGeneration == generation else { return }
            do {
                if let id { try await backend.setProfile(id: id) }
                guard profileChoiceGeneration == generation else { return }
                if let setup { record(setup, done: done) } else { status = done }
            } catch {
                guard profileChoiceGeneration == generation else { return }
                status = Self.message(error)
            }
            await refresh()
        }
        profileWriteTail = (writeID, task)
        await task.value
        if profileWriteTail?.id == writeID { profileWriteTail = nil }
    }

    private func record(_ choice: SetupChoice, done: String) {
        do {
            try backend.recordSetupChoice(choice)
            status = done
            snapshot?.setupChoice = choice
        } catch {
            status = Self.message(error)
        }
    }

    private func note(_ id: String, _ text: String) {
        notes[id] = text
        status = text
    }

    // MARK: - Wording

    static let firstRunTitle = "Choose a model for the agent"
    static let firstRunNotice = "You can use the app without a model; the agent features need one."
    static let withoutModelText =
        "Continue editing maps without starting the agent. Choose a model later in Better Cartography › Models…."
    static let deleteWhileActiveConsequence =
        "Any reply being generated with this model is cancelled; the map, its file, its undo history and the conversation are kept"
    static let profileKeptAfterDelete =
        "The selected profile stays selected and reports the model missing until it is installed again."
    /// Only Apache-2.0 entries are redistributed in offline bundles (#499).
    static let redistributionRule = "Offline bundles carry Apache-2.0 models only."
    static let notMeasured = "not measured"
    static let shaderHelp =
        "Duration of the first-token warm-up task, which includes compiling the GPU shaders; it is not GPU compile time alone."
    static let measureHelp =
        "Unloads the model, loads it again, runs the shader warm-up and one short reply, and records the times for this Mac. Uses several GB of memory while it runs."

    static func licenceNotice(spdx: String, files: [String]) -> String {
        let stated = files.isEmpty ? "" : ", as stated in \(files.joined(separator: ", "))"
        let bundle = spdx == "Apache-2.0" ? "May be included in an offline bundle." : "Not included in offline bundles."
        return "Licence: \(spdx)\(stated). \(bundle) \(redistributionRule)"
    }

    static func installConsent(_ row: ModelRow) -> String {
        "Downloads \(row.name) (\(sizeText(row.totalBytes))) from Hugging Face at the pinned commit \(row.commit.prefix(12)). Every file is checked against the app’s catalog before the model can be used. If you cancel, the files already downloaded are kept and the next install continues from them."
    }

    static func importConsent(_ row: ModelRow, bundle: URL) -> String {
        "Copies \(row.name) (\(sizeText(row.totalBytes))) at commit \(row.commit.prefix(12)) from the offline bundle at \(bundle.path). Every file is checked against the app’s catalog before the model can be used. Nothing is downloaded."
    }

    static func deleteTitle(_ row: ModelRow) -> String { "Delete \(row.name)?" }

    static func deleteConsequence(_ impact: DeletionImpact) -> String {
        var parts = ["Deletes \(impact.entryID) at commit \(impact.commit.prefix(12)) from this Mac and reclaims \(sizeText(impact.bytesReclaimed))."]
        if !impact.supersededCommits.isEmpty {
            let commits = impact.supersededCommits.map { String($0.prefix(12)) }.joined(separator: ", ")
            parts.append("Also deletes the older version\(impact.supersededCommits.count == 1 ? "" : "s") \(commits) that an update replaced.")
        }
        if impact.affectsActiveProfile {
            parts.append(deleteWhileActiveConsequence + ".")
            parts.append(profileKeptAfterDelete)
        } else {
            parts.append("The selected profile does not use it. Maps and conversation history are kept.")
        }
        parts.append("Active replies stop before model files are changed. Start a new reply after deletion finishes.")
        return parts.joined(separator: " ")
    }

    static func cancelledText(_ kept: Int64) -> String {
        kept > 0
            ? "Cancelled. \(sizeText(kept)) already downloaded are kept; install again to continue."
            : "Cancelled. Nothing was downloaded."
    }

    static func systemText(_ status: SystemModelStatus) -> String {
        switch status {
        case .available: "Apple’s on-device model is available on this Mac."
        case .deviceNotEligible: "This Mac can’t run Apple’s on-device model. Install a local model, or continue without one."
        case .appleIntelligenceNotEnabled:
            "Apple’s on-device model needs Apple Intelligence: turn it on in System Settings › Apple Intelligence & Siri, then choose it again."
        case .modelNotReady:
            "Apple’s on-device model is not ready yet (it may still be downloading). Choose it again later, or install a local model."
        case .unsupportedLocale:
            "Apple’s on-device model doesn’t support this Mac’s language or region. Install a local model, or continue without one."
        }
    }

    static func stateText(_ state: ModelRowState) -> String {
        switch state {
        case .missing: "Not installed"
        case .assetsIncomplete: "Assets incomplete"
        case .staged(let done, let total): "Paused: \(sizeText(done)) of \(sizeText(total)) kept"
        case .installing(let done, let total, _): "Installing: \(sizeText(done)) of \(sizeText(total))"
        case .installedUnverified: "Not verified"
        case .verified: "Verified"
        }
    }

    static func progress(_ state: ModelRowState) -> Double? {
        switch state {
        case .staged(let done, let total), .installing(let done, let total, _):
            total > 0 ? min(1, Double(done) / Double(total)) : nil
        default: nil
        }
    }

    static func timings(_ state: ModelRowState) -> VerifiedTimings? {
        if case .verified(let timings) = state { timings } else { nil }
    }

    /// "not measured" for nil; milliseconds under a second, else seconds.
    static func timingText(_ ms: Double?) -> String {
        guard let ms else { return notMeasured }
        if ms < 1000 { return "\(Int(ms.rounded())) ms" }
        return String(format: "%.1f s", ms / 1000)
    }

    static func elapsedText(_ ms: Double?) -> String {
        guard let ms else { return "" }
        let seconds = Int(ms / 1000)
        return String(format: "%d:%02d elapsed", seconds / 60, seconds % 60)
    }

    static func sizeText(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }

    static func unavailableText(_ error: Error) -> String {
        "The model catalog or store can’t be read (\(message(error))). Maps are not affected and can be edited and saved as usual."
    }

    static func message(_ error: Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
    }

    static func milliseconds(_ duration: Duration) -> Double {
        let parts = duration.components
        return Double(parts.seconds) * 1000 + Double(parts.attoseconds) / 1e15
    }
}
