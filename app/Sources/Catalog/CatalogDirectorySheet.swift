// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import SwiftUI

enum PublicPortal: String, Codable, Sendable, CaseIterable {
    case canada, arcgis
    case earthSearch = "earth_search"
    case ogcRecords = "ogc_records"
    case dcat

    static let catalogs: [PublicPortal] = [.canada, .arcgis, .earthSearch]
    static let feeds: [PublicPortal] = [.ogcRecords, .dcat]

    var name: String {
        switch self {
        case .canada: "Canada · CKAN"
        case .arcgis: "ArcGIS Online"
        case .earthSearch: "Earth Search · STAC"
        case .ogcRecords: "OGC API Records · Dutch sample"
        case .dcat: "DCAT · Ireland"
        }
    }

    var host: String {
        switch self {
        case .canada: "open.canada.ca"
        case .arcgis: "www.arcgis.com"
        case .earthSearch: "earth-search.aws.element84.com"
        case .ogcRecords: "demo.pygeoapi.io"
        case .dcat: "data.gov.ie"
        }
    }
}

struct CatalogDirectoryQuery: Codable, Equatable, Sendable {
    var terms: String
    var portals: [PublicPortal]
    var bounds: CatalogGeographicBounds?
}

struct CatalogDirectoryPage: Decodable, Sendable {
    struct Distribution: Decodable, Sendable, Identifiable {
        let id: String
        let format: String
        let kind: String
        let hosts: [String]
        var saved: Bool
        let publisherId: String?
        let terms: String?
        let access: String?

        var actionTitle: String {
            switch kind {
            case "file": "Inspect download"
            case "service": "Inspect data service"
            default: "Inspect metadata"
            }
        }

        var accessNote: String {
            switch access {
            case "external_review": "External host. Review this destination and its terms separately before contact."
            case "unsupported": "Unsupported format. You can save the metadata for review."
            case "unverified": "No verified destination. Review the publisher’s source."
            default: "Metadata only. Review the publisher’s terms and destination separately before contact."
            }
        }
    }
    struct Record: Decodable, Sendable, Identifiable {
        let id: String
        let publisherId: String
        let publisher: String
        let title: String
        let titles: [String: String]?
        let languages: [String]?
        let description: String?
        let edition: String
        let terms: String
        let stale: Bool
        var distributions: [Distribution]
    }
    struct Page: Decodable, Sendable {
        let portal: PublicPortal
        let host: String
        let state: String
        var records: [Record]
        let total: UInt64?
        let next: UInt32?
        let message: String?
    }
    let query: CatalogDirectoryQuery
    var pages: [Page]
}

@MainActor @Observable
final class CatalogDirectoryReview {
    var terms = "" { didSet { if terms != oldValue { invalidate() } } }
    var portals = Set(PublicPortal.catalogs) { didSet { if portals != oldValue { invalidate() } } }
    private(set) var browsingFeeds = false

    func chooseDirectoryMode(feeds: Bool) {
        guard feeds || browsingFeeds else { return }
        invalidate()
        browsingFeeds = feeds
        useArea = false
        portals = feeds ? [] : Set(PublicPortal.catalogs)
    }

    var useArea = false { didSet { if useArea != oldValue { invalidate() } } }
    var area: CatalogGeographicBounds? { didSet { if area != oldValue { invalidate() } } }
    var areaMessage: String?
    var pages: [CatalogDirectoryPage.Page] = []
    var error: String?
    var control: ServiceDescribeControl?
    var selected: String?
    var online = Set<PublicPortal>()
    var savedOnly = false
    var saving = false

    var coarse: CatalogGeographicBounds? {
        guard !browsingFeeds, useArea, let area else { return nil }
        return CatalogGeographicBounds(west: floor(area.west), south: floor(area.south),
                                       east: ceil(area.east), north: ceil(area.north))
    }

    var query: CatalogDirectoryQuery {
        CatalogDirectoryQuery(terms: terms.trimmingCharacters(in: .whitespacesAndNewlines),
                              portals: PublicPortal.allCases.filter(portals.contains), bounds: coarse)
    }

    func cancel() {
        control?.cancel()
        control = nil
    }

    func invalidate() {
        cancel()
        pages = []
        error = nil
        selected = nil
        online = []
        savedOnly = false
    }

