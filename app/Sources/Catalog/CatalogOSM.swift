// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

struct CatalogOSMReview: Decodable, Sendable {
    struct Region: Decodable, Sendable, Identifiable {
        let id, name: String
        let parent: String?
        let geopackage: Bool
    }

    let totalRegions: Int
    let cachedOn: String
    let region: Region?
    let children: [Region]
    let datasetId, snapshot, sha256: String?
    let wholeFileBytes: UInt64?
    let bounds: CatalogGeographicBounds?
    let footprint: [[Double]]?
    let coverage, members, terms, format: String
    let blocker: String?

    struct Request: Encodable, Sendable {
        var region: String?
        var preset = "trails"
        var area: CatalogGeographicBounds?
        var budgetBytes: UInt64?
    }

    static func read(engine: Engine, request: Request) async throws -> Self {
        let json = try CatalogJSON.encodeText(request)
        let text = try await Task.detached { try engine.catalogOsm(requestJson: json) }.value
        return try CatalogJSON.decode(Self.self, from: text)
    }
}

@MainActor
struct CatalogOSMChooser: View {
    @Bindable var model: CatalogSearchModel
    @State private var browsing = false
    @State private var preset = "trails"
    @State private var failure: String?
    @State private var preparing = false

    var body: some View {
        VStack(alignment: .leading, spacing: 9) {
            Button("Browse Geofabrik regions…") { browsing = true }
            Divider()
            Picker("Local files", selection: $preset) {
                Text("Trails").tag("trails")
                Text("Streets").tag("streets")
                Text("Water").tag("water")
            }
            .disabled(preparing)
            Button(preparing ? "Reviewing snapshots…" : "Choose local PBF files…") { choose() }
                .disabled(preparing)
            Text("Up to four snapshots, 64 MiB total. Select overlapping extracts together.")
                .font(.caption).foregroundStyle(.secondary)
            if let failure { Text(failure).foregroundStyle(.orange) }
        }
        .sheet(isPresented: $browsing) { CatalogOSMBrowser(model: model) }
    }

    private func choose() {
        let picker = NSOpenPanel()
        picker.allowsMultipleSelection = true
        picker.canChooseDirectories = false
        picker.message = "Choose one to four OpenStreetMap PBF snapshots."
        guard picker.runModal() == .OK, !picker.urls.isEmpty else { return }
        let consent = NSAlert()
        consent.messageText = "Review local OpenStreetMap files"
        consent.informativeText = "Confirm these snapshots are OpenStreetMap data licensed under ODbL 1.0. Give credit on published maps and review share-alike before distributing an edited database. Only Add to Map creates a layer."
        consent.addButton(withTitle: "Confirm ODbL and Review")
        consent.addButton(withTitle: "Cancel")
        guard consent.runModal() == .alertFirstButtonReturn else { return }
        let engine = model.document.engine, paths = picker.urls.map(\.path), choice = preset
        let owner = engine.documentId()
        preparing = true
        failure = nil
        model.select(nil)
        Task {
            defer { preparing = false }
            do {
                let text = try await Task.detached {
                    try engine.catalogOsmFiles(paths: paths, preset: choice, confirmOdbl: true)
                }.value
                guard engine.documentId() == owner, model.collection == .openStreetMap,
                      model.selectedDatasetId == nil else { return }
                let descriptor = try CatalogJSON.decode(CatalogDatasetDescriptor.self, from: text)
                model.select(descriptor.id)
            } catch { failure = CatalogText.message(error) }
        }
    }
}

@MainActor
private struct CatalogOSMBrowser: View {
    @Bindable var model: CatalogSearchModel
    @Environment(\.dismiss) private var dismiss
    @State private var region: String?
    @State private var review: CatalogOSMReview?
    @State private var failure: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                if let current = review?.region {
                    Button("Up") { region = current.parent }
                }
                Text(review?.region?.name ?? "Geofabrik regions").font(.headline)
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            if let review {
                Text("\(review.totalRegions) cached regions · \(review.cachedOn)").foregroundStyle(.secondary)
                if let blocker = review.blocker { Text(blocker).font(.callout) }
                if let bytes = review.wholeFileBytes, let bounds = review.bounds {
                    Text("\(bytes.formatted()) bytes · \(review.snapshot ?? "Unknown edition")")
                    Text(CatalogText.bounds(bounds))
                    HStack {
                        ForEach(["trails", "streets", "water"], id: \.self) { preset in
                            Button(preset.capitalized) {
                                model.select("osm.liechtenstein-" + preset)
                                model.chooseArea(.typedBounds(bounds: bounds))
                                dismiss()
                            }
                        }
                    }
                }
                List(review.children) { child in
                    Button { region = child.id } label: {
                        HStack {
                            Text(child.name)
                            Spacer()
                            Text(child.geopackage ? "PBF · GeoPackage" : "PBF").foregroundStyle(.secondary)
                            Image(systemName: "chevron.right")
                        }.contentShape(Rectangle())
                    }.buttonStyle(.plain)
                }
                Text(review.format).font(.caption)
            }
            if let failure { Text(failure).foregroundStyle(.orange) }
        }
        .padding(18).frame(width: 510, height: 480)
        .task(id: region) {
            do {
                let result = try await CatalogOSMReview.read(engine: model.document.engine, request: .init(region: region))
                if !Task.isCancelled { review = result; failure = nil }
            } catch { if !Task.isCancelled { failure = CatalogText.message(error) } }
        }
    }
}

