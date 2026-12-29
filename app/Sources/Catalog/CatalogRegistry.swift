// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct CatalogRegistryReview: Decodable, Sendable {
    struct Identity: Decodable, Sendable {
        let product, edition: String
    }

    struct Check: Decodable, Sendable {
        let checkedAt: UInt64
        let state: String

        var text: String {
            let date = Date(timeIntervalSince1970: TimeInterval(checkedAt))
            return state.replacingOccurrences(of: "_", with: " ").capitalized
                + " · " + date.formatted(date: .abbreviated, time: .shortened)
        }
    }

    struct Checks: Decodable, Sendable {
        let metadata, sampleAsset, export: Check?
    }

    struct Record: Decodable, Sendable {
        let version: UInt64
        let identity: Identity
        let checks: Checks
        let replacementEdition: String?
    }

    let active: Record
    let candidate: Record?
    let canRollback, trusted, fallback: Bool
    let reviewId: String
    let remedy: String?

    static func decode(_ text: String) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: Data(text.utf8))
    }
}

/// Board 04, CAT-03A. A source is never contacted while browsing.
/// The user may choose a publisher bulletin and separately review its changes.
@MainActor
struct CatalogRegistrySection: View {
    let engine: Engine
    let datasetID: String
    let onChange: () -> Void
    @State private var report: CatalogRegistryReview?
    @State private var chosenFile: URL?
    @State private var picking = false
    @State private var rollingBack = false
    @State private var busy = false
    @State private var failure: String?

    var body: some View {
        // The task needs a mounted view even before the first report exists.
        // Group forwards its modifiers to its children, which used to be empty.
        VStack(alignment: .leading, spacing: 0) {
            if let report {
                GroupBox {
                    VStack(alignment: .leading, spacing: 8) {
                        evidence(report.active, heading: report.fallback ? "Fallback" : "Current")
                        if let remedy = report.remedy { Text(remedy).foregroundStyle(.secondary) }
                        if let candidate = report.candidate {
                            Divider()
                            evidence(candidate, heading: "Proposed")
                            Text("This updates health evidence only. The pinned edition, terms and map layers stay unchanged.")
                            HStack {
                                Button("Apply Update") { load(chosenFile, approval: report.reviewId) }
                                Button("Keep Current") { load(nil) }
                            }
                        } else {
                            HStack {
                                RegistryFileButton { picking = true }
                                    .fixedSize()
                                if report.canRollback {
                                    Button("Roll Back…") { rollingBack = true }
                                }
                            }
                            if !report.trusted {
                                Text("A verified publisher key is required to install updates.")
                                    .foregroundStyle(.secondary)
                            }
                        }
                        if busy { ProgressView().controlSize(.small) }
                        if let failure { Text(failure).foregroundStyle(.red) }
                    }
                    .disabled(busy)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(4)
                } label: { Label("Source Health", systemImage: "checkmark.shield") }
                .font(.callout)
                .fileImporter(isPresented: $picking, allowedContentTypes: [.json]) { result in
                    if case let .success(url) = result { load(url) }
                }
                .confirmationDialog("Restore the previous verified record or bundled information?",
                                    isPresented: $rollingBack) {
                    Button("Roll Back") { load(nil, approval: report.reviewId) }
                    Button("Cancel", role: .cancel) {}
                }
            } else if failure != nil {
                Label("No source health information is available for this dataset.", systemImage: "info.circle")
                    .font(.callout).foregroundStyle(.secondary)
            } else {
                ProgressView("Reading saved source health…").controlSize(.small)
            }
        }
        .task { await request(nil, approval: nil) }
    }

    private func evidence(_ record: CatalogRegistryReview.Record, heading: String) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text("\(heading) · \(record.version == 0 ? "Bundled" : "Version \(record.version)")")
                .font(.headline)
            Text("Edition \(record.identity.edition)").textSelection(.enabled)
            if let other = record.replacementEdition { Text("Replacement available for review · \(other)") }
            ForEach(["Metadata", "Sample file", "Export"], id: \.self) { label in
                let checks = record.checks
                let check = label == "Metadata" ? checks.metadata : (label == "Export" ? checks.export : checks.sampleAsset)
                Text("\(label) · \(check?.text ?? "Not checked")")
            }
        }
    }

    private func load(_ url: URL?, approval: String? = nil) {
        Task { await request(url, approval: approval) }
    }

    private func request(_ url: URL?, approval: String?) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let engine = engine, id = datasetID
            let result = try await Task.detached {
                let scoped = url?.startAccessingSecurityScopedResource() ?? false
                defer { if scoped { url?.stopAccessingSecurityScopedResource() } }
                let response = try engine.catalogRegistryReview(datasetId: id, file: url?.path, approval: approval)
                return try CatalogRegistryReview.decode(response)
            }.value
            guard !Task.isCancelled, result.active.identity.product == datasetID else { return }
            report = result
            chosenFile = url
            failure = nil
            if approval != nil { onChange() }
        } catch {
            guard !Task.isCancelled else { return }
            // Session-only services have no bundled publisher record.
            failure = error.localizedDescription
        }
    }
}

/// Expose a native, keyboard-focusable action even when SwiftUI has not
/// created its virtual accessibility children in the scrolling detail.
@MainActor
private struct RegistryFileButton: NSViewRepresentable {
    let choose: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(choose) }

    func makeNSView(context: Context) -> NSButton {
        let button = NSButton(title: "Check for Updates…", target: context.coordinator,
                              action: #selector(Coordinator.press(_:)))
        button.identifier = NSUserInterfaceItemIdentifier("CatalogRegistry.chooseFile")
        button.setAccessibilityLabel(button.title)
        button.toolTip = "Choose a signed registry file. No network request is sent."
        button.setAccessibilityHelp(button.toolTip)
        if let cell = button.cell as? NSButtonCell {
            cell.setAccessibilityLabel(button.title)
            cell.setAccessibilityHelp(button.toolTip)
        }
        return button
    }

    func updateNSView(_ button: NSButton, context: Context) {
        context.coordinator.choose = choose
        button.isEnabled = context.environment.isEnabled
    }

    @MainActor
    final class Coordinator: NSObject {
        var choose: () -> Void
        init(_ choose: @escaping () -> Void) { self.choose = choose }
        @objc func press(_ sender: NSButton) {
            if sender.isEnabled { choose() }
        }
    }
}
