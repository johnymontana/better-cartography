import AppKit
import CartoEngine
import SwiftUI

/// Opens remote raster metadata off the main actor, then adds one undo step.
struct RasterURLSheet: View {
    let document: MapDocument
    let close: () -> Void
    @State private var url = ""
    @State private var request = MetadataRequest()
    @State private var error: String?

    private var address: String { url.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var loading: Bool { request.isLoading }
    private var validURL: Bool {
        guard let value = URL(string: address), let host = value.host, !host.isEmpty else { return false }
        return value.scheme == "https" || value.scheme == "http"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add from URL").font(.headline)
            Text("Add a Cloud Optimized GeoTIFF or another remote raster. The map reads only the area in view.")
                .foregroundStyle(.secondary)
            TextField("https://example.com/imagery.tif", text: $url)
                .textFieldStyle(.roundedBorder)
                .disabled(loading)
                .onSubmit { if validURL && !loading { add() } }
            if let error {
                Text(error).foregroundStyle(.red).textSelection(.enabled)
            }
            HStack {
                if loading {
                    ProgressView().controlSize(.small)
                    Text("Opening raster…").foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel") { request.cancel(); close() }
                    .keyboardShortcut(.cancelAction)
                Button("Add") { add() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!validURL || loading)
            }
        }
        .padding(24)
        .frame(width: 480)
        .onDisappear { request.cancel() }
    }

    private func add() {
        guard !document.terrainRequests.isClosed else { return }
        error = nil
        let engine = document.engine
        let path = address
        do {
            guard document.terrainRequests.register(request) else { return }
            let admission = try document.beginNativeEngineEdit()
            request.start(nativeAdmission: admission, prepare: { try engine.prepareRasterImport(path: path) }, apply: { prepared in
                guard !document.terrainRequests.isClosed else { return }
                let layer = try engine.importPreparedRasterNative(admission: admission, prepared: prepared, name: nil)
                document.registerEngineUndo(actionName: "Import “\(layer.name)”")
                document.changed()
                close()
            }, failure: { error = $0.localizedDescription })
        } catch { self.error = error.localizedDescription }
    }
}

extension MapDocument {
    @IBAction func addRasterURL(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        // This sheet is presented by AppKit, so SwiftUI's environment dismiss
        // action has no presentation to close. Dismiss its native controller.
        weak var controller: NSViewController?
        let sheet = NSHostingController(rootView: RasterURLSheet(document: self) { controller?.dismiss(nil) })
        controller = sheet
        sheet.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(sheet)
    }
}
