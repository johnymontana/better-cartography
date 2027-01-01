// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct CatalogNaturalEarthEdition: Codable, Equatable, Sendable {
    let theme: String
    let scaleMillions: Int
    let version: String
    let boundary: String?
}

struct CatalogNaturalEarthRequest: Codable, Hashable, Sendable {
    var theme: String
    var groundWidthKm: Double
    var printWidthMm: Double
    var scaleMillions: Int?
    var boundary: String?
}

struct CatalogNaturalEarthComparison: Codable, Equatable, Sendable {
    struct Choice: Codable, Equatable, Sendable, Identifiable {
        var scaleMillions: Int
        var datasetId: String?
        var edition: String?
        var bytes: UInt64?
        var unavailable: String?
        var packId: String?
        var id: Int { scaleMillions }
    }

    var intendedDenominator: UInt64
    var recommendedMillions: Int
    var selectedMillions: Int
    var boundary: String?
    var rationale: String
    var choices: [Choice]
    var selected: Choice? { choices.first { $0.scaleMillions == selectedMillions } }

    static func read(_ engine: Engine, _ request: CatalogNaturalEarthRequest) throws -> Self {
        let reply = try engine.catalogNaturalEarthCompare(requestJson: CatalogJSON.encodeText(request))
        return try CatalogJSON.decode(Self.self, from: reply)
    }
}

struct CatalogNaturalEarthIntent: Equatable, Sendable {
    var theme = "rivers"
    var groundKm = 40_075.0
    var paperMm = 350.0
    var boundary: String?
    func request(for edition: CatalogNaturalEarthEdition) -> CatalogNaturalEarthRequest {
        .init(theme: theme, groundWidthKm: groundKm, printWidthMm: paperMm,
              scaleMillions: edition.scaleMillions, boundary: boundary)
    }
}

/// Board 04. Comparison is an offline read. Only choosing a row changes
/// the selected edition, which the usual Add to Map bar plans and reviews.
@MainActor
struct CatalogNaturalEarthView: View {
    @Bindable var model: CatalogSearchModel
    let edition: CatalogNaturalEarthEdition
    @State private var result: CatalogNaturalEarthComparison?
    @State private var error: String?
    @State private var reviewed: CatalogNaturalEarthRequest?
    @State private var showPack = false
    private var request: CatalogNaturalEarthRequest { model.earth.request(for: edition) }

    var body: some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                Picker("Theme", selection: $model.earth.theme) {
                    Text("Countries & borders").tag("boundaries")
                    Text("Places").tag("places")
                    Text("Roads").tag("roads")
                    Text("Rail").tag("rail")
                    Text("Coastline").tag("coastline")
                    Text("Rivers").tag("rivers")
                    Text("Lakes").tag("lakes")
                    Text("Land").tag("land")
                    Text("Ocean").tag("ocean")
                    Text("Physical labels").tag("physical_labels")
                    Text("Shaded relief").tag("shaded_relief")
                }
                Picker("Boundary policy", selection: $model.earth.boundary) {
                    Text("No political boundaries").tag(String?.none)
                    Text("Natural Earth de facto").tag(Optional("de_facto"))
                    Text("ISO viewpoint").tag(Optional("iso"))
                    Text("United Kingdom viewpoint").tag(Optional("united_kingdom"))
                }
                .help("Applies to countries and to the world pack. Other themes are physical or cultural layers.")
                HStack {
                    Button("World sheet") { model.earth.groundKm = 40_075; model.earth.paperMm = 350 }
                    Button("Regional inset") { model.earth.groundKm = 1500; model.earth.paperMm = 150 }
                }
                Grid(alignment: .leading) {
                    GridRow {
                        Text("Ground width")
                        TextField("Kilometres", value: $model.earth.groundKm, format: .number)
                            .frame(maxWidth: 110).accessibilityLabel("Ground width in kilometres")
                        Text("km")
                    }
                    GridRow {
                        Text("Print width")
                        TextField("Millimetres", value: $model.earth.paperMm, format: .number)
                            .frame(maxWidth: 110).accessibilityLabel("Print width in millimetres")
                        Text("mm")
                    }
                }
                if reviewed == request, let result {
                    Text(result.rationale).font(.callout).fixedSize(horizontal: false, vertical: true)
                    ForEach(result.choices) { row in
                        choice(row, suggested: row.scaleMillions == result.recommendedMillions)
                    }
                    if let reason = model.earthReviewReason {
                        Text(reason).foregroundStyle(.secondary)
                    }
                    Divider()
                    if let pack = result.selected?.packId {
                        DisclosureGroup("Offline world pack · 1:\(result.selectedMillions)M", isExpanded: $showPack) {
                            if showPack { NaturalEarthPack(model: model, packId: pack).id(pack) }
                        }
                    } else {
                        Text("No world pack at this scale with the chosen boundary policy.")
                    }
                    Text("Each verified file is cached for reuse across documents. Prepare Offline on a layer to include its source in the saved package.")
                        .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else if reviewed == request, let error {
                    Text(error).foregroundStyle(.orange)
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .controlSize(.small).font(.caption).padding(6)
            .frame(maxWidth: .infinity, alignment: .leading)
        } label: {
            Label("Natural Earth · Compare scales", systemImage: "globe.europe.africa")
        }
        .task(id: request) {
            let input = request
            let engine = model.document.engine
            let answer = await Task.detached { Result { try CatalogNaturalEarthComparison.read(engine, input) } }.value
            guard !Task.isCancelled, input == request else { return }
            reviewed = input
            switch answer {
            case .success(let comparison): result = comparison; error = nil
            case .failure(let failure): result = nil; error = CatalogText.message(failure)
            }
        }
    }