@MainActor
struct CatalogOSMSection: View {
    @Bindable var model: CatalogSearchModel
    let descriptor: CatalogDatasetDescriptor
    @State private var report: CatalogOSMReview?
    @State private var error: String?

    var body: some View {
        GroupBox("OpenStreetMap · PBF snapshot") {
            VStack(alignment: .leading, spacing: 8) {
                if descriptor.providerId == "osm", let report,
                   let bytes = report.wholeFileBytes, let bounds = report.bounds {
                    HStack(alignment: .top, spacing: 12) {
                        footprint(report.footprint ?? [], bounds: bounds)
                        VStack(alignment: .leading, spacing: 5) {
                            Text("Whole region · \(bytes.formatted()) bytes").font(.headline)
                            Text(report.snapshot ?? "Date unknown")
                            Text(CatalogText.bounds(bounds)).font(.caption)
                            Button("Use regional extent") { model.chooseArea(.typedBounds(bounds: bounds)) }
                        }
                    }
                    Text(report.coverage).font(.callout)
                    Text(report.members).foregroundStyle(.secondary)
                    Text(report.terms).font(.caption)
                    if !model.isPlanning, let plan = model.plan, plan.datasetId == descriptor.id, plan.acquirable {
                        Toggle("Download the whole Liechtenstein file when I choose Add to Map", isOn: Binding(
                            get: { model.confirmedOSMPlan == plan.planId },
                            set: { model.confirmedOSMPlan = $0 ? plan.planId : nil }
                        ))
                    }
                } else if descriptor.providerId == "osm-local" {
                    Text(descriptor.summary)
                    Text(descriptor.release.note ?? "").font(.callout)
                    if case .bounds(let bounds) = descriptor.coverage {
                        Button("Use selected file extent") { model.chooseArea(.typedBounds(bounds: bounds)) }
                    }
                } else if let error {
                    Text(error).foregroundStyle(.orange)
                } else {
                    ProgressView("Reading cached footprint")
                }
                DisclosureGroup("File identity and storage") {
                    Text(descriptor.estimateBasis)
                    ForEach(Array(descriptor.pinnedAssets.enumerated()), id: \.offset) { _, asset in
                        Text(asset.sha256 ?? "No checksum").font(.caption.monospaced()).textSelection(.enabled)
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        .task(id: model.plan?.planId) {
            guard descriptor.providerId == "osm" else { return }
            let preset = String(descriptor.product.dropFirst("liechtenstein-".count))
            do {
                let result = try await CatalogOSMReview.read(engine: model.document.engine,
                    request: .init(region: "liechtenstein", preset: preset, area: model.plan?.area.bounds))
                if !Task.isCancelled { report = result; error = nil }
            } catch {
                if !Task.isCancelled { report = nil; self.error = CatalogText.message(error) }
            }
        }
    }

    private func footprint(_ ring: [[Double]], bounds: CatalogGeographicBounds) -> some View {
        Canvas { context, size in
            let width = bounds.east - bounds.west, height = bounds.north - bounds.south
            let scale = min(size.width / width, size.height / height)
            var path = Path()
            for (i, point) in ring.enumerated() where point.count == 2 {
                let xy = CGPoint(x: size.width / 2 + (point[0] - bounds.west - width / 2) * scale,
                                 y: size.height / 2 + (bounds.north - point[1] - height / 2) * scale)
                if i == 0 { path.move(to: xy) } else { path.addLine(to: xy) }
            }
            path.closeSubpath()
            context.fill(path, with: .color(.accentColor.opacity(0.18)))
            context.stroke(path, with: .color(.accentColor), lineWidth: 1.5)
        }
        .frame(width: 72, height: 95).padding(4)
        .accessibilityLabel("Cached regional footprint")
    }
}
