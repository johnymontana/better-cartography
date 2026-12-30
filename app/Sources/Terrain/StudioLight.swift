// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

enum LightBearing {
    /// The map is north-up. The light is measured in the processing grid.
    static func degrees(at point: CGPoint, center: CGPoint) -> Double? {
        let x = point.x - center.x, y = center.y - point.y
        guard x.isFinite, y.isFinite, hypot(x, y) >= 5 else { return nil }
        return step(atan2(x, y) * 180 / .pi, by: 0)
    }

    static func step(_ value: Double, by amount: Double) -> Double {
        let angle = (value + amount).truncatingRemainder(dividingBy: 360)
        return angle < 0 ? angle + 360 : angle
    }
}

enum ReliefStatus {
    static func latest(in rows: [TerrainRenderStatusSpec], layerID: String) -> TerrainRenderStatusSpec? {
        rows.filter { $0.layerId == layerID }.max { $0.generation < $1.generation }
    }

    static func description(_ row: TerrainRenderStatusSpec) -> String {
        let quality = row.quality == .preview ? "Preview" : "Final"
        return "Generation \(row.generation) · \(quality) requested · " + TerrainRenderStatusText.summary(row)
    }
}

/// The normal terrain editor owns the draft and commands. The board keeps
/// its own pinned inspector, leaving the adjacent Metal viewport unobscured.
struct StudioLightPanel: View {
    let document: MapDocument
    let board: BoardPresentation

    var body: some View {
        if let model = board.light {
            ReliefInspector(document: document, model: model, close: { board.showLight(nil) })
                .id(model.layerID)
        }
    }
}

private struct ReliefInspector: View {
    let document: MapDocument
    @Bindable var model: TerrainEditorController
    let close: () -> Void

