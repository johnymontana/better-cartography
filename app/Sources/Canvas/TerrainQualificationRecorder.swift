// Better Cartography — proprietary, see app/LICENSE.
// Opt-in Release qualification telemetry around the ordinary native draw path.
#if CANVAS_METRICS
import CartoEngine
import Foundation
import MetalKit

@MainActor
final class TerrainQualificationRecorder {
    private struct Pending {
        let report: TerrainCanvasReportSpec
        let before: Double
        let after: Double
        let visible: Bool
        let isVisibleNow: @MainActor () -> Bool
    }
    private let path: String?
    private var pending: [UInt64: Pending] = [:]
    private var next: UInt64 = 0
    private var writtenBytes = 0
    private var stopped = false
    private let rendererID = UUID().uuidString
    private static let maxFrames: UInt64 = 1024
    private static let maxPending = 64
    private static let maxBytes = 16 * 1024 * 1024

    init() {
        // The QA bundle supplies a fresh output path. No global environment,
        // app delegate, observer or persistent user preference is changed.
        let candidate = Bundle.main.object(forInfoDictionaryKey: "CartoTerrainQualificationLog") as? String
        path = candidate.flatMap { $0.hasPrefix("/") ? $0 : nil }
    }
    var enabled: Bool { path != nil }

    func willSubmit(_ report: TerrainCanvasReportSpec, before: Double, after: Double,
                   visible: Bool, isVisibleNow: @escaping @MainActor () -> Bool, drawable: any MTLDrawable) -> UInt64? {
        guard enabled, !stopped else { return nil }
        guard next < Self.maxFrames, pending.count < Self.maxPending else {
            // Report the cap after the caller has committed the drawable.
            return nil
        }
        next += 1
        let id = next
        let sample = Pending(report: report, before: before, after: after, visible: visible, isVisibleNow: isVisibleNow)
        pending[id] = sample
        // Register before command-buffer commit; every callback refers to the
        // exact report captured for this drawable, never a later status poll.
        drawable.addPresentedHandler { [weak self] drawable in
            let presented = drawable.presentedTime
            Task { @MainActor in self?.presented(id, at: presented) }
        }
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(10))
            guard let self, let sample = self.pending.removeValue(forKey: id) else { return }
            self.write(self.row(id, sample, event: "presentation_missing_after_10s", presented: nil))
        }
        return id
    }

    // Called only after commands.commit(). MainActor callback delivery cannot
    // remove the pending sample until the current synchronous draw returns.
    func didSubmit(_ id: UInt64?) {
        guard enabled, !stopped else { return }
        guard let id, let sample = pending[id] else {
            stop(reason: "frame_or_pending_cap")
            return
        }
        write(row(id, sample, event: "submitted", presented: nil))
    }

    func failed(_ message: String) {
        guard enabled, !stopped else { return }
        // Error category only. Source paths, document names and arbitrary error
        // strings are not written by this measurement channel.
        write(["event": "draw_failed", "renderer_id": rendererID, "category": message])
    }

    private func presented(_ id: UInt64, at time: Double) {
        guard let sample = pending.removeValue(forKey: id) else {
            if !stopped { write(["event": "late_or_unknown_presentation", "renderer_id": rendererID, "frame": id]) }
            return
        }
        write(row(id, sample, event: "presented", presented: time))
    }

    private func row(_ id: UInt64, _ sample: Pending, event: String, presented: Double?) -> [String: Any] {
        let report = sample.report
        var reasons: [String] = []
        if report.stale { reasons.append("stale_scene") }
        if !sample.visible { reasons.append("not_visible_at_submission") }
        if event == "presented", !sample.isVisibleNow() { reasons.append("not_visible_at_presentation_callback") }
        if report.images.isEmpty { reasons.append("no_terrain_images") }
        if !sample.before.isFinite || !sample.after.isFinite || sample.after < sample.before {
            reasons.append("invalid_ffi_bracket")
        }
        if let presented {
            if !presented.isFinite || presented <= 0 || presented < sample.after {
                reasons.append("invalid_presentation_time")
            }
        } else { reasons.append("not_presented") }
        let images: [[String: Any]] = report.images.map { image in
            var imageReasons: [String] = []
            if image.requestedQuality != .final || image.imageQuality != .final { imageReasons.append("not_final") }
            if !image.currentRequestImage || image.originRequestId != image.currentRequestId { imageReasons.append("origin_not_current_request") }
            if image.stage != .ready { imageReasons.append("not_ready") }
            if image.timings?.saturated == true { imageReasons.append("timing_overflow") }
            if image.requestAgeNs == nil { imageReasons.append("missing_request_age") }
            if image.imageIdentity == nil { imageReasons.append("missing_image_identity") }
            var value: [String: Any] = [
                "layer_id": image.layerId, "current_request_id": image.currentRequestId,
                "origin_request_id": image.originRequestId as Any? ?? NSNull(),
                "image_id": image.imageIdentity as Any? ?? NSNull(),
                "width": image.imageWidth, "height": image.imageHeight,
                "requested_quality": Self.qualityName(image.requestedQuality),
                "image_quality": image.imageQuality.map { Self.qualityName($0) } as Any? ?? NSNull(),
                "stage": Self.stageName(image.stage), "unqualified_reasons": imageReasons,
                "request_age_ns": image.requestAgeNs as Any? ?? NSNull(),
                "queue_ns": image.queueNs as Any? ?? NSNull(),
                "prepare_ns": image.prepareNs as Any? ?? NSNull(),
                "worker_ns": image.workerNs as Any? ?? NSNull(),
                "cpu_nodes": image.cpuNodes, "metal_nodes": image.metalNodes, "cache_hits": image.cacheHits,
                "fallback_reasons": image.fallbackReasons, "omitted_fallback_reasons": image.omittedFallbackReasons]
            if let age = image.requestAgeNs, let presented,
               let interval = TerrainPresentationInterval.make(requestAgeNs: age,
                    before: sample.before, after: sample.after, presented: presented) {
                value["request_to_present_lower_seconds"] = interval.lowerSeconds
                value["request_to_present_upper_seconds"] = interval.upperSeconds
            }
            if let timing = image.timings {
                value["nested_timings_ns"] = ["source_read_processing_warp": timing.sourceNs,
                    "crop": timing.cropNs, "node_wall": timing.nodeWallNs, "cpu_wall": timing.cpuNs,
                    "upload": timing.uploadNs, "gpu": timing.gpuNs, "readback": timing.readbackNs,
                    "display_warp_inclusive": timing.warpNs]
            }
            return value
        }
        return ["event": event, "renderer_id": rendererID, "frame": id,
                "ffi_before": sample.before, "ffi_after": sample.after,
                "presented_time": presented as Any? ?? NSNull(),
                "ffi_uncertainty_seconds": sample.after - sample.before,
                "target_width": report.targetWidth, "target_height": report.targetHeight,
                "scene_query_ns": report.sceneQueryNs, "render_submit_ns": report.renderSubmitNs,
                "ledger_limit_bytes": report.ledgerLimitBytes,
                "ledger_live_bytes": report.ledgerLiveBytes,
                "ledger_high_water_bytes": report.ledgerHighWaterBytes,
                "unqualified_reasons": reasons, "images": images]
    }

    private static func qualityName(_ value: TerrainRenderQualitySpec) -> String {
        switch value { case .preview: "preview"; case .final: "final" }
    }
    private static func stageName(_ value: TerrainRenderStageSpec) -> String {
        switch value {
        case .idle: "idle"
        case .queued: "queued"
        case .waitingForCapacity: "waiting_for_capacity"
        case .preparing: "preparing"
        case .executing: "executing"
        case .ready: "ready"
        case .failed: "failed"
        case .cancelled: "cancelled"
        }
    }

    private func stop(reason: String) {
        guard !stopped else { return }
        write(["event": "recording_stopped", "renderer_id": rendererID, "reason": reason,
               "unresolved_frames": pending.keys.sorted()])
        stopped = true
        pending.removeAll()
    }

    private func write(_ record: [String: Any]) {
        guard let path, !stopped else { return }
        do {
            var data = try JSONSerialization.data(withJSONObject: record, options: [.sortedKeys])
            data.append(10)
            guard data.count <= 256 * 1024, writtenBytes + data.count <= Self.maxBytes else {
                // Leave a bounded terminal receipt; never silently claim a full cohort.
                let terminal = Data("{\"event\":\"recording_stopped\",\"reason\":\"byte_cap\"}\n".utf8)
                try append(terminal, path: path)
                stopped = true
                pending.removeAll()
                return
            }
            try append(data, path: path)
            writtenBytes += data.count
        } catch {
            stopped = true
            pending.removeAll()
            // An absent/truncated report is a failed qualification, not a pass.
            NSLog("Terrain qualification recording failed (no source data logged)")
        }
    }
    private func append(_ data: Data, path: String) throws {
        if !FileManager.default.fileExists(atPath: path) {
            guard FileManager.default.createFile(atPath: path, contents: nil) else {
                throw CocoaError(.fileWriteUnknown)
            }
        }
        let file = try FileHandle(forWritingTo: URL(fileURLWithPath: path))
        defer { try? file.close() }
        let existing = try file.seekToEnd()
        guard existing + UInt64(data.count) <= UInt64(Self.maxBytes + 1024) else {
            throw CocoaError(.fileWriteOutOfSpace)
        }
        try file.write(contentsOf: data)
    }
}
#endif