    private func choice(_ row: CatalogNaturalEarthComparison.Choice, suggested: Bool) -> some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: 2) {
                Text("1:\(row.scaleMillions)M" + (suggested ? " · Suggested" : "")).font(.callout.weight(.medium))
                if let unavailable = row.unavailable {
                    Text(unavailable).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else if let version = row.edition, let bytes = row.bytes {
                    Text("Edition \(version) · \(CatalogText.bytes(bytes))").foregroundStyle(.secondary)
                }
            }
            Spacer()
            if let id = row.datasetId, row.unavailable == nil {
                if id == model.selectedDatasetId {
                    Label("Selected", systemImage: "checkmark.circle.fill").foregroundStyle(Color.accentColor)
                } else {
                    Button("Choose") { model.select(id) }
                        .accessibilityLabel("Choose 1:\(row.scaleMillions) million")
                }
            }
        }
    }
}

/// A separate whole-world plan. Its five exact plans, including public
/// destinations, are visible before the user authorizes any transfer.
@MainActor
private struct NaturalEarthPack: View {
    let model: CatalogSearchModel
    let packId: String
    @State private var plan: CatalogRecipePlan?
    @State private var json: String?
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let plan, let json {
                Text(plan.title).font(.callout.bold())
                Text("Whole world · Five layers in one group · Public domain")
                ForEach(plan.roles, id: \.role) { role in
                    let line = CatalogRecipeModel.line(role)
                    Text("\(line.title) · \(line.download)").fontWeight(.medium)
                    if let info = role.plan {
                        Text(info.release.note ?? info.release.id).foregroundStyle(.secondary)
                    } else if let local = role.local {
                        Text("Move saved layer \(local.layerId) into this group.").textSelection(.enabled)
                    }
                }
                ForEach(plan.destinations.indices, id: \.self) { index in
                    let destination = plan.destinations[index]
                    Text("\(destination.destinationHost) · \(destination.sends)").textSelection(.enabled)
                }
                ForEach(plan.missingRoles, id: \.role) { Text($0.reason).foregroundStyle(.orange) }
                Button("Add World Pack to Map") {
                    do {
                        error = nil
                        _ = try model.document.engine.runRecipe(planJson: json, recipePlanId: plan.recipePlanId)
                    } catch let failure { error = CatalogText.message(failure) }
                }
                .disabled(!plan.acquirable || plan.needsSeparateApproval || model.document.catalogJobs.live != nil)
                CatalogJobCard(model: model.document.catalogJobs, stages: plan.stages,
                               operations: [NetworkJobPresentation.recipeOperationID])
            }
            if let error { Text(error).foregroundStyle(.orange) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: model.document.state.revision) {
            plan = nil; json = nil; error = nil
            let engine = model.document.engine
            let area = CatalogAreaKind.typedBounds(bounds: .init(west: -180, south: -90, east: 180, north: 90))
            do {
                let text = try CatalogJSON.encodeText(CatalogRecipePlanRequest(recipeId: packId, area: area, keepCompleted: false))
                let reply = try await Task.detached { try engine.catalogRecipePlan(requestJson: text) }.value
                guard !Task.isCancelled else { return }
                let reviewed = try CatalogJSON.decode(CatalogRecipePlan.self, from: reply)
                guard reviewed.recipeId == packId else { return }
                json = reply; plan = reviewed
            } catch let failure { if !Task.isCancelled { error = CatalogText.message(failure) } }
        }
    }
}
