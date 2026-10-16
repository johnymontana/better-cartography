// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// The Foundation Models tool bridge of one agent run (#502): the manifest-built tools,
/// the phase router, the control tools' state and the run's revision and keys.
///
/// The runner captures the tools in one immutable DynamicProfile per outer
/// generation. SDK-internal continuations keep that window and schema; a phase
/// switch or admitted plan changes presentation only on the next generation.
public struct ToolBridge: Sendable {
    public let catalog: ToolCatalog
    public let router: PhaseRouter
    public let controls: ControlState
    public let turn: TurnContext
    let invoker: any CapabilityInvoker

    public init(invoker: any CapabilityInvoker, runID: UUID, domainWindow: DomainToolWindow = .two) throws {
        let manifest = try CapabilityManifest.load(from: invoker)
        let turn = TurnContext(runID: runID, startingRevision: invoker.currentRevision())
        let catalog = try ToolCatalog(manifest: manifest, invoker: invoker, turn: turn)
        let controls = ControlState()
        let ranking = PhaseRanking(catalog: catalog)
        let controlTools: [any Tool] = [
            DiscoverCapabilitiesTool(invoker: invoker, turn: turn),
            InspectTool(invoker: invoker, manifest: manifest, turn: turn, ranking: ranking, controls: controls, domainWindow: domainWindow),
            try SwitchPhaseTool(ranking: ranking, state: controls, turn: turn, domainWindow: domainWindow),
            AskUserTool(state: controls, turn: turn),
            FinishTool(state: controls, turn: turn),
        ]
        self.catalog = catalog
        self.router = PhaseRouter(catalog: catalog, controlTools: controlTools, domainWindow: domainWindow)
        self.controls = controls
        self.turn = turn
        self.invoker = invoker
    }

    /// Before each turn: the revision the turn's context is read at.
    public func beginTurn() {
        turn.resync(to: invoker.currentRevision())
    }

    /// The tools of one turn: the five control tools and the phase's ranked domain tools.
    public func generationTools(phase: ToolPhase, request: RoutingRequest) -> [any Tool] {
        generationTools(phase: phase, request: request, presentation: .needsPlan)
    }

    func generationTools(phase: ToolPhase, request: RoutingRequest, presentation: GoalPlanPresentation) -> [any Tool] {
        let tools = router.tools(for: phase, request: request, eligibility: presentation.domainEligibility).map { tool -> any Tool in
            if let control = tool as? SwitchPhaseTool { return control.presenting(presentation) }
            if let control = tool as? InspectTool { return control.presenting(presentation) }
            if let capability = tool as? ManifestTool { return capability.presenting(presentation) }
            return tool
        }
        controls.configure(phase: phase, request: request, toolNames: tools.map(\.name))
        return tools
    }

    /// The tools a `switch_phase` answer promised: their names equal
    /// `phaseSwitch.toolNames`, ranked for the same request (#564).
    public func generationTools(for phaseSwitch: PhaseSwitch) -> [any Tool] {
        generationTools(phase: phaseSwitch.phase, request: phaseSwitch.request)
    }

    /// The next turn's tools: a pending `switch_phase` wins (taken, so it applies once),
    /// else `phase` and `request`.
    public func nextTurnTools(phase: ToolPhase, request: RoutingRequest) -> [any Tool] {
        nextTurnTools(phase: phase, request: request, presentation: .needsPlan)
    }

    func nextTurnTools(phase: ToolPhase, request: RoutingRequest, presentation: GoalPlanPresentation) -> [any Tool] {
        if let switched = controls.takePhaseSwitch() {
            return generationTools(phase: switched.phase, request: switched.request, presentation: presentation)
        }
        return generationTools(phase: phase, request: request, presentation: presentation)
    }
}
