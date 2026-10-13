// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// A modeless node-list editor. The historical name is retained for callers;
/// presentation deliberately does not enter an AppKit sheet/modal session.
struct TerrainSettingsSheet: View {
    let document: MapDocument
    @Bindable var model: TerrainEditorController
    let close: () -> Void
    @State private var selectedPreset = ""
    @State private var presetName = ""
    @State private var showAdd = false
    @State private var removeReplacement = ""
    @State private var composition = "curve_v1"
    @State private var compositionShade = ""
    @State private var lakeLayer = ""
    @State private var lakeFilter = ""
    @State private var featherText = "60"
    @State private var showingComposition = false
    @State private var compositionReturnsFocus = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
            Divider()
            HStack(alignment: .top, spacing: 16) {
                nodeList.frame(width: 245)
                Divider()
                ScrollViewReader { reader in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 14) {
                            metadata
                            scale.id("map-scale")
                            presets
                            Divider()
                            // A preset may reuse the selected UUID for another
                            // algorithm. Replace its native accessibility tree
                            // on operation changes, while parameter edits retain
                            // the same controls and their current text/focus.
                            nodeDetails.id(model.rows.first(where: { $0.id == model.selectedNode })?.detailIdentity)
                        }.padding(.trailing, 6)
                    }.scrollBounceBehavior(.basedOnSize)
                        .onChange(of: model.draft.focusSerial) { _, _ in
                            if let id = model.draft.focusRequest { reader.scrollTo(id, anchor: .center) }
                        }
                }
            }.frame(minHeight: 160, idealHeight: 490, maxHeight: .infinity)
            TerrainDiagnosticsView(messages: model.messages, maximumHeight: 110).foregroundStyle(.red)
            Divider()
            HStack {
                Button("Cancel Edit") { model.cancelDraft() }
                    .help("Escape discards only the current uncommitted gesture or text; accepted changes remain undoable.")
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button("Done") { if model.flush() { close() } }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(minWidth: 850, idealWidth: 940, minHeight: 620, idealHeight: 760)
        .onChange(of: document.state.refreshGeneration) { _, _ in model.refreshAfterDocumentChange() }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { _ in model.refreshAfterDocumentChange() }
        .onDisappear { model.shutdown() }
        .popover(isPresented: $showAdd) { TerrainAddNodeView(model: model) { showAdd = false } }
        .popover(isPresented: $showingComposition) { compositionForm.padding(18).frame(width: 430) }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Terrain · \(model.title)").font(.headline).lineLimit(1)
                Spacer()
                if model.locked { Label("Locked — read only", systemImage: "lock") }
                Picker("Comparison", selection: Binding(get: { model.comparing }, set: model.compare)) {
                    Text("Current").tag(false)
                    Text("Original at editor open").tag(true)
                }.pickerStyle(.segmented).labelsHidden().frame(width: 330).disabled(model.locked || model.unavailable)
                Button("Reset to Original", action: model.reset).disabled(!model.editable)
            }
            if let status = document.state.terrainRenderStatus.first(where: { $0.layerId == model.layerID }) {
                HStack {
                    Text(TerrainRenderStatusText.summary(status)).font(.caption)
                    if [.queued, .waitingForCapacity, .preparing, .executing].contains(status.stage) {
                        ProgressView().controlSize(.small)
                        Button("Cancel Render") { model.renderAction(status, retry: false) }.controlSize(.small)
                    } else if status.stage == .cancelled || status.stage == .failed {
                        Button("Retry Render") { model.renderAction(status, retry: true) }.controlSize(.small)
                    }
                }
                TerrainDiagnosticsView(messages: [status.diagnostic].compactMap { $0 } + status.fallbackReasons,
                                       maximumHeight: 70).foregroundStyle(.secondary)
                if status.availableQuality != nil {
                    Text("Available image: \(status.completedWindows) windows · \(status.cpuNodes) CPU nodes · \(status.metalNodes) Metal nodes · \(status.cacheHits) cache hits")
                        .font(.caption2).foregroundStyle(.secondary)
                        .help("These are statistics of the completed available image, not in-flight progress or proof that this image has been displayed.")
                }
            }
        }
    }

    private var metadata: some View {
        DisclosureGroup("Sources and processing") {
            VStack(alignment: .leading, spacing: 6) {
                if let summary = model.summary {
                    Text("\(summary.sourceCount) source(s) · \(summary.width ?? 0) × \(summary.height ?? 0) cells")
                    Text(summary.processingCrs ?? "Processing CRS unresolved").textSelection(.enabled)
                    if let size = summary.resolutionM { Text("Cell size: \(size.formatted()) metres") }
                    TerrainDiagnosticsView(messages: summary.sourceDetails, maximumHeight: 200)
                        .textSelection(.enabled)
                    TerrainDiagnosticsView(messages: summary.diagnostics, maximumHeight: 130)
                }
                HStack {
                    Button("Verify Sources", action: model.verifySources).disabled(model.sourceRequest.isLoading)
                    if model.sourceRequest.isLoading {
                        ProgressView().controlSize(.small)
                        Button("Cancel Verification") { model.sourceRequest.cancel() }
                    }
                }
                Text("Verification checks saved revisions; it never refreshes or replaces a source.")
                TerrainDiagnosticsView(messages: [model.sourceStatus].compactMap { $0 }, maximumHeight: 100)
            }.font(.caption).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var scale: some View {
        let field = model.draft.fieldCallbacks()
        return VStack(alignment: .leading, spacing: 5) {
            TerrainNumberControl(title: "Map scale 1 :", unit: "", field: field, text: Binding(
                get: { model.draft.numberText("map-scale", value: model.scale) },
                set: { text in field.perform { model.scaleText(text) } }),
                value: model.scale, slider: 1_000...1_000_000,
                valueChanged: { value in field.perform { model.scaleText(String(value)) } },
                editingChanged: { editing in field.perform { model.gesture(editing) } },
                accept: { field.perform { _ = model.flush() } },
                cancel: { field.perform { model.cancelDraft() } },
                requestFocus: model.draft.focusRequest == "map-scale", focusSerial: model.draft.focusSerial)
                .id(field.nativeRevision)
            Text("Ground-scale generalization is independent of canvas zoom and export DPI. Numeric entry accepts the full engine-supported range.")
                .font(.caption).foregroundStyle(.secondary)
        }.disabled(!model.editable)
    }

    private var presets: some View {
        DisclosureGroup("Presets") {
            VStack(alignment: .leading, spacing: 8) {
                Picker("Preset", selection: $selectedPreset) {
                    Text("Choose a preset").tag("")
                    Section("Built-in") { ForEach(model.builtins, id: \.name) { Text($0.name).tag("builtin:" + $0.name) } }
                    Section("Saved in this map") { ForEach(model.presets, id: \.name) { Text($0.name).tag("user:" + $0.name) } }
                }
                HStack {
                    Button("Apply") {
                        if let preset = selectedBuiltin { model.applyPreset(preset, builtin: true) }
                        else if let preset = selectedUser { model.applyPreset(preset, builtin: false) }
                    }.disabled(selectedBuiltin == nil && selectedUser == nil)
                    if let preset = selectedUser {
                        Button("Rename") {
                            if model.renamePreset(preset, name: presetName, duplicate: false) { selectNamedPreset() }
                        }.disabled(presetName.isEmpty)
                        Button("Duplicate") {
                            if model.renamePreset(preset, name: presetName, duplicate: true) { selectNamedPreset() }
                        }.disabled(presetName.isEmpty)
                        Button("Remove") { if model.removePreset(preset) { selectedPreset = "" } }
                    }
                }
                if let preset = selectedUser {
                    Button("Replace selected preset with Current") { model.replacePreset(preset) }
                }
                HStack {
                    TextField("Preset name", text: $presetName)
                    Button("Save Current As…") {
                        if model.savePreset(presetName) { selectNamedPreset() }
                    }.disabled(presetName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                Text("User presets belong to this map. Names must be unique; built-ins remain unchanged. Apply, rename and reset each have one Undo step.")
                    .font(.caption).foregroundStyle(.secondary)
            }.disabled(!model.editable)
                .onChange(of: model.presets.map(\.name)) {
                    if selectedPreset.hasPrefix("user:"), selectedUser == nil { selectedPreset = "" }
                }
        }
    }
    private func selectNamedPreset() {
        selectedPreset = "user:" + presetName
    }
    private var selectedBuiltin: TerrainPresetSpec? { model.builtins.first { "builtin:" + $0.name == selectedPreset } }
    private var selectedUser: TerrainPresetSpec? { model.presets.first { "user:" + $0.name == selectedPreset } }

    private var nodeList: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Operations").font(.subheadline.bold())
                Spacer()
                Button { if model.flush() { showAdd = true } } label: { Image(systemName: "plus") }
                    .help("Add a typed operation").disabled(!model.editable)
            }
            List(selection: Binding(get: { model.selectedNode }, set: model.select)) {
                ForEach(model.rows) { row in
                    VStack(alignment: .leading, spacing: 3) {
                        Text(row.title)
                        HStack {
                            Text(row.type.editorTitle).font(.caption)
                            if !row.enabled { Text("Bypassed").font(.caption).foregroundStyle(.secondary) }
                            if TerrainEditorController.inputID(model.pipeline?.output) == row.id {
                                Text("Output").font(.caption.bold()).foregroundStyle(Color.accentColor)
                            }
                        }
                    }.tag(row.id)
                }
            }.listStyle(.bordered(alternatesRowBackgrounds: true))
            HStack {
                Button { model.move(-1) } label: { Image(systemName: "arrow.up") }.help("Move operation earlier")
                Button { model.move(1) } label: { Image(systemName: "arrow.down") }.help("Move operation later")
                Spacer()
                Button("Compose…") { showingComposition = true }
            }.disabled(!model.editable || model.selectedNode == nil)
            Text("List order does not rewire inputs. Named inputs below determine data flow.").font(.caption).foregroundStyle(.secondary)
            Picker("Final color output", selection: Binding(get: { TerrainEditorController.inputID(model.pipeline?.output) }, set: model.setOutput)) {
                ForEach(model.inputs(.color), id: \.id) { Text($0.title).tag($0.id) }
            }.disabled(!model.editable)
        }
    }

    @ViewBuilder private var nodeDetails: some View {
        if let selected = model.selected, let row = model.rows.first(where: { $0.id == selected.id }) {
            Text(row.title).font(.headline)
            Text(row.algorithm).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            TerrainDiagnosticsView(messages: model.effectiveDetails).foregroundStyle(.secondary)
            if model.parameters.contains(where: { $0.key == "curvature_scale_per_m" }) {
                Text("Local curvature turns the light using a bounded local approximation; it is not ray-traced illumination.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if model.parameters.contains(where: { $0.key == "range.kind" }) {
                Text("Aspect is downhill, clockwise from processing-grid north. A sector may wrap through north; flat-cell inclusion is explicit.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Toggle("Enabled", isOn: Binding(get: { selected.enabled }, set: { model.setEnabled($0) }))
                .disabled(!model.editable)
            Picker("Bypass input", selection: Binding(get: { TerrainEditorController.inputID(selected.bypass) }, set: {
                model.setEnabled(selected.enabled, bypass: $0)
            })) {
                Text("None — choose before disabling").tag("")
                ForEach(model.inputs(row.type, excluding: selected.id), id: \.id) { Text($0.title).tag($0.id) }
            }.disabled(!model.editable)
            ForEach(model.ports, id: \.key) { port in
                Picker(port.title.capitalized, selection: Binding(get: { TerrainEditorController.inputID(port.input) }, set: {
                    model.setPort(port.key, id: $0)
                })) {
                    if port.optional { Text("None").tag("") }
                    ForEach(model.inputs(port.valueType, excluding: selected.id), id: \.id) { Text($0.title).tag($0.id) }
                }.disabled(!model.editable)
            }
            ForEach(model.parameters, id: \.key) { parameter in
                TerrainParameterControls(model: model, parameter: parameter).disabled(!model.editable)
            }
            Divider()
            Picker("Replace references with", selection: $removeReplacement) {
                Text("None — refuse if still referenced").tag("")
                ForEach(model.inputs(row.type, excluding: selected.id), id: \.id) { Text($0.title).tag($0.id) }
            }
            Button("Remove operation") { model.remove(replacement: removeReplacement) }.disabled(!model.editable)
            Text("Removing a referenced operation requires an explicit compatible replacement. Cyclic or unsupported connections are rejected with a reason.")
                .font(.caption).foregroundStyle(.secondary)
        } else {
            if let legacy = model.nodeSummaries.first(where: { $0.id == model.selectedNode }) {
                Text(legacy.title).font(.headline)
                Text(legacy.algorithmId).font(.caption).textSelection(.enabled)
                TerrainDiagnosticsView(messages: [legacy.diagnostic].compactMap { $0 })
            }
            Text("Select an operation to edit its typed inputs and controls.").foregroundStyle(.secondary)
        }
    }

    private var compositionForm: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Compose terrain").font(.headline)
            Picker("Adjustment", selection: $composition) {
                Text("Tone curve").tag("curve_v1")
                Text("Levels").tag("levels_v1")
                Text("Lake flattening").tag("lake")
                Text("Hypsometric tint + relief").tag("tint")
            }
            Picker("Relief shade", selection: $compositionShade) {
                Text("Choose a shade").tag("")
                ForEach(model.inputs(.scalarShade), id: \.id) { Text($0.title).tag($0.id) }
            }
            if composition == "lake" {
                Picker("Polygon layer", selection: $lakeLayer) {
                    Text("Choose a layer").tag("")
                    ForEach(model.vectorLayers, id: \.id) { Text($0.name).tag($0.id) }
                }
                TextField("Optional mask SQL filter", text: $lakeFilter)
                TextField("Feather sigma (metres)", text: $featherText)
                Text("Display visibility does not change the mask. The worker checks polygon geometry.").font(.caption)
            }
            HStack {
                Button("Cancel", action: dismissComposition)
                Spacer()
                Button("Add adjustment") {
                    guard compositionHasCurrentShade else { return }
                    guard composition != "lake" || Double(featherText)?.isFinite == true else {
                        model.error = "Enter a finite feather sigma in metres."; return
                    }
                    if model.compose(kind: composition, shade: compositionShade, polygon: lakeLayer,
                                     filter: lakeFilter, feather: Double(featherText) ?? 0) {
                        // The next adjustment should start from the newly
                        // composed shade, not bypass it via the old selection.
                        compositionShade = ""
                        dismissComposition()
                    }
                }.disabled(!compositionHasCurrentShade || (composition == "lake" && lakeLayer.isEmpty))
            }
        }.onAppear {
            compositionReturnsFocus = false
            // Undo, preset changes or node removal can retire the selection
            // retained by Cancel. Never present a blank, invalid picker value.
            if !compositionHasCurrentShade { compositionShade = model.inputs(.scalarShade).last?.id ?? "" }
        }.onExitCommand(perform: dismissComposition)
        .onDisappear {
            // A click outside the popover owns its newly selected control.
            // Only an explicit dismissal returns command focus to this editor.
            guard compositionReturnsFocus, !showingComposition else { return }
            compositionReturnsFocus = false
            model.compositionDidDismiss()
        }
    }

    private var compositionHasCurrentShade: Bool {
        model.inputs(.scalarShade).contains { $0.id == compositionShade }
    }

    private func dismissComposition() {
        compositionReturnsFocus = true
        showingComposition = false
    }
}

private struct TerrainAddNodeView: View {
    @Bindable var model: TerrainEditorController
    let close: () -> Void
    @State private var key = ""
    @State private var bindings: [String: String] = [:]
    @State private var polygon = ""
    private var entry: TerrainCatalogEntrySpec? { model.catalog.first { $0.key == key } }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Add terrain operation").font(.headline)
            Picker("Operation", selection: $key) {
                Text("Choose an operation").tag("")
                ForEach(model.catalog, id: \.key) { Text($0.title).tag($0.key) }
            }.onChange(of: key) { _, _ in bindings = [:] }
            if let entry {
                Text("\(entry.algorithmId) · \(entry.outputType.editorTitle)").font(.caption)
                ForEach(entry.ports, id: \.key) { port in
                    Picker(port.title.capitalized, selection: Binding(get: { bindings[port.key] ?? (port.valueType == .elevation ? "elevation" : "") }, set: { bindings[port.key] = $0 })) {
                        Text(port.optional ? "None" : "Choose an input").tag("")
                        ForEach(model.inputs(port.valueType), id: \.id) { Text($0.title).tag($0.id) }
                    }
                }
                if entry.needsPolygonLayer {
                    Picker("Polygon layer", selection: $polygon) {
                        Text("Choose a layer").tag("")
                        ForEach(model.vectorLayers, id: \.id) { Text($0.name).tag($0.id) }
                    }
                }
            }
            TerrainDiagnosticsView(messages: model.messages, maximumHeight: 100).foregroundStyle(.red)
            HStack {
                Button("Cancel", action: close)
                Spacer()
                Button("Add") {
                    let ports = (entry?.ports ?? []).compactMap { port -> TerrainPortBindingSpec? in
                        let id = bindings[port.key] ?? (port.valueType == .elevation ? "elevation" : "")
                        guard let input = TerrainEditorController.input(id) else { return nil }
                        return TerrainPortBindingSpec(key: port.key, input: input)
                    }
                    model.add(key: key, bindings: ports, polygon: polygon.isEmpty ? nil : polygon)
                    if model.messages.isEmpty { close() }
                }.disabled(entry == nil)
            }
        }.padding(22).frame(width: 480)
    }
}

private extension TerrainValueTypeSpec {
    var editorTitle: String {
        switch self {
        case .elevation: "Elevation"
        case .scalarShade: "Shade"
        case .slopeDegrees: "Slope (degrees)"
        case .aspectDegrees: "Aspect (degrees)"
        case .mask: "Mask"
        case .color: "Color"
        }
    }
}
