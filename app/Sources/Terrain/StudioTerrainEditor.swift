// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct StudioTerrainInput: View {
    let workspace: TerrainWorkspaceController
    var body: some View {
        Picker("Elevation input", selection: Binding(get: { workspace.sourceID ?? "" }, set: {
            workspace.onChoose?(workspace.recipe, $0)
        })) {
            if workspace.sourceID == nil { Text("Choose an elevation input").tag("") }
            ForEach(workspace.eligibleLayers, id: \.id) { layer in Text(layer.name).tag(layer.id) }
        }
    }
}

extension TerrainWorkspaceController {
    var terrainStatus: String {
        if recipe == .importDEM { return intake.status }
        if recipe == .surface {
            if running { return "Computing relief…" }
            if let preview = surface.stage.surfacePreview {
                return "\(preview.contourCount.formatted()) contours · Awaiting Add"
            }
            return surface.stoppingID == nil ? "Set up surface" : "Stopping…"
        }
        return terrain?.status ?? "Choose an elevation input"
    }

    var terrainMessage: String? {
        if let issue { return issue }
        if recipe == .importDEM {
            if intake.prepared != nil { return intake.canAdd ? nil : "Name the output layer." }
            return intake.error ?? (running ? nil : intake.problem)
        }
        if recipe == .surface {
            if surface.stage.surfacePreview != nil && !surface.canAdd { return "Name the output group." }
            return surface.stage.message ?? surface.notice
        }
        guard let terrain else { return nil }
        if let problem = terrain.problem { return problem }
        if terrain.run.featureCount != nil && !terrain.canAdd { return "Name the output layer." }
        return terrain.run.message
    }

    var terrainReady: Bool {
        switch recipe {
        case .importDEM: intake.prepared != nil
        case .surface: surface.stage.surfacePreview != nil
        default: terrain?.run.featureCount != nil
        }
    }

    func validateTerrain() {
        terrain?.run.documentChanged(document)
        intake.invalidateChangedMap()
        surface.stage.documentChanged(document)
    }
}

struct StudioTerrainEditor: View {
    let workspace: TerrainWorkspaceController
    @State private var locked = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Label("Geoprocessing", systemImage: "mountain.2").foregroundStyle(.secondary)
                Spacer()
                Picker("Recipe type", selection: Binding(get: { workspace.recipe }, set: {
                    workspace.onChoose?($0, nil)
                })) {
                    ForEach(TerrainWorkspaceRecipe.allCases) { Text($0.rawValue).tag($0) }
                }.labelsHidden().fixedSize()
            }.padding(14)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    switch workspace.recipe {
                    case .surface:
                        TerrainSurfaceRecipeForm(model: workspace.surface)
                        if workspace.surface.sources.isEmpty { importButton }
                    case .importDEM:
                        TerrainImportSheet(model: workspace.intake).id(ObjectIdentifier(workspace.intake))
                    default:
                        StudioTerrainInput(workspace: workspace)
                        if let terrain = workspace.terrain {
                            if terrain.contours { ContourSheet(model: terrain) }
                            else { TerrainClassSheet(model: terrain) }
                        } else { importButton }
                    }
                }.frame(maxWidth: 620, alignment: .leading).padding(18)
            }.frame(maxWidth: .infinity).id(workspace.recipe).disabled(locked)
            Divider()
            VStack(alignment: .leading, spacing: 7) {
                if let notice = locked ? "Unlock the map to prepare a result." : workspace.terrainMessage {
                    Label(notice, systemImage: "info.circle").font(.callout)
                        .lineLimit(3).help(notice).textSelection(.enabled)
                }
                HStack {
                    if workspace.running { ProgressView().controlSize(.small) }
                    Text(workspace.terrainStatus).font(.callout.weight(.medium))
                        .monospacedDigit().accessibilityAddTraits(.updatesFrequently)
                    Spacer(minLength: 6)
                    if workspace.running {
                        Button("Stop") { workspace.stopRecipe() }.accessibilityLabel("Stop Recipe")
                    } else if workspace.terrainReady {
                        Button("Review") { workspace.onReview?() }.buttonStyle(.borderedProminent)
                    } else {
                        controls.disabled(locked)
                    }
                }
            }.padding(14)
        }
        .onChange(of: workspace.document.state.refreshGeneration) { workspace.validateTerrain() }
        .onReceive(workspace.document.publisher(for: \.isLocked, options: [.initial, .new])) { value in
            locked = value
            workspace.intake.documentLocked = value
            workspace.validateTerrain()
        }
        .onChange(of: workspace.running) { _, running in
            guard !running, workspace.active, let window = workspace.document.windowForSheet else { return }
            NSAccessibility.post(element: window, notification: .announcementRequested,
                userInfo: [.announcement: workspace.terrainMessage ?? workspace.terrainStatus,
                           .priority: NSAccessibilityPriorityLevel.medium.rawValue])
        }
    }

    private var importButton: some View {
        Button("Import Elevation…") { workspace.onChoose?(.importDEM, nil) }
    }

    @ViewBuilder private var controls: some View {
        switch workspace.recipe {
        case .importDEM:
            Button("Inspect") { workspace.intake.inspect() }.disabled(workspace.intake.sourceSpec == nil)
            Button("Run") { workspace.intake.prepare() }.disabled(!workspace.intake.canPrepare)
                .buttonStyle(.borderedProminent)
        case .surface:
            Button("Run") { workspace.surface.run() }
                .disabled(workspace.surface.options == nil || workspace.surface.stoppingID != nil)
                .buttonStyle(.borderedProminent)
        default:
            if let terrain = workspace.terrain {
                Button("Run") { terrain.start() }.disabled(terrain.problem != nil).buttonStyle(.borderedProminent)
            }
        }
    }
}

