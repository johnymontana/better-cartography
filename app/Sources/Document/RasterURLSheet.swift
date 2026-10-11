import AppKit
import CartoEngine
import SwiftUI

/// Opens remote raster metadata off the main actor, then adds one undo step.
struct RasterURLSheet: View {
    let document: MapDocument
    @Environment(\.dismiss) private var dismiss
    @State private var url = ""
    @State private var loading = false
    @State private var error: String?

    private var address: String { url.trimmingCharacters(in: .whitespacesAndNewlines) }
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
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                    .disabled(loading)
                Button("Add") { add() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!validURL || loading)
            }
        }
        .padding(24)
        .frame(width: 480)
    }

    private func add() {
        loading = true
        error = nil
        let engine = document.engine
        let path = address
        Task {
            do {
                let prepared = try await Task.detached(priority: .userInitiated) {
                    try engine.prepareRasterImport(path: path)
                }.value
                // Commit and native Undo registration share one main-actor turn.
                let layer = try engine.importPreparedRaster(prepared: prepared, name: nil)
                document.registerEngineUndo(actionName: "Import “\(layer.name)”")
                document.changed()
                dismiss()
            } catch {
                self.error = error.localizedDescription
                loading = false
            }
        }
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
