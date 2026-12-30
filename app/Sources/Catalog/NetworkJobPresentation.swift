// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// How a catalog acquisition job (#336, `catalog.acquisition.run`) reads in
/// the toolbar pill and the job card (board 05). A pure mapping of the
/// engine's `JobRecord` and the plan's stage names: no logic of its own.
/// Byte counts are the engine's; an unknown total stays unknown.
struct NetworkJobPresentation: Equatable {
    static let operationID = "catalog.acquisition.run"
    /// A suggested basemap's one job (#361).
    static let recipeOperationID = "catalog.recipe.run"
    /// The network jobs the pill and the job model follow: the acquisition,
    /// a catalog refresh preview (#360) and a basemap recipe (#361).
    static let operationIDs: Set<String> = ["catalog.acquisition.run", "catalog.refresh.preview", "catalog.recipe.run"]
    /// The jobs that add to the map when they complete.
    static let addingOperationIDs: Set<String> = ["catalog.acquisition.run", "catalog.recipe.run"]

    /// "Adding Places".
    let title: String
    /// "download · 23,552 of 38,912 bytes", or the terminal outcome.
    let detail: String
    let systemImage: String
    /// The download's fraction while its total is known; else nil.
    let progress: Double?
    let canCancel: Bool
    let partial: Bool
    /// The index in `stages` of the stage the job is in; `stages.count` once
    /// it completed.
    let currentStageIndex: Int
    let state: JobState

    /// The job card's line for each engine stage name. A recipe role's
    /// stage (`places/download`) reads "Places · Downloading".
    static func stageTitle(_ stage: String) -> String {
        if let slash = stage.firstIndex(of: "/") {
            let role = stage[..<slash].replacingOccurrences(of: "_", with: " ")
            return role.prefix(1).uppercased() + role.dropFirst() + " · " + stageTitle(String(stage[stage.index(after: slash)...]))
        }
        return switch stage {
        case "resolve_release": "Resolving release"
        case "read_footers": "Reading GeoParquet footers"
        case "list_tiles": "Listing tiles"
        case "download": "Downloading"
        case "verify": "Verifying schema, CRS and feature counts"
        case "clip_write": "Keeping features in the area · writing working copy"
        case "add_layer": "Adding layer to the map"
        case "compare": "Comparing with your layer"
        case "add_group": "Adding group to the map"
        default: stage
        }
    }

    static func bytes(_ value: UInt64) -> String {
        value.formatted(.number) + " bytes"
    }

    /// `nil` for a job that is not a catalog acquisition.
    init?(record: JobRecord, stages: [String], stopSent: Bool = false) {
        guard let operation = record.operationId, Self.operationIDs.contains(operation) else { return nil }
        let recipe = operation == Self.recipeOperationID ? record.resultJson.flatMap {
            try? CatalogJSON.decode(CatalogRecipeOutcome.self, from: $0)
        } : nil
        let receipt = operation == Self.operationID && record.state == .completed ? record.resultJson.flatMap {
            try? CatalogJSON.decode(StudioTransfer.Result.self, from: $0)
        } : nil
        let incomplete = receipt.map { $0.snapshot.completeness != .complete } ?? false
        partial = recipe?.partial == true || incomplete
        title = record.label
        state = record.state
        let stage = record.progress?.stage
        let index = stage.flatMap { stages.firstIndex(of: $0) } ?? 0
        currentStageIndex = record.state == .completed ? stages.count : index
        canCancel = (record.state == .queued || record.state == .running) && !record.cancelRequested
        switch record.state {
        case .queued:
            detail = "Waiting to start"
            systemImage = "arrow.down.circle"
            progress = nil
        case .running, .cancelling:
            let name = stage.map(Self.stageTitle) ?? "Starting"
            if record.state == .cancelling || record.cancelRequested {
                detail = "Stop requested · waiting for the result"
            } else if stage.map(Self.isDownload) == true, let progress = record.progress {
                let total = progress.total.map(Self.bytes) ?? "an unknown size"
                detail = "\(name) · \(progress.done.formatted(.number)) of \(total)"
            } else if stage.map(Self.baseStage) == "list_tiles", let progress = record.progress, let total = progress.total {
                // #353: one HEAD per tile; board 14's job shows tiles, then MB.
                detail = "\(name) · \(progress.done.formatted(.number)) of \(total.formatted(.number)) tiles"
            } else {
                detail = name
            }
            systemImage = "arrow.down.circle"
            if stage.map({ Self.isDownload($0) || Self.baseStage($0) == "list_tiles" }) == true,
               let p = record.progress, let total = p.total, total > 0 {
                progress = min(1, Double(p.done) / Double(total))
            } else {
                progress = nil
            }
        case .completed:
            let result: String
            if let receipt, incomplete {
                result = "Added with limited coverage · \(LayerSourceText.delivered(receipt.snapshot))"
            } else if let recipe, recipe.partial {
                let missing = recipe.roles.filter { $0.status != "added" }.map { $0.role + " (" + $0.status + ")" }
                result = "Partial basemap · " + missing.joined(separator: ", ")
            } else {
                result = Self.addingOperationIDs.contains(operation) ? "Added to the map" : "Preview ready · nothing changed yet"
            }
            detail = record.cancelRequested || stopSent ? result + " · Stop arrived too late" : result
            systemImage = partial ? "exclamationmark.triangle" : "checkmark.circle"
            progress = nil
        case .cancelled:
            detail = "Cancelled · nothing was added"
            systemImage = "xmark.circle"
            progress = nil
        case .unknownEffect:
            detail = "Result unknown. Inspect the map and destination before retrying."
            systemImage = "exclamationmark.triangle"
            progress = nil
        case .failed:
            detail = record.diagnostic ?? "Failed · nothing was added"
            systemImage = "exclamationmark.triangle"
            progress = nil
        }
    }

    /// A stage name without its recipe role (`places/download` → `download`).
    static func baseStage(_ stage: String) -> String {
        stage.split(separator: "/").last.map(String.init) ?? stage
    }

    static func isDownload(_ stage: String) -> Bool { baseStage(stage) == "download" }

    /// Whether the job is still running (the pill shows it).
    var isLive: Bool { state == .queued || state == .running || state == .cancelling }
}
