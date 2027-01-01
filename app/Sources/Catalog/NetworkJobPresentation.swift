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

    let title: String
    enum Source: String {
        case network = "Network"
        case bundled = "Offline"
        case localFiles = "Local files"
        case savedLayers = "Saved layers"
    }
    let source: Source
    var bundled: Bool { source == .bundled }

    init?(record: JobRecord, stages: [String], bundled: Bool, stopSent: Bool = false) {
        self.init(record: record, stages: stages, source: bundled ? .bundled : .network, stopSent: stopSent)
    }
    var sourceLabel: String { source.rawValue }

    /// A finished job shows the outcome instead of an active checklist.
    let liveStages: [String]
    let isLive: Bool

    func displayedStage(_ stage: String) -> String {
        Self.stageTitle(stage, source: source)
    }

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
    static func stageTitle(_ stage: String, source: Source = .network) -> String {
        if let slash = stage.firstIndex(of: "/") {
            let role = stage[..<slash].replacingOccurrences(of: "_", with: " ")
            return role.prefix(1).uppercased() + role.dropFirst() + " · " + stageTitle(String(stage[stage.index(after: slash)...]), source: source)
        }
        return switch stage {
        case "resolve_release": "Resolving release"
        case "read_footers": "Reading GeoParquet footers"
        case "list_tiles": "Listing tiles"
        case "download":
            switch source {
            case .localFiles: "Opening local files"
            case .savedLayers: "Reading saved layers"
            case .bundled: "Reading bundled cells"
            case .network: "Downloading"
            }
        case "verify":
            switch source {
            case .localFiles: "Verifying files and extracting features"
            case .savedLayers: "Verifying saved layers"
            case .bundled: "Verifying grid and source"
            case .network: "Verifying schema, CRS and feature counts"
            }
        case "clip_write": source == .bundled ? "Writing terrain cells" : "Keeping features in the area · writing working copy"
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
    init?(record: JobRecord, stages: [String], source: Source = .network, stopSent: Bool = false) {
        guard let operation = record.operationId, Self.operationIDs.contains(operation) else { return nil }
        self.source = source
        let recipe = operation == Self.recipeOperationID ? record.resultJson.flatMap {
            try? CatalogJSON.decode(CatalogRecipeOutcome.self, from: $0)
        } : nil
        let receipt = operation == Self.operationID && record.state == .completed ? record.resultJson.flatMap {
            try? CatalogJSON.decode(StudioTransfer.Result.self, from: $0)
        } : nil
        let incomplete = receipt.map { $0.snapshot.completeness != .complete } ?? false
        partial = recipe?.partial == true || incomplete
        state = record.state
        isLive = record.state == .queued || record.state == .running || record.state == .cancelling
        liveStages = isLive ? stages : []
        let prefix = "Adding "
        if !isLive, Self.addingOperationIDs.contains(operation), record.label.hasPrefix(prefix) {
            title = String(record.label.dropFirst(prefix.count))
        } else {
            title = record.label
        }
        let stage = record.progress?.stage
        let index = stage.flatMap { stages.firstIndex(of: $0) } ?? 0
        currentStageIndex = record.state == .completed ? stages.count : index
        canCancel = (record.state == .queued || record.state == .running) && !record.cancelRequested
        switch record.state {
        case .queued:
            detail = record.cancelRequested ? "Stop requested · waiting for the result" : "Waiting to start"
            systemImage = source == .network ? "arrow.down.circle" : "doc"
            progress = nil
        case .running, .cancelling:
            let name = stage.map { Self.stageTitle($0, source: source) } ?? "Starting"
            if record.state == .cancelling || record.cancelRequested {
                detail = "Stop requested · waiting for the result"
            } else if source == .network, stage.map(Self.isDownload) == true, let progress = record.progress {
                let total = progress.total.map(Self.bytes) ?? "an unknown size"
                detail = "\(name) · \(progress.done.formatted(.number)) of \(total)"
            } else if stage.map(Self.baseStage) == "list_tiles", let progress = record.progress, let total = progress.total {
                // #353: one HEAD per tile; board 14's job shows tiles, then MB.
                detail = "\(name) · \(progress.done.formatted(.number)) of \(total.formatted(.number)) tiles"
            } else {
                detail = name
            }
            systemImage = source == .network ? "arrow.down.circle" : "doc"
            if source == .network, stage.map({ Self.isDownload($0) || Self.baseStage($0) == "list_tiles" }) == true,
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
                let missing = recipe.roles.filter { $0.status != "added" && $0.status != "omitted" }
                    .map { $0.role + " (" + $0.status + ")" }
                result = missing.isEmpty ? "Partial basemap" : "Partial basemap · " + missing.joined(separator: ", ")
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
}