    func search(_ engine: Engine, contact: Bool = false, portal: PublicPortal? = nil,
                offset: UInt32 = 0, saved: Bool = false) {
        cancel()
        var request = query
        if saved && request.terms.isEmpty { request.terms = "Saved" }
        if let portal {
            guard portals.contains(portal) else { return }
            request.portals = [portal]
        }
        guard !request.portals.isEmpty, !request.terms.isEmpty else { return }
        let snapshot = request
        let ticket = ServiceDescribeControl()
        control = ticket
        error = nil
        selected = nil
        Task {
            defer { if control === ticket { control = nil } }
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    let json = try CatalogJSON.encodeText(snapshot)
                    let text = contact
                        ? try engine.catalogDirectorySearchOnline(queryJson: json, offset: offset, control: ticket)
                        : try engine.catalogDirectoryLookup(queryJson: json, offset: offset, saved: saved)
                    return try CatalogJSON.decode(CatalogDirectoryPage.self, from: text)
                }.value
                guard control === ticket, !ticket.isCancelled() else { return }
                if let portal, let index = pages.firstIndex(where: { $0.portal == portal }),
                   let replacement = result.pages.first, replacement.portal == portal {
                    pages[index] = replacement
                    if contact { online.insert(portal) }
                } else {
                    pages = result.pages
                    online = contact ? Set(snapshot.portals) : []
                }
                savedOnly = saved
            } catch {
                guard control === ticket, !ticket.isCancelled() else { return }
                self.error = CatalogText.message(error)
            }
        }
    }

    func save(_ engine: Engine, distribution: CatalogDirectoryPage.Distribution) {
        guard selected == distribution.id, control == nil, !saving else { return }
        saving = true
        error = nil
        Task {
            defer { saving = false }
            do {
                try await Task.detached(priority: .utility) {
                    try engine.catalogDirectorySave(distributionId: distribution.id, saved: !distribution.saved)
                }.value
                if savedOnly { search(engine, saved: true); return }
                for i in pages.indices {
                    for j in pages[i].records.indices {
                        if let k = pages[i].records[j].distributions.firstIndex(where: { $0.id == distribution.id }) {
                            pages[i].records[j].distributions[k].saved = !distribution.saved
                        }
                    }
                }
            } catch { self.error = CatalogText.message(error) }
        }
    }
}

