// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Combine
import SwiftUI

/// Typed controls for the shared prepared-generation API, using processing cells.
struct TerrainClassSheet: View {
    let document: MapDocument
    let sourceID: String
    let sourceInfo: ClassSourceInfo
    let sourceName: String
    let request: MetadataRequest
    let close: () -> Void
    @State private var name = "Terrain classes"
    @State private var aspect = false
    @State private var boundaries = "0, 5, 15, 30, 45, 90"
    @State private var customArea = false
    @State private var column = "0"
    @State private var row = "0"
    @State private var width = ""
    @State private var height = ""
    @State private var replace = false
    @State private var documentLocked = false
    @State private var control: TerrainOperationControl?
    @State private var error: String?

    private var options: ClassOptions? {
        let parts = boundaries.split(separator: ",", omittingEmptySubsequences: false)
        let parsed = parts.compactMap { Double($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
        guard !parts.isEmpty, parsed.count == parts.count, parsed.allSatisfy(\.isFinite) else { return nil }
        var aoi: ClassAoi?
        if customArea {
            guard let x = Int64(column), let y = Int64(row), x >= 0, y >= 0,
                  let w = UInt32(width), let h = UInt32(height), w > 0, h > 0 else { return nil }
            aoi = ClassAoi(column: x, row: y, width: w, height: h)
        }
        return ClassOptions(sourceLayerId: sourceID, kind: aspect ? .aspect : .slope,
                            boundariesDeg: parsed, aoi: aoi,
                            replaceLayerId: replace ? sourceID : nil, parentId: nil)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(sourceInfo.generated ? "Regenerate Class Polygons" : "Generate Class Polygons").font(.headline)
            Text("Source: \(sourceName)").font(.caption).foregroundStyle(.secondary)
            Form {
                if sourceInfo.generated { Toggle("Replace selected layer data", isOn: $replace) }
                if !replace { TextField("Layer name", text: $name) }
                Picker("Physical measurement", selection: Binding(get: { aspect }, set: { value in
                    aspect = value
                    boundaries = value ? "22.5, 67.5, 112.5, 157.5, 202.5, 247.5, 292.5, 337.5" : "0, 5, 15, 30, 45, 90"
                })) {
                    Text("Slope").tag(false)
                    Text("Aspect").tag(true)
                }
                TextField(aspect ? "Range starts (degrees)" : "Range boundaries (degrees)", text: $boundaries)
                Toggle("Use a cell rectangle", isOn: $customArea)
                if customArea {
                    HStack { TextField("Column", text: $column); TextField("Row", text: $row) }
                    HStack { TextField("Width", text: $width); TextField("Height", text: $height) }
                }
            }.disabled(request.isLoading || documentLocked)
            Text(aspect
                 ? "Aspect is downhill, clockwise from grid north. The final range wraps to the first. Flat ground has a separate class."
                 : "Slope ranges must cover 0–90°. Each starts at its lower boundary; only the final range includes its upper boundary.")
                .font(.caption).foregroundStyle(.secondary)
            Text("The processing grid is \(sourceInfo.width) × \(sourceInfo.height) cells. Polygons use physical elevation and exact cell edges; missing neighborhoods remain gaps. Shading exaggeration does not affect classes.")
                .font(.caption).foregroundStyle(.secondary)
            if replace {
                Text("Current styling and the layer name are retained. Changed settings with manual label edits require review before replacement.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let error {
                TerrainDiagnosticsView(messages: [error], maximumHeight: 100)
                    .foregroundStyle(.red)
            }
            HStack {
                if request.isLoading {
                    ProgressView().controlSize(.small)
                    Text("Reading elevation and joining class boundaries…")
                }
                Spacer()
                Button("Cancel") { cancel(); close() }.keyboardShortcut(.cancelAction)
                Button(replace ? "Regenerate" : "Generate", action: generate)
                    .keyboardShortcut(.defaultAction)
                    .disabled(documentLocked || options == nil || request.isLoading || (!replace && name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
            }
        }.padding(24).frame(width: 600)
        // Match preferredContentSize when an asynchronous failure adds the
        // bounded diagnostic, keeping the title and actions inside the panel.
        .fixedSize(horizontal: false, vertical: true)
        .onAppear {
            aspect = sourceInfo.kind == .aspect
            boundaries = sourceInfo.boundariesDeg.map { String($0) }.joined(separator: ", ")
            replace = sourceInfo.generated
            if let aoi = sourceInfo.aoi {
                customArea = true; column = String(aoi.column); row = String(aoi.row)
                width = String(aoi.width); height = String(aoi.height)
            } else { width = String(sourceInfo.width); height = String(sourceInfo.height) }
        }
        .onReceive(document.publisher(for: \.isLocked, options: [.initial, .new])) { documentLocked = $0 }
        .onDisappear { cancel() }
    }
    private func cancel() { control?.cancel(); control = nil; request.cancel() }
    private func generate() {
        guard let options, !document.isLocked, !document.terrainRequests.isClosed else { return }
        error = nil
        do {
            let control = try TerrainOperationControl()
            self.control = control
            guard document.terrainRequests.register(request) else { return }
            let admission = try document.beginNativeEngineEdit()
            try document.engine.setTerrainWritable(writable: !document.isLocked)
            let operation = try document.engine.beginClasses(options: options, control: control)
            request.start(nativeAdmission: admission, cancelPreparation: { control.cancel() }, prepare: { try operation.prepare() }, apply: { prepared in
                do {
                    guard !document.terrainRequests.isClosed else { return }
                    try document.engine.setTerrainWritable(writable: !document.isLocked)
                    let layer = try document.engine.commitPreparedClasses(prepared: prepared, name: name)
                    document.registerEngineUndo(actionName: replace ? "Regenerate Class Polygons" : "Generate Class Polygons")
                    document.changed()
                    document.state.selectedLayerIDs = [layer.id]
                    close()
                } catch { self.error = tableErrorMessage(error) }
            }, failure: { error = tableErrorMessage($0) })
        } catch { self.error = tableErrorMessage(error) }
    }
}

private final class TerrainClassHostingController: NSHostingController<TerrainClassSheet> {
    weak var panelWindowForSizing: NSWindow?

    override var preferredContentSize: NSSize {
        didSet { updatePreferredWindowSize() }
    }

    func updatePreferredWindowSize() {
        guard let window = panelWindowForSizing else { return }
        let size = preferredContentSize
        guard size.width.isFinite, size.height.isFinite, size.width > 0, size.height > 0,
              window.contentView?.frame.size != size else { return }
        // Custom presentation retains the hosting controller's ideal-size
        // updates, including the bounded diagnostic appearing after a failure.
        window.setContentSize(size)
    }
}

/// A cancellable, document-owned tool window. It never starts an AppKit modal
/// session, so ordinary document save review and application termination remain
/// available while native preparation runs.
@MainActor
private final class TerrainClassPanelAnimator: NSObject, NSViewControllerPresentationAnimator, NSWindowDelegate {
    private weak var parentWindow: NSWindow?
    private weak var presentedController: NSViewController?
    private var panel: NSPanel?
    private let request: MetadataRequest
    private let title: String
    private var dismissing = false
    private var nativeCloseInProgress = false

    init(parentWindow: NSWindow, request: MetadataRequest, title: String) {
        self.parentWindow = parentWindow
        self.request = request
        self.title = title
        super.init()
    }

    deinit { NotificationCenter.default.removeObserver(self) }

    func animatePresentation(of viewController: NSViewController, from fromViewController: NSViewController) {
        guard let parent = parentWindow else { request.cancel(); return }
        let window = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 600, height: 1),
                             styleMask: [.titled, .closable], backing: .buffered, defer: true)
        window.title = title
        window.isReleasedWhenClosed = false
        window.hidesOnDeactivate = false
        window.isFloatingPanel = false
        window.delegate = self
        window.contentViewController = viewController
        panel = window
        presentedController = viewController
        if let hosting = viewController as? TerrainClassHostingController {
            hosting.panelWindowForSizing = window
            hosting.view.layoutSubtreeIfNeeded()
            hosting.updatePreferredWindowSize()
        }
        window.setFrameOrigin(NSPoint(x: parent.frame.midX - window.frame.width / 2,
                                      y: parent.frame.midY - window.frame.height / 2))
        // Child ordering keeps the tool with its document; cancellation uses an
        // explicit close observer rather than relying on implicit child cleanup.
        NotificationCenter.default.addObserver(self, selector: #selector(parentWillClose),
                                               name: NSWindow.willCloseNotification, object: parent)
        parent.addChildWindow(window, ordered: .above)
        window.makeKeyAndOrderFront(nil)
    }

    func animateDismissal(of viewController: NSViewController, from fromViewController: NSViewController) {
        dismissing = true
        request.cancel()
        NotificationCenter.default.removeObserver(self)
        (viewController as? TerrainClassHostingController)?.panelWindowForSizing = nil
        presentedController = nil
        guard let window = panel else { return }
        panel = nil
        window.delegate = nil
        window.parent?.removeChildWindow(window)
        window.orderOut(nil)
        // A direct native close also reaches this path through windowWillClose.
        // Do not recursively close a window already sending that notification.
        if !nativeCloseInProgress { window.close() }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        dismiss()
        return false
    }

    func windowWillClose(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, window === panel else { return }
        nativeCloseInProgress = true
        dismiss()
    }

    @objc private func parentWillClose(_ notification: Notification) { dismiss() }

    private func dismiss() {
        request.cancel()
        guard !dismissing else { return }
        dismissing = true
        presentedController?.dismiss(nil)
    }
}

extension MapDocument {
    @IBAction func generateTerrainClasses(_ sender: Any?) {
        guard let id = state.selectedLayerID else { return }
        showTerrainClassGeneration(layerID: id)
    }
    func showTerrainClassGeneration(layerID: String) {
        guard let parent = windowForSheet, let presenter = parent.contentViewController else { return }
        // One class-generation tool per document. Changing sidebar selection
        // does not retarget an existing preparation or create duplicate workers.
        if let existing = (presenter.presentedViewControllers ?? []).first(where: { $0 is TerrainClassHostingController }) {
            existing.view.window?.makeKeyAndOrderFront(nil)
            return
        }
        guard !isLocked else { return }
        do {
            let info = try engine.classSourceInfo(layerId: layerID)
            let request = MetadataRequest()
            let title = info.generated ? "Regenerate Class Polygons" : "Generate Class Polygons"
            let sourceName = state.layers.first(where: { $0.id == layerID })?.name ?? "Selected terrain layer"
            weak var controller: NSViewController?
            let tool = TerrainClassHostingController(rootView: TerrainClassSheet(document: self,
                sourceID: layerID, sourceInfo: info, sourceName: sourceName, request: request) { controller?.dismiss(nil) })
            controller = tool
            tool.sizingOptions = .preferredContentSize
            presenter.present(tool, animator: TerrainClassPanelAnimator(parentWindow: parent, request: request, title: title))
        } catch { presentError(error) }
    }
}
