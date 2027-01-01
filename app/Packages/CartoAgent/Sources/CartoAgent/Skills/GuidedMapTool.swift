// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A verified list can identify existing map inputs. A model cannot name
/// the active selection, apply a preview or supply a path for the inspector.
public struct GuidedMapTool: Equatable, Sendable {
    public enum Kind: String, Sendable {
        case contours
        case classes = "slope-aspect"
        case profile = "route-profile"
        case coverage = "scale-representation"
    }
    public let kind: Kind
    public let id: UUID
    public let revision: UInt64
    public let layerIDs: Set<String>
    public let goal: String

    static func intent(_ text: String) -> Kind? {
        if TerrainClassPlan(text) != nil { return .classes }
        let words = Set(text.split { !$0.isLetter && !$0.isNumber }.map(String.init))
        if let verb = text.split(whereSeparator: \.isWhitespace).first,
           ["add", "make", "create", "draw", "generate", "prepare", "refresh", "update"].contains(verb),
           ["height profile", "elevation profile", "route profile"].contains(where: text.contains) {
            return .profile
        }
        if let verb = text.split(whereSeparator: \.isWhitespace).first,
           ["add", "make", "create", "draw", "generate", "prepare", "derive"].contains(verb),
           !words.isDisjoint(with: ["contours", "contour"]) { return .contours }
        if text.contains("scale representation") || text.contains("shared boundar") ||
            (words.contains("overview") && !words.isDisjoint(with: ["mm", "scale", "simplify", "polygons"])) {
            return .coverage
        }
        return nil
    }

    public init?(summary: AgentRunSummary, run: UUID) {
        let goal = SkillDiscovery.intent(summary.goal)
        guard let kind = Self.intent(goal),
              let evidence = SkillInspection(kind.rawValue, summary: summary, run: run),
              case .array(let rows)? = evidence.inspection("layer.tree.list")?.result else { return nil }
        let ids = Set(rows.compactMap { $0["id"]?.stringValue })
        guard !ids.isEmpty, ids.count == rows.count, !ids.contains("") else { return nil }
        self.kind = kind
        self.goal = goal
        id = run
        revision = summary.finalRevision
        layerIDs = ids
    }
}
