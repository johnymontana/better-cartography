// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

@MainActor
struct VerifyArtistKitButton: View {
    let engine: Engine
    @State private var inspection: SceneKitModel?

    var body: some View {
        Button("Verify Kit…", systemImage: "checkmark.seal") {
            let owner = engine.documentLifecycleControl()
            let panel = NSOpenPanel()
            panel.canChooseDirectories = true
            panel.canChooseFiles = false
            panel.prompt = "Verify Kit"
            panel.message = "Choose the Artist Kit folder containing manifest.json. No project is needed."
            guard panel.runModal() == .OK, let folder = panel.url, !owner.isClosed(),
                  owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else { return }
            let kit = SceneKitModel(inspector: engine)
            kit.verify(folder)
            inspection = kit
        }
        .sheet(item: $inspection) { kit in SceneKitSheet(kit: kit) }
    }
}

@MainActor
struct SceneKitSheet: View {
    @Bindable var kit: SceneKitModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Artist Kit", systemImage: "shippingbox").font(.title2.bold())
                Spacer()
                if !kit.inspecting, let source = kit.source {
                    Text(source.profile.name).font(.headline).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let error = kit.error {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .fixedSize(horizontal: false, vertical: true)
                            .textSelection(.enabled)
                    }
                    if kit.waiting {
                        HStack {
                            ProgressView().controlSize(.small)
                            Text(kit.stopping ? "Stopping…" : kit.inspecting ? "Checking files against the manifest…" : "Writing the kit…")
                        }
                    } else if let report = kit.report {
                        summary(report)
                    } else if let source = kit.source, !kit.inspecting {
                        choices(source).disabled(!source.current)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            if !kit.inspecting, !kit.waiting, kit.report == nil, let source = kit.source {
                if source.current {
                    SceneTransferReview(model: source.model, scene: source.scene, profile: source.profile,
                                        approval: $kit.approval, kit: kit.options)
                } else {
                    Label("The scene changed or is locked. Close this sheet and reload the profile.",
                          systemImage: "lock.shield")
                }
            }
            Divider()
            HStack {
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).disabled(kit.waiting)
                Spacer()
                if kit.waiting {
                    if !kit.inspecting {
                        Button("Stop") { kit.stop() }.disabled(kit.stopping)
                    }
                } else if kit.inspecting || kit.report != nil {
                    if let folder = kit.folder {
                        Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([folder]) }
                        Button(kit.inspecting ? "Check Again" : "Verify Files") { kit.verify(folder) }
                    }
                } else {
                    Button("Export Artist Kit…") { chooseDestination() }
                        .buttonStyle(.borderedProminent)
                        .disabled(kit.approval == nil || kit.source?.current != true)
                }
            }
        }
        .padding(20).frame(width: 586, height: 578)
        .interactiveDismissDisabled(kit.waiting)
        .onDisappear { kit.close() }
    }

    @ViewBuilder private func choices(_ source: SceneKitSource) -> some View {
        let settings = source.profile.settings
        GroupBox {
            VStack(alignment: .leading, spacing: 6) {
                LabeledContent("Relightable terrain", value: "\(settings.heightFactor.formatted())× height · metres")
                    .font(.headline)
                Text("GLB model, unshaded tint, validity mask and a manifest with credits, alignment and file checksums.")
                if source.water { Label("Separate water mask", systemImage: "water.waves") }
                if source.routes { Label("Route ribbons and local vector paths", systemImage: "point.topleft.down.to.point.bottomright.curvepath") }
                Text("Change water and routes in the profile’s Layer transfer section.")
                    .font(.callout).foregroundStyle(.secondary)
            }.frame(maxWidth: .infinity, alignment: .leading).padding(6)
        }
        Text("Optional files").font(.headline)
        HStack(spacing: 24) {
            Toggle("Object-space normals", isOn: $kit.options.normals)
            Toggle("Local occlusion", isOn: $kit.options.occlusion)
        }
        Toggle("Saved camera", isOn: $kit.options.camera).disabled(settings.viewId == nil)
        if settings.viewId == nil {
            Text("Select a saved view in the profile to include a camera.").font(.callout).foregroundStyle(.secondary)
        }
        Toggle("Generic route labels", isOn: $kit.options.annotations).disabled(!source.routes)
        Text("Labels require ground routes. Original names, attributes and source paths stay out of the kit.")
            .font(.callout).foregroundStyle(.secondary)
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                Toggle("Share geographic registration", isOn: Binding(
                    get: { kit.options.geographic }, set: { kit.options.shareLocation($0) }
                )).fontWeight(.medium)
                Toggle("Include original elevations as a GeoTIFF", isOn: $kit.options.height)
                    .disabled(!kit.options.geographic)
                location(kit.options)
            }.frame(maxWidth: .infinity, alignment: .leading).padding(6)
        }
    }

    private func location(_ options: SceneKitOptions) -> some View {
        Label {
            Text(options.locationDisclosure)
                .foregroundStyle(options.geographic ? Color.primary : Color.secondary)
        } icon: {
            Image(systemName: options.geographic ? "location.fill" : "location.slash")
                .foregroundStyle(options.geographic ? Color.orange : Color.secondary)
        }
        .font(.callout)
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private func summary(_ report: SceneKitReport) -> some View {
        Label(kit.inspecting ? "Files match the manifest" : "Artist Kit saved", systemImage: "checkmark.seal.fill")
            .font(.headline)
        if kit.savedBeforeStop { Text("Saved before Stop. Check the exported folder.") }
        if let folder = kit.folder {
            Label(folder.lastPathComponent, systemImage: "folder").lineLimit(1).truncationMode(.middle).help(folder.path)
        }
        location(report.options)
        GroupBox {
            VStack(alignment: .leading, spacing: 6) {
                LabeledContent("Grid", value: "\(report.width.formatted()) × \(report.height.formatted()) · \(report.spacingM.formatted()) m spacing")
                LabeledContent("Terrain", value: "\(report.vertices.formatted()) vertices · \(report.triangles.formatted()) triangles")
                LabeledContent("Components", value: "\(report.heightFactor.formatted())× height · \(report.water ? "Water" : "No water") · Routes \(report.routes.formatted())")
                Text(report.options.includedExtras).foregroundStyle(.secondary)
            }.monospacedDigit().padding(6)
        }
        Text("Keep the kit with manifest.json for credits and alignment. Edit a copy to preserve verification.")
        if !report.omissions.isEmpty {
            Text("Omitted").font(.headline)
            ForEach(report.omissions.indices, id: \.self) { index in
                Text(report.omissions[index]).font(.callout)
            }
        }
        let size = ByteCountFormatter.string(fromByteCount: Int64(clamping: report.artifactBytes), countStyle: .file)
        DisclosureGroup("\(report.files.count) files · \(size) · SHA-256") {
            VStack(alignment: .leading, spacing: 6) {
                Text("Compare the manifest checksum with a trusted copy to confirm its origin.")
                ForEach(report.files, id: \.name) { file in
                    Text("\(file.name) · \(file.bytes.formatted()) bytes").fontWeight(.medium)
                    Text(file.sha256).font(.caption.monospaced())
                }
            }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
        }
    }

    private func chooseDestination() {
        guard let reviewed = kit.approval, kit.source?.current == true else { return }
        let options = kit.options
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "Export Artist Kit"
        panel.message = "Choose a parent folder. Studio creates a new kit folder. " + options.locationDisclosure
        guard panel.runModal() == .OK, let parent = panel.url,
              kit.options == options, kit.approval == reviewed else { return }
        kit.export(to: parent.appending(path: "Artist Kit \(UUID().uuidString.prefix(8))", directoryHint: .isDirectory))
    }
}
