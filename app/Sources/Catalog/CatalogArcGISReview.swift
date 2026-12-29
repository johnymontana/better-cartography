// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import SwiftUI

struct CatalogArcGISItem: Encodable, Sendable {
    let itemId: String
    let owner: String
    let modified: String
    let host: String
    let layerId: UInt32?
    let fields: [String]
}

/// The host displays only the engine's reviewed facts. Portal metadata
/// cannot produce a dataset ID or an Add action.
struct CatalogArcGISReport: Decodable, Sendable {
    struct Layer: Decodable, Sendable {
        let layerId: UInt32
        let server: String
        let objectId: String
        let globalId: String?
        let wkid: UInt32
        let itemId: String?
        let owner: String?
    }
    struct Endpoint: Decodable, Sendable {
        let arcgis: Layer
        let numberMatched: UInt64
        let pageSize: UInt32
        let conformance: [String]
    }
    struct Dataset: Decodable, Sendable {
        let id: String
        let title: String
        let summary: String
        let columns: [CatalogColumn]
        let service: Endpoint
        let unavailable: String?
    }
    let datasets: [Dataset]
    let serviceUrl: String
    let retrievedOn: String
}

@MainActor @Observable
final class CatalogArcGISReview: Identifiable {
    let record: CatalogDirectoryPage.Record
    let host: String
    var layer = "" { didSet { if oldValue != layer { clear() } } }
    var fields = "" { didSet { if oldValue != fields { clear() } } }
    var control: ServiceDescribeControl?
    var report: CatalogArcGISReport?
    var message: String?

    init(record: CatalogDirectoryPage.Record, host: String) {
        self.record = record
        self.host = host
    }

    var request: CatalogArcGISItem? {
        guard layer.isEmpty || UInt32(layer) != nil else { return nil }
        let names = fields.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
        guard names.count <= 128, names.allSatisfy({ !$0.isEmpty }) else { return nil }
        return CatalogArcGISItem(itemId: record.publisherId, owner: record.publisher, modified: record.edition,
                                 host: host, layerId: UInt32(layer), fields: names)
    }

    func clear() {
        control?.cancel()
        control = nil
        report = nil
        message = nil
    }

    func inspect(_ engine: Engine) {
        guard let request, control == nil else { return }
        clear()
        let ticket = ServiceDescribeControl()
        control = ticket
        Task {
            defer { if control === ticket { control = nil } }
            do {
                let verified = try await Task.detached(priority: .userInitiated) {
                    let json = try engine.catalogArcgisInspect(itemJson: CatalogJSON.encodeText(request), control: ticket)
                    return try CatalogJSON.decode(CatalogArcGISReport.self, from: json)
                }.value
                guard control === ticket, !ticket.isCancelled() else { return }
                report = verified
            } catch {
                guard control === ticket, !ticket.isCancelled() else { return }
                message = CatalogText.message(error)
            }
        }
    }
}

@MainActor
struct CatalogArcGISSheet: View {
    let engine: Engine
    @Bindable var review: CatalogArcGISReview
    let select: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Review feature access").font(.title2.bold())
            Text(verbatim: review.record.title).font(.headline)
            Text(verbatim: "\(review.record.publisher) · \(review.record.publisherId)").textSelection(.enabled)
            Text(verbatim: review.record.terms).font(.caption)
            Text("Inspect checks the public item at www.arcgis.com and sends metadata, count and empty queries to \(review.host). No map area or credentials are sent. Check the provider’s costs and terms first.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                TextField("Layer ID if needed", text: $review.layer).frame(width: 145)
                TextField("Fields, separated by commas (all by default)", text: $review.fields)
            }
            .disabled(review.control != nil)
            HStack {
                Button(review.message == nil ? "Inspect Layer" : "Retry Inspection") { review.inspect(engine) }
                    .disabled(review.control != nil || review.request == nil)
                if review.control != nil {
                    ProgressView().controlSize(.small)
                    Button("Stop") { review.clear() }
                }
                if review.request == nil { Text("Use a numeric layer ID and up to 128 field names.").foregroundStyle(.orange) }
            }
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 7) {
                    if let report = review.report, let dataset = report.datasets.first {
                        details(report, dataset)
                    } else if let message = review.message {
                        Text(verbatim: message).foregroundStyle(.orange)
                    } else {
                        Text("Feature access is unverified. A portal title or rendered image cannot confirm it.")
                            .foregroundStyle(.secondary)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            Divider()
            HStack {
                Button("Close") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                if let dataset = review.report?.datasets.first, dataset.unavailable == nil {
                    Button("Review Licence and Area") { select(dataset.id) }
                }
            }
        }
        .padding(22)
        .frame(width: 670, height: 585)
        .onDisappear { review.clear() }
    }

    @ViewBuilder private func details(_ report: CatalogArcGISReport, _ dataset: CatalogArcGISReport.Dataset) -> some View {
        let endpoint = dataset.service
        let layer = endpoint.arcgis
        Text(verbatim: "\(dataset.title) · \(report.retrievedOn)").font(.headline)
        Text(verbatim: report.serviceUrl).textSelection(.enabled)
        Text(verbatim: endpoint.conformance.joined(separator: " · "))
        Text(verbatim: dataset.summary)
        Text("\(endpoint.numberMatched) features in the layer · up to \(endpoint.pageSize) per batch")
        Text(verbatim: "Object ID \(layer.objectId) · Global ID \(layer.globalId ?? "missing, refresh unavailable")")
        if let reason = dataset.unavailable { Text(verbatim: reason).foregroundStyle(.orange) }
        ForEach(dataset.columns, id: \.name) { column in
            Text(verbatim: "\(column.name) · \(column.dataType)\(column.doc.map { " · " + $0 } ?? "")")
                .font(.caption).textSelection(.enabled)
        }
    }
}
