// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct TerrainSettingsSheet: View {
    let document: MapDocument
    let layerID: String
    let close: () -> Void
    @State private var summary: TerrainSummarySpec?
    @State private var scale = 25000.0
    @State private var scaleText = "25000"
    @State private var edit: TerrainEditHandle?
    @State private var pending = PendingDocumentEdit()
    @State private var presets: [TerrainPresetSummary] = []
    @State private var selectedPreset = ""
    @State private var presetName = ""
    @State private var error: String?
    @State private var sourceRequest = MetadataRequest()
    @State private var sourceStatus: String?
    private var locked: Bool { document.isLocked || document.state.isLocked(layerID) }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Terrain Settings").font(.headline)
            if let summary {
                Text("\(summary.sourceCount) elevation source(s) · \(summary.width ?? 0) × \(summary.height ?? 0) cells")
                Text(summary.processingCrs ?? "Processing CRS unresolved").lineLimit(2).font(.caption).textSelection(.enabled)
                if let resolution = summary.resolutionM { Text("Cell size: \(resolution.formatted()) m").font(.caption) }
                TerrainDiagnosticsView(messages: summary.diagnostics, maximumHeight: 180)
                    .foregroundStyle(.secondary)
            }
            HStack {
                Button("Verify Sources", action: verifySources).disabled(sourceRequest.isLoading)
                if sourceRequest.isLoading { ProgressView().controlSize(.small) }
            }
            if let sourceStatus {
                TerrainDiagnosticsView(messages: [sourceStatus], maximumHeight: 100)
            }
            Form {
                TextField("Map scale 1 :", text: Binding(get: { scaleText }, set: setScaleText))
                    .onSubmit { _ = commitText() }
                Slider(value: Binding(get: { scale }, set: previewScale), in: 1000...1000000,
                       onEditingChanged: { if $0 { beginGesture() } else { commitGesture() } })
                    .accessibilityLabel("Terrain map scale")
                Text("Map scale controls terrain generalization independently of canvas zoom.").font(.caption).foregroundStyle(.secondary)
                Divider()
                Picker("Preset", selection: $selectedPreset) {
                    Text("Choose a saved preset").tag("")
                    ForEach(presets, id: \.name) { Text($0.name).tag($0.name) }
                }
                HStack {
                    Button("Apply") { applyPreset() }
                    Button("Remove") { removePreset() }
                }.disabled(selectedPreset.isEmpty)
                HStack {
                    TextField("New preset name", text: $presetName)
                    Button("Save Current As…") { savePreset() }
                        .disabled(presetName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }.disabled(locked)
            if let error {
                TerrainDiagnosticsView(messages: [error], maximumHeight: 100)
                    .foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel") { cancelDraft(); close() }.keyboardShortcut(.cancelAction)
                Button("Done") { if commitText() { close() } }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(24).frame(width: 510)
        // preferredContentSize measures the vertical ideal. Use that same
        // height after asynchronous verification inserts a status message.
        .fixedSize(horizontal: false, vertical: true)
        .onChange(of: document.state.revision, initial: true) { load() }
        .onDisappear { cancelDraft() }
    }

    private func load() {
        cancelDraft()
        sourceRequest.cancel(); sourceStatus = nil
        do {
            summary = try document.engine.terrainSummary(layerId: layerID)
            if let denominator = summary?.mapScaleDenominator {
                scale = denominator; scaleText = String(denominator)
            }
            presets = try document.engine.listTerrainPresets()
            if !presets.contains(where: { $0.name == selectedPreset }) { selectedPreset = "" }
        } catch { self.error = error.localizedDescription }
    }
    private func permission() throws {
        try document.engine.setTerrainWritable(writable: !document.isLocked)
    }
    private func setScaleText(_ value: String) {
        if let edit { try? document.engine.cancelTerrainEdit(edit: edit) }
        edit = nil
        scaleText = value
        error = nil
        // Register synchronously with the keystroke: Save/Duplicate may happen
        // before SwiftUI runs an onChange callback. Loading does not draft edits.
        pending.set(in: document.pendingEdits, phase: .text) { _ = commitText() }
    }
    private func beginGesture() {
        pending.cancel()
        guard edit == nil, !locked else { return }
        do { try permission(); edit = try document.engine.beginTerrainEdit(layerId: layerID) }
        catch { self.error = error.localizedDescription }
    }
    private func previewScale(_ value: Double) {
        if edit == nil { beginGesture() }
        guard let edit else { return }
        do {
            try document.engine.previewTerrainMapScale(edit: edit, denominator: value)
            scale = value; scaleText = String(value)
            pending.set(in: document.pendingEdits, phase: .style) { commitGesture() }
        } catch { self.error = error.localizedDescription; cancelDraft() }
    }
    private func commitGesture() {
        guard let edit else { return }
        self.edit = nil; pending.cancel()
        do {
            try permission()
            error = nil
            if try document.engine.commitTerrainEdit(edit: edit) {
                document.registerEngineUndo(actionName: "Change terrain map scale")
                document.changed()
            }
        } catch { self.error = error.localizedDescription; load() }
    }
    @discardableResult
    private func commitText() -> Bool {
        if edit != nil { commitGesture(); return error == nil }
        pending.cancel()
        guard !locked else { return true }
        guard let value = Double(scaleText), value.isFinite, value > 0 else {
            error = "Enter a positive map scale denominator."; return false
        }
        do {
            try permission()
            let changed = try document.engine.setTerrainMapScale(layerId: layerID, denominator: value)
            error = nil; scale = value
            if changed { document.registerEngineUndo(actionName: "Change terrain map scale"); document.changed() }
            return true
        } catch { self.error = error.localizedDescription; return false }
    }
    private func cancelDraft() {
        pending.cancel()
        sourceRequest.cancel()
        if let edit { try? document.engine.cancelTerrainEdit(edit: edit) }
        edit = nil
    }
    private func verifySources() {
        do {
            let control = try TerrainOperationControl()
            guard document.terrainRequests.register(sourceRequest) else { return }
            let engine = document.engine
            let id = layerID
            sourceStatus = nil
            sourceRequest.start(cancelPreparation: { control.cancel() }, prepare: {
                try engine.verifyTerrainSources(layerId: id, control: control)
            }, apply: { result in
                sourceStatus = result.ready ? "Sources match their saved revisions." : result.diagnostics.joined(separator: "\n")
            }, failure: { sourceStatus = $0.localizedDescription })
        } catch { sourceStatus = error.localizedDescription }
    }
    private func applyPreset() {
        cancelDraft()
        do {
            try permission()
            if try document.engine.applyTerrainPreset(layerId: layerID, name: selectedPreset) {
                document.registerEngineUndo(actionName: "Apply terrain preset"); document.changed()
            }
            error = nil; load()
        } catch { self.error = error.localizedDescription }
    }
    private func savePreset() {
        guard commitText() else { return }
        do {
            try permission()
            if try document.engine.saveTerrainPreset(layerId: layerID, name: presetName) {
                document.registerEngineUndo(actionName: "Save terrain preset"); document.changed()
            }
            selectedPreset = presetName; presetName = ""; error = nil; load()
        } catch { self.error = error.localizedDescription }
    }
    private func removePreset() {
        do {
            try permission()
            if try document.engine.removeTerrainPreset(name: selectedPreset) {
                document.registerEngineUndo(actionName: "Remove terrain preset"); document.changed()
            }
            selectedPreset = ""; error = nil; load()
        } catch { self.error = error.localizedDescription }
    }
}

extension MapDocument {
    func showTerrainSettings(layerID: String) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        weak var controller: NSViewController?
        let sheet = NSHostingController(rootView: TerrainSettingsSheet(document: self, layerID: layerID) { controller?.dismiss(nil) })
        controller = sheet
        sheet.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(sheet)
    }
}
