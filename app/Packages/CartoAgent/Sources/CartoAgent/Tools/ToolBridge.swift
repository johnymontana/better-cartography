// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// The Foundation Models tool bridge of one agent run (#502): the manifest-built tools,
/// the phase router, the control tools' state and the run's revision and keys.
///
/// #329 builds one per run and, each turn, passes `generationTools(phase:request:)` as
/// `GenerationRequest.tools`; `SessionRunner` builds a `LanguageModelSession` with them
/// per request, so phase routing is per turn and a `switch_phase` takes effect on the
/// next generate (`controls.takePhaseSwitch()`). A `LanguageModelSession.DynamicProfile`
/// session is not wired here: that needs a Providers change, which #329 owns.
public struct ToolBridge: Sendable {
    public let catalog: ToolCatalog
    public let router: PhaseRouter
    public let controls: ControlState
    public let turn: TurnContext
    let invoker: any CapabilityInvoker

    public init(invoker: any CapabilityInvoker, runID: UUID) throws {
        let manifest = try CapabilityManifest.load(from: invoker)
        let turn = TurnContext(runID: runID, startingRevision: invoker.currentRevision())
        let catalog = try ToolCatalog(manifest: manifest, invoker: invoker, turn: turn)
        let controls = ControlState()
        let ranking = PhaseRanking(catalog: catalog)
        let controlTools: [any Tool] = [
            DiscoverCapabilitiesTool(invoker: invoker, turn: turn),
            InspectTool(invoker: invoker, manifest: manifest, turn: turn),
            SwitchPhaseTool(ranking: ranking, state: controls, turn: turn),
            AskUserTool(state: controls, turn: turn),
            FinishTool(state: controls, turn: turn),
        ]
        self.catalog = catalog
        self.router = PhaseRouter(catalog: catalog, controlTools: controlTools)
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
        turn.requireProposal(for: request, ranking: router.ranking)
        return routedTools(phase: phase, request: request)
    }

    /// The tools a `switch_phase` answer promised: their names equal
    /// `phaseSwitch.toolNames`, ranked for the same request (#564).
    public func generationTools(for phaseSwitch: PhaseSwitch) -> [any Tool] {
        // A phase request may tighten, never loosen, the host-goal latch.
        turn.requireProposal(for: phaseSwitch.request, ranking: router.ranking)
        return routedTools(phase: phaseSwitch.phase, request: phaseSwitch.request)
    }

    private func routedTools(phase: ToolPhase, request: RoutingRequest) -> [any Tool] {
        guard turn.requiresProposal else { return router.tools(for: phase, request: request) }
        return router.controlTools + router.ranking.proposalTools(for: phase, request: request,
            limit: PhaseRouter.maximumTools - router.controlTools.count).map { $0 as any Tool }
    }

    /// The next turn's tools: a pending `switch_phase` wins (taken, so it applies once),
    /// else `phase` and `request`.
    public func nextTurnTools(phase: ToolPhase, request: RoutingRequest) -> [any Tool] {
        turn.requireProposal(for: request, ranking: router.ranking)
        if let phaseSwitch = controls.takePhaseSwitch() { return generationTools(for: phaseSwitch) }
        return generationTools(phase: phase, request: request)
    }
}
