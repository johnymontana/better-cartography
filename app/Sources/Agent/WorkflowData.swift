// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation

/// A bounded, native join between the user's requested inputs and delivered
/// layers. Untrusted text and suggested datasets never count as bindings.
struct WorkflowData: Codable, Equatable, Sendable {
    enum Role: String, Codable, Sendable { case trails, elevation }

    struct Request: Sendable, Equatable {
        enum Area: Sendable { case view, polygon, clarify }
        let roles: [Role]
        let area: Area
        var confirmedGoal: String { "Get " + roles.map(\.rawValue).joined(separator: " and ") + " for this map" }

        init?(_ goal: String) {
            // Saved-source and transfer questions use the offline Catalog
            // inspections, even when they mention trails or elevation.
            guard PhaseRouter.isCatalogDataRequest(.init(text: goal)),
                  !PhaseRouter.prefersCatalogAssistant(goal) else { return nil }
            let words = goal.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
            let split = words.firstIndex { ["for", "in", "near", "around", "here", "within"].contains($0) } ?? words.endIndex
            guard split > 1 else { return nil }
            let inputs = Set(words[1..<split]).subtracting(["and", "data", "the", "some"])
            let trails = ["trails", "trail", "paths", "path"]
            let elevation = ["elevation", "terrain", "dem"]
            // Leave other Catalog workflows (for example trails and huts)
            // to their own route. Never silently drop another requested role.
            guard !inputs.isEmpty, inputs.isSubset(of: trails + elevation) else { return nil }
            var roles: [Role] = []
            if !inputs.isDisjoint(with: trails) { roles.append(.trails) }
            if !inputs.isDisjoint(with: elevation) { roles.append(.elevation) }
            self.roles = roles
            let suffix = words[split...].drop { ["for", "in", "within"].contains($0) }.joined(separator: " ")
            switch suffix {
            case "this valley", "here", "this map", "this area", "the map extent", "this view",
                 "the visible area", "the current view", "the current map", "the map": area = .view
            case "the selected polygon", "this selected polygon", "selected polygon": area = .polygon
            default: area = .clarify
            }
        }
    }

    struct Binding: Codable, Equatable, Sendable {
        let role: Role
        let layerID: String
        let jobID: String?
        let planID: String?
    }
    let requested: [Role]
    let revision: UInt64
    let area: CatalogAreaKind
    let crs: String
    var bindings: [Binding] = []

    var missing: [Role] { requested.filter { role in !bindings.contains { $0.role == role } } }
    var status: String {
        var lines = bindings.map { ($0.jobID == nil ? "Reusing " : "Added ") + $0.role.rawValue }
        if !missing.isEmpty { lines.append("Still needed: " + missing.map(\.rawValue).joined(separator: ", ")) }
        return lines.joined(separator: " · ")
    }

    /// Only the bundled line collection carries this path classification.
    /// Raster imagery, including a shaded relief picture, isn't elevation.
    static func role(for datasetID: String) -> Role? {
        switch datasetID {
        case "overture.transportation": .trails
        case _ where CatalogTerrainOptions.includes(datasetID): .elevation
        case CatalogSeamlessTile.dataset, CatalogSwissSurvey.dataset: .elevation
        case "usgs.3dep-1as", "usgs.3dep-13as", "usgs.3dep-1m", "usgs.3dep-1as-tetons": .elevation
        default: nil
        }
    }

    func needs(_ datasetID: String) -> Bool {
        guard let role = Self.role(for: datasetID) else { return false }
        return missing.contains(role)
    }

    func covers(_ frozen: CatalogArea) -> Bool {
        guard frozen.sourceCrs == crs else { return false }
        switch area {
        case .currentView(let extent):
            return (frozen.kind == .mapExtent || frozen.kind == area) && extent == frozen.sourceExtent
        case .selectedPolygon: return area == frozen.kind
        default: return false
        }
    }

