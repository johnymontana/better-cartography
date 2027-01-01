// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A narrowly scoped setup, independent of the wording in a playbook, document
/// or generated response. Other layout work keeps its regular proposal route.
struct PageComposition: Sendable {
    static let confirm = "Set up page"
    static let cancel = "Cancel"
    static let frameName = "Main map"
    enum Workflow: String, Sendable {
        case orientation = "frame-orientation"
        case press = "press-color-review"
        case fit = "compose-page"
        case furniture = "map-furniture"
        case legend = "legend-review"
        case credits = "source-credits"
        case requiredNames = "required-names"
        case preflight = "page-preflight"
        case export = "page-export"
        case describe = "map-description"

        var edits: Set<String> {
            switch self {
            case .orientation: ["page.frame_grid.set", "page.north_arrow.add"]
            case .fit: ["page.tree.add", "art.frame.add"]
            case .credits: ["page.attribution.add", "art.text.add"]
            case .preflight, .requiredNames, .describe, .press: []
            case .export: [PageExport.operation]
            case .legend: ["page.legend_override.apply"]
            case .furniture: ["art.text.add", "page.legend.add", "page.scale_bar.add", "page.legend_override.apply"]
            }
        }
    }
    let workflow: Workflow
    let landscape: Bool
    var orientation: FrameOrientation.Request?
    var names: RequiredNames?
    var proof = false
    var legendOnly = false
    var legendRequest: LegendReview.Request?
    var exportRequest: PageExport.Request?
    var pageName: String { landscape ? "A4 landscape" : "A4 portrait" }
    var trim: String { landscape ? "297 × 210 mm" : "210 × 297 mm" }
    private static let pointsPerMM = 72.0 / 25.4

    /// Only the complete, trusted human goal can open this route. Never strip
    /// quoted names or trailing qualifications to turn another goal into this one.
    static func request(_ goal: String) -> Self? {
        let text = goal.lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")
        if let orientation = FrameOrientation.Request(text) {
            return Self(workflow: .orientation, landscape: false, orientation: orientation)
        }
        if let request = RequiredNames(goal) {
            return Self(workflow: .requiredNames, landscape: false, names: request)
        }
        if PressColorReview.matches(text) { return Self(workflow: .press, landscape: false) }
        if let request = PageExport.Request(text) {
            return Self(workflow: .export, landscape: false, exportRequest: request)
        }
        if MapDescription.matches(text) { return Self(workflow: .describe, landscape: false) }
        if PagePreflight.matches(text) {
            return Self(workflow: .preflight, landscape: false, proof: text.contains("proof"))
        }
        if SourceCredits.matches(text) { return Self(workflow: .credits, landscape: false) }
        if let request = LegendReview.Request(text) {
            return Self(workflow: .legend, landscape: false, legendRequest: request)
        }
        if MapFurniture.addKey(text) { return Self(workflow: .furniture, landscape: false, legendOnly: true) }
        if MapFurniture.matches(text) { return Self(workflow: .furniture, landscape: false) }
        let paper = #"(?:an? |the )?(?:(?:portrait|landscape) a4|a4(?: portrait| landscape)?)"#
        let fit = #"(?:fit|place|put) (?:this |the |my )?(?:current )?(?:map|view|map view) (?:on|onto|in|to) "# + paper + #"(?: page| sheet)?"#
        let create = #"(?:make|create|add|set up) "# + paper + #" page with (?:a |one )?map frame"#
        let pattern = #"^(?:(?:can|could|would) you )?(?:please )?(?:"# + fit + "|" + create + #")[.!?]?$"#
        guard text.range(of: pattern, options: .regularExpression) != nil else { return nil }
        return Self(workflow: .fit, landscape: text.contains("landscape"))
    }

    struct Review: Sendable {
        let runID: UUID
        let revision: UInt64
        let pageID: String?
        let question: PendingQuestion
        var orientation: FrameOrientation?
        var namesFrame: String?
        var press: PressColorReview?
        var furniture: MapFurniture?
        var legend: LegendReview?
        var credits: SourceCredits?
        var export: PageExport?
        var description: MapDescription?
    }

    enum Status: Sendable {
        case review(Review)
        case approval(PageExport.Delivery)
        case description(MapDescriptionDraft)
        case cancelled
        case done(String)
        case blocked(String)
    }

