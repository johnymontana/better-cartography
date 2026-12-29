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
    var engine: any CatalogConnectionEngine
    var connections: CatalogConnections = .shared
    /// After the key was stored; the caller plans again.
    let onConnected: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var key = ""
    @State private var error: String?

    init(providerProfile: String, destinationHost: String, datasetTitle: String? = nil,
         engine: any CatalogConnectionEngine, connections: CatalogConnections = .shared,
         onConnected: @escaping () -> Void) {
        self.providerProfile = providerProfile; self.destinationHost = destinationHost
        self.datasetTitle = datasetTitle; self.engine = engine; self.connections = connections
        self.onConnected = onConnected
    }

    static func savedAs(_ profile: String) -> String { "Profile “\(profile)” in your Keychain" }
    static func sentTo(_ host: String) -> String { "\(host) only" }
    static let note = "The key is never shown in the acquisition plan, written to logs or project files, or given to the assistant. Quota and sign-in errors are reported separately."

    var body: some View {
        StudioProviderSheet(title: "Connect to \(providerProfile)", symbol: "key",
                            provider: destinationHost, area: "None during setup",
                            sends: "Nothing now. A later authorized request uses this key at \(Self.sentTo(destinationHost)).",
                            estimate: "No transfer now. Provider charges are unknown.",
                            destination: Self.savedAs(providerProfile), error: error) {
            if let datasetTitle { StudioHeading(datasetTitle) }
            Label("Access required", systemImage: "lock").font(.callout.weight(.medium))
            SecureField("API key", text: $key)
                .textFieldStyle(.roundedBorder)
                .accessibilityHint("Saved in your Keychain and sent only to \(destinationHost)")
            Text(Self.note).font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        } actions: {
            Button("Cancel") { close() }.keyboardShortcut(.cancelAction)
            Button("Connect") { connect() }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(!canConnect)
        }
        .onDisappear { key = "" }
    }

    private var canConnect: Bool {
        !key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func connect() {
        guard canConnect else { return }
        do {
            try connections.connect(providerProfile: providerProfile, secret: key, engine: engine)
            key = ""
            onConnected()
            dismiss()
        } catch {
            // The engine's and the Keychain's errors never contain the key.
            self.error = "Could not connect. Check the key and Keychain access."
        }
    }

    private func close() {
        key = ""
        dismiss()
    }
}
