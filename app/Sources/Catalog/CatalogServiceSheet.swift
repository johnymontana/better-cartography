// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import UniformTypeIdentifiers
import SwiftUI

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
        var licence: CatalogLicence?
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
        case "stac": "STAC \(version)"
        case "wmts": "WMTS \(version)"
        default: "\(kind) \(version)"
        }
    }
}

struct CatalogInspectionReport: Decodable, Sendable {
    struct Listed: Decodable, Sendable {
        var name: String
        var title: String?
    }
    var description: CatalogServiceDescription
    var uninspected: [Listed]
    var incomplete: [String]

    struct Rows {
        let datasets: [CatalogServiceDescription.Dataset]
        let uninspected: [Listed]
        let unsupported: [CatalogServiceDescription.Unsupported]

        var isEmpty: Bool { datasets.isEmpty && uninspected.isEmpty && unsupported.isEmpty }
    }

    /// Filter the displayed rows only. Selection and inspection limits apply
    /// to the full report, including collections hidden by the search.
    func rows(matching query: String) -> Rows {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !term.isEmpty else {
            return Rows(datasets: description.datasets, uninspected: uninspected, unsupported: description.unsupported)
        }
        func matches(_ value: String?) -> Bool { value?.localizedCaseInsensitiveContains(term) == true }
        return Rows(
            datasets: description.datasets.filter { matches($0.title) || matches($0.service?.collection ?? $0.id) },
            uninspected: uninspected.filter { matches($0.name) || matches($0.title) },
            unsupported: description.unsupported.filter { matches($0.name) || matches($0.reason) }
        )
    }
}

/// Present the existing bounded local reader only after the Add Source
/// sheet is gone. Retain the user's scope through inspection and import.
struct CatalogLocalSource {
    var url: URL
    var access: CatalogFolderAccess?

    @MainActor func inspect(in document: MapDocument) {
        document.inspectLocalFile(url, catalogAccess: access)
    }
}

/// One in-memory Add Source draft, owned by the presenting window. A
/// result belongs to its ticket, document and exact reviewed address.
@MainActor @Observable
final class CatalogSourceReview {
    private var address = ""
    var url: String {
        get { address }
        set {
            guard address != newValue else { return }
            clearReport()
            if CatalogFirmsReport.containsKeyPath(newValue) {
                address = StudioEndpoint.rejected
                error = CatalogFirmsReport.keyHint
            } else {
                address = StudioEndpoint.publicInput(newValue, route: .service)
            }
        }
    }
    var endpoint: StudioEndpoint { StudioEndpoint(trimmed, route: .service) }
    var query = ""
    var selected: Set<String> = []
    var control: ServiceDescribeControl?
    var receipt: CatalogInspection?
    var report: CatalogInspectionReport?
    var duplicates: Set<String> = []
    var error: String?
    var trimmed: String { url.trimmingCharacters(in: .whitespacesAndNewlines) }

    func clearReport() {
        control?.cancel()
        control = nil
        receipt = nil
        report = nil
        selected.removeAll()
        duplicates.removeAll()
        query = ""
        error = nil
    }

    func inspect(engine: Engine, collection: String? = nil) {
        guard control == nil else { return }
        let target = trimmed
        guard endpoint.allowed else {
            if error == nil { error = endpoint.problem }
            return
        }
        let ticket = ServiceDescribeControl(), previous = collection == nil ? nil : receipt
        control = ticket
        error = nil
        Task {
            defer { if control === ticket { control = nil } }
            do {
                let (received, next, saved) = try await Task.detached(priority: .userInitiated) {
                    let received = try engine.catalogInspectService(url: target, collection: collection,
                                                                    previous: previous, control: ticket)
                    let next = try CatalogJSON.decode(CatalogInspectionReport.self, from: received.reportJson())
                    return (received, next, try? engine.catalogInspectionDuplicates(inspection: received))
                }.value
                guard control === ticket, !ticket.isCancelled(), trimmed == target else { return }
                receipt = received
                report = next
                if previous == nil { selected.removeAll() }
                duplicates = Set(saved ?? [])
                if saved == nil { error = "Could not check for duplicates. Check access to My Sources." }
            } catch {
                guard control === ticket, !ticket.isCancelled() else { return }
                self.error = StudioEndpoint.failure(CatalogText.message(error))
            }
        }
    }
}

