// Better Cartography — proprietary, see app/LICENSE.
import Foundation

extension PhaseRanking {
    /// A phase can also present implemented layer operations explicitly named or
    /// hinted by this request, when the request already names layer work in the
    /// phase. The shared required layer_id parameter identifies the target family;
    /// this does not infer an actual layer, invoke anything or grant authority.
    /// Rows come only from this host's catalog. Unrelated operations, unavailable
    /// rows and other target families keep their ordinary phase presentation.
    func layerTargetCandidates(for phase: ToolPhase, request: RoutingRequest) -> [CapabilityRow] {
        let ordinary = candidates(for: phase)
        // Identifier components are not natural-language hints. An unknown
        // layer.opacity.set_extra must not select layer.opacity.set by accident.
        let naturalHints = Self.literalTokens(of: request.text)
            .filter { !$0.contains(".") && !$0.contains("_") }.joined(separator: " ")
        let related = request.requestedOperationIDs
            .union(citedRows(in: request.text).map(\.id))
            .union(hintedRows(in: naturalHints).map(\.id))
        guard ordinary.contains(where: {
            $0.isImplemented && Self.requiresLayerID($0) && related.contains($0.id)
        }) else { return ordinary }
        let existing = Set(ordinary.map(\.id))
        return ordinary + catalog.manifest.rows.filter {
            !existing.contains($0.id) && $0.isImplemented
                && Self.requiresLayerID($0) && related.contains($0.id)
        }
    }

    static func requiresLayerID(_ row: CapabilityRow) -> Bool {
        row.arguments.contains { $0.required && $0.type == "layer_id" }
    }
}
