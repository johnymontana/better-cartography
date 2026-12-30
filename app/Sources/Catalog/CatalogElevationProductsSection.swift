// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

// Find Products (#354): the USGS 3DEP detail view's one network request
// before Add (board 14, "Catalog: elevation sources"; the candidate list
// follows board 05's grouped rows). Presentation only: the engine searches
// The National Map, selects the newest publication per 1° cell, lists what
// it excludes and why, and keeps the selection as the dataset's release, so
// the plan below and Add to Map read exactly those files. The search runs
// off the main actor and only when the user asks; Cancel stops it and a
// cancelled search stores nothing. Accepting a blocking conflict searches
// again with that code.

/// The candidate list and conflicts of a USGS 3DEP dataset, above the
/// facts. Shown only for providerId "usgs" datasets that are searched (not
/// the pinned benchmark).
@MainActor
struct CatalogElevationProductsSection: View {
    @Bindable var model: CatalogSearchModel
    let descriptor: CatalogDatasetDescriptor
    var client: any CatalogElevationProductsClient

    @State private var searching = false
    @State private var control: ServiceDescribeControl?
    @State private var found: CatalogElevationProductSearch?
    @State private var error: String?
    @State private var accepted: Set<String> = []

    static let note = "Find Products sends this area's bounding box and the product name to tnmaccess.nationalmap.gov. Nothing else is sent, and nothing is downloaded until you add."

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 10) {
                    Button { search() } label: {
                        Label("Find Products in The National Map", systemImage: "magnifyingglass")
                    }
                    .disabled(searching)
                    .accessibilityHint("Sends the area's bounding box to The National Map; asks nothing else")
                    if searching {
                        ProgressView().controlSize(.small)
                        Button("Cancel") { cancel() }.controlSize(.small)
                    }
                    Spacer()
                }
                Label(Self.note, systemImage: "network")
                    .font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if let error {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .font(.caption).foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let found { results(found) }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(4)
        } label: { Label("Products in The National Map", systemImage: "square.grid.3x3") }
        .onAppear { restore() }
        .onChange(of: descriptor.id) { restore() }
        .onChange(of: model.areaVersion) { reset() }
        .onChange(of: model.productSearch) { if !searching { restore() } }
        .onChange(of: model.document.state.revision) { cancel() }
        .onDisappear { cancel() }
    }

    @ViewBuilder
    private func results(_ s: CatalogElevationProductSearch) -> some View {
        Text(Self.summary(s)).font(.callout.weight(.medium))
        Text("Original search · \(CatalogText.bounds(s.area.bounds))")
            .font(.caption).foregroundStyle(.secondary)
        if !s.candidates.isEmpty {
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 5) {
                GridRow {
                    ForEach(["Product", "Published", "Size", "State"], id: \.self) {
                        Text($0).font(.caption).foregroundStyle(.secondary)
                    }
                }
                ForEach(s.candidates) { c in
                    GridRow {
                        Text(c.title).font(.callout).lineLimit(1).help(c.downloadUrl)
                        Text(c.publicationDate.map(CatalogText.date) ?? "Undated").font(.callout)
                        Text(c.sizeBytes.map(CatalogText.bytes) ?? "Unknown").font(.callout.monospacedDigit())
                        Text(Self.state(c)).font(.caption)
                            .foregroundStyle(c.selected ? Color.accentColor : .secondary)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
        ForEach(Array(s.excluded.enumerated()), id: \.offset) { _, x in
            Text("Not offered: \(x.title) — \(x.reason)").font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        ForEach(s.conflicts) { c in
            if c.acceptable {
                Toggle(isOn: Binding(get: { accepted.contains(c.code) }, set: { on in
                    if on { accepted.insert(c.code) } else { accepted.remove(c.code) }
                    search()
                })) {
                    Text(c.reason).font(.caption).fixedSize(horizontal: false, vertical: true)
                }
                .toggleStyle(.checkbox)
                .accessibilityHint("Accepting searches again and keeps the selection")
            } else {
                Label(c.reason, systemImage: c.blocking ? "xmark.octagon" : "info.circle")
                    .font(.caption).foregroundStyle(c.blocking ? .orange : .secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    /// "3 products · 2 selected · 1 superseded · release tnm-…".
    static func summary(_ s: CatalogElevationProductSearch) -> String {
        let selected = s.candidates.filter(\.selected).count
        let superseded = s.candidates.filter { $0.supersededBy != nil }.count
        var parts = ["\(s.total) listed", "\(selected) selected"]
        if superseded > 0 { parts.append("\(superseded) superseded") }
        if let release = s.selection?.release.id, s.stored { parts.append("release \(release)") }
        else if s.candidates.isEmpty { parts.append("nothing covers this area") }
        else if s.conflicts.contains(where: { $0.blocking && !$0.accepted }) { parts.append("not kept until accepted") }
        return parts.joined(separator: " · ")
    }

    static func state(_ c: CatalogElevationCandidate) -> String {
        if c.selected { return "Selected" }
        if let by = c.supersededBy { return "Superseded by \(by)" }
        return "Listed only"
    }

    private func restore() {
        reset()
        guard descriptor.id == model.selectedDatasetId else { return }
        found = model.productSearch
        accepted = found?.acceptedCodes ?? []
    }

    private func reset() {
        cancel(); found = nil; error = nil; accepted = []
    }

    private func cancel() {
        control?.cancel(); control = nil; searching = false
    }

    private func search() {
        model.beginProducts(descriptor.id)
        let client = client
        let query = CatalogElevationProductQuery(datasetId: descriptor.id, area: model.areaKind,
                                                 accept: accepted.sorted())
        control?.cancel()
        let control = ServiceDescribeControl()
        self.control = control
        let revision = model.document.state.revision
        searching = true; error = nil; found = nil
        Task { @MainActor in
            let reply: Result<CatalogElevationProductSearch, Error>
            do {
                let json = try CatalogJSON.encodeText(query)
                let text = try await Task.detached {
                    try client.catalogQueryElevationProducts(requestJson: json, control: control)
                }.value
                reply = .success(try CatalogJSON.decode(CatalogElevationProductSearch.self, from: text))
            } catch { reply = .failure(error) }
            guard !control.isCancelled(), self.control === control,
                  model.areaKind == query.area, model.selectedDatasetId == query.datasetId,
                  revision == model.document.state.revision else { return }
            self.control = nil
            searching = false
            switch reply {
            case .success(let s):
                guard s.datasetId == query.datasetId else {
                    error = "The returned products belong to a different dataset."
                    return
                }
                found = s
                accepted = s.acceptedCodes
                model.remember(s)
            case .failure(let e): error = CatalogText.message(e)
            }
        }
    }
}
