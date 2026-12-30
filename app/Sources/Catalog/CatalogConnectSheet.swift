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
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "key.fill")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.orange.gradient, in: .rect(cornerRadius: 9))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(replacing == nil ? "Connect to \(providerProfile)" : "Replace key for \(providerProfile)").font(.title3.weight(.semibold))
                    if let datasetTitle {
                        Text(datasetTitle).font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            Form {
                if paid {
                    if replacing == nil {
                        TextField("Payer profile", text: $account, prompt: Text("e.g. survey-team"))
                        Text("Use a local name with lowercase letters, digits, _ or -. It appears in your project. Keep account numbers and keys out of it.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    SecureField("Access key ID", text: $accessId)
                    SecureField("Secret access key", text: $key)
                    SecureField("Session token", text: $sessionToken, prompt: Text("For temporary keys"))
                    Text("AWS Requester Pays charges this account for S3 requests and transfer after you approve Add. Connecting sends no request.")
                        .font(.callout).fixedSize(horizontal: false, vertical: true)
                } else {
                    SecureField(providerProfile == CatalogFirmsReport.provider ? "FIRMS MAP_KEY" : "API key", text: $key)
                        .accessibilityHint("Saved in your Keychain and sent only to \(destinationHost)")
                }
                LabeledContent("Saved as", value: Self.savedAs(profileID))
                LabeledContent(paid ? "Signs requests to" : "Sent to", value: Self.sentTo(destinationHost))
                LabeledContent("Purpose", value: paid ? "Acquire a snapshot · approval required" : "Acquire a snapshot · no charges")
            }
            .formStyle(.grouped)
            .frame(height: paid ? 386 : 184)
            Label(Self.note, systemImage: "lock.shield")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if let error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Spacer()
                Button("Cancel") { close() }
                    .keyboardShortcut(.cancelAction)
                Button(replacing == nil ? "Connect" : "Replace Key") { connect() }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!ready || key.isEmpty || profileID.isEmpty || (paid && accessId.isEmpty))
            }
        }
        .padding(24)
        .frame(width: 460)
        .task {
            await connections.primeOnce(engine: engine)
            ready = true
        }
        .onDisappear { clearKeys() }
    }

    private func connect() {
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
            // The engine's and the Keychain's errors never contain the key.
            self.error = CatalogText.message(error)
        }
    }

    private func close() {
        clearKeys()
        dismiss()
    }
}
