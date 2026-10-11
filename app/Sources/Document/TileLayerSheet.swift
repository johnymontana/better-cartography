// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Adds the source through the session; URL/zoom validation lives in the engine.
struct TileLayerSheet: View {
    let document: MapDocument
    let close: () -> Void
    @State private var preset = TilePreset.openStreetMap
    @State private var name = "OpenStreetMap"
    @State private var url = "https://tile.openstreetmap.org/{z}/{x}/{y}.png"
    @State private var maximumZoom = 19
    @State private var subdomains = ""
    @State private var attribution = "© OpenStreetMap contributors"
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add Tile Layer").font(.title2)
            Form {
                Picker("Preset", selection: $preset) {
                    ForEach(TilePreset.allCases) { Text($0.rawValue).tag($0) }
                }
                TextField("Name", text: $name)
                TextField("URL template", text: $url, prompt: Text("https://…/{z}/{x}/{y}.png"))
                    .textContentType(.URL)
                Stepper("Maximum zoom: \(maximumZoom)", value: $maximumZoom, in: 0...22)
                TextField("Subdomains", text: $subdomains, prompt: Text("a,b,c — only for {s} templates"))
                TextField("Attribution", text: $attribution)
            }
            Text("Use {z}, {x} and {y}; use {-y} for TMS tiles. Tiles are drawn under your data and cached in saved maps.")
                .font(.caption).foregroundStyle(.secondary)
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: close).keyboardShortcut(.cancelAction)
                Button("Add Tile Layer", action: add).keyboardShortcut(.defaultAction)
                    .disabled(url.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(20).frame(width: 560)
        .onChange(of: preset) { _, value in
            guard value != .custom else { return }
            name = value.rawValue
            url = value.url
            maximumZoom = value.maximumZoom
            attribution = value.attribution
            subdomains = ""
            error = nil
        }
    }

    private func add() {
        let credits = attribution.trimmingCharacters(in: .whitespacesAndNewlines)
        let spec = TileLayerSpec(
            name: name.trimmingCharacters(in: .whitespacesAndNewlines),
            url: url.trimmingCharacters(in: .whitespacesAndNewlines),
            minZoom: 0, maxZoom: UInt8(maximumZoom), tileSize: 256,
            subdomains: subdomains.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) },
            attribution: credits.isEmpty ? nil : credits
        )
        document.performEngineEdit("Add Tile Layer", onError: { error = tableErrorMessage($0) }) { engine in
            let layer = try engine.addTileLayer(spec: spec)
            document.state.selectedLayerIDs = [layer.id]
            close()
            return true
        }
    }
}

private enum TilePreset: String, CaseIterable, Identifiable {
    case custom = "Custom"
    case openStreetMap = "OpenStreetMap"
    case openTopoMap = "OpenTopoMap"
    case imagery = "Esri World Imagery"
    var id: String { rawValue }
    var maximumZoom: Int { self == .openTopoMap ? 17 : 19 }
    var url: String {
        switch self {
        case .custom: ""
        case .openStreetMap: "https://tile.openstreetmap.org/{z}/{x}/{y}.png"
        case .openTopoMap: "https://a.tile.opentopomap.org/{z}/{x}/{y}.png"
        case .imagery: "https://services.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}"
        }
    }
    var attribution: String {
        switch self {
        case .custom: ""
        case .openStreetMap: "© OpenStreetMap contributors"
        case .openTopoMap: "Map data © OpenStreetMap contributors, SRTM; map style © OpenTopoMap (CC-BY-SA)"
        case .imagery: "© Esri and its imagery contributors"
        }
    }
}

extension MapDocument {
    @IBAction func addTileLayer(_ sender: Any?) {
        guard let presenter = windowForSheet?.contentViewController else { return }
        weak var controller: NSViewController?
        let sheet = NSHostingController(rootView: TileLayerSheet(document: self) { controller?.dismiss(nil) })
        controller = sheet
        sheet.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(sheet)
    }
}
