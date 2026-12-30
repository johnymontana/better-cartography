// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct StudioRecipeIdentity: View {
    let model: DerivedVectorRecipeModel
    let request: DerivedVectorRequest
    var body: some View {
        StudioSourceRow("Input", model.layerName(request.source))
        StudioSourceRow("Scope", request.keys.map { "\($0.count) listed · \(request.keyColumn)" } ?? "All features · \(request.keyColumn)")
        if let keys = request.keys {
            DisclosureGroup("Review keys") { Text(keys.joined(separator: "\n")).font(.caption.monospaced()).textSelection(.enabled) }
        }
        if let sample = request.sample { StudioSourceRow("Raster", model.layerName(sample.raster)) }
        if let second = request.process?.operation.other {
            StudioSourceRow("Second input", "\(model.layerName(second.layer)) · \(second.keyColumn)")
        }
        StudioSourceRow("Recipe", StudioSpatialTool.parameters(request))
        if let process = request.process {
            DisclosureGroup("All parameters") {
                Text((try? CatalogJSON.encodeText(process)) ?? "Unavailable")
                    .font(.caption.monospaced()).textSelection(.enabled)
            }
        }
    }
}

/// The inputs stay mounted, including in an 800-point window. Only an
/// explicit review reveals the inspector overlay on a compact Mac.
struct StudioRecipeEditor: View {
    let workspace: TerrainWorkspaceController
    private var model: DerivedVectorRecipeModel { workspace.derived }
    @State private var locked = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Label("Geoprocessing", systemImage: "square.on.square.intersection.dashed")
                    .font(.callout.weight(.medium)).foregroundStyle(.secondary)
                Spacer()
                Picker("Recipe type", selection: Binding(get: { workspace.recipe }, set: { recipe in
                    workspace.onChoose?(recipe, nil)
                })) {
                    ForEach(TerrainWorkspaceRecipe.allCases) { Text($0.rawValue).tag($0) }
                }.labelsHidden().fixedSize()
            }.padding(14)
            Divider()
            ScrollView {
                DerivedVectorRecipeForm(model: model)
                    .padding(16).frame(maxWidth: .infinity)
            }
            Divider()
            VStack(alignment: .leading, spacing: 7) {
                if let notice = locked ? "Unlock the map to prepare a result." : model.guidance {
                    Label(notice, systemImage: "info.circle").font(.callout)
                        .lineLimit(3).help(notice).textSelection(.enabled)
                }
                HStack {
                    if model.request.isLoading || model.listing.isLoading { ProgressView().controlSize(.small) }
                    Text(model.stageTitle).font(.callout.weight(.medium))
                        .monospacedDigit().accessibilityAddTraits(.updatesFrequently)
                    Spacer(minLength: 6)
                    if model.request.isLoading {
                        Button("Stop") { model.stopRecipe() }.accessibilityLabel("Stop Recipe")
                    } else {
                        if model.inspection != nil || model.plan != nil {
                            Button(model.inspection != nil ? "Review Geometry" : "Review") { workspace.onReview?() }
                                .buttonStyle(.bordered)
                        }
                        if model.plan == nil {
                            Button(model.repairMode ? "Estimate Repair" : "Estimate") { model.estimate() }
                                .disabled(locked || !model.canEstimate).buttonStyle(.borderedProminent)
                        } else if model.preview == nil {
                            Button("Discard") { model.discard() }
                            Button(model.repairMode ? "Preview Repair" : "Run") { model.run() }
                                .disabled(locked || model.studioBlocker != nil).buttonStyle(.borderedProminent)
                        }
                    }
                }
            }.padding(14)
        }
        .onReceive(model.document.publisher(for: \.isLocked, options: [.initial, .new])) { value in
            locked = value
            if value { model.discard() }
        }
        .onChange(of: model.request.isLoading) { _, running in
            guard !running, workspace.active, let window = model.document.windowForSheet else { return }
            NSAccessibility.post(element: window, notification: .announcementRequested,
                userInfo: [.announcement: model.notice ?? model.stageTitle, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
        }
    }
}

struct StudioRecipeReview: View {
    let workspace: TerrainWorkspaceController
    private var model: DerivedVectorRecipeModel { workspace.derived }
    @FocusState private var focus: Bool
    @AccessibilityFocusState private var reading: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            StudioHeading(model.stageTitle, isTarget: true)
                .focusable().focused($focus).accessibilityFocused($reading)
                .padding(12)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let notice = model.guidance {
                        Label(notice, systemImage: "info.circle").font(.callout).textSelection(.enabled)
                    }
                    DerivedVectorRecipeResults(model: model)
                }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
            }
            if let report = model.preview {
                Divider()
                VStack(alignment: .leading, spacing: 8) {
                    if !report.conflicts.isEmpty { Text("Resolve conflicts before continuing.").font(.caption) }
                    HStack {
                        Button(report.request.replace == nil ? "Discard" : "Keep Previous") { model.discard() }
                        Spacer(minLength: 6)
                        Button(report.request.replace == nil ? "Add to Map" : "Replace") {
                            if model.apply() { workspace.onClose?() }
                        }.disabled(!model.canApply).buttonStyle(.borderedProminent)
                    }
                }.padding(12)
            }
        }
        .onChange(of: workspace.reviewFocus) { _, _ in focus = true; reading = true }
    }
}
