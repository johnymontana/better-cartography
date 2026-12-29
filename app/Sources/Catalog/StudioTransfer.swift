// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Frozen offer. Changing even a field and changing it back invalidates
/// the sheet. Only the model holding the reviewed JSON can launch it.
struct StudioTransferOffer: Identifiable {
    let id = UUID()
    let plan: CatalogAcquisitionPlan
    let raster: Bool
    let attributionRequired: Bool?
}

struct StudioTransfer {
    let id: String
    let plan: CatalogAcquisitionPlan
    var record: JobRecord?
    var layerID: String?

    private struct Result: Decodable {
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
    }

    var preventsSubmission: Bool {
        guard let record else { return true }
        return ![.cancelled, .failed, .completed].contains(record.state)
    }

    /// A completed copy stays visible while it belongs to this document.
    /// The acquisition idempotency key remains the engine's plan ID.
    func notice(for request: CatalogAcquisitionPlan, present: Bool) -> String? {
        if record?.state == .unknownEffect { return "Check the map and Activity before trying this source again." }
        if preventsSubmission { return "Already submitted. Follow this transfer in Activity." }
        guard record?.state == .completed else { return nil }
        if request.planId == plan.planId { return "This plan already completed. Review the source in Activity." }
        if present && plan.layerName == request.layerName && plan.release == request.release
            && plan.area.bounds == request.area.bounds && plan.area.footprint == request.area.footprint
            && plan.clip == request.clip && plan.areaRule == request.areaRule && plan.zoom == request.zoom
            && plan.requestedDetail == request.requestedDetail && plan.serviceOptions == request.serviceOptions
            && plan.ogcImagery == request.ogcImagery {
            return "This copy is already in the map. Inspect its source in Activity."
        }
        return nil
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
                Label("Network", systemImage: "network").font(.callout)
            }.padding(16)
            Divider()
            ScrollView {
                Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 10) {
                    GridRow(alignment: .top) {
                        column("Working copy") {
                            Text(plan.layerName).font(.headline)
                            Text(plan.title)
                            Text(CatalogText.release(plan.release))
                            Text(CatalogText.area(plan.area))
                            if let detail = plan.requestedDetail { Text("Requested · \(detail)") }
                            Text(CatalogPlanForm.result(plan, isRaster: offer.raster))
                            Text("Added to this map. Refresh is manual. Undo removes the copy and cannot recall requests.")
                        }
                        column("Provider access") {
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
                            ForEach(plan.licence.restrictions, id: \.self) { Text($0) }
                        }
                        column("Estimated use") {
                            ForEach(CatalogPlanForm.estimateRows(plan), id: \.title) { row in
                                Text("\(Text(row.title).fontWeight(.medium))  \(row.value)")
                            }
                            Text("Provider fees unknown").foregroundStyle(.secondary)
                        }
                    }
                }.font(.callout).padding(16).textSelection(.enabled)
            }
            Divider()
            HStack {
                Text(model.addError ?? (model.isCurrent(offer)
                    ? "Add authorizes this transfer only." : "The plan changed. Review it again."))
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
