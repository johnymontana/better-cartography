// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import UniformTypeIdentifiers
import SwiftUI

struct CatalogCoverReview: Decodable, Sendable {
    struct Entry: Decodable, Sendable, Identifiable {
        let id: Int
        let rgb: UInt32
        let name: String

        init(from decoder: Decoder) throws {
            var fields = try decoder.unkeyedContainer()
            id = try fields.decode(Int.self)
            let hex = try fields.decode(String.self)
            guard hex.count == 7, hex.first == "#", let value = UInt32(hex.dropFirst(), radix: 16) else {
                throw DecodingError.dataCorruptedError(in: fields, debugDescription: "Invalid legend colour")
            }
            rgb = value
            name = try fields.decode(String.self)
        }

        var color: Color {
            Color(.sRGB, red: Double(rgb >> 16) / 255, green: Double((rgb >> 8) & 255) / 255,
                  blue: Double(rgb & 255) / 255, opacity: 1)
        }
    }

    struct Edition: Decodable, Sendable {
        let id, title, method, credit: String
        let classes: [Entry]
    }

    let legend: Edition
    let comparable: Bool?
    let guidance: String
}

@MainActor
struct CatalogLandCoverLegend: View {
    let engine: Engine
    let datasetID: String
    var select: (String) -> Void
    @State private var review: CatalogCoverReview?
    @State private var failure: String?

    private var alternate: String {
        datasetID == "worldcover.map-2021-v200" ? "worldcover.map-2020-v100" : "worldcover.map-2021-v200"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Land cover").font(.headline)
            Picker("Edition", selection: Binding(get: { datasetID }, set: select)) {
                Text("2020 · v100").tag("worldcover.map-2020-v100")
                Text("2021 · v200").tag("worldcover.map-2021-v200")
            }
            .pickerStyle(.segmented)

            if let result = review {
                Label(result.guidance, systemImage: "exclamationmark.triangle")
                    .font(.callout).fixedSize(horizontal: false, vertical: true)
                Text("Preview legend · raw codes").font(.subheadline.weight(.semibold))
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 168), alignment: .leading)], alignment: .leading, spacing: 7) {
                    ForEach(result.legend.classes) { entry in
                        HStack(spacing: 7) {
                            RoundedRectangle(cornerRadius: 3)
                                .fill(entry.color)
                                .overlay(RoundedRectangle(cornerRadius: 3).stroke(.primary.opacity(0.2)))
                                .frame(width: 16, height: 16)
                            Text(String(entry.id)).monospacedDigit().foregroundStyle(.secondary)
                            Text(entry.name).fixedSize(horizontal: false, vertical: true)
                        }.accessibilityElement(children: .combine)
                    }
                }
                Text("Zero means NoData. The map keeps one raw band and uses nearest sampling.")
                    .font(.caption).foregroundStyle(.secondary)
            } else if let failure {
                Text(failure).foregroundStyle(.secondary)
            }
        }
        .task(id: datasetID) {
            review = nil
            failure = nil
            do {
                let text = try engine.catalogLandCover(datasetId: datasetID, compareWith: alternate)
                review = try CatalogJSON.decode(CatalogCoverReview.self, from: text)
            } catch {
                failure = "The legend is unavailable. Check the edition before adding."
            }
        }
    }
}

/// The user identifies the edition. A matching value range does not prove
/// the publisher, collection or observation date.
@MainActor
struct CatalogLocalCoverSheet: View {
    let document: MapDocument
    @Environment(\.dismiss) private var dismiss
    @State private var edition: String
    private let regionalID: String?

    init(document: MapDocument, regionalID: String? = nil) {
        self.document = document
        self.regionalID = regionalID
        _edition = State(initialValue: regionalID ?? "annual-nlcd.conus-2023")
    }
    @State private var result: CatalogCoverReview?
    @State private var file: URL?
    @State private var chip: CatalogCoverChip?
    @State private var confirmPrintTerms = false
    @State private var history: DocumentLifecycleControl?
    @State private var busy = false
    @State private var control: ServiceDescribeControl?
    @State private var failure: String?