    /// Only the host workflow below constructs these actions. An SDK call
    /// never has this value, even when its JSON matches the requested action.
    struct Edit: Sendable {
        let operation: String
        let arguments: JSONValue
        let revision: UInt64
        fileprivate init(_ operation: String, _ arguments: JSONValue, revision: UInt64) {
            self.operation = operation
            self.arguments = arguments
            self.revision = revision
        }
    }

    struct Block: Error { let reason: String; init(_ reason: String) { self.reason = reason } }
    struct Page: Decodable, Sendable {
        let id: String
        let sizePt, marginsPt: [Double]
        func matches(_ request: PageComposition) -> Bool {
            let mm = sizePt.map { $0 / pointsPerMM }
            guard mm.count == 2 else { return false }
            let target = request.landscape ? [297.0, 210.0] : [210.0, 297.0]
            return abs(mm[0] - target[0]) < 0.01 && abs(mm[1] - target[1]) < 0.01
        }
        var printable: [Double]? {
            guard marginsPt.count == 4, sizePt.count == 2 else { return nil }
            let box = [marginsPt[3], marginsPt[0], sizePt[0] - marginsPt[1], sizePt[1] - marginsPt[2]]
            return box[2] > box[0] && box[3] > box[1] ? box : nil
        }
    }
    struct Art: Decodable, Sendable {
        struct Node: Decodable, Sendable {
            struct Kind: Decodable, Sendable {
                let type: String
                let clip: JSONValue?
                let frame: JSONValue?
                let content, units: String?
            }
            let id, name: String
            let locked, visible: Bool
            let kind: Kind
        }
        let pageId: String
        let parentId: String?
        let node: Node
        let boundsPt: [Double]
    }
    struct Frame: Decodable, Sendable {
        let pageId, crs: String
        let node: Art.Node
        let scaleDenominator, rotationDeg: Double
        let extent: [Double]
    }
    private struct View: Decodable {
        let minX, minY, maxX, maxY: Double
        var bounds: [Double] { [minX, minY, maxX, maxY] }
    }

    /// Run under TurnContext's serial action slot. Every read and write goes
    /// through the normal capability, evidence, Stop and engine policy checks.
    struct Dispatch {
        let bridge: ToolBridge
        let monitor: AgentRunMonitor
        var revision: UInt64

        mutating func call<T: Decodable>(_ id: String, _ arguments: JSONValue = .object([:]),
                                        edit: Edit? = nil) throws -> T {
            guard let tool = bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.isImplemented, (tool.row.kind == "inspect") == (edit == nil),
                  monitor.currentRevision() == revision else { throw Block("The map changed or the operation is unavailable.") }
            guard monitor.reserveWorkflowCall() else { throw Block("Stopped or out of time or tool calls.") }
            let response = tool.run(argumentsJSON: arguments.jsonText, expectedRevision: edit?.revision, pageEdit: edit)
            guard case .success(let actual, let result, _) = response.outcome else {
                throw Block("\(id) returned \(response.outcome.tag).")
            }
            guard actual == revision + (edit == nil ? 0 : 1) else { throw Block("The map changed during setup.") }
            revision = actual
            if let raw = result as? T { return raw }
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            return try decoder.decode(T.self, from: Data(result.jsonText.utf8))
        }

        func stage(_ delivery: PageExport.Delivery) throws -> Status {
            let id = PageExport.operation
            let args = delivery.arguments
            guard monitor.currentRevision() == revision, delivery.selection.revision == revision,
                  bridge.turn.pageWorkflow == .export, bridge.turn.runID == delivery.selection.runID,
                  let tool = bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                  tool.row.kind == "job", tool.row.isImplemented, monitor.remainingWorkflowCalls >= 2,
                  monitor.reserveWorkflowCall() else { throw Block("Start a fresh page export and check the destination.") }
            let edit = Edit(id, args, revision: revision)
            let result = tool.run(argumentsJSON: args.jsonText, expectedRevision: revision, pageEdit: edit)
            guard case .needsApproval = result.outcome else {
                throw Block("No matching file approval was staged. Inspect History and the destination before retrying.")
            }
            return .approval(delivery)
        }

        mutating func add<T: Decodable>(_ id: String, _ args: JSONValue) throws -> T {
            try call(id, args, edit: Edit(id, args, revision: revision))
        }
    }

    func inspect(bridge: ToolBridge, monitor: AgentRunMonitor, notices: [String: SourceNotice] = [:],
                 layout: LayoutTarget = .init()) async -> Status {
        await run(bridge: bridge, monitor: monitor, confirmed: nil, notices: notices, layout: layout)
    }

