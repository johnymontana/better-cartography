// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

extension MapWindowController {
    @IBAction func placeLinkedImage(_ sender: Any?) {
        guard canPlaceImage, let model = layoutWorkspace?.model, !model.document.isLocked, let page = model.selectedPage else { return }
        let doc = model.document
        let owner = doc.engine.documentLifecycleControl()
        let docID = owner.documentId()
        let revision = doc.engine.revision()
        guard let source = LinkedSourcePanel.choose() else { return }
        Task {
            do {
                let input = try await source.read(store: doc.linkedImages.store, documentID: docID)
                var added: String?
                let changed = doc.performScopedEngineEdit("Place Linked Image", expectedHistory: owner, onError: { model.fail($0) }) { engine, admission in
                    let json = try engine.artAddLinkedImage(admission: admission, documentId: docID, expectedRevision: revision,
                                                            pageId: page.id, specJson: #"{"path":""}"#,
                                                            bookmark: input.token, sourceName: source.url.lastPathComponent,
                                                            bytes: input.data, portability: source.permission)
                    added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)))?.id
                    return true
                }
                if changed, let added { model.selectItems([added]); _ = try await doc.linkedImages.refresh() }
            } catch { model.fail(error) }
        }
    }

    @IBAction func manageLinkedImages(_ sender: Any?) {
        guard let doc = document as? MapDocument, let window, window.attachedSheet == nil else { return }
        let host = NSHostingController(rootView: LinkedImagesSheet(document: doc, coordinator: doc.linkedImages) { [weak window] in
            if let window, let sheet = window.attachedSheet { window.endSheet(sheet) }
        })
        let sheet = NSWindow(contentViewController: host)
        sheet.title = "Linked Images"
        sheet.styleMask = [.titled, .closable]
        window.beginSheet(sheet)
    }
}

private struct LinkedSourcePanel: Sendable {
    let url: URL
    let permission: String

    @MainActor static func choose() -> Self? {
        let panel = NSOpenPanel()
        panel.title = "Choose Linked Image"
        panel.message = "Choose the source and whether its rights permit copying this image into a portable map."
        panel.prompt = "Use Source"
        panel.allowedContentTypes = PlaceImage.contentTypes
        panel.canChooseDirectories = false
        let permission = NSPopUpButton()
        permission.addItems(withTitles: ["Unknown", "Permitted", "Restricted"])
        permission.setAccessibilityLabel("Portable copy permission")
        let stack = NSStackView(views: [NSTextField(labelWithString: "Portable copy permission"), permission])
        stack.orientation = .horizontal
        stack.frame.size = stack.fittingSize
        panel.accessoryView = stack
        panel.isAccessoryViewDisclosed = true
        guard panel.runModal() == .OK, let url = panel.url else { return nil }
        return Self(url: url, permission: ["unknown", "permitted", "restricted"][permission.indexOfSelectedItem])
    }

    func read(store: LinkedImageGrantStore, documentID: String) async throws -> (token: String, data: Data) {
        try await Task.detached(priority: .userInitiated) {
            let grant = try LinkedImageGrant(url: url, portability: permission, documentID: documentID)
            let data = try LinkedImageGrant.bytes(at: url)
            let token = try store.register(grant)
            return (token, data)
        }.value
    }
}

