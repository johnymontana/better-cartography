// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

enum CatalogPlaceFormat: String, Codable, CaseIterable, Sendable {
    case gnis
    case geonames
    case aliases = "geonames_aliases"

    var title: String {
        switch self {
        case .gnis: "GNIS"
        case .geonames: "GeoNames"
        case .aliases: "GeoNames aliases (V2)"
        }
    }
}

struct CatalogPlaceExtract: Encodable, Sendable {
    let path: String
    let format: CatalogPlaceFormat
    let edition: String
}

struct CatalogPlaceQuery: Encodable, Sendable {
    var text: String
    var offset: Int = 0
    var sourceId: String?
}

struct CatalogPlacePage: Decodable, Sendable {
    struct Source: Decodable, Sendable {
        let format: CatalogPlaceFormat
        let edition, credit, sha256: String
        let indexed, skipped: Int
    }
    struct Candidate: Decodable, Sendable {
        let sourceId, featureClass, jurisdiction, edition: String
        let revision: String?
    }
    struct Spelling: Decodable, Sendable {
        let text, script, status: String
        let language, alternateId, usedFrom, usedTo: String?
    }
    struct Hit: Decodable, Sendable, Identifiable {
        let candidate: Candidate
        let title, credit, datum: String
        let matched: Spelling
        let latitude, longitude: Double
        let manualLabel: String?
        let reviewArea: CatalogAreaKind
        var id: String { candidate.sourceId }
    }
    let version: String
    let sources: [Source]
    let total, offset: Int
    let hits: [Hit]
}

@MainActor @Observable
final class CatalogPlacesModel {
    struct Input: Identifiable, Sendable {
        let id = UUID()
        let url: URL
        let format: CatalogPlaceFormat
        var edition = ""
    }

    private let engine: Engine
    private(set) var page: CatalogPlacePage?
    private(set) var submitted = ""
    private(set) var busy = false
    private(set) var selected: CatalogPlacePage.Hit?
    var files: [Input] = []
    var text = "" {
        didSet {
            if text != oldValue { selected = nil }
        }
    }
    var label = ""
    var error: String?

    init(engine: Engine) { self.engine = engine }

    func select(_ hit: CatalogPlacePage.Hit) {
        selected = hit
        label = hit.manualLabel ?? hit.title
    }

    private func read(_ query: CatalogPlaceQuery) async throws -> CatalogPlacePage {
        let input = try CatalogJSON.encodeText(query)
        let json = try await Task.detached(priority: .utility) { [engine] in
            try engine.catalogPlaceQuery(queryJson: input)
        }.value
        return try CatalogJSON.decode(CatalogPlacePage.self, from: json)
    }

    func search(offset: Int = 0) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        error = nil
        selected = nil
        let request = text
        do {
            page = try await read(CatalogPlaceQuery(text: request, offset: offset))
            submitted = request
        } catch { self.error = CatalogText.message(error) }
    }

    func prepare() async {
        guard let page, !files.isEmpty, !busy else { return }
        busy = true
        defer { busy = false }
        error = nil
        do {
            let inputs = files.map { CatalogPlaceExtract(path: $0.url.path, format: $0.format, edition: $0.edition) }
            let input = try CatalogJSON.encodeText(inputs)
            let urls = files.map(\.url)
            let json = try await Task.detached(priority: .utility) { [engine] in
                let grants = urls.filter { $0.startAccessingSecurityScopedResource() }
                defer { grants.forEach { $0.stopAccessingSecurityScopedResource() } }
                return try engine.catalogPlacePrepare(version: page.version, extractsJson: input)
            }.value
            self.page = try CatalogJSON.decode(CatalogPlacePage.self, from: json)
            files.removeAll()
            selected = nil
            submitted = ""
            if !text.isEmpty {
                self.page = try await read(CatalogPlaceQuery(text: text))
                submitted = text
            }
        } catch { self.error = CatalogText.message(error) }
    }

    func saveLabel(reset: Bool = false) async {
        guard let page, let hit = selected, !busy else { return }
        busy = true
        defer { busy = false }
        error = nil
        let value = reset ? nil : label
        do {
            _ = try await Task.detached(priority: .utility) { [engine] in
                try engine.catalogPlaceLabel(version: page.version, sourceId: hit.id, label: value)
            }.value
            selected = nil
            let fresh = try await read(CatalogPlaceQuery(text: submitted, offset: page.offset))
            self.page = fresh
            if let updated = fresh.hits.first(where: { $0.id == hit.id }) { select(updated) }
        } catch { self.error = CatalogText.message(error) }
    }

    /// A user action only. Recheck this account's version after another
    /// window or CLI could have replaced the extract under the review.
    func chooseArea(in catalog: CatalogSearchModel) async {
        guard let page, let hit = selected, !busy else { return }
        busy = true
        defer { busy = false }
        error = nil
        do {
            let fresh = try await read(CatalogPlaceQuery(text: "", sourceId: hit.id))
            guard catalog.collection == .placeNames, selected?.id == hit.id else { return }
            guard fresh.version == page.version, fresh.hits.first?.reviewArea == hit.reviewArea else {
                selected = nil
                error = "Place names changed. Refresh and choose the place again."
                return
            }
            catalog.useOfflineArea(hit.reviewArea)
        } catch { self.error = CatalogText.message(error) }
    }
}

