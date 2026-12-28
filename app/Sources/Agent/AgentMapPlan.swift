// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation

extension AgentMapBrief {
    /// The native host resolves sources once, off the main thread. Changes
    /// to output size or format can reuse this snapshot without new reads.
    struct PlanEvidence: Sendable {
        let manifest: CapabilityManifest
        let scope: AgentCapabilityScope
        let elevation: MapWorkflowPlan.Binding?
        let terrainProblem: MapWorkflowPlan.Stop?

        static func read(_ context: Context, from invoker: any AgentRunInvocation,
                         scope: AgentCapabilityScope) throws -> Self {
            let manifest = try CapabilityManifest.load(from: invoker)
            let terrain = context.layers.filter { $0.kind == "terrain" && $0.visible }
            func missing(_ stop: MapWorkflowPlan.Stop? = nil) -> Self {
                Self(manifest: manifest, scope: scope, elevation: nil, terrainProblem: stop)
            }
            guard !terrain.isEmpty else { return missing() }
            let operation = "terrain.layer.get"
            guard scope.allows(operation) else { return missing(.outsideScope(operation)) }
            guard let row = manifest.row(id: operation), row.kind == "inspect", row.isImplemented else {
                return missing(.unavailable(operation))
            }
            // Prefer an explicit selection, otherwise use drawing order. A
            // terrain layer name or a Catalog proposal is never source evidence.
            let selected = terrain.filter(\.selected)
            let candidates = selected.isEmpty ? terrain : selected
            for layer in candidates.prefix(8) {
                let arguments = JSONValue.object(["layer_id": .string(layer.id)])
                guard let json = try? invoker.invokeForDocument(documentID: context.documentId, operationID: operation,
                    argumentsJSON: arguments.jsonText, expectedRevision: context.revision, idempotencyKey: nil),
                      case .success(let revision, let result, _) = Outcome.decode(json),
                      revision == context.revision, result["layer_id"] == .string(layer.id),
                      result["diagnostics"] == .array([]),
                      let document = result["document"], document["processing"]?.objectValue != nil,
                      let sources = document["sources"]?.arrayValue, !sources.isEmpty else { continue }
                let ids = sources.compactMap { source -> String? in
                    guard let id = source["id"]?.stringValue, UUID(uuidString: id) != nil,
                          let revision = source["revision"], revision != .null else { return nil }
                    return id
                }
                guard ids.count == sources.count, Set(ids).count == ids.count else { continue }
                return Self(manifest: manifest, scope: scope, elevation: .elevation(layerID: layer.id, sourceIDs: ids),
                            terrainProblem: nil)
            }
            return missing(.choice("Check the elevation source in Terrain, select a valid layer and request a fresh brief."))
        }
    }

    var origin: MapWorkflowPlan.Origin {
        .init(documentID: context.documentId, incarnation: incarnation, conversationID: conversationID,
              originalEventID: originalEventID, revision: context.revision)
    }

    var plan: MapWorkflowPlan? {
        guard let target = request.planTarget else { return nil }
        var bindings: [MapWorkflowPlan.Binding] = []
        var blockers: [MapWorkflowPlan.Role: MapWorkflowPlan.Stop] = [:]
        let layers = context.layers.filter { $0.visible && $0.kind != "group" }.map(\.id)
        if !layers.isEmpty { bindings.append(.layers(layers)) }
        if let elevation = evidence.elevation { bindings.append(elevation) }
        blockers[.elevation] = evidence.terrainProblem

        // The context card reports only resolved frames on its current
        // page. A different requested sheet must not adopt that page's frame.
        if let page = context.page, fits(page) {
            if page.pageCount > 1 && !page.active && context.selection.art?.isEmpty != false {
                blockers[.page] = .choice("Choose the intended page in Layout, then request a fresh brief.")
            }
            bindings.append(.page(page.id))
            let frames = (context.frames ?? []).filter { $0.pageId == page.id }
            let selection = Set((context.selection.art ?? []).map(\.id))
            let candidates = frames.count > 1 ? frames.filter { selection.contains($0.id) } : frames
            if let frame = candidates.first, candidates.count == 1 {
                bindings.append(.frame(pageID: page.id, id: frame.id))
            } else if !frames.isEmpty {
                blockers[.frame] = .choice("Select one map frame in Layout, then request a fresh brief.")
            }
        }
        return MapWorkflowPlan(origin: origin, target: target, request: request,
                               bindings: bindings, manifest: evidence.manifest, scope: evidence.scope,
                               manual: manualSteps, blockers: blockers)
    }

    private func fits(_ page: Context.Page) -> Bool {
        let words = request.medium.lowercased().split { !$0.isLetter && !$0.isNumber }.map(String.init)
        if let preset = LayoutPagePreset.allCases.first(where: { words.contains($0.name.lowercased()) }),
           LayoutPagePreset.matching(page.sizePt) != preset { return false }
        if let orientation = request.orientation, LayoutPageOrientation.of(page.sizePt).rawValue != orientation { return false }
        return true
    }
}
