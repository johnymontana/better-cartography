// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// An approval belongs to one export of this saved profile. A changed map,
/// a cancelled review or closing the sheet requires another review.
@MainActor
struct SceneGeometrySheet: View {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    let profile: PublishedSceneProfile
    let revision: UInt64
    @State private var build: SceneBuildModel
    @State private var approval: SceneTransferApproval?
    @State private var changed = false
    @Environment(\.dismiss) private var dismiss

    init(model: StudioSceneModel, scene: TerrainSceneSummary, profile: PublishedSceneProfile,
         revision: UInt64, build: SceneBuildModel = SceneBuildModel()) {
        self.model = model
        self.scene = scene
        self.profile = profile
        self.revision = revision
        _build = State(initialValue: build)
    }

    private var settings: PublishingSettings { profile.settings }
    private var ready: Bool {
        !changed && !profile.stale && !build.waiting && model.catalog?.revision == revision
            && build.validation?.revision == revision && build.validation?.fingerprint == profile.fingerprint
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Portable GLB", systemImage: "cube").font(.title2.bold())
            Text(profile.name).font(.headline).lineLimit(1)
            GroupBox {
                VStack(alignment: .leading, spacing: 7) {
                    LabeledContent("Geometry", value: settings.heightFactor == 1
                        ? "True scale · 1×" : "\(settings.heightFactor.formatted())× height about \(settings.pivotM.formatted()) m")
                        .fontWeight(.medium)
                    LabeledContent("Clip", value: "\(clipWidth) × \(clipHeight) m")
                    LabeledContent("Local axes", value: "+X east · +Y up · +Z south")
                    Text("All slopes, including hidden faces. Gaps stay open. Includes normals and UVs.")
                        .fixedSize(horizontal: false, vertical: true)
                    Text("Water, textures, labels, features and cameras stay in Studio.")
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(6)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let metrics = build.report?.glb, let folder = build.folder {
                        Label {
                            Text(build.message ?? "Geometry exported.").font(.headline)
                        } icon: {
                            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                        }
                        SceneGeometryMeasurements(metrics: metrics)
                        HStack {
                            Label(folder.lastPathComponent, systemImage: "folder")
                                .lineLimit(1).truncationMode(.middle).help(folder.path)
                            Button("Show in Finder") {
                                NSWorkspace.shared.activateFileViewerSelecting([folder.appending(path: "terrain.glb")])
                            }
                        }
                    } else if build.waiting {
                        HStack {
                            ProgressView().controlSize(.small)
                            Text(build.stopping ? "Stopping…" : build.control == nil ? "Checking geometry…" : "Writing and verifying geometry…")
                        }
                    } else if changed || model.catalog?.revision != revision {
                        Label("The scene changed. Close this sheet and reload the profile.", systemImage: "arrow.clockwise")
                    } else {
                        if let message = build.message {
                            Label(message, systemImage: build.failed ? "exclamationmark.triangle" : "info.circle")
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        if ready {
                            Text("\(scene.gridCrs) · E \(settings.clip.minX.formatted()) to \(settings.clip.maxX.formatted()) m · N \(settings.clip.minY.formatted()) to \(settings.clip.maxY.formatted()) m")
                                .font(.callout).monospacedDigit().textSelection(.enabled)
                            SceneTransferReview(model: model, scene: scene, profile: profile, approval: $approval)
                        } else {
                            Text("Adjust Crop and resource limits or Layer transfer in the profile, then save the reviewed settings.")
                                .foregroundStyle(.secondary)
                            Button("Check Again") { validate() }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            Label("Share terrain.glb and credits.json together. Keep receipt.json private because it contains the model’s location.",
                  systemImage: "lock.shield")
                .font(.callout).foregroundStyle(.secondary)
            Divider()
            HStack {
                if build.report != nil { Spacer() }
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).disabled(build.waiting)
                if build.report == nil { Spacer() }
                if build.control != nil {
                    Button("Stop") { build.stop() }.disabled(build.stopping)
                } else if build.report == nil {
                    Button(settings.heightFactor == 1 ? "Export Geometry…" : "Export \(settings.heightFactor.formatted())× Geometry…") {
                        chooseDestination()
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(!ready || approval == nil)
                }
            }
        }
        .padding(20).frame(width: 554, height: build.report == nil ? 520 : 474)
        .interactiveDismissDisabled(build.waiting)
        .onAppear { if build.report == nil && build.validation == nil { validate() } }
        .onChange(of: model.catalog?.revision) { changed = true; approval = nil }
        .onDisappear { build.clear() }
    }

    private var clipWidth: String { (settings.clip.maxX - settings.clip.minX).formatted() }
    private var clipHeight: String { (settings.clip.maxY - settings.clip.minY).formatted() }

    private func validate() {
        approval = nil
        build.run(.validateGeometry, engine: model.document.engine, scene: scene.sceneId,
                  profile: profile.profileId, revision: revision)
    }

    private func chooseDestination() {
        guard ready, let reviewed = approval else { return }
        let engine = model.document.engine
        let owner = engine.documentLifecycleControl()
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "Export Geometry"
        panel.message = "Choose a parent folder. Studio creates a new folder for the model, credits and private receipt."
        guard panel.runModal() == .OK, let parent = panel.url else { return }
        guard ready, approval == reviewed, model.active, model.selection == scene.sceneId,
              !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
              engine.revision() == revision else {
            changed = true
            approval = nil
            return
        }
        let folder = parent.appending(path: "Terrain GLB \(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        approval = nil
        build.run(.geometry(folder, reviewed), engine: engine, scene: scene.sceneId,
                  profile: profile.profileId, revision: revision)
    }
}

struct SceneGeometryMeasurements: View {
    let metrics: SceneGlbMetrics

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(metrics.vertices.formatted()) vertices · \(metrics.triangles.formatted()) triangles · \(metrics.decodedBytes.formatted()) bytes decoded")
            Text("Maximum coordinate rounding \(millimetres(metrics.maxCoordinateErrorM)) · simplification \(millimetres(metrics.maxSimplificationErrorM))")
            Text("\(metrics.heightFactor.formatted())× height · pivot \(metrics.pivotM.formatted()) m")
        }
        .font(.callout).monospacedDigit().textSelection(.enabled)
    }

    private func millimetres(_ metres: Double) -> String {
        (metres * 1_000).formatted(.number.precision(.fractionLength(0...4))) + " mm"
    }
}