    @State private var confirmNode: TerrainNodeSpec?
    @State private var levelsInput: TerrainEditorNodeRow?
    private var layer: LayerSummary? { document.state.layers.first { $0.id == model.layerID } }
    private var status: TerrainRenderStatusSpec? {
        ReliefStatus.latest(in: document.state.terrainRenderStatus, layerID: model.layerID)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Image(systemName: "sun.max")
                Text(model.title).font(.headline).lineLimit(1).help(model.title)
                if model.locked { Image(systemName: "lock.fill").accessibilityLabel("Locked") }
                Spacer()
                Button(action: close) { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain).accessibilityLabel("Close relief controls")
            }
            if layer == nil || model.unavailable {
                Text("Relief unavailable. Verify the source and processing grid in Terrain Settings.")
            } else {
                if model.locked { Text("Unlock the layer and document to change relief.").font(.callout) }
                if model.comparing { Text("Original comparison is active. Return to Current in Terrain Settings.") }
                if layer?.visible == false { Text("This layer is hidden. Show it in Layers to see changes.") }
                HStack {
                    Text("Request").foregroundStyle(.secondary)
                    Picker("Relief quality", selection: Binding(get: { model.previewingLight || model.draft.isDirty }, set: model.requestLightPreview)) {
                        Text("Preview").tag(true)
                        Text("Final").tag(false)
                    }.pickerStyle(.segmented).labelsHidden().disabled(!model.editable || model.draft.isDirty)
                }
                if let status {
                    HStack(alignment: .firstTextBaseline) {
                        Text(ReliefStatus.description(status))
                            .font(.caption.monospacedDigit()).fixedSize(horizontal: false, vertical: true)
                            .accessibilityLabel("Relief render. " + ReliefStatus.description(status))
                        Spacer(minLength: 0)
                        if [.queued, .waitingForCapacity, .preparing, .executing].contains(status.stage) {
                            Button("Cancel Render") { model.renderAction(status, retry: false) }
                        } else if status.stage == .cancelled || status.stage == .failed {
                            Button("Retry") { model.renderAction(status, retry: true) }
                        }
                    }.controlSize(.small)
                } else {
                    Text("Awaiting relief status").foregroundStyle(.secondary)
                }
                Divider()
                ScrollViewReader { reader in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 10) {
                            Picker("Operation", selection: Binding(get: { model.selectedNode }, set: model.select)) {
                                if model.lightRows.isEmpty { Text("No lighting or tone").tag(String?.none) }
                                ForEach(model.lightRows) { node in
                                    Text(node.title + (node.enabled ? "" : " · Bypassed")).tag(Optional(node.id))
                                }
                            }.id("operation")
                            if let node = model.selected, model.lightRows.contains(where: { $0.id == node.id }) {
                                controls(node).id(model.rows.first { $0.id == node.id }?.detailIdentity)
                            } else {
                                Text("Choose an operation. Add a shading operation in Terrain Settings to aim a light.")
                            }
                            Divider()
                            tone
                            Text("Editing requests Preview. Accepted edits return to Final. Elevations, contours and label placement settings stay unchanged.")
                                .foregroundStyle(.secondary).font(.caption)
                            if let status {
                                TerrainDiagnosticsView(messages: [status.diagnostic].compactMap { $0 } + status.fallbackReasons)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .onChange(of: model.selectedNode) { reader.scrollTo("operation", anchor: .top) }
                    .onChange(of: model.draft.focusSerial) {
                        if let key = model.draft.focusRequest { reader.scrollTo(key, anchor: .center) }
                    }
                }
            }
            if model.draft.isDirty {
                Text("Finish the edit or cancel to leave Relief.").font(.caption)
            }
            TerrainDiagnosticsView(messages: model.messages, maximumHeight: 72).foregroundStyle(.red)
            Divider()
            HStack {
                Button("Terrain Settings…") {
                    guard !model.draft.isDirty else { return }
                    close()
                    document.showTerrainSettings(layerID: model.layerID)
                }
                .disabled(model.draft.isDirty)
                .help("Open the full graph, mask, class and output controls")
                Spacer()
                Button("Cancel Edit") { model.cancelDraft() }
                    .disabled(!model.draft.isDirty)
            }
        }
        .font(.callout).padding(14).frame(width: 332).background(.bar)
        .overlay(alignment: .leading) { Divider() }
        .onChange(of: document.state.refreshGeneration) { model.refreshAfterDocumentChange() }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didResignKeyNotification)) { note in
            if (note.object as? NSWindow) === document.windowForSheet { model.interruptGesture() }
        }
        .onDisappear { model.interruptGesture() }
        .onReceive(document.publisher(for: \.isLocked, options: [.new])) { _ in model.refreshAfterDocumentChange() }
        .alert("Switch this operation to Classic?", isPresented: Binding(get: { confirmNode != nil },
            set: { if !$0 { confirmNode = nil } }), presenting: confirmNode) { node in
            Button("Use Directional Light") { model.makeDirectional(node) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Replace this multidirectional shade with one light. Keep its elevation input, altitude, Z factor and downstream connections.")
        }
        .alert("Add a Levels adjustment?", isPresented: Binding(get: { levelsInput != nil },
            set: { if !$0 { levelsInput = nil } }), presenting: levelsInput) { row in
            Button("Add Levels") {
                guard model.rows.contains(where: { $0.id == row.id && $0.type == .scalarShade && $0.enabled }) else { return }
                _ = model.compose(kind: "levels_v1", shade: row.id, polygon: "", filter: "", feather: 0)
            }
            Button("Cancel", role: .cancel) {}
        } message: { row in
            Text("Compose Levels with \(row.title). This changes the relief output. Choose the shade that should feed the final image.")
        }
    }

    @ViewBuilder private func controls(_ node: TerrainNodeSpec) -> some View {
        let hasLight = model.parameters.contains { $0.key == "azimuth_deg" }
        if !node.enabled {
            Text("Bypassed. Enable this operation in Terrain Settings to see its effect.")
        } else if case .multidirectional = node.operation {
            Text("Multidirectional shading combines several lights. Choose a single light to aim it.")
                .foregroundStyle(.secondary)
            Button("Use Directional Light…") { confirmNode = node }
                .disabled(!model.editable || model.draft.isDirty)
        } else if !hasLight {
            Text("No single light on this operation. Select a directional shade for azimuth.")
                .foregroundStyle(.secondary)
        }
        if hasLight, let azimuth = model.parameters.first(where: { $0.key == "azimuth_deg" }) {
            TerrainParameterControls(model: model, parameter: azimuth)
                .disabled(!model.editable || !node.enabled)
        }
        ForEach(model.parameters.filter { $0.key != "azimuth_deg" }, id: \.key) { parameter in
            TerrainParameterControls(model: model, parameter: parameter)
                .disabled(!model.editable || !node.enabled)
        }
        if hasLight || model.parameters.contains(where: { $0.key == "altitude_deg" }) {
            Button(hasLight ? "Restore Light Angles" : "Restore Altitude") {
                // After Return, a number field can still own text Undo. A
                // restore changes both angles in a single document command.
                guard let window = document.windowForSheet, window.makeFirstResponder(nil),
                      !model.draft.isDirty else { return }
                model.restoreLight(node)
            }
                .help("Restore just this operation’s azimuth and altitude from when it was opened or created")
                .disabled(!model.editable || model.draft.isDirty || !model.canRestoreLight(node))
        }
    }

    @ViewBuilder private var tone: some View {
        StudioHeading("Contrast")
        let adjustments = model.rows.filter { ["levels_v1", "curve_v1"].contains($0.operationKey) }
        ForEach(adjustments) { row in
            Button(row.title) { model.select(row.id) }
        }
        let shades = model.rows.filter { $0.type == .scalarShade && $0.enabled }
        if shades.isEmpty {
            Text("Add an enabled relief shade to adjust contrast.").foregroundStyle(.secondary)
        } else {
            Menu("Add Levels to Shade…") {
                ForEach(shades) { row in Button(row.title) { levelsInput = row } }
            }.disabled(!model.editable || model.draft.isDirty)
        }
    }
}
