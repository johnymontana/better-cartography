// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct CatalogLibraryPage: Decodable, Sendable {
    struct Item: Decodable, Sendable, Identifiable {
        var id: String
        var title: String
        var datasetId: String?
        var group: String
        var tags: [String]
        var favorite: Bool
        var enabled: Bool
        var policy: String
        var validatedAt: UInt64
        var touchedAt: UInt64
        var described: Bool
        var dependencies: Int
        var offlineDraw: Bool?
        var offlineExport: Bool?
        var sourcesPinned: Bool?
    }
    let scope, version: String
    let total, unreadableSources: Int
    let items: [Item]

    static func read(engine: Engine, scope: String, text: String = "", offset: UInt32 = 0) async throws -> Self {
        let json = try await Task.detached(priority: .utility) {
            try engine.catalogLibraryQuery(scope: scope, text: text, offset: offset, includeDisabled: true)
        }.value
        return try CatalogJSON.decode(Self.self, from: json)
    }
}

struct CatalogSourceEdit: Encodable, Sendable {
    var operation: String
    var id: String?
    var datasetIds: [String]?
    var title: String?
    var group: String?
    var tags: [String]?
    var favorite: Bool?
    var enabled: Bool?
    var policy: String?
    var bookmark: String?

    /// Account preferences never register an Undo item. All project edits,
    /// including a multi-selection, are one native and engine history step.
    @MainActor
    func apply(to document: MapDocument, page: CatalogLibraryPage) async throws {
        let engine = document.engine
        let json = try CatalogJSON.encodeText(self)
        try Task.checkCancellation()
        if page.scope == "user" {
            _ = try await Task.detached(priority: .utility) {
                try engine.catalogLibraryEdit(scope: page.scope, version: page.version, editJson: json)
            }.value
        } else {
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            if try engine.catalogLibraryEdit(scope: page.scope, version: page.version, editJson: json) {
                document.registerEngineUndo(actionName: "Edit Project Sources")
                document.changed()
            }
        }
    }
}

/// Private connection references stay with the Mac account. The URL is
/// shown to the user, never contacted by browsing or library inspection.
enum CatalogServiceTarget {
    #if CARTO_MAC_UI_SMOKE
    static let store = CatalogSmokeStore()
    #else
    // A separate service keeps endpoints out of provider profiles. This
    // account-local Keychain item is never copied to a document or prompt.
    static let store = CatalogKeychain(namespace: "com.betterCartography.catalog-targets")
    #endif

    static func key(scope: String, documentID: String, dataset: String) -> String {
        "catalog.service.\(scope == "user" ? "account" : documentID).\(dataset)"
    }

    static func url(kind: String, baseURL: String, collection: String) -> String? {
        // The engine supplies a canonical URL with no credentials or query.
        guard let base = URLComponents(string: baseURL),
              base.user == nil, base.password == nil, base.query == nil, base.fragment == nil,
              let host = base.host,
              base.scheme == "https" || (base.scheme == "http" && ["localhost", "127.0.0.1", "[::1]"].contains(host))
        else { return nil }
        // Arbitrary path segments can themselves be API keys. Only persist
        // known service roots, with optional numeric protocol versions.
        let paths: Set<String> = ["api", "data", "geoserver", "ogc", "ogcapi", "ows", "features",
                                  "wfs", "wms", "wmts", "stac", "services", "collections"]
        let safe = base.percentEncodedPath.split(separator: "/").allSatisfy { segment in
            paths.contains(segment.lowercased()) ||
                String(segment).range(of: #"^v?[0-9]{1,2}(\.[0-9]{1,2}){0,2}$"#, options: .regularExpression) != nil
        }
        guard safe, !baseURL.contains("%"), baseURL.utf8.count <= 512,
              collection.utf8.count <= 96, collection.allSatisfy({ $0.isASCII && !$0.isNewline }),
              collection.range(of: #"^[a-zA-Z0-9_][a-zA-Z0-9_. -]*(:[a-zA-Z0-9_][a-zA-Z0-9_. -]*)?$"#,
                               options: .regularExpression) != nil,
              collection.range(of: #"(?i)token|secret|api[-_ ]?key|password|[a-z0-9]{32}"#,
                               options: .regularExpression) == nil,
              let name = collection.addingPercentEncoding(withAllowedCharacters: .alphanumerics)
        else { return nil }
        switch kind {
        case "ogc_features": return baseURL + "/collections/" + name
        case "wfs": return baseURL + "?typeNames=" + name
        case "wms": return baseURL + "?SERVICE=WMS&REQUEST=GetCapabilities"
        case "wmts": return baseURL + "?SERVICE=WMTS&REQUEST=GetCapabilities"
        default: return baseURL
        }
    }
}

@MainActor
struct CatalogSaveSources: View {
    let document: MapDocument
    let ids: [String]
    var service: CatalogServiceDescription?
    var inspection: CatalogInspection?
    var sourceBusy: Binding<Bool>?
    var endpoint: CatalogServiceImagery?
    @State private var message: String?
    @State private var saving = false

