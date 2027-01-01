// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

extension CatalogAcquisitionPlan {
    var transferSource: NetworkJobPresentation.Source {
        providerId == "osm-local" ? .localFiles : (usesBundledSolent ? .bundled : .network)
    }
}

/// Frozen offer. Changing even a field and changing it back invalidates
/// the sheet. Only the model holding the reviewed JSON can launch it.
struct StudioTransferOffer: Identifiable {
    let id = UUID()
    let plan: CatalogAcquisitionPlan
    let raster: Bool
    let attributionRequired: Bool?
    let fees: String?

    var live: Bool { plan.result == "live_service_link" }

    var effects: String {
        if plan.transferSource != .network { return "Adds a copy from this Mac. Undo removes the copy." }
        return live ? "Links this map to the service. Viewing the map sends further image requests that can reveal your area. Undo cannot recall requests."
             : "Adds a copy to this map. Refresh is manual. Undo removes the copy and cannot recall requests."
    }

    var consent: String {
        if plan.transferSource != .network { return "Add imports this copy without a network request." }
        return live ? "Add authorizes requests as you view the map." : "Add authorizes this transfer only."
    }
}

struct StudioTransfer {
    let id: String
    let offer: StudioTransferOffer
    var plan: CatalogAcquisitionPlan { offer.plan }
    var record: JobRecord?
    var layerID: String?
    var complete = false

    struct Result: Decodable {
        let layerId: String
        let snapshot: CatalogSourceSnapshot
    }

    mutating func accept(_ update: JobRecord) {
        guard update.id == id, update.operationId == NetworkJobPresentation.operationID else { return }
        record = update
        guard update.state == .completed, let text = update.resultJson,
              let result = try? CatalogJSON.decode(Result.self, from: text),
              result.snapshot.datasetId == plan.datasetId,
              result.snapshot.planId == plan.planId else { return }
        layerID = result.layerId
        complete = result.snapshot.completeness == .complete
    }

    var preventsSubmission: Bool {
        guard let record else { return true }
        return ![.cancelled, .failed, .completed].contains(record.state)
    }

    /// A completed copy stays visible while it belongs to this document.
    /// The acquisition idempotency key remains the engine's plan ID.
    func notice(for request: CatalogAcquisitionPlan) -> String? {
        if record?.state == .unknownEffect { return "Check the map and Activity before trying this source again." }
        if preventsSubmission { return "Already submitted. Follow this transfer in Activity." }
        guard record?.state == .completed else { return nil }
        if request.planId == plan.planId { return "This plan already completed. Review the source in Activity." }
        return nil
    }

    static func sameCopy(_ plan: CatalogAcquisitionPlan, _ request: CatalogAcquisitionPlan) -> Bool {
        plan.datasetId == request.datasetId && plan.providerId == request.providerId
            && plan.result == request.result && plan.layerName == request.layerName && plan.release == request.release
            && plan.area.bounds == request.area.bounds && plan.area.footprint == request.area.footprint
            && plan.clip == request.clip && plan.areaRule == request.areaRule && plan.zoom == request.zoom
            && plan.requestedDetail == request.requestedDetail && plan.serviceOptions == request.serviceOptions
            && plan.ogcImagery == request.ogcImagery
    }
}

struct StudioTransferSheet: View {
    @Bindable var model: CatalogSearchModel
    let offer: StudioTransferOffer
    @Environment(\.dismiss) private var dismiss
    @AccessibilityFocusState private var heading: Bool
    @FocusState private var titleFocused: Bool

    var body: some View {
        let plan = offer.plan
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                StudioHeading("Review Transfer", isTarget: true)
                    .focusable().focused($titleFocused).accessibilityFocused($heading)
                Spacer()
                Label(plan.transferSource.rawValue, systemImage: plan.transferSource == .network ? "network" : "doc")
                    .font(.callout)
            }.padding(16)
            Divider()
            ScrollView {
                Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 10) {
                    GridRow(alignment: .top) {
                        column(offer.live ? "Live service" : "Working copy") {
                            Text(plan.layerName).font(.headline)
                            Text(plan.title)
                            Text(CatalogText.release(plan.release))
                            Text(CatalogText.area(plan.area))
                            if let detail = plan.requestedDetail { Text("Requested · \(detail)") }
                            Text(CatalogPlanForm.result(plan, isRaster: offer.raster))
                            Text(offer.effects)
                            if plan.ogcImagery?.keepPartial == true {
                                Label("Keep partial coverage if tiles are missing", systemImage: "exclamationmark.triangle")
                            }
                        }
                        column(plan.transferSource == .network ? "Provider access" : "Local access") {
                            ForEach(CatalogPlanForm.networkRows(plan), id: \.title) { row in
                                Text("\(Text(row.title).fontWeight(.medium))  \(row.value)")
                            }
                            Text(CatalogPlanForm.networkNote(plan)).foregroundStyle(.secondary)
                        }
                    }
                    Divider()
                    GridRow(alignment: .top) {
                        column("Licence and credit") {
                            Text(CatalogText.licence(plan.licence))
                            if let credit = plan.attribution { Text(credit) }
                            else if offer.attributionRequired == true { Text("Credit required · consult provider terms") }
                            if let notice = plan.rights?.notice { Text(notice) }
                            if plan.providerId == "hydrosheds", let note = plan.licence.note { Text(note) }
                            ForEach(plan.licence.restrictions, id: \.self) { Text($0) }
                        }
                        column("Estimated use") {
                            ForEach(CatalogPlanForm.estimateRows(plan), id: \.title) { row in
                                Text("\(Text(row.title).fontWeight(.medium))  \(row.value)")
                            }
                            if plan.transferSource == .network {
                                Text("Provider fees · \(offer.fees ?? "Unknown")").foregroundStyle(.secondary)
                            }
                        }
                    }
                }.font(.callout).padding(16).textSelection(.enabled)
            }
            Divider()
            HStack {
                Text(model.addError ?? (model.isCurrent(offer)
                    ? offer.consent : "The plan changed. Review it again."))
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Add to Map") {
                    if model.confirm(offer) != nil { dismiss() }
                }.buttonStyle(.borderedProminent).disabled(!model.isCurrent(offer))
            }.padding(16)
        }
        .frame(width: 704, height: 416)
        .onAppear { titleFocused = true; heading = true }
    }

    private func column<Body: View>(_ title: String, @ViewBuilder content: () -> Body) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            StudioHeading(title)
            content()
        }.frame(maxWidth: .infinity, alignment: .leading).fixedSize(horizontal: false, vertical: true)
            .gridColumnAlignment(.leading)
    }
}
