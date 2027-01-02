// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// A single private build per pane. Hold the exact document epoch and
/// reviewed revision throughout the picker and detached worker.
@MainActor @Observable
final class SceneBuildModel {
    private(set) var validation: SceneBuildValidation?
    private(set) var report: SceneBuildReport?
    private(set) var handoff: SceneHandoffReport?
    private(set) var folder: URL?
    private(set) var control: TerrainOperationControl?
    private(set) var waiting = false
    private(set) var stopping = false
    private(set) var message: String?
    private(set) var failed = false
    private var token = UUID()

    func clear() {
        token = UUID()
        control?.cancel()
        control = nil
        validation = nil
        report = nil
        handoff = nil
        folder = nil
        message = nil
        failed = false
        waiting = false
        stopping = false
    }

    func stop() {
        control?.cancel()
        stopping = true
    }

    enum Step: Sendable {
        case validate, build(URL, SceneTransferApproval? = nil), verify(URL)
        case handoff(URL, SceneTransferApproval)
        case validateGeometry, validateMaterial(SceneGlbMaterial)
        case geometry(URL, SceneTransferApproval, material: SceneGlbMaterial? = nil)
    }

    @discardableResult
    func run(_ step: Step, engine: Engine, scene: String, profile: String,
             revision: UInt64) -> Task<Void, Never>? {
        guard !waiting else { return nil }
        let owner = engine.documentLifecycleControl()
        let ticket = UUID()
        token = ticket
        waiting = true
        failed = false
        message = nil
        stopping = false
        return Task { [weak self] in
            guard let self, ticket == self.token else { return }
            defer {
                if ticket == self.token {
                    self.waiting = false
                    self.control = nil
                    self.stopping = false
                }
            }
            @MainActor func current() -> Bool {
                ticket == self.token && !owner.isClosed()
                    && owner.incarnationId() == engine.documentLifecycleControl().incarnationId()
            }
            guard current() else { return }
            do {
                switch step {
                case .validate, .validateGeometry, .validateMaterial:
                    self.validation = nil
                    let checked = try await Task.detached(priority: .userInitiated) {
                        if case .validateMaterial(let material) = step {
                            return try engine.validateSceneMaterial(sceneId: scene, profileId: profile,
                                                                    expectedRevision: revision, material: material)
                        }
                        if case .validateGeometry = step {
                            return try engine.validateSceneGlb(sceneId: scene, profileId: profile, expectedRevision: revision)
                        }
                        return try engine.validateSceneBuild(sceneId: scene, profileId: profile, expectedRevision: revision)
                    }.value
                    guard current(), engine.revision() == revision else { return }
                    self.validation = checked
                case .build(let destination, let review):
                    let stop = try TerrainOperationControl()
                    self.control = stop
                    let receipt = try await Task.detached(priority: .userInitiated) {
                        if let review {
                            return try engine.runGuideProbe(sceneId: scene, profileId: profile, expectedRevision: revision,
                                                            approval: review, folder: destination.path, control: stop)
                        }
                        return try engine.testSceneBuild(sceneId: scene, profileId: profile, expectedRevision: revision,
                                                  folder: destination.path, control: stop)
                    }.value
                    guard current() else { return }
                    // Successful publication is authoritative even when Stop
                    // arrived after its external effect was admitted.
                    self.handoff = nil
                    self.report = receipt
                    self.folder = destination
                    self.message = stop.isCancelled() ? "Committed before Stop. Inspect the receipt." : "Private build verified."
                case .geometry(let destination, let approval, let material):
                    self.report = nil
                    self.folder = nil
                    self.handoff = nil
                    guard !self.stopping else {
                        self.message = "Stopped before export."
                        return
                    }
                    let stop = try material == nil ? TerrainOperationControl() : TerrainOperationControl.forSceneMaterial()
                    self.control = stop
                    let receipt = try await Task.detached(priority: .userInitiated) {
                        if let material {
                            return try engine.exportSceneMaterial(sceneId: scene, profileId: profile,
                                expectedRevision: revision, material: material, approval: approval,
                                folder: destination.path, control: stop)
                        }
                        return try engine.exportSceneGlb(sceneId: scene, profileId: profile, expectedRevision: revision,
                                                         approval: approval, folder: destination.path, control: stop)
                    }.value
                    guard current() else { return }
                    self.report = receipt
                    self.folder = destination
                    let completed = material == nil ? "Geometry exported." : "Model exported with embedded textures."
                    self.message = stop.isCancelled() ? "Saved before Stop. Inspect the receipt." : completed
                case .handoff(let destination, let approval):
                    let stop = try TerrainOperationControl()
                    self.control = stop
                    let receipt = try await Task.detached(priority: .userInitiated) {
                        try engine.exportSceneHandoff(sceneId: scene, profileId: profile, expectedRevision: revision,
                                                      approval: approval, acceptLosses: true,
                                                      folder: destination.path, control: stop)
                    }.value
                    guard current() else { return }
                    self.report = nil
                    self.handoff = receipt
                    self.folder = destination
                    self.message = "Static copy saved with credits and a loss report."
                case .verify(let destination):
                    let receipt = try await Task.detached(priority: .userInitiated) {
                        try engine.verifySceneBuild(folder: destination.path)
                    }.value
                    guard current() else { return }
                    guard receipt.sceneId == scene, receipt.profileId == profile else {
                        throw EngineError.Failed(message: "This receipt belongs to another scene or profile.")
                    }
                    self.handoff = nil
                    self.report = receipt
                    self.folder = destination
                    self.message = "Artifact sizes and hashes verified."
                }
            } catch {
                guard current() else { return }
                self.failed = true
                self.message = tableErrorMessage(error)
            }
        }
    }
}

