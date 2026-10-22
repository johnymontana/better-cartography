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
}

/// A recipe as `catalog_recipe_list` lists it, with whether the map area
/// fits its coverage.
struct CatalogRecipeSummary: Codable, Equatable, Identifiable, Sendable {
    var recipeId: String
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

/// One role of a recipe plan: its acquisition plan (absent only when the
/// dataset is not in this build) and why it is missing, if it is.
struct CatalogRecipePlanRole: Codable, Equatable, Sendable {
    var role: String
    var title: String
    var datasetId: String
    var plan: CatalogAcquisitionPlan?
    var missing: String?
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
}

/// One role of a finished recipe job (`JobRecord.result_json`).
struct CatalogRecipeRoleOutcome: Codable, Equatable, Sendable {
    var role: String
    /// `added`, `failed`, `missing` or `not_run`.
    var status: String
    var layerId: String?
    var snapshot: CatalogSourceSnapshot?
    var duplicateIds: [String]
    var code: String?
    var reason: String?
}

/// A recipe job's result: the group it added (none when it failed).
struct CatalogRecipeOutcome: Codable, Equatable, Sendable {
    var groupId: String?
    var groupName: String
    var partial: Bool
    var roles: [CatalogRecipeRoleOutcome]
}
