// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

/// Better Cartography › Models…: the first-run question, the catalog's models with
/// their state, progress, licence and per-stage timings, the profile choice and the
/// install/cancel/import/verify/measure/delete controls (#503). Presentation only:
/// `ModelManagerController` sends every action to the app's `ModelManagement` (#42).
struct ModelManagerSheet: View {
    @Bindable var model: ModelManagerModel
    let controller: ModelManagerController

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if model.isFirstRun { firstRun }
            HStack(spacing: 12) {
                LocalProfileSummary(status: model.snapshot?.readiness ?? .checking)
                Spacer()
                Button("Check Again") { model.reload() }
            }
            Text("Models run on this Mac. Install asks for confirmation before downloading. Import Bundle uses local files.")
                .font(.callout).foregroundStyle(.secondary)
            if let unavailable = model.unavailable {
                Label(unavailable, systemImage: "exclamationmark.triangle")
                    .frame(maxWidth: .infinity, minHeight: 160, alignment: .topLeading)
            } else {
                table
                details
                profilePicker
            }
            if let status = model.status {
                Text(status).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            }
            buttons
        }
        .padding(20)
        .frame(minWidth: 940, minHeight: 520)
    }

    // MARK: - First run

    private var firstRun: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                Text(ModelManagerModel.firstRunTitle).font(.headline)
                Text(ModelManagerModel.firstRunNotice)
                if let system = model.systemModel {
                    Label(ModelManagerModel.systemText(system),
                          systemImage: system == .available ? "checkmark.circle" : "info.circle")
                        .font(.callout)
                }
                HStack {
                    Button("Use Apple’s On-Device Model") { model.chooseSystemModel() }
                    Menu("Other Local Profiles") {
                        ForEach(model.profiles.filter { $0.textEntryID != nil || $0.visionEntryID != nil }) { profile in
                            Button(profile.blockingEntryIDs.isEmpty ? "Use \(profile.name)" : "Install \(profile.name)…") {
                                controller.confirmProfile(profile)
                            }
                        }
                    }.fixedSize()
                    Spacer()
                    Button("Continue Without a Model") { model.continueWithoutModel() }
                }.disabled(model.selectingSystemProfile)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(4)
        }
        .accessibilityLabel("First-run model choice")
    }

    // MARK: - Models

    private var table: some View {
        Table(model.rows, selection: $model.selection) {
            TableColumn("Model", value: \.name).width(min: 215, ideal: 280)
            TableColumn("Role", value: \.role).width(50)
            TableColumn("Size") { Text(ModelManagerModel.sizeText($0.totalBytes)) }.width(70)
            TableColumn("Licence", value: \.licenceSPDX).width(80)
            TableColumn("State") { row in stateCell(row) }.width(min: 160, ideal: 200)
        }
        .frame(minHeight: 130)
        .accessibilityLabel("Models in the catalog")
    }

    @ViewBuilder
    private func stateCell(_ row: ModelRow) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(ModelManagerModel.stateText(row.state))
            if case .assetsIncomplete(let missing) = row.state {
                Text(missing.prefix(3).map { String($0.prefix(80)) }.joined(separator: ", "))
                    .font(.caption2).foregroundStyle(.secondary)
            }
            if let fraction = ModelManagerModel.progress(row.state) {
                ProgressView(value: fraction).controlSize(.small)
            }
            if case .installing(_, _, let elapsed) = row.state {
                Text([model.live[row.id]?.phase, ModelManagerModel.elapsedText(elapsed)].compactMap(\.self)
                    .filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.caption2).foregroundStyle(.secondary)
            }
        }
    }

    private func timing(_ row: ModelRow, help: String? = nil, _ value: (VerifiedTimings) -> Double?) -> some View {
        let timings = ModelManagerModel.timings(row.state)
        let text = timings.map { ModelManagerModel.timingText(value($0)) } ?? "—"
        return Text(text)
            .foregroundStyle(text == ModelManagerModel.notMeasured ? .secondary : .primary)
            .help([help, timings?.measuredOn.map { "Measured on \($0)" }].compactMap(\.self).joined(separator: "\n"))
    }

    @ViewBuilder
    private var details: some View {
        if let row = model.selectedRow {
            VStack(alignment: .leading, spacing: 4) {
                Text("\(row.repo) @ \(row.commit.prefix(12))").font(.caption.monospaced()).textSelection(.enabled)
                Text(ModelManagerModel.licenceNotice(spdx: row.licenceSPDX, files: row.licenceFiles)).font(.caption)
                if ModelManagerModel.timings(row.state) != nil {
                    HStack(spacing: 12) {
                        Group {
                            Text("Download")
                            timing(row) { $0.downloadMs }
                            Text("Verify")
                            timing(row) { $0.verificationMs }
                            Text("Cold load")
                            timing(row) { $0.coldLoadMs }
                            Text("Shaders")
                            timing(row, help: ModelManagerModel.shaderHelp) { $0.shaderCompileMs }
                            Text("Warm reply")
                            timing(row) { $0.warmResponseMs }
                        }
                    }.font(.caption).monospacedDigit()
                }
                if let measuredOn = ModelManagerModel.timings(row.state)?.measuredOn {
                    Text("Cold load, shaders and warm reply measured on \(measuredOn).").font(.caption).foregroundStyle(.secondary)
                }
                if let note = model.notes[row.id] {
                    Text(note).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
        } else {
            Text("Select a model to see its licence, version and the last result.").font(.caption).foregroundStyle(.secondary)
        }
    }

    private var profilePicker: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Picker("Profile", selection: Binding(get: {
                    guard let snapshot = model.snapshot, snapshot.profileChosen,
                          snapshot.profileProblem == nil, model.selectedProfile != nil else { return "" }
                    return snapshot.selectedProfileID ?? ""
                },
                                                     set: { id in Task { await model.select(profile: id) } })) {
                    Text("Choose a profile…").tag("").disabled(true)
                    ForEach(model.profiles) { profile in
                        Text(profile.name + (profile.recommended ? " (recommended)" : "")).tag(profile.id)
                            .disabled(!profile.selectable)
                    }
                }.disabled(model.selectingSystemProfile)
                .fixedSize()
                if model.snapshot?.profileChosen == false, let candidate = model.selectedProfile {
                    Text("Suggested · " + candidate.name).font(.caption).foregroundStyle(.secondary)
                }
            }
            if model.snapshot?.profileChosen == true && !model.selectedProfileMissing.isEmpty {
                Label("The selected profile needs \(model.selectedProfileMissing.joined(separator: ", ")): install \(model.selectedProfileMissing.count == 1 ? "it" : "them") before the agent can use it.",
                      systemImage: "exclamationmark.circle")
                    .font(.caption)
            }
            if !model.isFirstRun, let system = model.systemModel {
                Text(ModelManagerModel.systemText(system)).font(.caption).foregroundStyle(.secondary)
            }
            Text("Changing the profile or deleting a model stops active replies. Start a new reply after it finishes.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    // MARK: - Buttons

    private var buttons: some View {
        HStack {
            let row = model.selectedRow
            Button("Install…") { if let row { controller.confirmInstall(row) } }
                .disabled(row.map { !model.canInstall($0) } ?? true)
            Button("Cancel Install") { if let row { model.cancel(row.id) } }
                .disabled(row.map { !model.canCancel($0) } ?? true)
            Button("Import Bundle…") { if let row { controller.importBundle(for: row) } }
                .disabled(row.map { !model.canInstall($0) } ?? true)
                .help("Install the selected model from an offline bundle directory, without downloading.")
            Button("Verify") { if let row { Task { await model.verify(row.id) } } }
                .disabled(row.map { !model.canVerify($0) } ?? true)
                .help("Hash every file again and compare it with the catalog.")
            Button("Measure") { if let row { Task { await model.measure(row.id) } } }
                .disabled(row.map { !model.canMeasure($0) } ?? true)
                .help(ModelManagerModel.measureHelp)
            Button("Delete…") { if let row { controller.confirmDelete(row) } }
                .disabled(row.map { !model.canDelete($0) } ?? true)
            Spacer()
            Button("Done") { controller.close() }
                .keyboardShortcut(.defaultAction)
        }
    }
}

/// The window's CartoAgent side: maps `ModelManagement` (#42) to the model, and owns
/// the consent alerts and the bundle chooser. One instance, held by the window.
@MainActor
final class ModelManagerController: ModelManagerBackend {
    private let management: ModelManagement
    private let store: LocalModelStore
    private let timing: ModelTimingRunner
    /// Catalog entries as last shown: an install's consent is built from what the user saw.
    private var entries: [String: ModelCatalog.Entry] = [:]
    private var handles: [String: InstallHandle] = [:]
    /// Cancels that arrived before the install's handle did.
    private var cancelRequested: Set<String> = []
    weak var window: NSWindow?
    weak var model: ModelManagerModel?

    init(management: ModelManagement, store: LocalModelStore, coordinator: ResourceCoordinator) {
        self.management = management
        self.store = store
        timing = ModelTimingRunner(management: management, coordinator: coordinator)
    }

    // MARK: Backend

    func load() async throws -> ModelManagerSnapshot {
        let statuses = await management.list()
        let catalog = await management.catalog
        let profile = await management.profile()
        entries = Dictionary(uniqueKeysWithValues: statuses.map { ($0.entry.id, $0.entry) })
        let rows = statuses.map { status in
            let entry = status.entry
            return ModelRow(id: entry.id, name: entry.repo.split(separator: "/").last.map(String.init) ?? entry.repo,
                            repo: entry.repo, commit: entry.commit, role: entry.role.rawValue, totalBytes: entry.totalBytes,
                            licenceSPDX: entry.licence.spdx, licenceFiles: entry.licence.files,
                            state: state(of: status))
        }
        let verified = Set(rows.compactMap { row -> String? in
            if case .verified = row.state { return row.id }
            return nil
        })
        let system = Self.system(await SystemModelProvider().availability())
        let profiles = Self.profileRows(catalog: catalog, verified: verified, system: system)
        let saved: ModelProfile?
        var problem: String?
        do {
            saved = try ProfileStore(url: store.profileURL).load()
            if let saved {
                let current = catalog.profile(id: saved.id)
                if current?.text != saved.text || current?.vision != saved.vision {
                    problem = "The saved model versions differ from this catalog. Choose a current profile in Models."
                }
            }
        } catch {
            saved = nil
            problem = "The saved profile cannot be read. Choose a profile again. " + error.localizedDescription
        }
        var providerProblem: String?
        if let saved, problem == nil, profiles.first(where: { $0.id == saved.id })?.selectable == true {
            do {
                let checked = try await management.checkSelectedProfile()
                if checked.id != saved.id || checked.text != saved.text || checked.vision != saved.vision {
                    providerProblem = "The local profile changed. Check again before sending."
                }
            } catch { providerProblem = AgentChatModel.errorText(error) }
        }
        // An unreadable setup record asks the first-run question again, visibly.
        let setup = (try? ModelSetupStore(url: store.setupURL).load())?.kind
        let choice = setup.map(Self.choice)
        return ModelManagerSnapshot(rows: rows, profiles: profiles, selectedProfileID: saved?.id ?? profile.id,
                                    profileChosen: saved != nil, systemModel: system, setupChoice: choice,
                                    profileProblem: problem, providerProblem: providerProblem)
    }

    static func profileRows(catalog: ModelCatalog, verified: Set<String>, system: SystemModelStatus) -> [ProfileRow] {
        catalog.profiles.map { candidate in
            let ids = candidate.references.map { reference -> String? in
                reference.reference.kind == .system ? nil : catalog.entry(repo: reference.reference.repo)?.id
            }
            let text = ids.first ?? nil
            let vision = ids.count > 1 ? ids[1] : nil
            let blocking = [text, vision].compactMap(\.self).filter { !verified.contains($0) }
            let systemAvailable = !candidate.references.contains { $0.reference.kind == .system } || system == .available
            return ProfileRow(id: candidate.id, name: candidate.name, textEntryID: text, visionEntryID: vision,
                              recommended: candidate.recommended, selectable: blocking.isEmpty && systemAvailable, blockingEntryIDs: blocking)
        }
    }

    private func state(of status: ModelManagement.CatalogStatus) -> ModelRowState {
        let mapped: ModelRowState
        switch status.state {
        case .missing: mapped = .missing
        case .installing(let progress):
            return status.installingNow || handles[status.entry.id] != nil
                ? .installing(bytesDone: progress.bytesDone, bytesTotal: progress.bytesTotal, elapsedMs: nil)
                : .staged(bytesDone: progress.bytesDone, bytesTotal: progress.bytesTotal)
        case .installedUnverified: mapped = .installedUnverified
        case .verified(let record): mapped = .verified(timings(record))
        }
        do {
            _ = try store.installedSnapshot(for: status.entry.reference, role: status.entry.role)
        } catch {
            switch error {
            case .assetsIncomplete(_, let missing): return .assetsIncomplete(missing: missing)
            case .assetsMissing: return .missing
            default: break
            }
        }
        return mapped
    }

    /// Download and verification from the record; the rest from a Measure run, if any.
    private func timings(_ record: InstallRecord) -> VerifiedTimings {
        let measured = store.measuredTimings(repo: record.repo, commit: record.commit)
        return VerifiedTimings(downloadMs: record.timings.downloadMs, verificationMs: record.timings.verificationMs,
                               coldLoadMs: measured?.coldLoadMs, shaderCompileMs: measured?.shaderCompileMs,
                               warmResponseMs: measured?.warmResponseMs,
                               measuredOn: measured.map { ModelTimingRunner.hostText($0.host) })
    }

    func install(entryID: String) throws -> AsyncStream<InstallProgressEvent> {
        let consent = InstallConsent(for: try entry(entryID))
        return follow(entryID) { management in try await management.install(entryID: entryID, consent: consent) }
    }

    func importBundle(at url: URL, entryID: String) throws -> AsyncStream<InstallProgressEvent> {
        let consent = InstallConsent(for: try entry(entryID))
        return follow(entryID) { management in try await management.importBundle(at: url, consent: consent) }
    }

    private func entry(_ id: String) throws -> ModelCatalog.Entry {
        guard let entry = entries[id] else { throw ModelManagerMessage(text: Self.message(InstallError.notInCatalog(id))) }
        return entry
    }

    /// Starts the install and forwards its events. A refusal before it starts (busy,
    /// consent, bundle mismatch) arrives as `.failed` with the installer's wording.
    private func follow(_ id: String,
                        _ start: @escaping @Sendable (ModelManagement) async throws -> InstallHandle) -> AsyncStream<InstallProgressEvent> {
        let (stream, continuation) = AsyncStream.makeStream(of: InstallProgressEvent.self)
        let management = management
        Task {
            do {
                let handle = try await start(management)
                handles[id] = handle
                if cancelRequested.remove(id) != nil { handle.cancel() }
                for await event in handle.events { continuation.yield(map(event)) }
            } catch {
                continuation.yield(.failed(message: Self.message(error)))
            }
            handles[id] = nil
            cancelRequested.remove(id)
            continuation.finish()
        }
        return stream
    }

    private func map(_ event: InstallEvent) -> InstallProgressEvent {
        switch event {
        case .queued: .queued
        case .downloading(let file, let done, let total, let totalDone, let all):
            .downloading(file: file, bytesDone: done, bytesTotal: total, totalDone: totalDone, total: all)
        case .verifying(let file): .verifying(file: file)
        case .installing: .installing
        case .installed(let record): .installed(timings(record))
        case .cancelled(let kept): .cancelled(partialBytesKept: kept)
        case .failed(let error): .failed(message: Self.message(error))
        }
    }

    func cancel(entryID: String) {
        if let handle = handles[entryID] { handle.cancel() } else { cancelRequested.insert(entryID) }
    }

    func verify(entryID: String) async throws -> VerifiedTimings {
        let report = try await management.verify(entryID: entryID)
        guard report.allOK, let record = report.record else {
            let bad = report.files.filter { !$0.ok }.map(\.path)
            throw ModelManagerMessage(text: "\(bad.count) file\(bad.count == 1 ? " does" : "s do") not match the catalog (\(bad.joined(separator: ", "))). The install record was withdrawn, so the model is not loaded; install it again to repair it.")
        }
        return timings(record)
    }

    func deletionImpact(entryID: String) async throws -> DeletionImpact {
        let consent = try await management.deletionImpact(entryID: entryID)
        return DeletionImpact(entryID: consent.entryID, commit: consent.commit, bytesReclaimed: consent.bytesReclaimed,
                              affectsActiveProfile: consent.affectsActiveProfile, supersededCommits: consent.supersededCommits)
    }

    func remove(entryID: String, impact: DeletionImpact) async throws {
        let consent = DeleteConsent(entryID: impact.entryID, commit: impact.commit, bytesReclaimed: impact.bytesReclaimed,
                                    affectsActiveProfile: impact.affectsActiveProfile, supersededCommits: impact.supersededCommits)
        // A cancelled SDK generation alone does not revoke an already entered
        // engine tool. Retire actual Chat controls before changing model files,
        // and hold new native starts until the real removal callback settles.
        try await AgentNativePreparationActivity.shared.performModelTransition(
            stopChats: { MapDocument.stopChatsForNativeActivity() },
            operation: { try await self.management.remove(entryID: entryID, consent: consent) })
    }

    func setProfile(id: String) async throws {
        do {
            _ = try await AgentNativePreparationActivity.shared.performModelTransition(
                stopChats: { MapDocument.stopChatsForNativeActivity() },
                operation: { try await self.management.setProfile(id: id) })
        } catch let error as ModelManagement.ProfileError {
            switch error {
            case .unknownProfile(let id): throw ModelManagerMessage(text: "\(id) is not a profile in this app’s model catalog.")
            case .notVerified(let repo):
                throw ModelManagerMessage(text: "\(repo) is not installed and verified at its pinned commit. Install it first.")
            }
        }
    }

    func measure(entryID: String) async throws -> VerifiedTimings {
        let entry = try entry(entryID)
        _ = try await timing.measure(entry: entry)
        guard let record = store.installRecord(repo: entry.repo, commit: entry.commit) else {
            throw ModelManagerMessage(text: "\(entryID) is no longer verified.")
        }
        return timings(record)
    }

    func recordSetupChoice(_ choice: SetupChoice) throws {
        let kind: ModelSetupChoice.Kind = switch choice {
        case .system: .system
        case .profile(let id): .profile(id: id)
        case .none: .none
        }
        try ModelSetupStore(url: store.setupURL).save(ModelSetupChoice(kind: kind, appBuild: ModelTimingRunner.appBuild))
    }

    static func choice(_ kind: ModelSetupChoice.Kind) -> SetupChoice {
        switch kind {
        case .system: .system
        case .profile(let id): .profile(id: id)
        case .none: .none
        }
    }

    /// `SystemModelProvider.availability()`, one to one (`.busy` and the asset reasons
    /// do not occur for the system model; they read as not ready).
    static func system(_ availability: ProviderAvailability) -> SystemModelStatus {
        switch availability {
        case .available: .available
        case .unavailable(.deviceNotEligible): .deviceNotEligible
        case .unavailable(.appleIntelligenceNotEnabled): .appleIntelligenceNotEnabled
        case .unavailable(.unsupportedLocale): .unsupportedLocale
        case .unavailable(.modelNotReady), .busy, .unavailable: .modelNotReady
        }
    }

    static func message(_ error: any Error) -> String {
        (error as? LocalizedError)?.errorDescription ?? String(describing: error)
    }

    // MARK: Alerts and panels

    /// A snapshot only. The installer accounts for partial data, reserves
    /// space and checks again immediately before writing.
    private var installStorage: String {
        guard let free = try? ModelInstaller.volumeAvailableCapacityForImportantUsage(store.rootDirectory), free > 0 else {
            return "Free space unavailable. The installer checks storage before downloading."
        }
        return ModelManagerModel.sizeText(free) + " available on the model volume. The installer checks the remaining download plus a storage margin."
    }

    func confirmInstall(_ row: ModelRow) {
        confirm(title: "Install \(row.name)?",
                message: installStorage + "\n\n" + ModelManagerModel.installConsent(row) + "\n\n" + ModelManagerModel.licenceNotice(spdx: row.licenceSPDX, files: row.licenceFiles),
                button: "Install") { [weak self] in self?.model?.install(row.id) }
    }

    func importBundle(for row: ModelRow) {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.message = "Choose an offline model bundle folder (it holds model-bundle.json)."
        panel.prompt = "Choose Bundle"
        let handler: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .OK, let url = panel.url else { return }
            MainActor.assumeIsolated {
                self?.confirm(title: "Import \(row.name) from the bundle?",
                              message: ModelManagerModel.importConsent(row, bundle: url) + "\n\n"
                                  + ModelManagerModel.licenceNotice(spdx: row.licenceSPDX, files: row.licenceFiles),
                              button: "Import") { [weak self] in self?.model?.importBundle(at: url, entryID: row.id) }
            }
        }
        if let window { panel.beginSheetModal(for: window, completionHandler: handler) } else { handler(panel.runModal()) }
    }

    func confirmDelete(_ row: ModelRow) {
        Task {
            guard let model, let impact = await model.deletionImpact(row.id) else { return }
            confirm(title: ModelManagerModel.deleteTitle(row), message: ModelManagerModel.deleteConsequence(impact),
                    button: "Delete", destructive: true) { [weak self] in
                guard let model = self?.model else { return }
                Task { await model.delete(row.id, impact: impact) }
            }
        }
    }

    /// The first-run profile choice: one consent listing every model it still needs.
    func confirmProfile(_ profile: ProfileRow) {
        guard let model else { return }
        let needed = model.rows.filter { profile.blockingEntryIDs.contains($0.id) }
        guard !needed.isEmpty else {
            model.chooseProfile(profile.id)
            return
        }
        let message = needed.map { ModelManagerModel.installConsent($0) + " " + ModelManagerModel.licenceNotice(spdx: $0.licenceSPDX, files: $0.licenceFiles) }
            .joined(separator: "\n\n")
        confirm(title: "Install \(profile.name)?", message: installStorage + "\n\n" + message, button: "Install") { [weak self] in
            self?.model?.chooseProfile(profile.id)
        }
    }

    func close() {
        window?.performClose(nil)
    }

    private func confirm(title: String, message: String, button: String, destructive: Bool = false,
                         action: @escaping @MainActor () -> Void) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        let confirm = alert.addButton(withTitle: button)
        confirm.hasDestructiveAction = destructive
        alert.addButton(withTitle: "Cancel")
        let handler: (NSApplication.ModalResponse) -> Void = { response in
            if response == .alertFirstButtonReturn { MainActor.assumeIsolated { action() } }
        }
        if let window { alert.beginSheetModal(for: window, completionHandler: handler) } else { handler(alert.runModal()) }
    }
}
