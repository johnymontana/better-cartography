import AppKit
import CartoEngine
import SwiftUI

/// Opens remote raster metadata off the main actor, then adds one undo step.
struct RasterURLSheet: View {
    let document: MapDocument
    @Environment(\.dismiss) private var dismiss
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
                Button("Cancel") { request.cancel(); dismiss() }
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
        error = nil
        let engine = document.engine
        let path = address
        request.start(prepare: { try engine.prepareRasterImport(path: path) }, apply: { prepared in
            let layer = try engine.importPreparedRaster(prepared: prepared, name: nil)
            document.registerEngineUndo(actionName: "Import “\(layer.name)”")
            document.changed()
            dismiss()
        }, failure: { error = $0.localizedDescription })
    }
}

extension MapDocument {
    @IBAction func addRasterURL(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        let sheet = NSHostingController(rootView: RasterURLSheet(document: self))
        sheet.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(sheet)
    }
}
