// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

@MainActor
struct ThematicGuide {
    let goal: ThematicGoal
    let chat: AgentChatModel

    func available(_ document: MapDocument) -> Bool {
        chat.canReviewMeasure(goal) && document.state.selectedLayerID == goal.layer &&
            !document.isLocked && !document.state.isLocked(goal.layer) &&
            !document.state.isProtectedFromAssistant(goal.layer) &&
            UInt64(clamping: document.state.revision) == goal.revision
    }
}

extension ThematicInspectorModel {
    /// Resolve only exact, quoted catalog fields. The classifier still owns
    /// validity, unit conventions, preparation, preview and publication.
    func bindForReview() throws {
        guard let guide else { return }
        guard guide.available(document), guide.goal.revision == revision, guide.goal.layer == layerID,
              measure != .undecided, draft.magnitude.enabled == (guide.goal.measure == .circles), draft.recipe.method != "categorical",
              let fields = catalog?.fields else {
            throw EngineError.Failed(message: "Confirm a compatible numeric measure on the inspected, editable layer.")
        }
        let spec = try CatalogJSON.decode(ThematicRecipe.self, from: draft.payload())
        try Self.validate(spec, measure: measure, fields: fields)
        guard let value = fields.first(where: { $0.sql == spec.valueSql }) else {
            throw EngineError.Failed(message: "Choose the value from the field list.")
        }
        let divisor = fields.first(where: { $0.sql == spec.denominatorSql })
        if let progress = guide.chat.rateReview,
           !progress.allows(value: value.name, denominator: divisor?.name) || measure != .rate ||
            !["ratio", "fraction"].contains(spec.units.lowercased()) {
            throw EngineError.Failed(message: "Choose joined vacant units divided by total housing units. Use ratio or fraction as the unit.")
        }
        let fixed = spec.fixedDomain != nil || spec.method == "manual"
        try bind(spec, field: value.name, denominator: divisor?.name, policy: fixed ? "fixed" : "recalculate")
    }

    /// The linked legend may have user labels or hidden entries. Check
    /// visibility and sample space by rule index, never by editable text.
    func circleLegendStatus(_ samples: [MagnitudeEntry], legends: [String]) -> String {
        guard let page = document.state.activePageID, !legends.isEmpty, legends.count <= 24 else {
            return "Inspect a linked legend on the intended page at output size. Page fit is unverified."
        }
        var found = false
        for id in legends {
            guard let record = try? JSONValue.parse(document.engine.pageLegendGet(artId: id)) else {
                return "The linked legend could not be inspected. Check Layout."
            }
            guard record["page_id"] == .string(page) else { continue }
            let entries = record["entries"]?.arrayValue?.filter { $0["id"]?["layer_id"] == .string(layerID) } ?? []
            guard !entries.isEmpty else { continue }
            guard record["overflow"] == .array([]), record["diagnostics"] == .array([]),
                  samples.enumerated().allSatisfy({ index, sample in
                      guard let item = entries.first(where: { $0["id"]?["rule_index"] == .integer(Int64(index)) }),
                            item["sample_kind"] == .string("marker"),
                            let box = item["sample_box_pt"]?.arrayValue?.compactMap(\.doubleValue), box.count == 4 else { return false }
                      return min(box[2] - box[0], box[3] - box[1]) >= sample.diameterPt
                  }) else {
                return "Check hidden entries, fit or overflow in Layout. Manual legend text has been retained."
            }
            found = true
        }
        return found ? "Sample boxes fit the saved diameters. Compare the key and map at output size."
            : "No matching size key found on the active page. Check Layout before publication."
    }

    static func validate(_ spec: ThematicRecipe, measure: ThematicGoal.Measure, fields: [ThematicCatalog.Field]) throws {
        func numeric(_ sql: String?) -> Bool {
            guard let type = fields.first(where: { $0.sql == sql })?.dataType.uppercased() else { return false }
            return ["INTEGER", "UINTEGER", "BIGINT", "UBIGINT", "TINYINT", "UTINYINT", "SMALLINT", "USMALLINT"].contains(type) ||
                type == "FLOAT" || type == "DOUBLE" || type.hasPrefix("DECIMAL(")
        }
        guard numeric(spec.valueSql), !spec.units.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              spec.nullColor.lowercased() != spec.invalidColor.lowercased() else {
            throw EngineError.Failed(message: "Choose a numeric field, declare units and distinguish missing from invalid values.")
        }
        switch measure {
        case .rate:
            guard numeric(spec.denominatorSql), spec.valueSql != spec.denominatorSql,
                  !spec.perSquareKm, !spec.units.contains("%"), !spec.units.lowercased().contains("percent") else {
                throw EngineError.Failed(message: "Select a different numeric denominator. Use fractional units such as ratio.")
            }
        case .density:
            guard spec.perSquareKm, spec.denominatorSql == nil else {
                throw EngineError.Failed(message: "Use the document’s measurement policy for area per square kilometre.")
            }
        case .circles:
            guard let size = spec.size, !spec.perSquareKm, spec.denominatorSql == nil,
                  ["area", "linear", "graduated"].contains(size.mapping) else {
                throw EngineError.Failed(message: "Use a total with circle sizes. Density and rates need a different measure.")
            }
        case .total:
            guard !spec.perSquareKm, spec.denominatorSql == nil else {
                throw EngineError.Failed(message: "Raw totals cannot have a denominator or area normalization.")
            }
        case .undecided: throw EngineError.Failed(message: "Choose the meaning of the values first.")
        }
    }
}

struct ThematicMeasureReview: View {
    @Bindable var model: ThematicInspectorModel
    let goal: ThematicGoal
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if goal.measure == .undecided {
                Picker("What should readers compare?", selection: $model.measure) {
                    ForEach(ThematicGoal.Measure.allCases.filter { $0 != .circles }, id: \.self) { Text($0.rawValue).tag($0) }
                }
            }
            switch model.measure {
            case .rate:
                Text("Ratio · Divide the numerator by its matching population. For vacancy use vacant units over all units in the same period. Zero is valid. Missing values and zero divisors are separate.")
            case .density:
                Text("Density · Choose a count and confirm the area policy. State units per km².")
            case .circles:
                Text("Compare totals by circle area. Four times the value doubles the diameter until a limit is reached. A 6 pt radius is 12 pt across.")
                Text("Linear length exaggerates area. Graduated sizes show classes. Check omissions, minimums, caps and overlapping towns at print size.")
            case .total:
                Text("Total · Large districts may dominate the shading. Consider circles to compare counts.")
            case .undecided:
                Text("Choose a total, ratio or area density before preview.")
            }
            Text("Use field pickers. Keep cuts fixed across comparable maps. Manual cuts include the lower bound. Ties can reduce the class count.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }
}