    var body: some View {
        HStack {
            Menu {
                Button("My Sources") { save("user") }
                Button("This Project") { save("project") }
            } label: {
                Label(ids.count > 1 ? "Save \(ids.count) Collections" : "Save Source", systemImage: "bookmark")
            }
            .fixedSize()
            .disabled(ids.isEmpty || saving)
            .help("Save selected references without downloading any layers")
            if saving { ProgressView().controlSize(.small) }
            if let message { Text(message).font(.caption).foregroundStyle(.secondary) }
        }
        .onChange(of: ids) { message = nil }
    }

    private func save(_ scope: String) {
        let engine = document.engine
        let owner = engine.documentId()
        let selection = ids
        saving = true
        sourceBusy?.wrappedValue = true
        Task {
            defer { saving = false; sourceBusy?.wrappedValue = false }
            do {
                let page = try await CatalogLibraryPage.read(engine: engine, scope: scope)
                guard owner == engine.documentId() else { throw CancellationError() }
                if let inspection {
                    if page.scope == "user" {
                        _ = try await Task.detached(priority: .utility) {
                            try engine.catalogAcceptInspection(inspection: inspection, datasetIds: selection,
                                                               scope: page.scope, version: page.version)
                        }.value
                    } else {
                        let admission = try document.beginNativeEngineEdit()
                        defer { admission.finish() }
                        if try engine.catalogAcceptInspection(inspection: inspection, datasetIds: selection,
                                                              scope: page.scope, version: page.version) {
                            document.registerEngineUndo(actionName: "Save Selected Sources")
                            document.changed()
                        }
                    }
                } else {
                    try await CatalogSourceEdit(operation: "save", datasetIds: selection).apply(to: document, page: page)
                }
                var targets: [String: String] = [:]
                if let service {
                    for dataset in service.datasets where selection.contains(dataset.id) {
                        if let collection = dataset.service?.collection,
                           let target = CatalogServiceTarget.url(kind: service.kind, baseURL: service.serviceUrl, collection: collection) {
                            let key = CatalogServiceTarget.key(scope: scope, documentID: owner, dataset: dataset.id)
                            targets[key] = target
                        }
                    }
                }
                if let endpoint, let base = endpoint.serviceUrl, let collection = endpoint.collection,
                   let id = selection.first,
                   let target = CatalogServiceTarget.url(kind: endpoint.kind, baseURL: base, collection: collection) {
                    let key = CatalogServiceTarget.key(scope: scope, documentID: owner, dataset: id)
                    targets[key] = target
                }
                let remembered = try await Task.detached(priority: .utility) { [targets] in
                    for (key, target) in targets {
                        try CatalogServiceTarget.store.save(CatalogConnectionProfile(
                            profileId: key, providerProfile: "Catalog service"), secret: target)
                    }
                    return targets.count
                }.value
                if (service != nil || endpoint != nil) && remembered < selection.count {
                    message = "Saved references. Enter the service URL when reviewing an unrecognized address."
                    return
                }
                message = scope == "user" ? "Saved in My Sources" : "Saved in This Project"
            } catch { message = CatalogText.message(error) }
        }
    }
}

/// Board 17. The user chooses a local scope. Nothing starts a provider
/// request, opens a folder, or admits a file until the user asks.
@MainActor
struct CatalogLibraryView: View {
    @Bindable var model: CatalogSearchModel
    let scope: String
    @State private var search = ""
    @State private var page: CatalogLibraryPage?
    @State private var offset: UInt32 = 0
    @State private var refresh = 0
    @State private var error: String?
    @State private var connecting = false
    @State private var initialURL = ""
    @State private var localSource: CatalogLocalSource?
    @State private var reviewPage: CatalogLibraryPage?
    @State private var editing: CatalogLibraryPage.Item?
    @State private var removing: CatalogLibraryPage.Item?
    @State private var folder: CatalogLibraryPage.Item?
    @State private var picking = false
    @State private var scan: CatalogFolderAccess.Scan?
    @State private var scanned: String?
    @State private var busy = false

