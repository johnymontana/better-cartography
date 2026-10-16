import SwiftUI

/// Connect a provider that needs an API key. The key goes to the Keychain;
/// the plan, logs and the assistant only ever see the profile name.
struct ConnectSheet: View {
    @Bindable var model: ConceptModel
    @State private var key = ""
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let d = Catalog.dataset(model.connectFor)
        let profile = d?.credentialProfile ?? "Provider"
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "key.fill")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.orange.gradient, in: .rect(cornerRadius: 9))
                VStack(alignment: .leading, spacing: 2) {
                    Text("Connect to \(profile)").font(.title3.weight(.semibold))
                    Text(d?.title ?? "").font(.callout).foregroundStyle(.secondary)
                }
            }
            Form {
                SecureField("API key", text: $key)
                LabeledContent("Saved as", value: "Profile “\(profile)” in your Keychain")
                LabeledContent("Sent to", value: "portal.opentopography.org only")
            }
            .formStyle(.grouped)
            .frame(height: 150)
            Label("The key is never shown in the acquisition plan, written to logs or project files, or given to the assistant. Quota and sign-in errors are reported separately.",
                  systemImage: "lock.shield")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Link("Get a free key…", destination: URL(string: "https://opentopography.org")!)
                    .font(.callout)
                Spacer()
                Button("Cancel") { model.connectFor = nil }
                    .keyboardShortcut(.cancelAction)
                Button("Connect") {
                    model.connections.insert(profile)
                    model.connectFor = nil
                    model.flash("Connected to \(profile) · key stored in your Keychain")
                }
                .buttonStyle(.glassProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(key.count < 8 && !model.demoKeyFilled)
            }
        }
        .padding(24)
        .frame(width: 460)
        .onAppear { if model.demoKeyFilled { key = "demo-key-••••••••••" } }
    }
}

/// Preview what a source refresh will change before anything is replaced (CAT-06).
struct RefreshSheet: View {
    @Bindable var model: ConceptModel
    @State private var keepEdits = true
    @State private var labelField = "names.common"

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "arrow.triangle.2.circlepath")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.accentColor.gradient, in: .rect(cornerRadius: 9))
                VStack(alignment: .leading, spacing: 2) {
                    Text("Preview Refresh · Points of Interest").font(.title3.weight(.semibold))
                    Text("Overture Places · \(Overture.release) → 2026-10-15.0 · Map extent")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }

            HStack(spacing: 10) {
                tile("Added", "+2", .green)
                tile("Removed", "−1", .red)
                tile("Changed", "4", .orange)
                tile("Unchanged", "6", .secondary)
            }

            Form {
                Section("Schema") {
                    LabeledContent("names.primary", value: "renamed → names.common")
                    Picker("Label field", selection: $labelField) {
                        Text("names.common").tag("names.common")
                        Text("Keep current labels").tag("keep")
                    }
                }
                Section("Your edits") {
                    LabeledContent("Corvid Bivouac", value: "moved by you · new release moved it too")
                    LabeledContent("Tarn Spring", value: "renamed by you")
                    Picker("When both changed", selection: $keepEdits) {
                        Text("Keep my edits").tag(true)
                        Text("Take new values").tag(false)
                    }
                    .pickerStyle(.segmented)
                }
                Section("Kept as they are") {
                    Label("Symbols, labels, legend entries and layer order", systemImage: "checkmark.circle")
                }
            }
            .formStyle(.grouped)
            .frame(height: 300)

            Label("Downloads ≈ 41 KB from overturemaps-us-west-2. The current snapshot stays in the project, so Undo restores it exactly.",
                  systemImage: "info.circle")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack {
                Spacer()
                Button("Cancel") { model.refreshSource = nil }
                    .keyboardShortcut(.cancelAction)
                Button("Refresh") { model.applyRefresh(keepEdits: keepEdits) }
                    .buttonStyle(.glassProminent)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(24)
        .frame(width: 560)
    }

    private func tile(_ title: String, _ value: String, _ color: Color) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(value).font(.title2.weight(.semibold)).foregroundStyle(color).monospacedDigit()
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.background.secondary, in: .rect(cornerRadius: 10))
    }
}