@MainActor
struct StudioSceneBuild: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    let profile: PublishedSceneProfile
    let owner: DocumentLifecycleControl
    @State private var build = SceneBuildModel()
    @State private var approval: SceneTransferApproval?
    @State private var showingLosses = false
    @State private var showingGeometry = false
    @State private var artistKit: SceneKitModel?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if profile.settings.target == "model", let revision = model.catalog?.revision {
                HStack {
                    Button("Portable GLB…", systemImage: "cube") { showingGeometry = true }
                        .buttonStyle(.borderedProminent)
                        .disabled(profile.stale || build.waiting)
                    Button("Artist Kit…", systemImage: "shippingbox") {
                        artistKit = SceneKitModel(source: .init(model: model, scene: scene, profile: profile,
                                                                 revision: revision, owner: owner))
                    }
                    .disabled(profile.stale || build.waiting || model.preventsEdits)
                    .sheet(item: $artistKit) { kit in SceneKitSheet(kit: kit) }
                    Text("\(profile.settings.heightFactor.formatted())× height · metres")
                        .foregroundStyle(.secondary)
                }
                .sheet(isPresented: $showingGeometry) {
                    SceneGeometrySheet(model: model, scene: scene, profile: profile, revision: revision)
                }
                DisclosureGroup("Private test build") { privateBuild }
            } else {
                Text("Private test build").font(.headline)
                privateBuild
            }
        }
        .onChange(of: scene.sceneId) { build.clear() }
        .onChange(of: profile.profileId) { build.clear() }
        .onDisappear { build.clear() }
    }

    private var privateBuild: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Check the profile, read the clipped terrain and save measurements with a private receipt. Keep this folder local.")
                .font(.callout).foregroundStyle(.secondary)
            if let revision = model.catalog?.revision {
                if profile.settings.target != "model" {
                    SceneTransferReview(model: model, scene: scene, profile: profile, approval: $approval)
                }
                actions(revision)
                if profile.settings.target == "page" {
                    Button("Save Static Copy…") { showingLosses = true }
                        .disabled(approval == nil || profile.stale || build.waiting)
                        .confirmationDialog("Save a flattened screen preview?", isPresented: $showingLosses) {
                            Button("Accept Losses and Choose Folder…") {
                                guard let approval else { return }
                                choose(revision, verify: false, review: approval, handoff: true)
                            }
                        } message: {
                            Text("The 960 × 640 PNG omits editable layers, labels, vector overlays, coordinates, heights and print layout. Share it with the credits and loss report. Your project stays unchanged.")
                        }
                    Text("The private experiment uses a 12 × 8 inch page at 300 ppi, a saved color view and visible water. The model keeps true heights. Both use up to 257 samples per side.")
                        .font(.callout).foregroundStyle(.secondary)
                    Button("Test GLB and Proof…") {
                        guard let approval else { return }
                        choose(revision, verify: false, review: approval)
                    }.disabled(approval == nil || profile.stale || build.waiting ||
                               build.validation?.revision != revision || build.validation?.fingerprint != profile.fingerprint)
                }
                if let checked = build.validation, checked.revision == revision {
                    Text("\(checked.dependencies) dependencies · \(checked.artifactLimit.formatted()) byte limit")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
            if let message = build.message {
                Text(message).foregroundStyle(build.failed ? Color.orange : Color.secondary)
            }
            if let result = build.handoff, let url = build.folder {
                DisclosureGroup("Static copy · \(url.lastPathComponent)") {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("scene.png · \(result.bytes.formatted()) bytes")
                        Text(result.imageSha256).font(.caption.monospaced())
                        ForEach(result.losses, id: \.self) { Text($0) }
                        ForEach(result.attribution, id: \.self) { Text($0) }
                        Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                    }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
                }
            }
            if let report = build.report, let url = build.folder {
                DisclosureGroup("Receipt · \(url.lastPathComponent)") {
                    VStack(alignment: .leading, spacing: 6) {
                        if profile.stale || report.fingerprint != profile.fingerprint {
                            Label("Earlier profile inputs. Validate before rebuilding.", systemImage: "exclamationmark.triangle")
                        }
                        Text("\(report.writer) · Engine \(report.engineVersion)")
                        Text("Job \(report.jobId) · Revision \(report.revision)")
                        if let metrics = report.glb {
                            SceneGeometryMeasurements(metrics: metrics, components: report.components)
                        }
                        Text("\(report.artifactBytes.formatted()) bytes · \(report.preparationMs.formatted()) ms · \(report.peakReservedBytes.formatted()) bytes reserved at peak")
                        ForEach(report.products, id: \.name) { product in
                            Text("\(product.name) · \(product.bytes.formatted()) bytes")
                            Text(product.sha256).font(.caption.monospaced())
                        }
                        ForEach(report.warnings, id: \.self) { Text($0) }
                        Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                    }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
                }
            }
        }
    }

    @ViewBuilder private func actions(_ revision: UInt64) -> some View {
        if build.waiting {
            HStack {
                ProgressView().controlSize(.small)
                Text(build.stopping ? "Stopping…" : "Checking inputs and files…")
                if build.control != nil {
                    Button("Stop") { build.stop() }.disabled(build.stopping)
                }
            }
        } else {
            ViewThatFits(in: .horizontal) {
                HStack { buttons(revision) }
                VStack(alignment: .leading) { buttons(revision) }
            }
        }
    }

    @ViewBuilder private func buttons(_ revision: UInt64) -> some View {
        Button("Validate") {
            build.run(.validate, engine: model.document.engine, scene: scene.sceneId,
                      profile: profile.profileId, revision: revision)
        }
        Button(build.failed ? "Retry…" : "Build…") { choose(revision, verify: false) }
            .disabled(profile.stale || build.validation?.revision != revision || build.validation?.fingerprint != profile.fingerprint)
        Button("Inspect Receipt…") { choose(revision, verify: true) }
    }

    private func choose(_ revision: UInt64, verify: Bool, review: SceneTransferApproval? = nil, handoff: Bool = false) {
        let engine = model.document.engine
        let owner = engine.documentLifecycleControl()
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = !verify
        panel.message = verify ? "Choose the private build folder." : "Choose a parent folder for a new private build. Existing files stay untouched."
        if review != nil {
            panel.message = "Choose a parent folder for a private GLB, a CPU proof and their measurements. The receipt includes local source decisions. Keep it private."
        }
        if handoff { panel.message = "Choose a parent folder for the PNG and its loss report." }
        panel.prompt = verify ? "Inspect" : handoff ? "Save Static Copy" : "Build"
        guard panel.runModal() == .OK, let url = panel.url, model.active,
              !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
              model.selection == scene.sceneId else { return }
        let path = url.appending(path: "Scene Test \(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        guard review == nil || review == approval else { return }
        if handoff {
            guard let review else { return }
            let folder = url.appending(path: "Static Scene \(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
            build.run(.handoff(folder, review), engine: engine, scene: scene.sceneId,
                      profile: profile.profileId, revision: revision)
            return
        }
        build.run(verify ? .verify(url) : .build(path, review), engine: engine, scene: scene.sceneId,
                  profile: profile.profileId, revision: revision)
    }
}
