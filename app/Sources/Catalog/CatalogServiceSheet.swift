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
        var id: String
        var title: String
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
    /// After a describe that listed datasets; the caller browses them.
    let onDescribed: (CatalogServiceDescription) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var url = ""
    @State private var describing = false
    @State private var error: String?
    @State private var described: CatalogServiceDescription?
    /// The describe in flight; Cancel (or closing the sheet) cancels it.
    @State private var control: ServiceDescribeControl?

    static let note = "Describing reads the service's capabilities over HTTPS (plain http only on this Mac); a redirect to another host is refused. Its datasets stay in this window until it closes; each is blocked by “licence to check” until you record the licence in the plan inspector."
    static let subset = "WFS 2.0.0 and OGC API Features (Core, GeoJSON). WFS 1.x, filters and services that need sign-in are not supported."

    var trimmed: String { url.trimmingCharacters(in: .whitespacesAndNewlines) }
    var canDescribe: Bool { !trimmed.isEmpty && !describing }
    /// The host describing contacts, for the "Sends to" row.
    var host: String? { URL(string: trimmed)?.host() }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "network")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.accentColor.gradient, in: .rect(cornerRadius: 9))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Connect a Service").font(.title3.weight(.semibold))
                    Text(Self.subset).font(.callout).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            Form {
                TextField("Service URL", text: $url, prompt: Text("https://example.org/geoserver/wfs"))
                    .onSubmit { if canDescribe { describe() } }
                    .accessibilityHint("A WFS or OGC API Features base URL; nothing is sent until Describe")
                LabeledContent("Sends to", value: host.map { "\($0) only" } ?? "—")
                LabeledContent("Kept", value: "In this window only")
            }
            .formStyle(.grouped)
            .frame(height: 150)
            Label(Self.note, systemImage: "lock.shield")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if let described {
                summary(described)
            }
            if let error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                if describing { ProgressView().controlSize(.small) }
                Spacer()
                Button("Cancel") { control?.cancel(); control = nil; dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(described?.datasets.isEmpty == false ? "Browse" : "Describe") {
                    if let described, !described.datasets.isEmpty { onDescribed(described); dismiss() } else { describe() }
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(described == nil && !canDescribe)
            }
        }
        .padding(24)
        .frame(width: 500)
        .onChange(of: url) { described = nil; error = nil }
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
            ForEach(d.unsupported, id: \.name) { u in
                Text("Not supported: \(u.name) — \(u.reason)").font(.caption).foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func describe() {
        let url = trimmed, client = client
        control?.cancel()
        let control = ServiceDescribeControl()
        self.control = control
        describing = true; error = nil
        Task { @MainActor in
            let reply: Result<CatalogServiceDescription, Error>
            do {
                let text = try await Task.detached { try client.catalogDescribeService(url: url, control: control) }.value
                reply = .success(try CatalogJSON.decode(CatalogServiceDescription.self, from: text))
            } catch { reply = .failure(error) }
            guard !control.isCancelled() else { return }
            self.control = nil
            describing = false
            guard url == trimmed else { return }
            switch reply {
            case .success(let d):
                described = d
                if d.datasets.isEmpty { error = "The service lists no dataset this build can add." }
            case .failure(let e): error = CatalogText.message(e)
            }
        }
    }
}
