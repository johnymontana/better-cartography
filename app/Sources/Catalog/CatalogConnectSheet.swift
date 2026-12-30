// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Connect a provider that needs a key (#338, board 15; ported from the
/// concept's ConnectSheet, design/native-v0.2 CatalogSheets.swift): a secure
/// field, saved as a Keychain profile, sent only to the provider's host.
/// The field lives only while the sheet does, is cleared when it closes and
/// is never logged, printed or put in observable state.
@MainActor
struct CatalogConnectSheet: View {
    let providerProfile: String
    let destinationHost: String
    var datasetTitle: String?
    var replacing: CatalogConnectionProfile?
    var engine: any CatalogConnectionEngine
    var connections: CatalogConnections = .shared
    /// After the key was stored; the caller plans again.
    let onConnected: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var key = ""
    @State private var accessId = ""
    @State private var sessionToken = ""
    @State private var account = ""
    private var paid: Bool { Self.requiresPayerApproval(providerProfile) }

    static func requiresPayerApproval(_ provider: String) -> Bool {
        provider == CatalogStac.landsatProfile || provider == CatalogAerialSurvey.providerProfile
    }

    private var profileID: String {
        replacing?.profileId ?? (paid ? account : providerProfile)
    }

    private func clearKeys() {
        key = ""
        accessId = ""
        sessionToken = ""
    }
    @State private var error: String?
    @State private var ready = false

    init(providerProfile: String, destinationHost: String, datasetTitle: String? = nil,
         replacing: CatalogConnectionProfile? = nil, engine: any CatalogConnectionEngine, connections: CatalogConnections = .shared,
         onConnected: @escaping () -> Void) {
        self.providerProfile = providerProfile; self.destinationHost = destinationHost
        self.datasetTitle = datasetTitle; self.engine = engine; self.connections = connections
        self.replacing = replacing; self.onConnected = onConnected
    }

    static func savedAs(_ profile: String) -> String { "Profile “\(profile)” in your Keychain" }
    static func sentTo(_ host: String) -> String { "\(host) only" }
    static let note = "The key is never shown in the acquisition plan, written to logs or project files, or given to the assistant. Quota and sign-in errors are reported separately."

    var body: some View {
        StudioProviderSheet(title: replacing == nil ? "Connect to \(providerProfile)" : "Replace key for \(providerProfile)", symbol: "key",
                            provider: destinationHost, area: "None during setup",
                            sends: paid ? "Nothing now. After approval, signs requests to \(Self.sentTo(destinationHost))."
                                : "Nothing now. A later authorized request uses this key at \(Self.sentTo(destinationHost)).",
                            estimate: paid ? "AWS Requester Pays charges the selected account for S3 requests and transfer after approval."
                                : "No transfer now. Provider charges are unknown.",
                            destination: profileID.isEmpty ? "Name a Keychain profile" : Self.savedAs(profileID), error: error) {
            if let datasetTitle { StudioHeading(datasetTitle) }
            Label("Access required", systemImage: "lock").font(.callout.weight(.medium))
            if paid {
                if replacing == nil {
                    TextField("Payer profile", text: $account, prompt: Text("e.g. survey-team"))
                    Text("Use 1–64 lowercase letters, digits, _ or -. Start with a letter or digit. This name appears in your project. Keep keys and account numbers out of it.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                SecureField("Access key ID", text: $accessId)
                SecureField("Secret access key", text: $key)
                SecureField("Session token", text: $sessionToken, prompt: Text("For temporary keys"))
            } else {
                SecureField(providerProfile == CatalogFirmsReport.provider ? "FIRMS MAP_KEY" : "API key", text: $key)
                    .accessibilityHint("Saved in your Keychain and sent only to \(destinationHost)")
            }
            Text(Self.note).font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        } actions: {
            Button("Cancel") { close() }.keyboardShortcut(.cancelAction)
            Button(replacing == nil ? "Connect" : "Replace Key") { connect() }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(!canConnect)
        }
        .task {
            await connections.primeOnce(engine: engine)
            ready = true
        }
        .onDisappear { clearKeys() }
    }

    private var canConnect: Bool {
        ready && !key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && profileID.wholeMatch(of: #/[a-z0-9][a-z0-9_-]{0,63}/#) != nil
            && (!paid || !accessId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    private func connect() {
        guard canConnect else { return }
        if providerProfile == CatalogFirmsReport.provider, !CatalogFirmsReport.validKey(key) {
            error = "Enter your 32-character NASA FIRMS MAP_KEY."
            return
        }
        do {
            let destination = replacing == nil ? destinationHost : replacing?.destinationHost
            let value = paid ? [accessId, key, sessionToken].filter { !$0.isEmpty }.joined(separator: ":") : key
            if paid && replacing == nil && connections.profiles.contains(where: { $0.profileId == profileID }) {
                error = "Choose a different profile name or use Replace Key in Connections."
                return
            }
            try connections.connect(providerProfile: providerProfile, profileId: profileID,
                                    destinationHost: destination, secret: value, engine: engine)
            clearKeys()
            onConnected()
            dismiss()
        } catch {
            self.error = "Could not connect. Check the profile name, key and Keychain access."
        }
    }

    private func close() {
        clearKeys()
        dismiss()
    }
}