struct StudioTerrainReview: View {
    let workspace: TerrainWorkspaceController
    @FocusState private var focus: Bool
    @AccessibilityFocusState private var reading: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            StudioHeading(workspace.terrainStatus, isTarget: true)
                .focusable().focused($focus).accessibilityFocused($reading).padding(12)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if workspace.recipe == .surface {
                        TerrainSurfaceRecipeResults(model: workspace.surface)
                    } else {
                        if let message = workspace.terrainMessage {
                            Text(message).textSelection(.enabled).font(.callout)
                        }
                        if workspace.recipe == .importDEM { importDetails }
                        if let terrain = workspace.terrain {
                            StudioSourceRow("Input", terrain.source)
                            StudioSourceRow("Grid", terrain.grid)
                            StudioSourceRow("Levels", terrain.parameters)
                            StudioSourceRow("Coverage", terrain.draft.customArea ?
                                "\(terrain.draft.width) × \(terrain.draft.height) at \(terrain.draft.column), \(terrain.draft.row)" : "Full grid")
                            if let count = terrain.run.featureCount {
                                StudioSourceRow("Features", count.formatted())
                                StudioSourceRow("Output", terrain.draft.replace ? terrain.source : terrain.name)
                                if count == 0 { Text("Empty result. Check the interval or processing area.") }
                            }
                        }
                        if workspace.terrainReady {
                            Text("The result is private until you accept it.").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
            }
            if workspace.terrainReady || workspace.running {
                Divider()
                HStack {
                    if workspace.running {
                        ProgressView().controlSize(.small)
                        Spacer()
                        Button("Stop") { workspace.stopRecipe() }
                    } else if workspace.recipe == .importDEM {
                        Button("Discard") { workspace.intake.invalidate(keepingInfo: true) }
                        Spacer()
                        Button("Add to Map") { workspace.intake.add() }
                            .disabled(!workspace.intake.canAdd).buttonStyle(.borderedProminent)
                    } else if workspace.recipe == .surface {
                        Button("Discard") { workspace.surface.stage.discard() }
                        Spacer()
                        Button("Add to Map") { workspace.surface.add() }
                            .disabled(!workspace.surface.canAdd).buttonStyle(.borderedProminent)
                    } else if let terrain = workspace.terrain {
                        Button("Discard") { terrain.run.discard() }
                        Spacer()
                        Button(terrain.draft.replace ? "Replace" : "Add to Map") {
                            if terrain.add() { workspace.onClose?() }
                        }.disabled(!terrain.canAdd).buttonStyle(.borderedProminent)
                    }
                }.padding(12)
            }
        }
        .onChange(of: workspace.reviewFocus) { _, _ in focus = true; reading = true }
    }

    @ViewBuilder private var importDetails: some View {
        let intake = workspace.intake
        if let info = intake.info {
            StudioSourceRow("Source", "\(info.width ?? 0) × \(info.height ?? 0) · band \(info.band)")
            StudioSourceRow("Heights", intake.unitName(info.verticalUnit))
            StudioSourceRow("Grid CRS", intake.processingCRS)
        }
        if let prepared = intake.prepared {
            let grid = prepared.summary()
            let bands = intake.preparedBands
            ForEach(bands.indices, id: \.self) { index in
                Text(bands[index]).font(.callout).textSelection(.enabled)
            }
            StudioSourceRow("Grid CRS", grid.processingCrs ?? "Unavailable")
            StudioSourceRow("Cell size", "\((grid.resolutionM ?? 0).formatted()) metres")
            StudioSourceRow("Storage", intake.remote ? "HTTPS" : intake.managed ? "In this map" : "Linked")
            StudioSourceRow("Output", intake.name)
            ForEach(grid.diagnostics, id: \.self) { Text($0).font(.caption).textSelection(.enabled) }
            DisclosureGroup("Prepared source and revisions") {
                Text(grid.sourceDetails.joined(separator: "\n\n")).font(.caption)
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}
