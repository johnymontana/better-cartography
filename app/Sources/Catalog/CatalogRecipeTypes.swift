// Better Cartography — proprietary, see app/LICENSE.
import Foundation

// Codable mirrors of the basemap recipe types of
// `schemas/catalog.schema.json` (#361), decoded with `CatalogJSON` (snake
// case). Every value is the engine's; nothing here composes a reason.

/// One role of a recipe: the dataset that fills it and its layer's name.
struct CatalogRecipeRole: Codable, Equatable, Sendable {
    var role: String
    var title: String
    var datasetId: String
    var layerName: String
    var clip: Bool
    var zoom: UInt8?
    var required: Bool
    var alternatives: [String]?
}

/// Automatic selection omits the key. None of these grants network access.
struct CatalogRecipeChoice: Codable, Hashable, Sendable {
    var kind: String
    var datasetId: String?
    var layerId: String?
}

struct CatalogRecipeLocalLayer: Codable, Equatable, Sendable {
    var layerId: String
    var planId: String
    var credit: String?
    var licence: String?
    var offline: Bool
}

/// A recipe as `catalog_recipe_list` lists it, with whether the map area
/// fits its coverage.
struct CatalogRecipeSummary: Codable, Equatable, Identifiable, Sendable {
    var recipeId: String
    var scaleDenominator: UInt32?
    var version: UInt32
    var title: String
    var summary: String
    var groupName: String
    var coverage: CatalogGeographicBounds
    var roles: [CatalogRecipeRole]
    var fits: Bool
    var fitsReason: String?
    var id: String { recipeId }
}

/// Each role holds either a download, a saved layer, an omission or a gap.
struct CatalogRecipePlanRole: Codable, Equatable, Sendable {
    var role: String
    var title: String
    var datasetId: String
    var plan: CatalogAcquisitionPlan?
    var missing: String?
    var required: Bool = true
    var local: CatalogRecipeLocalLayer?
    var choice: CatalogRecipeChoice?
}

struct CatalogMissingRole: Codable, Equatable, Sendable {
    var role: String
    var reason: String
}

/// A recipe's plan: one acquisition plan per role over one frozen area.
struct CatalogRecipePlan: Codable, Equatable, Sendable {
    var recipePlanId: String
    var recipeId: String
    var recipeVersion: UInt32
    var scaleDenominator: UInt32?
    var title: String
    var groupName: String
    var area: CatalogArea
    var fits: Bool
    var keepCompleted: Bool
    var roles: [CatalogRecipePlanRole]
    var missingRoles: [CatalogMissingRole]
    /// `<role>/<stage>` in order, then `add_group`: the job card's lines.
    var stages: [String]
    var totalDownloadBytes: CatalogEstimate
    var acquirable: Bool
    var cachedOn: String
}

/// What `catalog_recipe_plan` is asked for.
struct CatalogRecipePlanRequest: Codable, Equatable, Sendable {
    var recipeId: String
    var area: CatalogAreaKind
    var keepCompleted: Bool
    var choices: [String: CatalogRecipeChoice] = [:]
}

/// One role of a finished recipe job (`JobRecord.result_json`).
struct CatalogRecipeRoleOutcome: Codable, Equatable, Sendable {
    var role: String
    /// `added`, `failed`, `missing`, `omitted` or `not_run`.
    var status: String
    var layerId: String?
    var snapshot: CatalogSourceSnapshot?
    var duplicateIds: [String]
    var code: String?
    var reason: String?
}

/// A recipe job's result: the group it added (none when it failed).
struct CatalogRecipeOutcome: Codable, Equatable, Sendable {
    var recipeId: String?
    var recipePlanId: String?
    var groupId: String?
    var groupName: String
    var partial: Bool
    var roles: [CatalogRecipeRoleOutcome]

    func matchesChildren(_ children: [String]) -> Bool {
        let added = roles.filter { $0.status == "added" }
        guard !added.isEmpty, added.count == children.count,
              partial || roles.allSatisfy({ $0.status == "added" || $0.status == "omitted" }) else { return false }
        return added.compactMap(\.layerId) == children
    }
}
