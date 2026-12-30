// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

// Connect a Service (#349): board 04 (the catalog's sidebar and results) and
// board 15 (a connection sheet: header, form, note, Cancel / Connect).
// Presentation ported from the concept's ConnectSheet
// (design/native-v0.2 CatalogSheets.swift), as CatalogConnectSheet is; the
// engine describes the service and owns every value shown. Its datasets
// stay blocked by "licence to check" until the user records the licence
// they read: the plan inspector's "Record Licence…" opens
// `CatalogServiceLicenceSheet`. Cancel stops a describe in flight, and a
// cancelled describe adds nothing to the catalog.

/// What the engine's describe returns, as the sheet and the sidebar show it.
struct CatalogServiceDescription: Decodable, Equatable, Sendable {
    struct Unsupported: Decodable, Equatable, Sendable {
        var name: String
        var reason: String
    }
    struct Dataset: Decodable, Equatable, Sendable {
        struct Endpoint: Decodable, Equatable, Sendable {
            var collection: String
        }
        var id: String
        var title: String
        var service: Endpoint?
    }
    var serviceUrl: String
    var kind: String
    var version: String
    var title: String?
    var retrievedOn: String
    var licenceText: String?
    var datasets: [Dataset]
    var unsupported: [Unsupported]

    /// "WFS 2.0.0" or "OGC API Features 1.0".
    var kindTitle: String {
        switch kind {
        case "wfs": "WFS \(version)"
        case "ogc_features": "OGC API Features \(version)"
        case "wms": "WMS \(version)"
        case "wmts": "WMTS \(version)"
        default: "\(kind) \(version)"
        }
    }
}

/// The URL sheet of "Connect a Service…": a URL field, what describing
/// sends and where, then the engine's description. Describing runs off the
/// main actor; the engine adds the service's datasets to this window's
/// catalog, which the sidebar then browses (`CatalogCollection.services`;
/// a STAC catalog's collections, `CatalogCollection.imagery`).
@MainActor
struct CatalogServiceSheet: View {
    var client: any CatalogEngineClient
    let document: MapDocument
    var initialURL = ""
    /// After a describe that listed datasets; the caller browses them.
    let onDescribed: (CatalogServiceDescription) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var url = ""
    @State private var selected: Set<String> = []
    @State private var describing = false
    @State private var error: String?
    @State private var described: CatalogServiceDescription?
    /// The describe in flight; Cancel (or closing the sheet) cancels it.
    @State private var control: ServiceDescribeControl?

    static let note = "Describing reads the service's capabilities over HTTPS (plain http only on this Mac); a redirect to another host is refused. Save only the collections you need. A reference does not import data. Record the licence in the plan inspector before Add."
    static let subset = "WFS 2.0, OGC API Features, WMS, WMTS and STAC. Use a public service address without a key."

    var trimmed: String { url.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var endpoint: StudioEndpoint { StudioEndpoint(trimmed, route: .service) }
    var canDescribe: Bool { endpoint.allowed && !describing }

    var body: some View {
        StudioProviderSheet(title: "Connect a Service", symbol: "network", provider: endpoint.provider,
                            area: "None for discovery",
                            sends: "Describe requests metadata and may read sample features for each collection. It sends no map or prompts.",
                            estimate: "Metadata size and service fees unknown",
                            destination: "This window unless saved", error: error ?? (trimmed.isEmpty ? nil : endpoint.problem)) {
            Text(Self.subset).font(.callout).foregroundStyle(.secondary)
            StudioAddressField(title: "Service URL", address: $url, prompt: "https://example.org/geoserver/wfs", route: .service)
                .textFieldStyle(.roundedBorder).disabled(describing)
                .accessibilityHint("Nothing is sent until Describe")
            if let described {
                ScrollView {
                    summary(described)
                    ForEach(described.datasets, id: \.id) { dataset in
                        Toggle(dataset.title, isOn: Binding(
                            get: { selected.contains(dataset.id) },
                            set: { enabled in
                                if enabled { _ = selected.insert(dataset.id) }
                                else { _ = selected.remove(dataset.id) }
                            }
                        ))
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    ForEach(described.unsupported, id: \.name) { entry in
                        if entry.reason.hasPrefix("not described:"),
                           ["wfs", "ogc_features"].contains(described.kind),
                           let target = CatalogServiceTarget.url(kind: described.kind, baseURL: described.serviceUrl,
                                                                 collection: entry.name) {
                            Button("Describe \(entry.name)…") { describe(extra: target) }
                                .disabled(describing)
                                .help("Describe this collection only, using the same service")
                        } else {
                            Text("Not supported: \(entry.name) — \(entry.reason)").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                .frame(maxHeight: 180)
                CatalogSaveSources(document: document, ids: selected.sorted(), service: described)
            }
            Text(Self.note).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        } actions: {
            if describing { ProgressView().controlSize(.small) }
            Button(describing ? "Stop" : "Cancel") {
                if describing {
                    control?.cancel()
                    control = nil
                    describing = false
                    error = "Stopped waiting for discovery. A request may already have reached the service."
                } else { dismiss() }
            }.keyboardShortcut(.cancelAction)
            Button(described?.datasets.isEmpty == false ? "Browse" : "Describe") {
                if let described, !described.datasets.isEmpty { onDescribed(described); dismiss() } else { describe() }
            }
            .buttonStyle(.borderedProminent)
            .keyboardShortcut(.defaultAction)
            .disabled(!canDescribe)
        }
        .onAppear { url = initialURL }
        .onChange(of: url) { described = nil; error = nil; selected.removeAll() }
        .interactiveDismissDisabled(describing)
        .onDisappear { control?.cancel(); control = nil }
    }

    private func summary(_ d: CatalogServiceDescription) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(d.title ?? d.serviceUrl) · \(d.kindTitle)").font(.callout.weight(.medium))
            Text("\(d.datasets.count) dataset(s), read \(CatalogText.date(d.retrievedOn))")
                .font(.caption).foregroundStyle(.secondary)
            if let terms = d.licenceText {
                Text("Terms advertised: \(terms)").font(.caption).foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func describe(extra: String? = nil) {
        guard canDescribe else { return }
        let url = trimmed, target = extra ?? trimmed, client = client
        control?.cancel()
        let control = ServiceDescribeControl()
        self.control = control
        describing = true; error = nil
        Task { @MainActor in
            let reply: Result<CatalogServiceDescription, Error>
            do {
                let text = try await Task.detached { try client.catalogDescribeService(url: target, control: control) }.value
                reply = .success(try CatalogJSON.decode(CatalogServiceDescription.self, from: text))
            } catch { reply = .failure(error) }
            guard self.control === control, !control.isCancelled() else { return }
            self.control = nil
            describing = false
            guard url == trimmed else { return }
            switch reply {
            case .success(let d):
                if extra != nil, var current = described {
                    guard current.kind == d.kind, current.serviceUrl == d.serviceUrl, d.datasets.count == 1,
                          let added = d.datasets.first, let collection = added.service?.collection,
                          current.unsupported.contains(where: { $0.name == collection }) else {
                        error = "This collection could not be described. Review the service again."
                        return
                    }
                    current.unsupported.removeAll { $0.name == collection }
                    current.datasets.append(added)
                    described = current
                } else { described = d }
                if d.datasets.isEmpty { error = "The service lists no dataset this build can add." }
            case .failure(let e): error = StudioEndpoint.failure(CatalogText.message(e))
            }
        }
    }
}
