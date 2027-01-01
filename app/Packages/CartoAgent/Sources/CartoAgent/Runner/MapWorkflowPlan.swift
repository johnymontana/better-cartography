// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A read-only dependency plan for one human brief. A plan never dispatches a
/// tool. In particular, a proposal, a manual preference and a verified input
/// are three different facts.
public struct MapWorkflowPlan: Sendable, Equatable {
    public struct Origin: Sendable, Equatable, Codable {
        public let documentID: String
        public let incarnation: UUID
        public let conversationID: UUID
        public let originalEventID: Int64
        public let revision: UInt64

        public init(documentID: String, incarnation: UUID, conversationID: UUID,
                    originalEventID: Int64, revision: UInt64) {
            self.documentID = documentID
            self.incarnation = incarnation
            self.conversationID = conversationID
            self.originalEventID = originalEventID
            self.revision = revision
        }
    }

    /// Stable role IDs, including the catalog's map, source and export roles.
    public enum Role: String, Sendable {
        case map, elevation = "elevation-surface", catalogProposal = "catalog-proposal"
        case page, frame = "map-frame", design = "reviewed-design", proof = "checked-proof"
        case pagePDF = "page-pdf", rasterMap = "raster-map", svgMap = "svg-map"
        case measure = "confirmed-measure", mapForm = "map-form-review"
        case pagePNG = "page-png", pageSVG = "page-svg"
    }

    /// Only the native host supplies these IDs, from one document revision.
    public enum Binding: Sendable, Equatable {
        case layers([String])
        case measure(MapForm.Recommendation)
        case elevation(layerID: String, sourceIDs: [String])
        case page(String)
        case frame(pageID: String, id: String)

        var role: Role {
            switch self {
            case .layers: .map
            case .measure: .measure
            case .elevation: .elevation
            case .page: .page
            case .frame: .frame
            }
        }
    }

    public enum Mode: Sendable { case reuse, propose, review, manual }

    public struct Step: Sendable, Identifiable, Equatable {
        public let id: Role
        public let title: String
        public let inputs: [Role]
        public let operationID: String?
        /// Advisory reference only. Planning neither reads a playbook nor
        /// emits a Skill receipt for the model.
        public let skill: SkillIdentity?
        public let binding: Binding?
        public let mode: Mode
    }

    public enum Stop: Error, Equatable, Sendable {
        case missing(Role)
        case choice(String)
        case unavailable(String)
        case outsideScope(String)
        case cycle(Role)
        case limit

        public var message: String {
            switch self {
            case .missing(.map): "Show or add a map layer, then request a fresh brief."
            case .missing(.elevation): "Add elevation for this area in Catalog or import a DEM. Then request a fresh brief."
            case .missing(let role): "Supply the missing \(role.rawValue) input before continuing."
            case .choice(let question): question
            case .unavailable(let operation): "The app cannot use \(operation). Complete that step manually and refresh the brief."
            case .outsideScope(let operation): "\(operation) is outside this mode. Choose Full Agent or complete it manually."
            case .cycle(let role): "A step depends on its own \(role.rawValue) output. Supply that input separately."
            case .limit: "This plan is too large. Split the work into smaller requests."
            }
        }
    }

    public let origin: Origin
    public let target: Role
    public let steps: [Step]
    public let stop: Stop?

    /// Rules are app code. Neither a model response nor skill Markdown can
    /// supply edges, operations, scope, or labels for these steps.
    struct Rule {
        let inputs: [Role]
        let title: String
        let operation: String?
        let review: Bool
        let skillID: String?

        init(_ inputs: [Role], _ title: String, _ operation: String? = nil, review: Bool = false, skillID: String? = nil) {
            self.inputs = inputs
            self.title = title
            self.operation = operation
            self.review = review
            self.skillID = skillID
        }
    }

    public init(origin: Origin, target: Role, request: MapBriefRequest,
                bindings: [Binding], manifest: CapabilityManifest, scope: AgentCapabilityScope,
                manual: Set<Role> = [], blockers: [Role: Stop] = [:]) {
        if target == .mapForm {
            let recommendation = bindings.compactMap { binding -> MapForm.Recommendation? in
                guard case .measure(let confirmed) = binding else { return nil }
                return confirmed
            }.first
            let rule = Rule([.measure], "Review \(recommendation?.choice.measure?.method ?? "map form")",
                            "style.thematic.list", review: true, skillID: recommendation?.skillID)
            self.init(origin: origin, target: target, bindings: bindings, manifest: manifest, scope: scope,
                      manual: manual, blockers: blockers, rules: [.mapForm: rule])
            return
        }
        let pageOutput = [.pagePDF, .pagePNG, .pageSVG].contains(target)
        let intent = SkillDiscovery.intent(request.original)
        let omitRelief = ["no terrain", "without terrain", "without relief", "no relief", "without elevation"]
            .contains { intent.contains($0) }
        let needsRelief = !omitRelief && (request.purpose == "Visitor map" || request.purpose == "Trail map"
            || ["terrain", "elevation", "relief", "hillshade"].contains { intent.contains($0) })
        let design = !request.purpose.isEmpty || needsRelief
        let map: Role = design ? .design : .map
        let rules: [Role: Rule] = [
            .catalogProposal: Rule([.map], "Find elevation options in Catalog", "catalog.proposal.get", review: true),
            .page: Rule([], "Set up the requested page", "page.tree.add", review: true),
            .frame: Rule([.page], "Place a map frame", "art.frame.add", review: true),
            .design: Rule(needsRelief ? [.map, .elevation] : [.map],
                          "Review the map design and pinned labels", "agent.proposal.begin", review: true),
            .proof: Rule(pageOutput ? [map, .frame] : [map],
                         pageOutput ? "Check the page, labels and credits" : "Check extent, labels and credits", review: true),
            .pagePDF: Rule([.proof], "Approve a destination and export PDF", "export.page.run", review: true),
            .pagePNG: Rule([.proof], "Approve a destination and export the page as PNG", "export.page.run", review: true),
            .pageSVG: Rule([.proof], "Approve a destination and export the page as SVG", "export.page.run", review: true),
            .rasterMap: Rule([.proof], "Approve a destination and export PNG", "export.raster.run", review: true),
            .svgMap: Rule([.proof], "Approve a destination and export SVG", "export.svg.run", review: true)
        ]
        var stops = blockers
        if let question = request.question { stops[target] = .choice(question) }
        self.init(origin: origin, target: target, bindings: bindings, manifest: manifest, scope: scope,
                  manual: manual, blockers: stops, rules: rules)
    }

