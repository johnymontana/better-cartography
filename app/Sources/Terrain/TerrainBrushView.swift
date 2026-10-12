// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct TerrainBrushView: View {
    let document: MapDocument
    @Bindable var model: TerrainBrushController
    let close: () -> Void
    @State private var confirmReset = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Retouch · \(model.title)").font(.headline)
            Text("Paint georeferenced shade or a reusable mask. Elevation, slope, contours and class polygons are unchanged.")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    creation
                    if !model.artworks.isEmpty {
                        Divider()
                        Picker("Artwork", selection: Binding(get: { model.selectedArtworkID }, set: model.selectArtwork)) {
                            ForEach(Array(model.artworks.enumerated()), id: \.element.id) { index, artwork in
                                Text("\(index + 1). \(artwork.kind == .shade ? "Shade edits" : "Painted mask")")
                                    .tag(artwork.id)
                            }
                        }.disabled(model.stroke.isPending || !model.editable)
                        if let selected = model.selected {
                            Text("Fixed edit resolution: \(selected.resolutionM.formatted()) m per cell")
                                .font(.caption).textSelection(.enabled)
                            Toggle("Artwork enabled", isOn: Binding(get: { selected.enabled }, set: model.setEnabled))
                                .disabled(!model.editable || model.stroke.isPending)
                            Picker("Brush", selection: $model.mode) {
                                if selected.kind == .shade {
                                    Text("Lighten").tag(TerrainBrushModeSpec.lighten)
                                    Text("Darken").tag(TerrainBrushModeSpec.darken)
                                    Text("Erase shade edits").tag(TerrainBrushModeSpec.eraseShade)
                                } else {
                                    Text("Paint mask").tag(TerrainBrushModeSpec.paintMask)
                                    Text("Erase mask").tag(TerrainBrushModeSpec.eraseMask)
                                }
                            }.disabled(!model.editable || model.stroke.isPending)
                            number("radius", title: "Radius", unit: "m", value: model.radius) { model.radius = $0 }
                            number("hardness", title: "Hardness", unit: "0–1", value: model.hardness) { model.hardness = $0 }
                            number("strength", title: "Strength", unit: "0–1", value: model.strength) { model.strength = $0 }
                            Text("The crosshair marks the pointer. Radius is measured on the fixed processing grid, not in screen pixels.")
                                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                            HStack {
                                Button(model.armed ? "Painting on Map" : "Paint on Map", action: model.arm)
                                    .disabled(!model.editable || !selected.enabled || model.stroke.isPending)
                                Button("Pan Tool") { model.setArmed(false) }
                            }
                            if selected.kind == .mask {
                                Text("Connect this painted mask to a mask input in Terrain Settings to affect the relief.")
                                    .font(.caption).fixedSize(horizontal: false, vertical: true)
                                Button("Terrain Settings…") {
                                    if model.flush(), let id = model.layerID { document.showTerrainSettings(layerID: id) }
                                }
                            }
                            Toggle("Compare without retouch", isOn: Binding(get: { model.comparing }, set: model.compare))
                                .disabled(!model.editable || model.stroke.isPending)
                            Button("Reset Selected Artwork…") { confirmReset = true }
                                .disabled(!model.editable || model.stroke.isPending || selected.manifestSha256 == nil)
                        }
                    }
                    if model.locked { Label("Locked — read only", systemImage: "lock") }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.trailing, 8)
            }
            .frame(minHeight: 150, maxHeight: .infinity)
            if model.stroke.isDrawing {
                Text("Stroke in progress. Release the pointer to finish.").font(.caption)
            } else if model.stroke.isPreparing {
                HStack { ProgressView().controlSize(.small); Text("Preparing the complete stroke…") }
            }
            TerrainDiagnosticsView(messages: model.messages, maximumHeight: 100).foregroundStyle(.red)
            HStack {
                Button("Cancel Edit", action: model.cancelEdits).keyboardShortcut(.cancelAction)
                if model.stroke.isPending && !model.stroke.isDrawing && !model.stroke.isPreparing {
                    Button("Retry Stroke", action: model.retryStroke)
                }
                Spacer()
                Button("Done") { if model.flush() { close() } }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(18)
        .frame(minWidth: 390, idealWidth: 450, minHeight: 430, idealHeight: 660)
        .onChange(of: document.state.revision) { _, _ in model.refresh() }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { _ in model.refresh() }
        .onDisappear { model.shutdown() }
        .confirmationDialog("Reset this artwork?", isPresented: $confirmReset) {
            Button("Reset Artwork", role: .destructive, action: model.resetArtwork)
        } message: { Text("Remove all strokes from the selected artwork. This is one undoable change; the elevation source is preserved.") }
    }

    private var creation: some View {
        VStack(alignment: .leading, spacing: 8) {
            Picker("Shade to retouch", selection: $model.selectedShadeID) {
                Text("Select a shade node").tag("")
                ForEach(model.shadeNodes, id: \.id) { node in Text(node.title).tag(node.id) }
            }
            HStack {
                Button("Add Shade Edits") { model.addArtwork(kind: .shade) }
                    .disabled(model.selectedShadeID.isEmpty)
                Button("Add Painted Mask") { model.addArtwork(kind: .mask) }
            }
        }.disabled(!model.editable || model.stroke.isPending)
    }

    private func number(_ key: String, title: String, unit: String, value: Double,
                        set: @escaping (Double) -> Void) -> some View {
        let field = model.optionsDraft.fieldCallbacks()
        let update: (String) -> Void = { text in
            field.perform {
                model.optionsDraft.number(key, title: title, text: text) { number in
                    set(number)
                    try model.validateConfiguration()
                }
            }
        }
        return TerrainNumberControl(title: title, unit: unit,
            text: Binding(get: { model.optionsDraft.numberText(key, value: value) }, set: update),
            value: value, valueChanged: { update(String($0)) },
            editingChanged: { editing in field.perform { if !editing { _ = model.flush() } } },
            accept: { field.perform { _ = model.flush() } },
            cancel: { field.perform { model.cancelEdits() } },
            requestFocus: model.optionsDraft.focusRequest == key,
            focusSerial: model.optionsDraft.focusSerial)
            .id(field.nativeRevision)
            .id(key)
            .disabled(!model.editable || model.stroke.isPending)
    }
}

