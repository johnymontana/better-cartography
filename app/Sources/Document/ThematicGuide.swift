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
              measure != .undecided, !draft.magnitude.enabled, draft.recipe.method != "categorical",
              let fields = catalog?.fields else {
            throw EngineError.Failed(message: "Choose a numeric measure on the inspected, editable polygon layer.")
        }
        let spec = try CatalogJSON.decode(ThematicRecipe.self, from: draft.payload())
        try Self.validate(spec, measure: measure, fields: fields)
        guard let value = fields.first(where: { $0.sql == spec.valueSql }) else {
            throw EngineError.Failed(message: "Choose the value from the field list.")
        }
        let divisor = fields.first(where: { $0.sql == spec.denominatorSql })
        let fixed = spec.fixedDomain != nil || spec.method == "manual"
        try bind(spec, field: value.name, denominator: divisor?.name, policy: fixed ? "fixed" : "recalculate")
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
                    ForEach(ThematicGoal.Measure.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
            }
            switch model.measure {
            case .rate:
                Text("Ratio · Divide the numerator by its matching population. For vacancy use vacant units over all units in the same period. Zero is valid. Missing values and zero divisors are separate.")
            case .density:
                Text("Density · Choose a count and confirm the area policy. State units per km².")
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