/// Separate local search. Changing the field has no side effects outside
/// this view. Apple Maps stays behind its own explicitly named area item.
@MainActor
struct CatalogPlaceNamesView: View {
    let catalog: CatalogSearchModel
    @Bindable var places: CatalogPlacesModel
    @State private var format: CatalogPlaceFormat = .gnis
    @State private var picking = false
    @State private var replacing = false
    @State private var expanded = false

    private var prepared: Bool { places.page?.sources.isEmpty == false }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Place names", systemImage: "mappin.and.ellipse").font(.title2.weight(.semibold))
                Spacer()
                if places.busy { ProgressView().controlSize(.small) }
                Button("Refresh") { Task { await places.search() } }
            }
            Label("Only on this Mac. No names are sent to a geocoder.", systemImage: "lock.shield")
                .font(.callout).foregroundStyle(.secondary)
            if prepared {
                DisclosureGroup("Offline extracts · \(places.page?.sources.count ?? 0)", isExpanded: $expanded) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 10) {
                            if let page = places.page {
                                ForEach(Array(page.sources.enumerated()), id: \.offset) { _, source in
                                    sourceRow(source)
                                }
                            }
                            extractControls
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }.frame(maxHeight: 260)
                }
            } else {
                ScrollView { extractControls.frame(maxWidth: .infinity, alignment: .leading) }
            }
            if let error = places.error {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red).textSelection(.enabled)
            }
            if prepared {
                Divider()
                HStack {
                    TextField("Place name or alternate spelling", text: $places.text)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { Task { await places.search() } }
                        .accessibilityLabel("Find a Place offline")
                    Button("Find a Place") { Task { await places.search() } }
                        .buttonStyle(.borderedProminent)
                        .disabled(places.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if let page = places.page, !places.submitted.isEmpty, places.submitted == places.text {
                    results(page)
                } else {
                    ContentUnavailableView("Find a Place", systemImage: "text.magnifyingglass",
                                           description: Text("Search original names, alternate spellings and historical names in your selected extracts."))
                }
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .disabled(places.busy)
        .task { if places.page == nil { await places.search() } }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.plainText, .zip, .data],
                      allowsMultipleSelection: true) { result in
            switch result {
            case .failure:
                places.error = "Could not open these files. Check access and try again."
            case .success(let urls):
                guard urls.count + places.files.count <= 12 else {
                    places.error = "Choose up to twelve local extracts."
                    return
                }
                for url in urls where !places.files.contains(where: { $0.url == url }) {
                    places.files.append(.init(url: url, format: format))
                }
            }
        }
        .confirmationDialog("Replace all offline place extracts?", isPresented: $replacing) {
            Button("Replace Extracts") { prepare() }
        } message: {
            Text("Only selected files will be available. Labels are retained for matching publisher IDs. Other local labels will be removed.")
        }
    }

    private func sourceRow(_ source: CatalogPlacePage.Source) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("\(source.format.title) · \(source.edition) · \(source.indexed) indexed · \(source.skipped) skipped")
            Text(source.credit)
            Text("SHA-256  \(source.sha256)").lineLimit(1).truncationMode(.middle)
        }
        .font(.caption).textSelection(.enabled)
    }

    private var extractControls: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Choose GNIS and GeoNames extracts").font(.headline)
            Text("Select downloaded UTF-8 text or regional ZIP files. Add GeoNames alternateNamesV2 rows from the same edition for languages and historical status.")
            Text("Use up to 12 files, 48 MiB expanded, 200,000 places and 500,000 names. Prepared copies and labels are stored on this Mac.")
                .font(.callout).foregroundStyle(.secondary)
            HStack {
                ForEach(CatalogPlaceFormat.allCases, id: \.rawValue) { choice in
                    Button("Choose \(choice.title)…") {
                        format = choice
                        picking = true
                    }
                }
            }
            ForEach($places.files) { $file in
                HStack {
                    Text(file.format.title)
                    Text(file.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    TextField("YYYY-MM-DD", text: $file.edition)
                        .frame(width: 110).accessibilityLabel("Source edition for \(file.url.lastPathComponent)")
                    Button("Remove", systemImage: "minus.circle") {
                        let id = file.id
                        places.files.removeAll { $0.id == id }
                    }.labelStyle(.iconOnly)
                }
            }
            if !places.files.isEmpty {
                Text("Enter the source edition date for each extract.").font(.caption)
            }
            Button("Prepare Offline") {
                if prepared { replacing = true } else { prepare() }
            }
            .buttonStyle(.borderedProminent)
            .disabled(places.page == nil || places.files.isEmpty || places.files.contains { $0.edition.isEmpty })
        }.padding(.vertical, 10)
    }

    private func prepare() {
        Task {
            await places.prepare()
            if places.error == nil { expanded = false }
        }
    }

    @ViewBuilder private func results(_ page: CatalogPlacePage) -> some View {
        if page.total == 0 {
            ContentUnavailableView("No local matches", systemImage: "magnifyingglass",
                                   description: Text("Try another spelling or prepare a different regional extract."))
        } else {
            HStack(alignment: .top, spacing: 18) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(page.total == 1 ? "1 match · Choose a place" : "\(page.total.formatted()) matches · Choose a place")
                        .font(.headline)
                    List(page.hits) { hit in
                        Button { places.select(hit) } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(hit.title).fontWeight(.semibold)
                                Text(hit.candidate.jurisdiction)
                                Text("\(hit.candidate.featureClass) · \(hit.id)")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8).contentShape(.rect)
                            .background(.tint.opacity(places.selected?.id == hit.id ? 0.12 : 0), in: .rect(cornerRadius: 8))
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("Review label")
                    }
                    .listStyle(.plain)
                    HStack {
                        Button("Previous") { Task { await places.search(offset: max(page.offset - 10, 0)) } }
                            .disabled(page.offset == 0)
                        Spacer()
                        Text("\(page.offset + 1)–\(page.offset + page.hits.count)").font(.caption)
                        Spacer()
                        Button("Next") { Task { await places.search(offset: page.offset + page.hits.count) } }
                            .disabled(page.offset + page.hits.count >= page.total)
                    }
                }.frame(minWidth: 245, idealWidth: 300)
                Divider()
                if let hit = places.selected {
                    ScrollView { review(hit) }.frame(minWidth: 310, maxWidth: .infinity)
                } else {
                    ContentUnavailableView("Review label", systemImage: "character.book.closed",
                                           description: Text("Compare jurisdictions and classes before choosing."))
                }
            }
        }
    }

    private func review(_ hit: CatalogPlacePage.Hit) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text("Review label").font(.headline)
            Text(hit.title).font(.title2)
            Text("\(hit.candidate.jurisdiction) · \(hit.candidate.featureClass)")
            Text("\(hit.id) · Edition \(hit.candidate.edition)")
            if let revision = hit.candidate.revision { Text("Source record dated \(revision)") }
            Divider()
            Text(hit.matched.text).font(.title3.weight(.medium))
            Text("\(hit.matched.script) · \(hit.matched.language ?? "Language unknown") · \(hit.matched.status)")
            if let id = hit.matched.alternateId { Text("Alternate name ID \(id)") }
            if hit.matched.usedFrom != nil || hit.matched.usedTo != nil {
                Text("Usage period  \(hit.matched.usedFrom ?? "Unknown") – \(hit.matched.usedTo ?? "Unknown")")
            }
            Text(hit.credit).font(.caption).foregroundStyle(.secondary)
            Divider()
            TextField("Local label", text: $places.label).textFieldStyle(.roundedBorder)
            HStack {
                Button("Save Label") { Task { await places.saveLabel() } }
                    .disabled(places.label.isEmpty || places.label == (hit.manualLabel ?? hit.title))
                Button("Restore Name") { Task { await places.saveLabel(reset: true) } }
                    .disabled(hit.manualLabel == nil)
            }
            Text("Saved on this Mac for this ID. Search names and map labels stay unchanged.")
                .font(.caption).foregroundStyle(.secondary)
            Divider()
            Text("\(hit.datum) · \(hit.latitude.formatted())° latitude, \(hit.longitude.formatted())° longitude")
            Text("Use an approximate window of up to 0.01° on each side of the point. Administrative boundaries may differ.")
                .font(.caption).foregroundStyle(.secondary)
            Button("Use Area for Catalog Search") { Task { await places.chooseArea(in: catalog) } }
        }
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