@MainActor
struct CatalogServiceSheet: View {
    let document: MapDocument
    var initialURL = ""
    @Binding var local: CatalogLocalSource?
    @Bindable var review: CatalogSourceReview
    var openDirectories: (() -> Void)? = nil
    let onDescribed: (CatalogServiceDescription, String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var saving = false
    @State private var choosing = false
    @State private var choosingTiles = false
    @State private var folder: URL?
    @State private var scan: CatalogFolderAccess.Scan?
    @State private var access: CatalogFolderAccess?
    @State private var scanning = false
    @State private var savedFolder = false
    @State private var checkedGrant: LinkedImageGrant?
    @FocusState private var searchFocused: Bool

    private var destination: String {
        guard review.endpoint.allowed, let scheme = URLComponents(string: review.trimmed)?.scheme else {
            return review.endpoint.provider
        }
        return "\(scheme.lowercased())://\(review.endpoint.provider)"
    }
    private var busy: Bool { review.control != nil || scanning || saving }

    static func inspectionDisclosure(_ destination: String) -> some View {
        Label("Inspect contacts \(destination) for service metadata. Inspecting one collection may read its schema and one sample. No credentials or map data are sent.", systemImage: "lock.shield")
            .fixedSize(horizontal: false, vertical: true)
    }

    var body: some View {
        VStack(spacing: 0) {
            if folder != nil || review.report != nil {
                reviewedSource
            } else {
                chooseSource
            }
        }
        .interactiveDismissDisabled(saving || review.control != nil)
        .onAppear { review.url = initialURL }
        .onDisappear { review.clearReport(); review.url = ""; clearFolder() }
        .sheet(isPresented: $choosingTiles) {
            TileLayerSheet(document: document) { choosingTiles = false }
        }
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.item, .folder]) { result in
            do {
                let item = try result.get()
                if item.hasDirectoryPath && item.pathExtension.lowercased() != "gdb" {
                    review.clearReport()
                    clearFolder()
                    review.url = ""
                    folder = item
                } else {
                    local = CatalogLocalSource(url: item)
                    dismiss()
                }
            } catch { review.error = "Choose a readable local file or folder." }
        }
    }

    private var chooseSource: some View {
        StudioProviderSheet(title: "Add Source", symbol: "plus.circle", provider: destination,
                            area: "None for discovery",
                            sends: "Inspect requests metadata and may read a collection schema and sample. No credentials, map or prompts are sent.",
                            estimate: "Metadata size and service fees unknown",
                            destination: "This window unless saved",
                            error: review.error ?? (review.trimmed.isEmpty ? nil : review.endpoint.problem)) {
            Text("WFS 2, OGC API Features, WMS, WMTS and STAC. For map services, paste a GetCapabilities URL.")
                .font(.callout).foregroundStyle(.secondary)
            StudioAddressField(title: "Service URL", address: $review.url, prompt: "https://example.org/ogc", route: .service)
                .textFieldStyle(.roundedBorder).disabled(busy)
                .accessibilityHint("Nothing is sent until Inspect")
            Text("Use a public HTTPS address without a key. HTTP is allowed only on this Mac. Redirects require a new review.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Divider()
            VStack(alignment: .leading, spacing: 8) {
                if let openDirectories {
                    Button("Public directories…", action: openDirectories)
                        .help("Choose a Records or DCAT metadata feed. No request is made on opening.")
                }
                HStack {
                    Button("Choose File or Folder…") { choosing = true }
                    Button("PMTiles or XYZ…") { choosingTiles = true }
                        .help("Display a local subset or an authorized tile service")
                }
            }
            .disabled(busy)
        } actions: {
            stopOrCancel
            Button("Inspect") { review.inspect(engine: document.engine) }
                .buttonStyle(.borderedProminent).disabled(!review.endpoint.allowed || busy)
        }
    }

    /// Keep the selection and the exact host visible together. Use the full
    /// sheet width for the collection list, with its own scrolling region.
    private var reviewedSource: some View {
        VStack(alignment: .leading, spacing: 9) {
            HStack {
                StudioHeading("Add Source", isTarget: true)
                Spacer()
                if review.report != nil {
                    Button("Change Source") { review.clearReport() }.disabled(busy)
                }
            }
            if let folder {
                folderReview(folder)
            } else if let report = review.report {
                Self.inspectionDisclosure(destination)
                collectionReview(report)
            }
            if let error = review.error { StudioNotice(text: error, isError: true) }
            Divider()
            HStack {
                if let report = review.report, let receipt = review.receipt {
                    CatalogSaveSources(document: document, ids: review.selected.sorted(), service: report.description,
                                       inspection: receipt, sourceBusy: $saving)
                        .disabled(busy)
                }
                Spacer()
                stopOrCancel
                if review.report != nil {
                    Button("Browse Selected") { browse() }
                        .buttonStyle(.borderedProminent).disabled(review.selected.isEmpty || busy)
                }
            }
        }
        .padding(16)
        .frame(width: 716, height: 440, alignment: .topLeading)
    }

    @ViewBuilder private var stopOrCancel: some View {
        if busy { ProgressView().controlSize(.small) }
        Button(review.control == nil ? "Cancel" : "Stop") {
            if let control = review.control {
                control.cancel()
                review.control = nil
                review.error = "Stopped waiting for discovery. A request may already have reached the service."
            } else { dismiss() }
        }
        .keyboardShortcut(.cancelAction).disabled(saving)
    }

    @ViewBuilder private func collectionReview(_ result: CatalogInspectionReport) -> some View {
        let rows = result.rows(matching: review.query)
        let service = result.description
        let display = service.kind == "wms" || service.kind == "wmts"
        VStack(alignment: .leading, spacing: 4) {
            Text("\(service.kindTitle) · Checked \(CatalogText.date(service.retrievedOn))").font(.headline)
            if display {
                Label("Display only · Review style, time and storage in the plan.", systemImage: "photo")
            } else if service.kind == "ogc_features" || service.kind == "wfs" {
                Label("Editable features · Add checks all pages before import.", systemImage: "list.bullet.rectangle")
            }
            if let title = service.title { Text(verbatim: title).lineLimit(2) }
            Text("Terms · \(service.licenceText ?? "Unknown. Save a reference only and check the licence before Add.")")
                .lineLimit(3).textSelection(.enabled)
            Text("Save stores selected references. Browse opens them in this window. Neither adds a layer.")
                .foregroundStyle(.secondary)
        }
        HStack {
            TextField("Find a layer by title or identifier", text: $review.query)
                .textFieldStyle(.roundedBorder)
                .focused($searchFocused)
            if !review.query.isEmpty {
                Button("Clear search", systemImage: "xmark.circle.fill") {
                    review.query = ""
                    searchFocused = true
                }
                .labelStyle(.iconOnly)
                .buttonStyle(.plain)
                .help("Clear search")
            }
        }
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 9) {
                ForEach(result.incomplete, id: \.self) { reason in
                    Text("Incomplete · \(reason)").foregroundStyle(.orange)
                }
                ForEach(rows.datasets, id: \.id) { dataset in
                    Toggle(isOn: Binding(get: { review.selected.contains(dataset.id) }, set: { value in
                        if value { review.selected.insert(dataset.id) } else { review.selected.remove(dataset.id) }
                    })) {
                        VStack(alignment: .leading) {
                            Text(verbatim: dataset.title).lineLimit(2)
                            Text(verbatim: dataset.service?.collection ?? dataset.id).font(.caption)
                            if let licence = dataset.licence {
                                CatalogLicenceBadge(licence)
                                if let note = licence.note { Text(verbatim: note).font(.caption).textSelection(.enabled) }
                                if let url = licence.url { Text(verbatim: url).font(.caption).textSelection(.enabled) }
                            } else { Text("Unknown licence · Reference only").font(.caption) }
                            if review.duplicates.contains(dataset.id) { Text("Already saved").foregroundStyle(.secondary) }
                        }
                    }
                    .disabled(review.selected.count >= 64 && !review.selected.contains(dataset.id))
                }
                if !rows.uninspected.isEmpty {
                    Text("Uninspected · \(rows.uninspected.count)").font(.headline)
                    ForEach(rows.uninspected, id: \.name) { item in
                        HStack {
                            VStack(alignment: .leading) {
                                if let title = item.title { Text(verbatim: title).lineLimit(2) }
                                Text(verbatim: item.name).font(.caption).lineLimit(2)
                            }
                            Spacer()
                            Button(display ? "Inspect Layer" : "Inspect Collection") { review.inspect(engine: document.engine, collection: item.name) }
                                .accessibilityLabel("Inspect collection \(item.name)")
                                .disabled(service.datasets.count >= 64)
                        }
                    }
                }
                if !rows.unsupported.isEmpty {
                    Text("Unsupported · \(rows.unsupported.count)").font(.headline)
                    ForEach(Array(rows.unsupported.enumerated()), id: \.offset) { _, item in
                        Text("\(item.name) · \(item.reason)").lineLimit(4).textSelection(.enabled)
                    }
                }
                if rows.isEmpty && !review.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text("No matches. Try another title or identifier, or clear the search.")
                } else if service.datasets.isEmpty && result.uninspected.isEmpty {
                    Text("No compatible collections found. Check the address or choose a local file.")
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.trailing, 8)
        }
        .frame(minHeight: 96, idealHeight: 255, maxHeight: 255)
        .disabled(busy)
        Text("\(review.selected.count) selected · \(service.datasets.count) inspected · Up to 64 per review")
            .foregroundStyle(.secondary)
    }

    private func browse() {
        guard !busy, review.endpoint.allowed, let receipt = review.receipt, let report = review.report,
              let first = report.description.datasets.first(where: { review.selected.contains($0.id) }) else { return }
        do {
            _ = try document.engine.catalogAcceptInspection(inspection: receipt, datasetIds: review.selected.sorted(),
                                                             scope: nil, version: nil)
            onDescribed(report.description, first.id)
            dismiss()
        } catch { review.error = CatalogText.message(error) }
    }

    private func clearFolder() {
        folder = nil
        access = nil
        checkedGrant = nil
        scan = nil
        scanning = false
        savedFolder = false
    }

    @ViewBuilder private func folderReview(_ folder: URL) -> some View {
        Label(folder.lastPathComponent, systemImage: "folder").font(.headline)
        Text("Inspect lists up to 200 supported files among 2,000 immediate entries. No subfolders, links or cloud files. Saving keeps a Mac-only grant for This Project.").foregroundStyle(.secondary)
        HStack {
            Button("Inspect Folder") { scanFolder(folder) }
            Button(savedFolder ? "Saved in This Project" : "Save Folder to This Project") {
                saveFolder(folder)
            }
            .disabled(scan == nil || savedFolder)
            Button("Clear") { clearFolder(); review.error = nil }
        }
        .disabled(busy)
        if let scan {
            if scan.truncated { Text("Incomplete · Choose a smaller folder to see every entry.").foregroundStyle(.orange) }
            if scan.files.isEmpty { Text("No supported files found. Choose another folder or a single file.") }
            List(scan.files) { file in
                HStack {
                    Text(verbatim: file.name).lineLimit(1)
                    Spacer()
                    Text(ByteCountFormatter.string(fromByteCount: Int64(file.size), countStyle: .file))
                        .foregroundStyle(.secondary)
                    Button("Inspect File") {
                        do {
                            guard let access else { throw CocoaError(.fileReadNoPermission) }
                            local = try CatalogLocalSource(url: access.resolve(file), access: access)
                            dismiss()
                        } catch { review.error = "File changed or access expired. Choose the folder again." }
                    }
                    .disabled(busy)
                }
            }
            .frame(height: 220)
        }
    }

    private func scanFolder(_ folder: URL) {
        let owner = document.engine.documentId()
        scan = nil
        access = nil
        checkedGrant = nil
        scanning = true
        review.error = nil
        Task {
            defer { scanning = false }
            do {
                let grant = try LinkedImageGrant(url: folder, portability: "catalog-folder", documentID: owner)
                let access = try CatalogFolderAccess(grant: grant, documentID: owner)
                let result = try await Task.detached(priority: .utility) { try access.scan() }.value
                guard folder == self.folder, owner == document.engine.documentId() else { return }
                self.access = access
                checkedGrant = grant
                scan = result
            } catch { review.error = "Folder unavailable. Choose a local folder and grant read access again." }
        }
    }

    private func saveFolder(_ folder: URL) {
        let engine = document.engine, owner = engine.documentId()
        saving = true
        review.error = nil
        Task {
            defer { saving = false }
            do {
                let page = try await CatalogLibraryPage.read(engine: engine, scope: "project")
                guard owner == engine.documentId(), self.folder == folder, scan != nil,
                      let grant = checkedGrant else { throw CancellationError() }
                _ = try CatalogFolderAccess(grant: grant, documentID: owner)
                let token = try LinkedImageGrantStore.catalogFolders.register(grant)
                do {
                    try await CatalogSourceEdit(operation: "folder", title: "Project Folder", bookmark: token)
                        .apply(to: document, page: page)
                    savedFolder = true
                } catch {
                    LinkedImageGrantStore.catalogFolders.discardUncommitted(token, documentID: owner)
                    throw error
                }
            } catch { review.error = "Could not save the folder. Verify access and review This Project again." }
        }
    }
}
