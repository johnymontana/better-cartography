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
    private var endpoint: StudioEndpoint { StudioEndpoint(address, route: .raster) }
    private var canAdd: Bool { !loading && endpoint.allowed && !document.isLocked }

    var body: some View {
        StudioProviderSheet(title: "Add from URL", symbol: "photo", provider: endpoint.provider,
                            area: StudioEndpoint.area(document.state),
                            sends: "Add reads metadata and raster data. Byte ranges can reveal the viewed area.",
                            estimate: "Transfer size and provider fees unknown",
                            destination: "Linked raster and public address in this map",
                            error: error ?? (address.isEmpty ? nil : endpoint.problem)) {
            StudioHeading("Remote raster")
            StudioAddressField(title: "Raster URL", address: $url, prompt: "https://example.org/imagery.tif", route: .raster)
                .textFieldStyle(.roundedBorder).disabled(loading)
            Text("Use a public Cloud Optimized GeoTIFF or another supported raster. Avoid private or signed links.")
            Text("Check the provider’s terms and attribution requirements before adding this source.")
                .font(.callout).foregroundStyle(.secondary)
        } actions: {
            if loading { ProgressView().controlSize(.small); Text("Opening raster…") }
            Button(loading ? "Stop Waiting" : "Cancel", role: .cancel) {
                if loading {
                    request.cancel()
                    error = "Stopped waiting. A read may finish, but no layer will be added."
                } else { close() }
            }.keyboardShortcut(.cancelAction)
            Button("Add") { add() }.keyboardShortcut(.defaultAction)
                .buttonStyle(.borderedProminent).disabled(!canAdd)
        }
        .onChange(of: url) { error = nil }
        .interactiveDismissDisabled(loading)
        .onDisappear { request.cancel() }
    }

    private func add() {
        guard canAdd, !document.terrainRequests.isClosed else { return }
        error = nil
        let engine = document.engine
        let path = address
        do {
            guard document.terrainRequests.register(request) else { return }
            let admission = try document.beginNativeEngineEdit()
            request.start(nativeAdmission: admission, prepare: { try engine.prepareRasterImport(path: path) }, apply: { prepared in
                guard !document.terrainRequests.isClosed else { return }
                guard !document.isLocked else {
                    error = "The map is locked. Unlock it to add the layer."
                    return
                }
                let layer = try engine.importPreparedRasterNative(admission: admission, prepared: prepared, name: nil)
                document.registerEngineUndo(actionName: "Import “\(layer.name)”")
                document.changed()
                close()
            }, failure: { error = StudioEndpoint.failure($0.localizedDescription) })
        } catch { self.error = StudioEndpoint.failure(error.localizedDescription) }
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