@MainActor
private final class TerrainBrushHostingController: NSHostingController<TerrainBrushView> {
    init(document: MapDocument, model: TerrainBrushController) {
        super.init(rootView: TerrainBrushView(document: document, model: model, close: {}))
        rootView = TerrainBrushView(document: document, model: model) { [weak self] in self?.dismiss(nil) }
    }
    @available(*, unavailable)
    required init?(coder: NSCoder) { return nil }
}

@MainActor
private final class TerrainBrushPanelAnimator: NSObject, NSViewControllerPresentationAnimator, NSWindowDelegate {
    private weak var parent: NSWindow?
    private weak var controller: NSViewController?
    private var panel: NSPanel?
    private let model: TerrainBrushController
    private var dismissing = false
    init(parent: NSWindow, model: TerrainBrushController) {
        self.parent = parent
        self.model = model
        super.init()
    }
    deinit { NotificationCenter.default.removeObserver(self) }

    func animatePresentation(of viewController: NSViewController, from fromViewController: NSViewController) {
        guard let parent else { model.shutdown(); return }
        let panel = DocumentToolPanel(contentRect: NSRect(x: 0, y: 0, width: 450, height: 660),
            styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: true)
        panel.documentWindow = parent
        panel.title = "Retouch · \(model.title)"
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = false
        panel.isFloatingPanel = false
        panel.contentMinSize = NSSize(width: 390, height: 430)
        panel.contentViewController = viewController
        panel.delegate = self
        self.panel = panel
        controller = viewController
        model.activateWindow = { [weak panel] in panel?.makeKeyAndOrderFront(nil) }
        if let visible = parent.screen?.visibleFrame {
            panel.setFrameOrigin(NSPoint(x: min(max(parent.frame.maxX - panel.frame.width, visible.minX), visible.maxX - panel.frame.width),
                                         y: min(max(parent.frame.maxY - panel.frame.height, visible.minY), visible.maxY - panel.frame.height)))
        }
        NotificationCenter.default.addObserver(self, selector: #selector(parentWillClose), name: NSWindow.willCloseNotification, object: parent)
        NotificationCenter.default.addObserver(self, selector: #selector(parentDidEndSheet), name: NSWindow.didEndSheetNotification, object: parent)
        parent.addChildWindow(panel, ordered: .above)
        panel.makeKeyAndOrderFront(nil)
    }
    func animateDismissal(of viewController: NSViewController, from fromViewController: NSViewController) {
        dismissing = true
        model.shutdown()
        NotificationCenter.default.removeObserver(self)
        controller = nil
        guard let panel else { return }
        self.panel = nil
        panel.delegate = nil
        panel.parent?.removeChildWindow(panel)
        panel.orderOut(nil)
        panel.close()
    }
    func windowShouldClose(_ sender: NSWindow) -> Bool { dismiss(); return false }
    @objc private func parentWillClose(_ notification: Notification) { dismiss() }
    @objc private func parentDidEndSheet(_ notification: Notification) {
        guard !dismissing, parent?.attachedSheet == nil else { return }
        model.restoreRejectedFocusAfterSheet()
    }
    private func dismiss() {
        guard !dismissing else { return }
        dismissing = true
        model.shutdown()
        controller?.dismiss(nil)
    }
}

extension MapDocument {
    func showTerrainRetouch(layerID: String) {
        guard let parent = windowForSheet, let presenter = parent.contentViewController else { return }
        if let existing = (presenter.presentedViewControllers ?? []).first(where: { $0 is TerrainBrushHostingController }) {
            existing.view.window?.makeKeyAndOrderFront(nil)
            return
        }
        guard terrainBrush.open(layerID: layerID) else { return }
        let controller = TerrainBrushHostingController(document: self, model: terrainBrush)
        presenter.present(controller, animator: TerrainBrushPanelAnimator(parent: parent, model: terrainBrush))
    }
}