    static func inspect(_ request: Request, engine: Engine, documentID: String,
                        scope: AgentCapabilityScope) throws -> Self {
        guard scope.isFull else { throw AreaError.scope }
        let (context, _) = try AgentMapBrief.read(engine, documentID: documentID)
        let area: CatalogAreaKind
        switch request.area {
        case .view:
            let extent = context.view.extent
            area = .currentView(extent: .init(minX: extent.minX, minY: extent.minY, maxX: extent.maxX, maxY: extent.maxY))
        case .polygon:
            guard context.selection.features.count == 1, let feature = context.selection.features.first,
                  let layer = context.layers.first(where: { $0.id == feature.layerID }) else { throw AreaError.selection }
            area = .selectedPolygon(feature: .init(layerId: layer.id, featureId: feature.featureID, layerRevision: layer.revision))
        case .clarify: throw AreaError.unknown
        }
        var data = Self(requested: request.roles, revision: context.revision, area: area, crs: context.crs)
        if request.roles.contains(.elevation),
           case .elevation(let layer, _)? = try AgentMapBrief.PlanEvidence.read(context, from: engine, scope: scope).elevation,
           data.suitableTerrain(layer, engine: engine) {
            data.bindings.append(.init(role: .elevation, layerID: layer, jobID: nil, planID: nil))
        }
        if request.roles.contains(.trails) {
            for layer in context.layers.filter({ $0.visible && $0.kind == "vector" }).prefix(32) {
                guard let report = Self.source(layer.id, engine: engine),
                      data.accepts(report.snapshot, role: .trails), Self.hasPaths(layer.id, engine: engine) else { continue }
                data.bindings.append(.init(role: .trails, layerID: layer.id, jobID: nil, planID: report.snapshot.planId))
                break
            }
        }
        guard engine.revision() == context.revision else { throw AgentMapBrief.BriefError.changed }
        return data
    }

    enum AreaError: LocalizedError {
        case selection, unknown, scope
        var errorDescription: String? {
            switch self {
            case .scope: "Catalog plans need Full Agent. You can also inspect sources in Catalog."
            case .selection: "Select one polygon and include the selection, or request data for this map."
            case .unknown: "Which area? Frame the intended place on the map and confirm the view."
            }
        }
    }

    private static func source(_ id: String, engine: Engine) -> CatalogLayerSourceReport? {
        guard let json = try? engine.layerSource(layerId: id),
              let report = try? CatalogJSON.decode(CatalogLayerSourceReport.self, from: json),
              report.layerId == id else { return nil }
        return report
    }

    private func suitableTerrain(_ id: String, engine: Engine) -> Bool {
        do {
            let summary = try engine.terrainSummary(layerId: id)
            guard summary.diagnostics.isEmpty, summary.sourceCount > 0,
                  let resolution = summary.resolutionM, resolution > 0 else { return false }
            // Local DEMs have no catalog record. Their processing and source
            // revisions were verified by terrain.layer.get above.
            guard let json = try engine.layerSource(layerId: id) else { return true }
            let report = try CatalogJSON.decode(CatalogLayerSourceReport.self, from: json)
            return report.layerId == id && accepts(report.snapshot, role: .elevation)
        } catch { return false }
    }

    private static func hasPaths(_ id: String, engine: Engine) -> Bool {
        let query = TableQuery(offset: 0, limit: 1, sort: nil,
            filter: #""class" IN ('path','footway','bridleway','track')"#)
        return (try? engine.queryTable(layerId: id, query: query).total) ?? 0 > 0
    }

    func accepts(_ source: CatalogSourceSnapshot, role: Role) -> Bool {
        Self.role(for: source.datasetId) == role && source.completeness == .complete && covers(source.requestedArea)
    }

    /// Called off main, only after the job, proposal and live layer source
    /// have been correlated. Check earlier bindings again after every Add.
    mutating func receive(_ report: CatalogLayerSourceReport, jobID: String, engine: Engine) -> String? {
        let source = report.snapshot
        if case .currentView(let expected) = area {
            let actual = engine.viewExtent()
            guard engine.crs() == crs, expected == CatalogBbox(minX: actual.minX, minY: actual.minY,
                                                              maxX: actual.maxX, maxY: actual.maxY) else {
                return "The view changed during Add. Check coverage for the new area."
            }
        }
        guard let role = Self.role(for: source.datasetId), missing.contains(role),
              accepts(source, role: role) else {
            return "Coverage is partial, unknown or for another area. Check the source in Catalog."
        }
        let next = Binding(role: role, layerID: report.layerId, jobID: jobID, planID: source.planId)
        let layers = engine.listLayers()
        for binding in bindings + [next] {
            let id = binding.layerID
            guard let layer = layers.first(where: { $0.id == id }), layer.visible else {
                return "A required layer was removed or hidden. Review the map and request data again."
            }
            if let plan = binding.planID {
                guard let current = Self.source(id, engine: engine), current.snapshot.planId == plan,
                      accepts(current.snapshot, role: binding.role) else { return "A source has changed. Review its coverage." }
            }
            switch binding.role {
            case .trails:
                guard layer.kind == "vector", Self.hasPaths(id, engine: engine) else {
                    return "No path-class features were verified. Transportation may contain roads alone."
                }
            case .elevation:
                guard layer.kind == "terrain", suitableTerrain(id, engine: engine) else {
                    return "Check the elevation layer and its coverage in Terrain."
                }
            }
        }
        bindings.append(next)
        return nil
    }
}
