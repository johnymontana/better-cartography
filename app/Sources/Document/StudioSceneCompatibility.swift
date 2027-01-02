// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

/// Keep the source window open and unchanged. A completed fork gets a
/// different identity, opened only by an explicit action in this sheet.
@MainActor
struct StudioSceneCompatibility: View {
    let model: StudioSceneModel
    @State private var showing = false
    @State private var busy = false
    @State private var report: SceneCompatibility?
    @State private var output: URL?
    @State private var message: String?
    @State private var ticket = UUID()

    var body: some View {
        Button("Project Copy…", systemImage: "doc.on.doc") {
            showing = true
            check()
        }
        .sheet(isPresented: $showing) {
            VStack(alignment: .leading, spacing: 12) {
                Text("Protect the original").font(.title2.bold())
                Text("Save a separate project before editing scenes. If an upgrade stops or assets go missing, reopen the original and make a new copy.")
                    .foregroundStyle(.secondary)
                if busy {
                    ProgressView("Verifying the project and its assets…")
                } else if let report {
                    details(report)
                }
                if let message {
                    Label(message, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 0)
                HStack {
                    Button("Check Original") { check() }
                    Spacer()
                    Button("Close") { showing = false }.keyboardShortcut(.cancelAction)
                    if let output {
                        Button("Reveal Copy") { NSWorkspace.shared.activateFileViewerSelecting([output]) }
                        Button("Open Copy") { open(output) }.keyboardShortcut(.defaultAction)
                    } else {
                        Button("Save Protected Copy…") { choose() }.keyboardShortcut(.defaultAction)
                    }
                }.disabled(busy)
            }
            .padding(20).frame(width: 590, height: 500)
            .interactiveDismissDisabled(busy)
            .onDisappear { ticket = UUID() }
        }
    }

    private func details(_ value: SceneCompatibility) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 9) {
                if let output { Label(output.lastPathComponent, systemImage: "doc.on.doc") }
                Label(value.verified ? "Verified assets" : "Review assets", systemImage: value.verified ? "checkmark.circle" : "exclamationmark.triangle")
                    .foregroundStyle(value.verified ? Color.primary : Color.orange)
                LabeledContent("Required reader", value: "\(value.schemaVersion) · This build supports through \(value.readerVersion)")
                if let version = value.migratedFrom {
                    LabeledContent("Opened from version", value: String(version))
                }
                LabeledContent("Scenes", value: "\(value.sceneIds.count) · \(value.views) views · \(value.profiles) profiles")
                ForEach(value.issues.indices, id: \.self) { i in
                    Text(value.issues[i]).foregroundStyle(.orange)
                }
                DisclosureGroup("Project and scene IDs") {
                    VStack(alignment: .leading) {
                        Text(value.documentId)
                        if let parent = value.parentId { Text("Original \(parent)") }
                        ForEach(value.sceneIds, id: \.self) { Text($0) }
                    }.font(.caption.monospaced()).textSelection(.enabled)
                }
                DisclosureGroup("Assets (\(value.assets.count))") {
                    LazyVStack(alignment: .leading, spacing: 8) {
                        ForEach(value.assets.indices, id: \.self) { i in
                            let asset = value.assets[i]
                            Label(asset.name, systemImage: asset.verified ? "checkmark" : "exclamationmark.triangle")
                            Text("\(asset.bytes.formatted()) bytes · \(asset.sha256)")
                                .font(.caption.monospaced()).textSelection(.enabled)
                        }
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func choose() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.bcartoProject]
        let name = model.document.fileURL?.deletingPathExtension().lastPathComponent ?? "Map"
        panel.nameFieldStringValue = "\(name) Scenes.bcarto"
        panel.message = "Choose a new name. Existing projects will be preserved."
        guard panel.runModal() == .OK, let url = panel.url, model.active else { return }
        check(url)
    }

    private func check(_ destination: URL? = nil) {
        let engine = model.document.engine
        let owner = engine.documentLifecycleControl()
        let id = owner.documentId()
        let revision = engine.revision()
        let token = UUID()
        ticket = token
        busy = true
        message = nil
        output = nil
        report = nil
        Task { @MainActor in
            defer { if ticket == token { busy = false } }
            do {
                let result = try await Task.detached(priority: .userInitiated) {
                    if let destination {
                        return try engine.saveProtectedSceneCopy(documentId: id, expectedRevision: revision,
                                                                 destination: destination.path)
                    }
                    return try engine.sceneCompatibility(documentId: id, expectedRevision: revision)
                }.value
                guard token == ticket, !owner.isClosed(),
                      owner.incarnationId() == engine.documentLifecycleControl().incarnationId() else { return }
                guard destination != nil || engine.revision() == revision else {
                    message = "The project changed. Check the original again."
                    return
                }
                report = result
                output = destination
            } catch {
                if token == ticket { message = TerrainEditorError.message(error) }
            }
        }
    }

    private func open(_ url: URL) {
        busy = true
        NSDocumentController.shared.openDocument(withContentsOf: url, display: true) { _, _, error in
            busy = false
            if let error { message = error.localizedDescription }
            else { showing = false }
        }
    }
}
