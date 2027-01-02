// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation

/// One user-authored request and a frozen engine read. Imported display
/// strings are never used as instructions, identifiers or corrections.
struct AgentMapBrief: Sendable {
    struct Layer: Decodable, Identifiable, Sendable {
        let id, name, kind: String
        let selected, visible, assistantProtected: Bool
        let revision: UInt64
    }
    struct Lock: Decodable, Sendable {
        let id, holderId: String
    }
    struct Constraint: Decodable, Identifiable, Sendable {
        struct Lifetime: Decodable, Sendable { let expiresAtRevision: UInt64? }
        let id, text: String
        let active: Bool
        let lifetime: Lifetime
    }
    struct Label: Equatable, Identifiable, Sendable {
        let layerID: String
        let featureID: Int64
        let text: String
        let overridden: Bool
        var id: String { "\(layerID)/\(featureID)" }
    }

    /// Include only engine identifiers. The displayed label can contain
    /// instructions from imported data. Keep the handoff bounded even if
    /// the reader has marked a large number of names for review.
    static func designPrompt(_ goal: String, pins: [Label]) -> String {
        guard !pins.isEmpty else { return goal }
        guard pins.count <= 8 else {
            return goal + " Preserve every label position. Leave placement changes for manual review."
        }
        return goal + " Preserve label IDs: \(pins.map(\.id).joined(separator: ", "))."
    }

    struct Context: Decodable, Sendable {
        struct Selection: Decodable, Sendable {
            struct Item: Decodable, Sendable { let id: String }
            let features, labels: [HostContextPayload.FeatureRef]
            let art: [Item]?
        }
        struct Page: Decodable, Sendable {
            let id, name: String
            let sizePt: [Double]
            let pageCount: Int
            let active: Bool
        }
        struct Frame: Decodable, Sendable {
            let id, pageId: String
        }
        struct View: Decodable, Sendable {
            struct Extent: Decodable, Sendable {
                let minX, minY, maxX, maxY: Double
            }
            let extent: Extent
            let scaleDenominator: Double?
        }
        let documentId: String
        let revision: UInt64
        let crs: String
        let view: View
        let hostIsStale: Bool
        let selection: Selection
        let page: Page?
        let frames: [Frame]?
        let layers: [Layer]
        let locks: [Lock]
        let constraints: [Constraint]
        var activeConstraints: [Constraint] {
            constraints.filter { $0.active && ($0.lifetime.expiresAtRevision ?? .max) >= revision }
        }
    }

    let incarnation: UUID
    let conversationID: UUID
    let originalEventID: Int64
    let context: Context
    let labels: [Label]
    let evidence: PlanEvidence
    var request: MapBriefRequest
    var form: MapForm.Recommendation?
    var suggestedFormat: MapBriefRequest.Format?
    var manualSteps: Set<MapWorkflowPlan.Role> = []
    var pins: [Label] = []
    var corrections: [String] = []

    var orientation: String { request.orientation ?? "Portrait" }
    var question: String? { request.question }

    /// Native bindings of agent.context.get/list (#323). The card may omit
    /// layers, so use the full typed snapshot, never parse its prose. The
    /// latest drawn labels use exactly the identities of the Labels tool.
    static func read(_ engine: Engine, documentID: String) throws -> (Context, [Label]) {
        struct Card: Decodable { let documentId: String; let revision: UInt64 }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let card = try decoder.decode(Card.self, from: Data(engine.projectCardJson(maxChars: 2175).utf8))
        let context = try decoder.decode(Context.self, from: Data(engine.contextSnapshotJson().utf8))
        let ids = Set(context.layers.map(\.id))
        var seen = Set<String>()
        let labels = engine.placedLabels().compactMap { placed -> Label? in
            let label = Label(layerID: placed.layerId, featureID: placed.featureId,
                              text: placed.text, overridden: placed.overridden)
            guard ids.contains(label.layerID), seen.insert(label.id).inserted else { return nil }
            return label
        }
        guard card.documentId == documentID, context.documentId == documentID, !context.hostIsStale,
              context.revision == card.revision, engine.revision() == card.revision else { throw BriefError.changed }
        return (context, labels)
    }

    enum BriefError: LocalizedError {
        case missingPin
        case changed
        var errorDescription: String? {
            switch self {
            case .changed: "The map changed while reading it. Review your request and try again."
            case .missingPin: "A pinned label changed or is out of view. Restore it or unpin it before checking again."
            }
        }
    }
}

/// A read-only planning path. It doesn't acquire a provider, begin a
/// transaction, flush pending inspector edits or create an engine constraint.
@MainActor
protocol MapBriefProviding: AnyObject, Sendable {
    func refreshBrief(_ brief: AgentMapBrief, attachSelection: Bool) async throws -> AgentMapBrief
    func suggestFormat(for brief: AgentMapBrief) async throws -> MapBriefRequest.Format
    func prepareBrief(_ request: MapBriefRequest, conversationID: UUID?, attachSelection: Bool)
        async throws -> (AgentMapBrief, ConversationStore)
}