@MainActor
struct CatalogDirectorySheet: View {
    let engine: Engine
    @Bindable var review: CatalogDirectoryReview
    let chooseRegion: () -> Void
    let select: (String) -> Void
    @State private var arcgis: CatalogArcGISReview?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(review.browsingFeeds ? "Public directories" : "Search Public Catalogs").font(.title2.bold())
                Spacer()
                if review.savedOnly { Text("Saved References").foregroundStyle(.secondary) }
                Button("Choose a Region…", action: chooseRegion)
                    .disabled(review.control != nil)
                    .help("Review regional sources and their distribution terms offline")
            }
            TextField("Topic, place or publisher", text: $review.terms)
                .textFieldStyle(.roundedBorder).onSubmit {
                    if !review.query.terms.isEmpty && !review.portals.isEmpty { review.search(engine) }
                }
            HStack {
                ForEach(review.browsingFeeds ? PublicPortal.feeds : PublicPortal.catalogs, id: \.self) { portal in
                    Toggle(isOn: Binding(get: { review.portals.contains(portal) }, set: { value in
                        if value { review.portals.insert(portal) } else { review.portals.remove(portal) }
                    })) {
                        VStack(alignment: .leading) {
                            Text(portal.name)
                            Text(portal.host).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                }
            }
            if review.browsingFeeds {
                Text("Select the feeds to inspect. Search Online reads one metadata page per feed. Your words are filtered locally. No coordinates, files or linked services are requested.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                Toggle("Include a coarse area from the current view", isOn: $review.useArea)
                    .disabled(review.area == nil)
                if let reason = review.areaMessage { Text(reason).font(.caption).foregroundStyle(.secondary) }
                if let b = review.coarse {
                    Text("West \(b.west, format: .number)°  South \(b.south, format: .number)°  East \(b.east, format: .number)°  North \(b.north, format: .number)°")
                }
                Text("Search Online sends the words above to the selected CKAN and ArcGIS portals. STAC filters words locally. Only checked bounds are sent. Each request reads one metadata page, with no previews or files.")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Button("Search Cache") { review.search(engine) }.disabled(review.query.terms.isEmpty)
                Button("Saved References") { review.search(engine, saved: true) }
                Spacer()
                Button("Search Online") { review.search(engine, contact: true) }
                    .disabled(review.query.terms.isEmpty)
            }
            .disabled(review.portals.isEmpty || review.control != nil)
            Divider()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if review.pages.isEmpty && review.control == nil {
                        Text("Search cached records offline or choose portals to contact. Saving keeps a reference on this Mac.").foregroundStyle(.secondary)
                    }
                    ForEach(review.pages, id: \.portal) { page in
                        section(page)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            .disabled(review.control != nil)
            Divider()
            HStack {
                if let error = review.error { Text(error).foregroundStyle(.orange) }
                if review.control != nil {
                    ProgressView().controlSize(.small)
                    Button("Stop") { review.cancel() }
                }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(22)
        .frame(width: 720, height: 590)
        .disabled(review.saving)
        .interactiveDismissDisabled(review.saving)
        .sheet(item: $arcgis) { draft in
            CatalogArcGISSheet(engine: engine, review: draft) { id in
                arcgis = nil
                select(id)
            }
        }
        .onDisappear { review.cancel() }
    }

    @ViewBuilder private func section(_ page: CatalogDirectoryPage.Page) -> some View {
        HStack {
            Text(page.portal.name).font(.headline)
            Text(page.state.capitalized).foregroundStyle(.secondary)
            if let count = page.total { Text("\(count) reported").foregroundStyle(.secondary) }
            Spacer()
            if !review.savedOnly && ["stale", "unavailable", "partial"].contains(page.state) {
                Button("Retry Online") { review.search(engine, contact: true, portal: page.portal) }
            }
        }
        if let message = page.message { Text(message).foregroundStyle(.secondary) }
        forRecords(page)
        if let offset = page.next {
            let contact = review.online.contains(page.portal)
            Button(contact ? "Next Online Page" : "Next Cached Page") {
                review.search(engine, contact: contact, portal: page.portal, offset: offset, saved: review.savedOnly)
            }
        }
    }

    @ViewBuilder private func forRecords(_ page: CatalogDirectoryPage.Page) -> some View {
        ForEach(page.records) { record in
            VStack(alignment: .leading, spacing: 5) {
                Text(verbatim: record.title).font(.body.weight(.medium))
                Text(verbatim: "\(record.publisher) · \(record.publisherId) · \(record.edition)").font(.caption).textSelection(.enabled)
                if let languages = record.languages, !languages.isEmpty {
                    Text(verbatim: languages.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary)
                }
                if let titles = record.titles {
                    ForEach(titles.keys.sorted(), id: \.self) { code in
                        if let title = titles[code], title != record.title {
                            Text(verbatim: "\(code) · \(title)").font(.callout)
                        }
                    }
                }
                if let text = record.description { Text(verbatim: text).font(.callout) }
                if record.stale { Text("Cached metadata may have changed.").foregroundStyle(.orange) }
                ForEach(record.distributions) { item in
                    Button { review.selected = item.id } label: {
                        HStack {
                            Image(systemName: item.saved ? "bookmark.fill" : "doc.text.magnifyingglass")
                            Text(verbatim: "\(item.actionTitle) · \(item.format)")
                            Text(verbatim: item.hosts.joined(separator: ", ")).foregroundStyle(.secondary)
                        }
                    }.buttonStyle(.link)
                    if review.selected == item.id {
                        Text(verbatim: "Record terms · \(record.terms)").textSelection(.enabled)
                        if let name = item.publisherId {
                            Text(verbatim: "Publisher distribution ID · \(name)").textSelection(.enabled)
                        }
                        if let terms = item.terms {
                            Text(verbatim: "Distribution terms · \(terms)").textSelection(.enabled)
                        }
                        Text(item.accessNote).font(.caption)
                        if page.portal == .arcgis, item.kind == "service", let host = item.hosts.first {
                            if item.format == "ImageServer" {
                                Text("Image only. No editable features.").foregroundStyle(.secondary)
                            } else {
                                Button("Inspect Layer…") { arcgis = CatalogArcGISReview(record: record, host: host) }
                            }
                        }
                        Button(item.saved ? "Remove Saved Reference" : "Save Selected Source") {
                            review.save(engine, distribution: item)
                        }
                    }
                }
            }
            Divider()
        }
    }
}
