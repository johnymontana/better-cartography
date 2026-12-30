// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Board 15. Account changes stay on this Mac. Project names come from
/// open documents only and never flow to the model or a provider.
@MainActor
struct CatalogConnectionsSheet: View {
    let engine: Engine
    let plan: CatalogAcquisitionPlan?
    var connections: CatalogConnections = .shared
    @Environment(\.dismiss) private var dismiss
    @State private var impact: [String: [String]] = [:]
    @State private var edit: Edit?
    @State private var revoking: CatalogConnectionProfile?
    @State private var notice: String?
    @State private var ready = false
    @State private var testing: CatalogConnectionProfile?
    @State private var isTesting = false

    private struct Edit: Identifiable {
        let id: String
        let host: String
        let existing: CatalogConnectionProfile?
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Connections", systemImage: "key.fill").font(.title2.weight(.semibold))
                .accessibilityAddTraits(.isHeader)
            Text("Keys stay in your Keychain. Accounts can acquire snapshots only after you start Add or refresh. A key grants no publication rights.")
                .foregroundStyle(.secondary)
            if let error = connections.primeError {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
            Form {
                Section("Usage and costs") {
                    LabeledContent("AWS Requester Pays", value: "Approval required for each Add")
                    Text("Check the payer, destination and transfer limits before approving AWS charges. A saved account cannot authorize charges on its own. Review printing and sharing under Usage for each edition.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if !ready {
                    ProgressView("Reading Keychain…")
                } else {
                    if let plan, case .required(let provider) = plan.credential,
                       !connections.isConnected(providerProfile: provider) {
                        Button("Connect to \(provider)…") {
                            edit = Edit(id: provider, host: plan.destination.destinationHost, existing: nil)
                        }
                    } else if connections.profiles.isEmpty {
                        Text("No saved accounts. Select a dataset that requires a key to set up a connection.")
                            .foregroundStyle(.secondary)
                    }
                    ForEach(connections.profiles, id: \.profileId) { profile in
                        account(profile)
                    }
                }
            }
            .formStyle(.grouped)
            .disabled(isTesting)
            if isTesting { ProgressView("Testing access…") }
            if let notice {
                Text(notice).font(.callout).textSelection(.enabled)
            }
            HStack {
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(20).frame(width: 540, height: 510)
        .task {
            await connections.primeOnce(engine: engine)
            impact = Self.openProjects()
            ready = true
        }
        .sheet(item: $edit) { target in
            CatalogConnectSheet(providerProfile: target.id, destinationHost: target.host,
                                replacing: target.existing, engine: engine, connections: connections) {
                notice = "Saved in Keychain. Existing snapshots are unchanged."
            }
        }
        .alert("Test access?", isPresented: Binding(
            get: { testing != nil }, set: { if !$0 { testing = nil } }
        ), presenting: testing) { profile in
            Button("Test Access") { testAccess(profile) }
            Button("Cancel", role: .cancel) {}
        } message: { profile in
            Text("Send the key for “\(profile.profileId)” to \(profile.destinationHost ?? "") for one no-charge access check. No map bounds are sent.")
        }
        .alert("Revoke access on this Mac?", isPresented: Binding(
            get: { revoking != nil }, set: { if !$0 { revoking = nil } }
        ), presenting: revoking) { profile in
            Button("Revoke", role: .destructive) {
                do {
                    try connections.disconnect(profileId: profile.profileId, engine: engine)
                    notice = "Removed this key from the app and Keychain. Revoke it with the provider too if needed."
                } catch { notice = "Could not remove this key. Check Keychain access and try again." }
            }
            Button("Cancel", role: .cancel) {}
        } message: { profile in
            Text("Remove “\(profile.profileId)” from Keychain. Saved snapshots stay usable. In-progress requests may finish.")
        }
    }

    private func account(_ profile: CatalogConnectionProfile) -> some View {
        Section(profile.providerProfile) {
            LabeledContent("Account", value: profile.profileId)
            LabeledContent("Destination", value: profile.destinationHost ?? "No approved public host")
            LabeledContent("Open projects", value: impact[profile.profileId]?.joined(separator: ", ") ?? "None")
            HStack {
                if profile.providerProfile == CatalogOpenTopographyReview.provider {
                    Text("Commercial access disabled").foregroundStyle(.secondary)
                } else {
                    Button("Test Keychain") {
                        do {
                            try connections.test(profile, engine: engine)
                            notice = "Key available for “\(profile.profileId)”. Nothing sent. The provider checks sign-in when you start Add."
                        } catch { notice = "The key is unavailable. Unlock Keychain or replace the key." }
                    }
                    if Self.canTestAccess(profile) {
                        Button("Test Access…") { testing = profile }
                    }
                    Button("Replace Key…") {
                        edit = Edit(id: profile.providerProfile,
                                    host: profile.destinationHost ?? "No approved public host", existing: profile)
                    }
                }
                Spacer()
                Button("Revoke…", role: .destructive) { revoking = profile }
            }
        }
    }

    /// The engine supports only the reviewed loopback fixture for this check.
    /// FIRMS embeds its key in the URL path and requires an explicit Add.
    static func canTestAccess(_ profile: CatalogConnectionProfile) -> Bool {
        profile.providerProfile == "fixture" && profile.destinationHost?.isEmpty == false
    }

    private func testAccess(_ profile: CatalogConnectionProfile) {
        guard Self.canTestAccess(profile), let host = profile.destinationHost else { return }
        let engine = engine
        isTesting = true
        notice = nil
        Task {
            defer { isTesting = false }
            do {
                let verified = try await Task.detached {
                    try engine.testCatalogConnection(profileId: profile.profileId, destinationHost: host)
                }.value
                notice = verified ? "Access verified for “\(profile.profileId)”." :
                    "Access refused. Replace the expired or revoked key."
            } catch { notice = "Access could not be verified. Check the selected destination and try again." }
        }
    }

    private static func openProjects() -> [String: [String]] {
        var projects: [String: [String]] = [:]
        for case let document as MapDocument in NSDocumentController.shared.documents {
            var seen = Set<String>()
            for layer in document.state.layers where layer.source != nil {
                guard let text = try? document.engine.layerSource(layerId: layer.id),
                      let report = try? CatalogJSON.decode(CatalogLayerSourceReport.self, from: text),
                      case .profile(let id) = report.snapshot.credential, seen.insert(id).inserted else { continue }
                projects[id, default: []].append(document.displayName ?? "Untitled")
            }
        }
        return projects
    }
}
