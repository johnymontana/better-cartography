// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine

/// Presentation only. Quality/completion/backend decisions come from the engine.
enum TerrainRenderStatusText {
    static func summary(_ status: TerrainRenderStatusSpec) -> String {
        let quality = status.quality == .final ? "Final" : "Preview"
        let task: String
        switch status.stage {
        case .idle: task = "Relief idle"
        case .queued: task = "\(quality) relief queued"
        case .waitingForCapacity: task = "Waiting for terrain worker"
        case .preparing: task = "Preparing \(quality.lowercased()) relief"
        case .executing: task = "Rendering \(quality.lowercased()) relief"
        case .ready:
            task = status.displayedQuality == status.quality && !status.compatibleFallback
                ? "\(quality) relief ready" : "\(quality) relief available"
        case .failed: task = "Relief could not be rendered"
        case .cancelled: task = "Relief cancelled"
        }
        guard status.compatibleFallback, let shown = status.displayedQuality else { return task }
        return task + (shown == .preview ? " · showing previous Preview" : " · showing previous Final")
    }
}
