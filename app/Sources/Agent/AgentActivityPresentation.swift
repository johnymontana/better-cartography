// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Board 01 callout 5 / board 03, COLLAB-004. A projection of already observed
/// document state; reading this value never starts work or grants permission.
@MainActor
struct AgentActivityPresentation: Equatable {
    enum Kind: String, Equatable {
        case idle, history, preparing, working, waitingForYou
        case proposalReady, proposalNeedsReview, stopping, unresolved, unavailable
    }
    let kind: Kind
    let title: String
    let detail: String
    var spokenStatus: String {
        detail == title || detail.hasPrefix(title + ". ") ? detail : "\(title). \(detail)"
    }
    let systemImage: String
    let progress: Double?
    let isBusy: Bool
    let canStop: Bool
    let showsStop: Bool

    init(document: MapDocument) {
        let model = document.chatModel
        let proposal = document.proposalModel
        let value: (Kind, String, String, String, Bool)
        if model.stopping {
            // In-flight job callbacks may still change activity. They cannot
            // turn a Stop request into a claim of settlement or new preparation.
            value = (.stopping, "Stopping", "Stopping; waiting for actual in-flight results", "stop.fill", true)
        } else if let warning = model.pendingResult {
            value = (.unresolved, "Results pending", warning, "exclamationmark.circle", false)
        } else if model.question != nil || model.approval != nil || model.nativeInput != nil
                    || model.stage == .waitingForInput || model.stage == .waitingForApproval {
            let protection = model.protectionQuestionText(layers: document.state.layers.map { ($0.id, $0.name) })
                .map { "Needs your permission: " + $0 }
            let detail = model.question?.question
                ?? model.nativeInput.map(AgentChatModel.outcomeText)
                ?? protection
                ?? model.approval.map(AgentChatModel.outcomeText)
                ?? model.activity
            value = (.waitingForYou, "Waiting for you", detail, "person.crop.circle.badge.questionmark", false)
        } else if model.busy {
            if model.stage == .preparing {
                value = (.preparing, "Preparing", model.activity, "hourglass", true)
            } else {
                let title = switch model.stage {
                case .planning: "Planning"
                case .inspecting: "Inspecting"
                case .committing: "Applying"
                case .observing: "Checking results"
                default: model.activity
                }
                value = (.working, title, model.activity, "sparkles", true)
            }
        } else if proposal.hasProposal, let record = proposal.record {
            if proposal.applying {
                value = (.working, "Applying", "Applying the reviewed proposal.", "hourglass", true)
            } else if proposal.isBusy {
                value = (.preparing, "Preparing preview", "Preparing the proposal's Before and After images.", "hourglass", true)
            } else if let message = proposal.message {
                value = (.proposalNeedsReview, "Proposal needs review", message, "exclamationmark.circle", false)
            } else if proposal.isOutOfDate || proposal.status?.validity == "refresh_required" {
                value = (.proposalNeedsReview, "Proposal needs review",
                         "\(proposal.badge). Inspect the proposal in Assistant.", "exclamationmark.circle", false)
            } else if proposal.status?.validity != "current" {
                value = (.proposalNeedsReview, "Proposal needs review",
                         "The proposal's current status is unavailable. Inspect it in Assistant.", "exclamationmark.circle", false)
            } else if UInt64(clamping: document.state.revision) != record.baseRevision
                        || proposal.status?.currentRevision != UInt64(clamping: document.state.revision) {
                value = (.proposalNeedsReview, "Proposal needs review",
                         "The map changed. Inspect the proposal before applying it.", "exclamationmark.circle", false)
            } else if proposal.hasPreparedComparison && !proposal.isCardVisible {
                value = (.proposalReady, "Proposal parked", "Choose Resume proposal on the map.", "rectangle.on.rectangle", false)
            } else if proposal.locked {
                value = (.proposalNeedsReview, "Document locked", "Unlock the document to apply this proposal.", "lock", false)
            } else if !proposal.canApply {
                value = (.proposalNeedsReview, "Proposal needs review",
                         "The comparison is unavailable. Inspect the proposal in Assistant.", "exclamationmark.circle", false)
            } else {
                value = (.proposalReady, "Proposal ready", "\(record.title). Preview only; changes have not been applied.", "rectangle.on.rectangle", false)
            }
        } else if let unavailable = model.unavailable {
            value = (.unavailable, "Assistant unavailable", unavailable, "exclamationmark.circle", false)
        } else if model.loadingHistory {
            value = (.history, "Loading history", "Loading this map's recorded conversation.", "clock", true)
        } else {
            value = (.idle, model.activity, model.stopReceipt ?? model.activity, "sparkles", false)
        }
        kind = value.0; title = value.1; systemImage = value.3; isBusy = value.4
        detail = AgentChatModel.bounded(value.2)
        // The current owning run exposes no preparation-plan ordinal/total.
        // Load phases, token counts and tool budgets are not a plan denominator.
        progress = nil
        canStop = model.canStop
        showsStop = model.busy || model.stopping
    }
}
