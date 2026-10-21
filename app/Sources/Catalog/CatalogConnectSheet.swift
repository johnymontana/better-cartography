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
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "key.fill")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.orange.gradient, in: .rect(cornerRadius: 9))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Connect to \(providerProfile)").font(.title3.weight(.semibold))
                    if let datasetTitle {
                        Text(datasetTitle).font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            Form {
                SecureField("API key", text: $key)
                    .accessibilityHint("Saved in your Keychain and sent only to \(destinationHost)")
                LabeledContent("Saved as", value: Self.savedAs(providerProfile))
                LabeledContent("Sent to", value: Self.sentTo(destinationHost))
            }
            .formStyle(.grouped)
            .frame(height: 150)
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
                Button("Connect") { connect() }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(key.isEmpty)
            }
        }
        .padding(24)
        .frame(width: 460)
        .onDisappear { key = "" }
    }

    private func connect() {
        do {
            try connections.connect(providerProfile: providerProfile, secret: key, engine: engine)
            key = ""
            onConnected()
            dismiss()
        } catch {
            // The engine's and the Keychain's errors never contain the key.
            self.error = CatalogText.message(error)
        }
    }

    private func close() {
        key = ""
        dismiss()
    }
}