    /// Work backwards, then emit in dependency order. Stop at the first
    /// unresolved prerequisite, keeping the useful prefix for the user.
    init(origin: Origin, target: Role, bindings: [Binding], manifest: CapabilityManifest,
         scope: AgentCapabilityScope, manual: Set<Role> = [], blockers: [Role: Stop] = [:],
         rules: [Role: Rule], limit: Int = 10) {
        self.origin = origin
        self.target = target
        var path = Set<Role>()
        var ordered: [Step] = []

        func visit(_ role: Role) throws(Stop) {
            if ordered.contains(where: { $0.id == role }) { return }
            guard path.insert(role).inserted else { throw .cycle(role) }
            defer { path.remove(role) }
            guard path.count + ordered.count <= limit else { throw .limit }
            if let stop = blockers[role] { throw stop }

            if let binding = bindings.first(where: { $0.role == role }) {
                let title: String
                switch binding {
                case .measure(let recommendation):
                    guard origin.revision == recommendation.source.revision,
                          bindings.contains(.layers([recommendation.source.layerID])) else {
                        throw .choice("Check the map again and confirm the measure on the current layer.")
                    }
                    title = recommendation.expression
                case .layers(let ids):
                    guard !ids.isEmpty else { throw .missing(.map) }
                    title = "Reuse \(ids.count) map layer\(ids.count == 1 ? "" : "s")"
                case .elevation(_, let sources):
                    guard !sources.isEmpty else { throw .missing(.elevation) }
                    title = "Reuse existing elevation"
                case .page: title = "Reuse the current page"
                case .frame(let pageID, _):
                    try visit(.page)
                    guard bindings.contains(.page(pageID)) else { throw .missing(.frame) }
                    title = "Reuse the page’s map frame"
                }
                ordered.append(Step(id: role, title: title, inputs: role == .frame ? [.page] : [],
                                    operationID: nil, skill: nil, binding: binding, mode: .reuse))
                return
            }

            // Finding a source does not supply a prepared elevation surface.
            if role == .elevation {
                try visit(.catalogProposal)
                throw .missing(.elevation)
            }
            guard let rule = rules[role] else { throw .missing(role) }
            for input in rule.inputs { try visit(input) }
            if let id = rule.operation {
                guard manifest.row(id: id)?.isImplemented == true else { throw .unavailable(id) }
                guard scope.allows(id) else { throw .outsideScope(id) }
            }
            let skill = SkillCatalog.entries.first { entry in
                rule.skillID.map { entry.id == $0 } ?? entry.outputRoles.contains(role.rawValue)
            }
            let mode: Mode = manual.contains(role) ? .manual : (rule.review ? .review : .propose)
            ordered.append(Step(id: role, title: rule.title, inputs: rule.inputs, operationID: rule.operation,
                                skill: skill?.identity, binding: nil, mode: mode))
        }

        do { try visit(target); stop = nil }
        catch { stop = error }
        steps = ordered
    }
}

extension MapBriefRequest {
    public enum Format: String, Sendable, CaseIterable {
        case pdf = "PDF", png = "PNG", svg = "SVG"
    }

    /// Explicit formats take precedence. Multiple formats need a human
    /// decision about which file to work on first.
    public var planTarget: MapWorkflowPlan.Role? {
        if asksAboutForm { return .mapForm }
        let words = Set(medium.uppercased().split { !$0.isLetter && !$0.isNumber }.map(String.init))
        let formats = Format.allCases.filter { words.contains($0.rawValue) }
        guard formats.count == 1, let format = formats.first else { return nil }
        let intent = SkillDiscovery.intent(original)
        let page = (intent.contains("layout") || intent.contains("page")) &&
            !intent.contains("map-only") && !intent.contains("map only")
        switch format {
        case .pdf: return .pagePDF
        case .png: return page ? .pagePNG : .rasterMap
        case .svg: return page ? .pageSVG : .svgMap
        }
    }

    public mutating func chooseFormat(_ format: Format) {
        let retained = medium.components(separatedBy: " · ").filter { !$0.isEmpty && Format(rawValue: $0) == nil }
        medium = (retained + [format.rawValue]).joined(separator: " · ")
    }
}