    func answer(_ text: String, review: Review, bridge: ToolBridge, monitor: AgentRunMonitor,
                destination: URL? = nil) async -> Status {
        guard text != Self.cancel else { return .cancelled }
        guard review.runID == bridge.turn.runID, bridge.turn.pageWorkflow == workflow else {
            return .blocked("The original setup is no longer active. Request a fresh setup.")
        }
        return await run(bridge: bridge, monitor: monitor, confirmed: review, reply: text, destination: destination)
    }

    private func run(bridge: ToolBridge, monitor: AgentRunMonitor, confirmed: Review?, reply: String = "",
                     notices: [String: SourceNotice] = [:], layout: LayoutTarget = .init(), destination: URL? = nil) async -> Status {
        await bridge.turn.withActionSlot { revision in
            var session = Dispatch(bridge: bridge, monitor: monitor, revision: revision)
            do {
                guard bridge.turn.pageWorkflow == workflow else { throw Block("The page request changed.") }
                if let confirmed {
                    guard confirmed.revision == revision, monitor.currentRevision() == revision else {
                        throw Block("The map changed after review. Request a fresh setup.")
                    }
                }
                switch workflow {
                case .orientation:
                    guard let orientation else { throw Block("Choose a grid or an orientation check.") }
                    if let confirmed {
                        guard let plan = confirmed.orientation else { return .cancelled }
                        return try plan.answer(reply, session: &session)
                    }
                    return try FrameOrientation.inspect(orientation, layout: layout, session: &session)
                case .export:
                    if let export = confirmed?.export {
                        guard let destination else { return .cancelled }
                        return try session.stage(export.delivery(to: destination))
                    }
                    guard let exportRequest else { throw Block("Specify one page and one format.") }
                    return try exportRequest.review(layout, session: &session)
                case .requiredNames:
                    guard let names else { throw Block("Supply the list of names to review.") }
                    return try names.inspect(layout, confirmed: confirmed, reply: reply, session: &session)
                case .describe:
                    if let plan = confirmed?.description { return try plan.answer(reply, session: &session) }
                    return try MapDescription.inspect(layout, session: &session)
                case .press:
                    if let plan = confirmed?.press { return try plan.answer(reply, session: &session) }
                    return try PressColorReview.inspect(layout, session: &session)
                case .preflight:
                    let result = try PagePreflight.inspect(layout, proof: proof, session: &session)
                    return .done(result.message)
                case .fit:
                    guard let confirmed else { return try inspect(session: &session) }
                    guard reply == Self.confirm else { return .cancelled }
                    return try apply(confirmed, session: &session)
                case .credits:
                    if let plan = confirmed?.credits { return try plan.answer(reply, session: &session) }
                    return try SourceCredits.inspect(notices: notices, session: &session)
                case .legend:
                    if let plan = confirmed?.legend { return try plan.answer(reply, session: &session) }
                    guard let legendRequest else { throw Block("Request a fresh legend review.") }
                    return try LegendReview.inspect(layout, request: legendRequest, session: &session)
                case .furniture:
                    if let confirmed, let plan = confirmed.furniture {
                        return try plan.answer(reply, session: &session)
                    }
                    return try MapFurniture.inspect(session: &session, legendOnly: legendOnly)
                }
            } catch {
                let reason = (error as? Block)?.reason ?? "A page or frame could not be verified."
                let edited = session.revision > revision ? " Some changes remain. Use Undo to remove them." : ""
                return .blocked("\(reason)\(edited) Check the map in Layout before continuing.")
            }
        }
    }

