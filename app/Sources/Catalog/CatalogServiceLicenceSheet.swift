// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Record Licence (#349, `catalog.service_licence.set`, host-only): the
/// licence the user read in a connected service's terms, for one of its
/// datasets. Board 15's connection-sheet layout (header, form, note,
/// Cancel / Record), as `CatalogServiceSheet` and `CatalogConnectSheet`.
/// Only the user's entry clears the "licence to check" blocker; the
/// assistant cannot. The engine validates and owns every value; this sheet
/// sends nothing over the network.
@MainActor
struct CatalogServiceLicenceSheet: View {
    let datasetTitle: String
    let destinationHost: String
    let releaseId: String
    /// The service's own words, when it advertised any.
    var advertised: String?
    /// A WMS/WMTS dataset (#348): the sheet asks whether the terms permit
    /// storing copies of its images.
    var offersStorage = false
    /// Only for a live STAC service. Storing ranges is separate from
    /// recording attribution and from permission to publish.
    var offersRangeStorage = false
    /// Records the entry; returns the engine's refusal, or `nil` when it
    /// was recorded.
    let record: (_ name: String, _ attribution: String, _ url: String?, _ permitsStorage: Bool, _ publication: CatalogPublicationReview) async -> String?
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var attribution = ""
    @State private var url = ""
    @State private var permitsStorage = false
    @State private var printing: Bool?
    @State private var embedding: Bool?
    @State private var redistribution: Bool?
    @State private var recording = false
    @State private var error: String?

    static let note = "Record the licence as the service's terms state it. It is kept with this window's catalog, shown on the plan as entered by you, and the attribution is credited on the map. The assistant cannot record a licence."

    static func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    var canRecord: Bool { !Self.trimmed(name).isEmpty && !Self.trimmed(attribution).isEmpty && !recording }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: "checkmark.seal")
                    .font(.system(size: 20, weight: .semibold))
                    .foregroundStyle(.white)
                    .frame(width: 40, height: 40)
                    .background(Color.accentColor.gradient, in: .rect(cornerRadius: 9))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Record Licence").font(.title3.weight(.semibold))
                    Text("\(datasetTitle) · \(destinationHost)").font(.callout).foregroundStyle(.secondary)
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            if let advertised {
                Text("Terms advertised: \(advertised)")
                    .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Form {
                LabeledContent("Edition", value: releaseId)
                TextField("Licence", text: $name, prompt: Text("CC-BY-4.0"))
                    .accessibilityHint("The licence's name, as the service's terms give it")
                TextField("Attribution", text: $attribution, prompt: Text("© Example Agency"))
                    .accessibilityHint("The credit a map must show")
                TextField("Terms URL", text: $url, prompt: Text("Optional, https://…"))
                    .accessibilityHint("Where the terms are published; optional")
                if offersRangeStorage {
                    Toggle("Terms permit saving ranges for Resume", isOn: $permitsStorage)
                        .accessibilityHint("Leave off to discard interrupted imagery downloads.")
                } else if offersStorage {
                    Toggle("Terms permit storing copies", isOn: $permitsStorage)
                        .accessibilityHint("Only when the service's terms say stored copies are allowed; otherwise the layer stays a live link")
                }
                permission("Printing", $printing)
                permission("Embedding", $embedding)
                permission("Redistribution", $redistribution)
                Text("Record only after verifying viewing and processing for this working copy. Unknown uses stay unavailable for export.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            .formStyle(.grouped)
            .frame(height: (offersStorage || offersRangeStorage) ? 390 : 350)
            Label(Self.note, systemImage: "info.circle")
                .font(.caption).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if let error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                if recording { ProgressView().controlSize(.small) }
                Spacer()
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Record") { submit() }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canRecord)
            }
        }
        .padding(24)
        .frame(width: 480)
    }

    private func permission(_ label: String, _ selection: Binding<Bool?>) -> some View {
        Picker(label, selection: selection) {
            Text("Unknown").tag(nil as Bool?)
            Text("Permitted").tag(true as Bool?)
            Text("Prohibited").tag(false as Bool?)
        }
    }

    private func submit() {
        guard canRecord else { return }
        let link = Self.trimmed(url)
        recording = true; error = nil
        Task { @MainActor in
            let refusal = await record(Self.trimmed(name), Self.trimmed(attribution), link.isEmpty ? nil : link,
                                       (offersStorage || offersRangeStorage) && permitsStorage,
                                       CatalogPublicationReview(releaseId: releaseId, printing: printing,
                                                                embedding: embedding, redistribution: redistribution))
            recording = false
            if let refusal { error = refusal } else { dismiss() }
        }
    }
}