    private var title: String { scope == "user" ? "My Sources" : "This Project" }
    private var loadKey: String { "\(scope)/\(model.document.state.revision)/\(offset)/\(refresh)/\(search)" }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(title).font(.title2.weight(.semibold))
                Spacer()
                Button("Add Source…") { initialURL = ""; connecting = true }
                if scope == "project" {
                    Button("Project Folder…") { reviewPage = page; folder = nil; picking = true }.disabled(page == nil)
                        .buttonStyle(.borderedProminent)
                }
                Button { refresh += 1 } label: { Label("Refresh", systemImage: "arrow.clockwise") }
                    .labelStyle(.iconOnly)
            }
            TextField("Search saved collections, folders and tags", text: $search)
                .textFieldStyle(.roundedBorder)
                .onChange(of: search) { offset = 0 }
            Label("Saved references only. Browsing sends nothing. Adding data is a separate step.", systemImage: "lock.shield")
                .foregroundStyle(.secondary).font(.callout)
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            if let page {
                if page.unreadableSources > 0 {
                    Text("Some source records could not be read. Layer counts may be incomplete.").foregroundStyle(.orange)
                }
                if page.items.isEmpty {
                    ContentUnavailableView("No Saved Sources", systemImage: "bookmark",
                        description: Text("Choose collections in Add Source, or save a dataset from its details."))
                } else {
                    List(page.items) { item in
                        row(item)
                    }
                    .listStyle(.inset)
                }
                HStack {
                    Text("Favorites first, then recent • \(page.total) references").foregroundStyle(.secondary)
                    Spacer()
                    Button("Previous") { offset = offset >= 5 ? offset - 5 : 0 }.disabled(offset == 0)
                    Button("Next") { offset += 5 }.disabled(Int(offset) + page.items.count >= page.total)
                }
            } else if error == nil {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .padding(20)
        .disabled(busy)
        .task(id: loadKey) { await load() }
        .sheet(isPresented: $connecting, onDismiss: {
            refresh += 1
            localSource?.inspect(in: model.document)
            localSource = nil
        }) {
            CatalogServiceSheet(document: model.document, initialURL: initialURL, local: $localSource, review: model.sourceReview) {
                model.servicesDescribed(kind: $0.kind, selected: $1)
            }
        }
        .sheet(item: $editing) { source in
            CatalogSourceEditor(item: source) { edit in update(edit) }
        }
        .confirmationDialog("Remove saved reference?", isPresented: Binding(
            get: { removing != nil }, set: { if !$0 { removing = nil } }
        ), presenting: removing) { source in
            Button("Remove Reference", role: .destructive) { update(CatalogSourceEdit(operation: "remove", id: source.id)) }
        } message: { source in
            Text("Keeps the original files and all \(source.dependencies) matching layers in this map.")
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.folder]) { result in
            if case .success(let url) = result { chooseFolder(url, replacing: folder) }
        }
    }

    private func load() async {
        page = nil
        scan = nil
        error = nil
        do {
            try await Task.sleep(for: .milliseconds(120))
            let result = try await CatalogLibraryPage.read(engine: model.document.engine, scope: scope, text: search, offset: offset)
            try Task.checkCancellation()
            if result.items.isEmpty && offset > 0 { offset = 0; return }
            page = result
        } catch { if !Task.isCancelled { self.error = CatalogText.message(error) } }
    }

    @ViewBuilder private func row(_ item: CatalogLibraryPage.Item) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Label(item.title, systemImage: item.favorite ? "star.fill" : item.datasetId == nil ? "folder" : "bookmark")
                    .font(.headline)
                if !item.enabled { Text("Disabled").foregroundStyle(.secondary) }
                Spacer()
                Menu {
                    Button("Edit Details…") { reviewPage = page; editing = item }
                    if item.datasetId == nil {
                        Button("Relink…") { reviewPage = page; folder = item; picking = true }
                    }
                    Button("Remove…", role: .destructive) { reviewPage = page; removing = item }
                } label: { Label("Manage", systemImage: "ellipsis.circle") }.fixedSize()
            }
            let labels = ([item.group] + item.tags.map { "#\($0)" }).filter { !$0.isEmpty }
            if !labels.isEmpty { Text(labels.joined(separator: " · ")).font(.callout) }
            Text("Reference checked \(Date(timeIntervalSince1970: Double(item.validatedAt)).formatted()) · \(item.policy.capitalized) · \(item.dependencies) matching layers")
                .font(.caption).foregroundStyle(.secondary)
            if item.dependencies > 0 {
                Text("Offline drawing \(status(item.offlineDraw)) · Export needs preflight · Source copies for recomputation \(status(item.sourcesPinned))")
                    .font(.caption)
            }
            if item.enabled {
                if let id = item.datasetId {
                    HStack {
                        if item.described {
                            Button("Review Plan") { model.reviewSavedSource(id) }
                        }
                        if !item.described || ["ogc-features.", "wfs.", "wms.", "wmts.", "stac."].contains(where: { id.hasPrefix($0) }) {
                            Button("Review Service…") { reviewTarget(id) }
                            Text("Describe again to check the current edition and terms.").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                } else {
                    Button("Rescan Folder") { rescan(item) }
                    if scanned == item.id, let scan {
                        if scan.files.isEmpty { Text("No supported local files in this folder.").font(.caption) }
                        if scan.truncated { Text("Scan limited to 2,000 entries or 200 files.").font(.caption) }
                        ForEach(scan.files) { file in
                            HStack {
                                Label(file.name, systemImage: "doc").lineLimit(1)
                                Spacer()
                                Text(ByteCountFormatter.string(fromByteCount: Int64(file.size), countStyle: .file))
                                    .font(.caption).foregroundStyle(.secondary)
                                Button("Inspect…") { inspect(file, in: item) }
                            }
                        }
                    }
                }
            }
        }
        .padding(.vertical, 8)
    }

    private func status(_ value: Bool?) -> String { value.map { $0 ? "ready" : "incomplete" } ?? "unknown" }

    private func reviewTarget(_ id: String) {
        let key = CatalogServiceTarget.key(scope: scope, documentID: model.document.engine.documentId(), dataset: id)
        let expected = loadKey
        Task {
            let url = await Task.detached(priority: .utility) {
                try? CatalogServiceTarget.store.secret(profileId: key)
            }.value
            guard loadKey == expected else { return }
            initialURL = url ?? ""
            connecting = true
        }
    }

    private func update(_ edit: CatalogSourceEdit, provisionalOwner: String? = nil) {
        let original = reviewPage
        reviewPage = nil
        busy = true
        Task {
            defer { busy = false }
            do {
                guard let original, original.scope == scope else { throw CancellationError() }
                try await edit.apply(to: model.document, page: original)
                refresh += 1
                if scope == "user", edit.operation == "remove",
                   let id = original.items.first(where: { $0.id == edit.id })?.datasetId {
                    let key = CatalogServiceTarget.key(scope: scope, documentID: "", dataset: id)
                    try await Task.detached(priority: .utility) {
                        try CatalogServiceTarget.store.remove(profileId: key)
                    }.value
                }
            } catch {
                if let provisionalOwner, let token = edit.bookmark {
                    LinkedImageGrantStore.catalogFolders.discardUncommitted(token, documentID: provisionalOwner)
                }
                self.error = CatalogText.message(error)
            }
        }
    }

    private func chooseFolder(_ url: URL, replacing item: CatalogLibraryPage.Item?) {
        do {
            let owner = model.document.engine.documentId()
            let grant = try LinkedImageGrant(url: url, portability: "catalog-folder", documentID: owner)
            _ = try CatalogFolderAccess(grant: grant, documentID: owner)
            let token = try LinkedImageGrantStore.catalogFolders.register(grant)
            if let item { update(CatalogSourceEdit(operation: "relink", id: item.id, bookmark: token), provisionalOwner: owner) }
            else { update(CatalogSourceEdit(operation: "folder", title: "Project Folder", bookmark: token), provisionalOwner: owner) }
        } catch { self.error = "Choose a readable local folder to grant access." }
    }

    private func access(_ item: CatalogLibraryPage.Item) throws -> CatalogFolderAccess {
        let engine = model.document.engine
        let token = try engine.catalogFolderBookmark(id: item.id)
        let owner = engine.documentId()
        guard let grant = LinkedImageGrantStore.catalogFolders.grant(token, documentID: owner) else {
            throw CocoaError(.fileReadNoPermission)
        }
        return try CatalogFolderAccess(grant: grant, documentID: owner)
    }

    private func rescan(_ item: CatalogLibraryPage.Item) {
        busy = true
        scan = nil
        error = nil
        let key = loadKey
        Task {
            defer { busy = false }
            do {
                let access = try access(item)
                let result = try await Task.detached(priority: .utility) { try access.scan() }.value
                guard key == loadKey else { return }
                scan = result
                scanned = item.id
            } catch { self.error = "Folder missing or access revoked. Choose Manage → Relink." }
        }
    }

    private func inspect(_ file: CatalogFolderAccess.Item, in item: CatalogLibraryPage.Item) {
        do {
            let access = try access(item)
            model.document.inspectLocalFile(try access.resolve(file), catalogAccess: access)
        } catch { self.error = "The file or folder changed. Rescan or relink before importing." }
    }
}

@MainActor
private struct CatalogSourceEditor: View {
    @State var item: CatalogLibraryPage.Item
    let save: (CatalogSourceEdit) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Form {
            TextField("Display name", text: $item.title)
            TextField("Group", text: $item.group)
            TextField("Tags, separated by commas", text: Binding(
                get: { item.tags.joined(separator: ",") },
                set: { item.tags = $0.components(separatedBy: ",") }
            ))
            Toggle("Favorite", isOn: $item.favorite)
            Toggle("Enabled", isOn: $item.enabled)
            if item.datasetId != nil {
                Picker("Edition", selection: $item.policy) {
                    Text("Pin this edition").tag("pinned")
                    Text("Review updates").tag("reviewed")
                }
            }
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Save") {
                    let tags = item.tags.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                    save(CatalogSourceEdit(operation: "edit", id: item.id, title: item.title, group: item.group,
                        tags: tags, favorite: item.favorite, enabled: item.enabled, policy: item.policy))
                    dismiss()
                }.keyboardShortcut(.defaultAction)
            }
        }
        .formStyle(.grouped)
        .padding()
        .frame(width: 440)
    }
}