    private func inspect(session: inout Dispatch, added: Art? = nil) throws -> Status {
        let pages: [Page] = try session.call("page.tree.list")
        let artwork: [Art] = try session.call("art.tree.list")
        let view: View = try session.call("view.extent.get")
        let crs: String = try session.call("projection.crs.get")
        guard view.maxX > view.minX, view.maxY > view.minY, !crs.isEmpty else { throw Block("Check the map view and CRS.") }

        let matching = pages.filter { $0.matches(self) }
        let pageIDs = Set(matching.map(\.id))
        let items = artwork.filter { pageIDs.contains($0.pageId) }
        let frames = items.filter { $0.node.kind.type == "frame" }
        let named = frames.filter { $0.node.name == Self.frameName }
        let candidates = named.isEmpty ? frames : named
        guard candidates.count <= 1 else { throw Block("More than one frame could be the target.") }
        if let item = candidates.first, let page = matching.first(where: { $0.id == item.pageId }) {
            if let added {
                guard added.pageId == page.id, added.node.id == item.node.id, item.node.name == Self.frameName else {
                    throw Block("The new frame identity could not be verified.")
                }
            }
            let frame: Frame = try session.call("art.frame.get", .object(["art_id": .string(item.node.id)]))
            guard frame.pageId == page.id, frame.node.id == item.node.id else { throw Block("The frame changed.") }
            guard frame.crs == crs else {
                throw Block("This frame uses a different CRS. Relief will be omitted. Use the project CRS.")
            }
            guard !frame.node.locked else { throw Block("This map frame is locked. Its position and view were preserved.") }
            guard frame.node.visible, item.parentId == nil, frame.node.kind.clip != .bool(false),
                  let box = page.printable, contains(box, item.boundsPt), frame.rotationDeg == 0,
                  (1...1e10).contains(frame.scaleDenominator), contains(frame.extent, view.bounds) else {
                throw Block("The existing frame cannot be verified as a clipped, printable fit for the whole view.")
            }
            guard session.monitor.currentRevision() == session.revision else { throw Block("The map changed during verification.") }
            let verb = added == nil ? "Reused" : "Verified"
            let scale = frame.scaleDenominator.formatted(.number.precision(.fractionLength(0...3)))
            return .done("\(verb) \(pageName), \(trim), page \(page.id). Frame \(item.node.id) fits the whole view at 1∶\(scale) in the project CRS. Check relief in a page proof before delivery.")
        }

        guard added == nil else { throw Block("Could not find the new frame on the requested page.") }
        guard matching.count <= 1 else { throw Block("More than one page matches the requested size.") }
        guard !items.contains(where: { $0.node.locked }) else { throw Block("Locked artwork occupies this page.") }
        guard items.isEmpty else { throw Block("This page has other artwork. Choose where to place the frame.") }
        let page = matching.first
        if let page, page.printable == nil { throw Block("The page has no printable area inside its margins.") }
        let action = page.map { "Add a frame to existing page \($0.id)" } ?? "Add a page with 10 mm margins and a frame"
        let prompt = "\(action)? \(pageName) · \(trim). “\(Self.frameName)” will fit the current view at a round scale in the project CRS."
        return .review(Review(runID: session.bridge.turn.runID, revision: session.revision, pageID: page?.id,
                              question: PendingQuestion(question: prompt, options: [Self.confirm, Self.cancel])))
    }

    private func apply(_ review: Review, session: inout Dispatch) throws -> Status {
        // Reserve room for both additions and the five independent read-backs
        // before the first write. A later Stop never triggers an automatic undo.
        let count = review.pageID == nil ? 7 : 6
        guard session.monitor.remainingWorkflowCalls >= count else { throw Block("Not enough tool calls to set up and verify a page.") }
        let target: String
        if let pageID = review.pageID { target = pageID }
        else {
            let margin = JSONValue.number(10 * Self.pointsPerMM)
            let page: Page = try session.add("page.tree.add", .object([
                "name": .string(pageName), "size": .string("A4"), "landscape": .bool(landscape),
                "margins_pt": .array(Array(repeating: margin, count: 4))
            ]))
            guard page.matches(self), page.printable != nil else { throw Block("The added page has an unexpected trim or margin box.") }
            target = page.id
        }
        // The engine's art.frame.add fits the current view in the margin box,
        // including geographic/projected CRS units and nominal scale rounding.
        let frame: Art = try session.add("art.frame.add", .object([
            "page_id": .string(target), "name": .string(Self.frameName), "clip": .bool(true)
        ]))
        guard frame.pageId == target else { throw Block("The new frame is on an unexpected page.") }
        return try inspect(session: &session, added: frame)
    }

    private func contains(_ outer: [Double], _ inner: [Double]) -> Bool {
        guard outer.count == 4, inner.count == 4, inner[2] > inner[0], inner[3] > inner[1] else { return false }
        let tolerance = max(1, outer[2] - outer[0], outer[3] - outer[1]) * 1e-9
        return outer[0] <= inner[0] + tolerance && outer[1] <= inner[1] + tolerance &&
            outer[2] >= inner[2] - tolerance && outer[3] >= inner[3] - tolerance
    }
}
