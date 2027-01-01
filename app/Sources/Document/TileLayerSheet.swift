// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Adds the source through the session; URL/zoom validation lives in the engine.
struct TileLayerSheet: View {
    let document: MapDocument
    let close: () -> Void
    @State private var kind = TileKind.raster
    @State private var sourceLayer = "water"
    @State private var preset = TilePreset.openStreetMap
    @State private var name = "OpenStreetMap"
    @State private var url = "https://tile.openstreetmap.org/{z}/{x}/{y}.png"
    @State private var maximumZoom = 19
    @State private var subdomains = ""
    @State private var attribution = "© OpenStreetMap contributors"
    @State private var error: String?
    @State private var request = MetadataRequest()
    @State private var pmtilesInfo: PmtilesInfoSpec?
    @State private var allLayers = false
    private var loading: Bool { request.isLoading }

    private var tileSubdomains: [String] {
        guard kind == .raster, url.contains("{s}") else { return [] }
        return subdomains.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
    }

    private var endpoint: StudioEndpoint {
        StudioEndpoint(url, route: kind == .pmtiles ? .archive : .tiles, subdomains: tileSubdomains)
    }

    private var canAdd: Bool {
        guard !loading, !document.isLocked, endpoint.allowed else { return false }
        if kind == .pmtiles { return pmtilesInfo != nil }
        return kind != .vector || !sourceLayer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var outbound: String {
        if endpoint.isLocal { return "Nothing. Read Archive inspects local metadata." }
        if kind == .pmtiles { return "Read Archive and Add each request metadata. Later tile reads can reveal the view." }
        return "Tile coordinates and zoom can reveal the viewed area. Requests begin after Add."
    }

    var body: some View {
        StudioProviderSheet(title: "Add Tile Layer", symbol: "square.grid.2x2",
                            provider: endpoint.provider, area: StudioEndpoint.area(document.state),
                            sends: outbound,
                            estimate: endpoint.isLocal ? "No network transfer" : "Tile count, size and fees unknown",
                            destination: kind == .pmtiles ? "Archive link and visited vector tile cache in this map" : "Layer and visited tile cache in this map",
                            error: error ?? (url.isEmpty ? nil : endpoint.problem)) {
            Form {
                Picker("Kind", selection: $kind) {
                    ForEach(TileKind.allCases) { Text($0.rawValue).tag($0) }
                }
                if kind == .raster {
                    Picker("Preset", selection: $preset) {
                        ForEach(TilePreset.allCases) { Text($0.rawValue).tag($0) }
                    }
                } else if kind == .vector {
                    TextField("Source layer", text: $sourceLayer, prompt: Text("water, transportation, place…"))
                }
                TextField("Name", text: $name)
                if kind == .pmtiles {
                    HStack {
                        StudioAddressField(title: "File or URL", address: $url, prompt: "/path/to/archive.pmtiles or https://…", route: .archive)
                        Button("Choose…", action: chooseArchive)
                    }
                    HStack {
                        Button("Read Archive", action: readArchive)
                            .disabled(!endpoint.allowed)
                        if loading { ProgressView().controlSize(.small) }
                    }
                    if let info = pmtilesInfo {
                        Text("Zooms \(info.minZoom)–\(info.maxZoom)").foregroundStyle(.secondary)
                        if info.tileType == .mvt {
                            Toggle("Add all layers as a group", isOn: $allLayers)
                            Picker("Source layer", selection: $sourceLayer) {
                                ForEach(info.vectorLayers, id: \.id) { Text($0.id).tag($0.id) }
                            }.disabled(allLayers)
                        } else {
                            Text("Raster archive").foregroundStyle(.secondary)
                        }
                    }
                } else {
                    StudioAddressField(title: "URL template", address: $url, prompt: kind == .raster ? "https://…/{z}/{x}/{y}.png" : "https://…/{z}/{x}/{y}.pbf", route: .tiles)
                        .textContentType(.URL)
                    Stepper("Maximum zoom: \(maximumZoom)", value: $maximumZoom, in: 0...22)
                }
                if kind == .raster {
                    TextField("Subdomains", text: $subdomains, prompt: Text("a,b,c — only for {s} templates"))
                }
                TextField("Attribution", text: $attribution)
            }
            .formStyle(.columns)
            .disabled(loading)
            Text(kind == .pmtiles
                 ? "Choose an authorized local subset for offline display within its extent. Read Archive contacts the provider for remote URLs."
                 : kind == .raster
                 ? "Display only. XYZ uses {z}, {x}, {y}. TMS uses {-y}. Only the first subdomain is used. Use an authorized provider. Visited tiles are cached in saved maps. No bulk download or offline guarantee."
                 : "Display only. Choose a named source layer in an authorized MVT tile set. Visited tiles are cached in saved maps. Offline coverage is unknown.")
                .font(.caption).foregroundStyle(.secondary)
            Text("Check the provider’s terms for credit, caching and reuse.")
                .font(.callout).foregroundStyle(.secondary)
        } actions: {
            Button(loading ? "Stop Waiting" : "Cancel", role: .cancel) {
                if loading {
                    request.cancel()
                    error = "Stopped waiting. A read may finish, but no layer will be added."
                } else { close() }
            }.keyboardShortcut(.cancelAction)
            Button("Add Tile Layer", action: add).keyboardShortcut(.defaultAction)
                .buttonStyle(.borderedProminent).disabled(!canAdd)
        }
        .interactiveDismissDisabled(loading)
        .onDisappear { request.cancel() }
        .onChange(of: kind) { _, value in
            if value == .vector {
                name = "Water"
                url = "https://tiles.openfreemap.org/planet/20261004_113936_pt/{z}/{x}/{y}.pbf"
                maximumZoom = 14
                attribution = "© OpenFreeMap © OpenMapTiles © OpenStreetMap contributors"
            } else if value == .pmtiles {
                name = ""
                url = ""
                attribution = ""
                pmtilesInfo = nil
            } else {
                name = preset.rawValue
                url = preset.url
                maximumZoom = preset.maximumZoom
                attribution = preset.attribution
            }
            error = nil
        }
        .onChange(of: url) { _, _ in pmtilesInfo = nil; error = nil }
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

    private func chooseArchive() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.message = "Choose a PMTiles archive"
        if panel.runModal() == .OK, let file = panel.url { url = file.path }
    }

    private func readArchive() {
        guard !loading, endpoint.allowed, !document.terrainRequests.isClosed else { return }
        error = nil
        let engine = document.engine
        let address = url.trimmingCharacters(in: .whitespacesAndNewlines)
        request.start(prepare: { try engine.tilesInfo(pathOrUrl: address) }, apply: { info in
            guard kind == .pmtiles, address == url.trimmingCharacters(in: .whitespacesAndNewlines) else { return }
            pmtilesInfo = info
            sourceLayer = info.vectorLayers.first?.id ?? ""
            attribution = info.attribution ?? ""
            if name.isEmpty {
                name = URL(string: address)?.deletingPathExtension().lastPathComponent ?? "PMTiles"
            }
        }, failure: { error = StudioEndpoint.failure(tableErrorMessage($0)) })
    }

    private func addArchive() {
        guard let info = pmtilesInfo, !document.terrainRequests.isClosed else { return }
        error = nil
        let engine = document.engine
        let address = url.trimmingCharacters(in: .whitespacesAndNewlines)
        let credits = attribution.trimmingCharacters(in: .whitespacesAndNewlines)
        let spec = PmtilesSpec(name: name.trimmingCharacters(in: .whitespacesAndNewlines),
                              sourceLayer: info.tileType == .mvt && !allLayers ? sourceLayer : nil,
                              allLayers: info.tileType == .mvt && allLayers,
                              minZoom: nil, maxZoom: nil, attribution: credits.isEmpty ? nil : credits)
        do {
            guard document.terrainRequests.register(request) else { return }
            let admission = try document.beginNativeEngineEdit()
            request.start(nativeAdmission: admission, prepare: { try engine.preparePmtilesImport(pathOrUrl: address) }, apply: { prepared in
                guard !document.terrainRequests.isClosed else { return }
                guard !document.isLocked else {
                    error = "The map is locked. Unlock it to add the layer."
                    return
                }
                let layer = try engine.addPreparedPmtilesNative(admission: admission, prepared: prepared, spec: spec)
                document.registerEngineUndo(actionName: "Add “\(layer.name)”")
                document.state.selectedLayerIDs = [layer.id]
                document.changed()
                close()
            }, failure: { error = StudioEndpoint.failure(tableErrorMessage($0)) })
        } catch { self.error = StudioEndpoint.failure(tableErrorMessage(error)) }
    }

    private func add() {
        guard canAdd else { return }
        if kind == .pmtiles { addArchive(); return }
        let credits = attribution.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanURL = url.trimmingCharacters(in: .whitespacesAndNewlines)
        document.performEngineEdit("Add Tile Layer", onError: { error = StudioEndpoint.failure(tableErrorMessage($0)) }) { engine in
            let layer: LayerSummary
            if kind == .vector {
                layer = try engine.addVectorTileLayer(spec: VectorTileSpec(
                    name: cleanName, url: .xyz(url: cleanURL),
                    sourceLayer: sourceLayer.trimmingCharacters(in: .whitespacesAndNewlines),
                    minZoom: 0, maxZoom: UInt8(maximumZoom),
                    attribution: credits.isEmpty ? nil : credits))
            } else {
                layer = try engine.addTileLayer(spec: TileLayerSpec(
                    name: cleanName, url: cleanURL,
                    minZoom: 0, maxZoom: UInt8(maximumZoom), tileSize: 256,
                    subdomains: tileSubdomains,
                    attribution: credits.isEmpty ? nil : credits))
            }
            document.state.selectedLayerIDs = [layer.id]
            close()
            return true
        }
    }
}

private enum TileKind: String, CaseIterable, Identifiable {
    case raster = "Raster tiles (XYZ/TMS)"
    case vector = "Vector tiles (MVT)"
    case pmtiles = "PMTiles archive"
    var id: String { rawValue }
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