@MainActor
private struct LinkedImagesSheet: View {
    let document: MapDocument
    @Bindable var coordinator: LinkedImageCoordinator
    let close: () -> Void
    @State private var busy = false
    @State private var failure: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Linked images").font(.title2)
            if let inventory = coordinator.inventory {
                if inventory.links.isEmpty { Text("This document has no linked images.").foregroundStyle(.secondary) }
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(inventory.links) { link in
                            VStack(alignment: .leading, spacing: 5) {
                                Text(link.sourceName).font(.headline)
                                Text("\(link.status.capitalized) · Portable copying \(link.portability)")
                                Text("Used by " + link.users.map(\.name).joined(separator: ", ")).font(.callout)
                                HStack {
                                    Button("Relink…") { run { try await document.relinkImage(link, in: inventory) } }
                                    Button("Embed") { embed(link, in: inventory) }
                                        .disabled(link.status != "available" || link.portability != "permitted")
                                }.disabled(busy || document.isLocked)
                            }.padding(.vertical, 3)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
            } else { ProgressView("Inspecting image links…") }
            if let error = failure ?? coordinator.message { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Button("Check Sources") { check() }.disabled(busy)
                Spacer()
                Button("Done", action: close).keyboardShortcut(.cancelAction)
            }
        }
        .padding(18).frame(minWidth: 500, minHeight: 340)
        .task { check() }
    }

    private func check() {
        run { _ = try await coordinator.refresh(force: true) }
    }

    private func embed(_ link: LinkedImageInventory.Link, in inventory: LinkedImageInventory) {
        let owner = document.engine.documentLifecycleControl()
        run {
            _ = try await coordinator.refresh(force: true)
            document.performScopedEngineEdit("Embed Image", expectedHistory: owner, onError: { failure = $0.localizedDescription }) { engine, admission in
                _ = try engine.assetLinkEmbed(admission: admission, documentId: inventory.documentId, instance: inventory.instance, expectedRevision: inventory.revision,
                                              bookmark: link.bookmark)
                return true
            }
            _ = try await coordinator.refresh()
        }
    }

    private func run(_ job: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        busy = true
        failure = nil
        Task {
            defer { busy = false }
            do { try await job() } catch { failure = error.localizedDescription }
        }
    }
}

extension MapDocument {
    /// Both the linked-sources sheet and the selected image's inspector use
    /// the displayed source identity and one reversible relink operation.
    @MainActor func relinkImage(_ link: LinkedImageInventory.Link, in inventory: LinkedImageInventory) async throws {
        let owner = engine.documentLifecycleControl()
        guard let source = LinkedSourcePanel.choose() else { return }
        let input = try await source.read(store: linkedImages.store, documentID: inventory.documentId)
        var refusal: Error?
        let applied = performScopedEngineEdit("Relink Image", expectedHistory: owner, onError: { refusal = $0 }) { engine, admission in
            _ = try engine.assetLinkRelink(admission: admission, documentId: inventory.documentId, instance: inventory.instance,
                                           expectedRevision: inventory.revision, oldBookmark: link.bookmark, bookmark: input.token,
                                           sourceName: source.url.lastPathComponent, bytes: input.data, portability: source.permission)
            return true
        }
        if let refusal { throw refusal }
        if applied { _ = try await linkedImages.refresh() }
    }

    @IBAction func saveAsPortable(_ sender: Any?) {
        let owner = engine.documentLifecycleControl()
        let panel = NSSavePanel()
        panel.title = "Save As Portable"
        panel.message = "Choose a new package. All linked image sources must be available and permitted for copying."
        panel.allowedContentTypes = [.bcartoProject]
        let name = fileURL?.deletingPathExtension().lastPathComponent ?? "Map"
        panel.nameFieldStringValue = "\(name) Portable.bcarto"
        guard panel.runModal() == .OK, let destination = panel.url else { return }
        Task {
            do {
                guard !owner.isClosed(), owner.incarnationId() == self.engine.documentLifecycleControl().incarnationId() else { throw CocoaError(.userCancelled) }
                try flushPendingDocumentEdits()
                let inputs = try await linkedImages.refresh(force: true)
                guard !owner.isClosed(), owner.incarnationId() == self.engine.documentLifecycleControl().incarnationId() else { throw CocoaError(.userCancelled) }
                let engine = self.engine
                _ = try await Task.detached(priority: .userInitiated) {
                    try engine.saveAsPortable(documentId: inputs.documentId, instance: inputs.instance, expectedRevision: inputs.revision,
                                              destination: destination.path)
                }.value
                NSWorkspace.shared.activateFileViewerSelecting([destination])
            } catch { presentError(error) }
        }
    }
}