    // Match the engine’s reviewed local editions. A link opens only when
    // the user chooses it, independently of checking the selected chip.
    private var printTerms: URL? {
        switch edition {
        case "worldcover.map-2020-v100", "worldcover.map-2021-v200":
            URL(string: "https://creativecommons.org/licenses/by/4.0/")
        case "annual-nlcd.conus-2023":
            URL(string: "https://www.usgs.gov/information-policies-and-instructions/copyrights-and-credits")
        case "corine.clc-2018":
            URL(string: "https://land.copernicus.eu/en/data-policy")
        default: nil
        }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.title = "Choose a single-band GeoTIFF"
        panel.allowedContentTypes = [.tiff]
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let selected = edition
        let engine = document.engine
        let token = ServiceDescribeControl()
        control = token
        history = engine.documentLifecycleControl()
        busy = true
        file = url
        chip = nil
        // Selecting the same path again can stage different bytes.
        confirmPrintTerms = false
        failure = nil
        Task {
            defer { busy = false }
            do {
                let copy = try await Task.detached {
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    return try engine.prepareCoverChip(datasetId: selected, path: url.path, control: token)
                }.value
                guard selected == edition, !token.isCancelled() else { return }
                chip = copy
            } catch { failure = tableErrorMessage(error) }
        }
    }

    private func add() {
        guard let chip, let history, result?.legend.id == edition else { return }
        let confirmed = printTerms != nil && confirmPrintTerms
        var id = ""
        let changed = document.performScopedEngineEdit("Add Land or Water Grid", changesSchema: true,
            expectedHistory: history, onError: { failure = tableErrorMessage($0) }) { engine, admission in
                id = try engine.commitCoverChipNative(
                    admission: admission, chip: chip, confirmPrintTerms: confirmed
                )
                return true
            }
        if changed {
            document.state.selectedLayerIDs = [id]
            dismiss()
        } else {
            self.chip = nil
            confirmPrintTerms = false
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Land or Water Grid").font(.title2)
            if let regionalID {
                Text(regionalID == "deafrica.clear-2023" ? "DE Africa · 2023 clear observation count" : "MapBiomas Brasil · Coleção 11 · 2024")
            } else {
                Picker("Product and band", selection: $edition) {
                    Text("WorldCover 2020 · v100").tag("worldcover.map-2020-v100")
                    Text("WorldCover 2021 · v200").tag("worldcover.map-2021-v200")
                    Text("Annual NLCD · CONUS 2023").tag("annual-nlcd.conus-2023")
                    Text("CORINE 2018 · three-digit codes").tag("corine.clc-2018")
                    Text("JRC 2021 · annual water class").tag("jrc.history-2021")
                    Text("JRC 1984–2021 · occurrence %").tag("jrc.occurrence")
                    Text("JRC 1984–2021 · valid observations").tag("jrc.observations")
                }
                .disabled(busy)
            }
            Text("Choose a local, single-band GeoTIFF up to 96 MiB. Verify the edition and terms yourself. The app checks the grid and raw values.")
                .fixedSize(horizontal: false, vertical: true)
            if let review = result, review.legend.id == edition {
                Text(review.legend.method).font(.headline)
                ScrollView {
                    VStack(alignment: .leading) {
                        ForEach(review.legend.classes) { entry in
                            HStack {
                                RoundedRectangle(cornerRadius: 2).fill(entry.color).frame(width: 16, height: 16)
                                Text(String(entry.id)).monospacedDigit()
                                Text(entry.name)
                            }
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.frame(height: 168)
                Text(review.legend.credit).font(.caption)
                Text(review.guidance).font(.callout).foregroundStyle(.secondary)
            }
            if let printTerms {
                VStack(alignment: .leading, spacing: 6) {
                    Link("Review source terms", destination: printTerms)
                    Toggle("I verified this file’s edition and permission to print with attribution.",
                           isOn: $confirmPrintTerms)
                        .toggleStyle(.checkbox)
                        .disabled(chip == nil || busy)
                    Text("Optional for Add to Map. To print, confirm the terms and include a visible attribution block on the page.")
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if let failure { Text(failure).foregroundStyle(.red) }
            HStack {
                Button("Choose GeoTIFF…", action: choose).disabled(busy || result?.legend.id != edition)
                if busy { ProgressView().controlSize(.small) }
                else if let file { Text(file.lastPathComponent).lineLimit(1).truncationMode(.middle) }
                Spacer()
                Button("Cancel") { control?.cancel(); dismiss() }.keyboardShortcut(.cancelAction)
                Button("Add to Map", action: add).keyboardShortcut(.defaultAction)
                    .disabled(chip == nil || busy || result?.legend.id != edition || document.isLocked)
            }
        }
        .padding(24).frame(width: 560)
        .onDisappear { control?.cancel() }
        .onChange(of: edition) { _, _ in
            chip = nil
            file = nil
            confirmPrintTerms = false
            failure = nil
        }
        .task(id: edition) {
            do {
                let json = try document.engine.catalogLandCover(datasetId: edition, compareWith: nil)
                result = try CatalogJSON.decode(CatalogCoverReview.self, from: json)
            } catch { failure = tableErrorMessage(error) }
        }
    }
}
