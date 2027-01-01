// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// One editable request per selected terrain layer. The editor, inspector,
/// Activity and the Stop command all refer to this same engine operation.
@MainActor @Observable
final class StudioTerrainVectors {
    struct Draft: Equatable {
        var interval = "100", base = "0", indexEvery = "5", indexOffset = "0"
        var feet = false, simplify = false
        var tolerance = "1"
        var aspect = false
        var boundaries = "0, 5, 15, 30, 45, 90"
        var customArea = false, replace = false
        var column = "0", row = "0", width = "", height = ""
    }

    let document: MapDocument
    let sourceID: String
    let contours: Bool
    let generated: Bool
    let grid: String
    let run = TerrainVectorRecipeRun()
    var guidance: AgentClassReview?
    private let original: Draft
    var name: String
    var draft: Draft {
        didSet {
            guard oldValue != draft, run.jobID != nil || run.message != nil else { return }
            run.discard("Parameters changed. Run again to review the updated result.")
        }
    }

    init(document: MapDocument, id: String, contours: Bool) throws {
        self.document = document
        sourceID = id
        self.contours = contours
        name = contours ? "Contours" : "Terrain classes"
        var d = Draft()
        if contours {
            let info = try document.engine.contourSourceInfo(layerId: id)
            grid = "\(info.width) × \(info.height)"
            d.interval = String(info.interval)
            d.base = String(info.base)
            d.feet = info.feet
            d.indexEvery = String(info.indexEvery)
            d.indexOffset = String(info.indexOffset)
            d.replace = info.generated
            if let value = info.simplifyToleranceM { d.simplify = true; d.tolerance = String(value) }
            d.customArea = info.aoi != nil
            d.column = String(info.aoi?.column ?? 0)
            d.row = String(info.aoi?.row ?? 0)
            d.width = String(info.aoi.map { UInt64($0.width) } ?? info.width)
            d.height = String(info.aoi.map { UInt64($0.height) } ?? info.height)
        } else {
            let info = try document.engine.classSourceInfo(layerId: id)
            grid = "\(info.width) × \(info.height)"
            d.aspect = info.kind == .aspect
            d.boundaries = info.boundariesDeg.map { String($0) }.joined(separator: ", ")
            d.replace = info.generated
            d.customArea = info.aoi != nil
            d.column = String(info.aoi?.column ?? 0)
            d.row = String(info.aoi?.row ?? 0)
            d.width = String(info.aoi.map { UInt64($0.width) } ?? info.width)
            d.height = String(info.aoi.map { UInt64($0.height) } ?? info.height)
        }
        generated = d.replace
        original = d
        draft = d
    }

    var pending: Bool { run.jobID != nil || original != draft || name != (contours ? "Contours" : "Terrain classes") }
    var source: String { document.state.layers.first { $0.id == sourceID }?.name ?? "Missing input" }
    var parameters: String {
        if contours { return "Every \(draft.interval) \(draft.feet ? "international feet" : "metres") · base \(draft.base)" }
        return "\(draft.aspect ? "Aspect" : "Slope") · \(draft.boundaries)°"
    }

    var problem: String? {
        let d = draft
        if document.isLocked { return "Unlock the map to run this recipe." }
        guard !document.terrainRequests.isClosed, document.state.layers.contains(where: { $0.id == sourceID })
            else { return "Choose an available elevation input." }
        if d.replace && (!generated || document.state.isLocked(sourceID)) { return "Unlock this layer to replace it." }
        if let guidance {
            guard document.engine.revision() == guidance.request.revision,
                  document.state.selectedLayerID == sourceID, !document.state.isProtectedFromAssistant(sourceID)
            else { return "The selected surface changed. Review the current input again." }
            if let ranges, ranges.count > (d.aspect ? 8 : 6) {
                return "The default colours would repeat. Use up to eight aspect sectors or five slope classes."
            }
        }
        if d.customArea {
            let minimum: UInt32 = contours ? 2 : 1
            guard (Int64(d.column) ?? -1) >= 0, (Int64(d.row) ?? -1) >= 0,
                  (UInt32(d.width) ?? 0) >= minimum, (UInt32(d.height) ?? 0) >= minimum
                else { return "Enter a nonnegative column and row and dimensions of at least \(minimum)." }
        }
        if contours {
            guard positive(d.interval) else { return "Enter a positive contour interval." }
            guard Double(d.base)?.isFinite == true else { return "Enter a finite base elevation." }
            guard (UInt32(d.indexEvery) ?? 0) > 0 else { return "Index every one or more contours." }
            guard Int64(d.indexOffset) != nil else { return "Enter a whole index level offset." }
            if d.simplify && !positive(d.tolerance) { return "Enter a positive tolerance in ground metres." }
        } else if ranges == nil {
            return d.aspect ? "Enter 2–256 increasing aspect starts from 0° up to but excluding 360°." :
                "Enter 2–257 increasing slope boundaries from 0° through 90°."
        }
        return nil
    }

    private func positive(_ text: String) -> Bool {
        guard let n = Double(text) else { return false }
        return n.isFinite && n > 0
    }

    private var ranges: [Double]? {
        let parts = draft.boundaries.components(separatedBy: ",")
        let values = parts.compactMap { Double($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
        guard values.count == parts.count, (2...(draft.aspect ? 256 : 257)).contains(values.count),
              values.allSatisfy(\.isFinite), zip(values, values.dropFirst()).allSatisfy(<),
              let first = values.first, let last = values.last,
              draft.aspect ? (first >= 0 && last < 360) : (first == 0 && last == 90) else { return nil }
        return values
    }

    var status: String {
        if run.request.isLoading { return contours ? "Preparing contours…" : "Preparing classes…" }
        if let count = run.featureCount {
            let noun = contours ? "contours" : "polygons"
            return "\(count.formatted()) \(noun) · Awaiting \(draft.replace ? "Replace" : "Add")"
        }
        return "Set up recipe"
    }

    var canAdd: Bool {
        run.featureCount != nil && (guidance == nil || run.featureCount != 0) && !run.request.isLoading && problem == nil &&
            (draft.replace || !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    @discardableResult func start() -> Task<Void, Never>? {
        guard problem == nil, !run.request.isLoading, run.featureCount == nil else { return nil }
        let d = draft
        let target = d.replace ? sourceID : nil
        let x = Int64(d.column) ?? 0, y = Int64(d.row) ?? 0
        let w = UInt32(d.width) ?? 0, h = UInt32(d.height) ?? 0
        if contours {
            guard let interval = Double(d.interval), let base = Double(d.base),
                  let every = UInt32(d.indexEvery), let offset = Int64(d.indexOffset) else { return nil }
            return run.run(.contours(.init(sourceLayerId: sourceID, interval: interval, base: base,
                feet: d.feet, indexEvery: every, indexOffset: offset,
                simplifyToleranceM: d.simplify ? Double(d.tolerance) : nil,
                aoi: d.customArea ? .init(column: x, row: y, width: w, height: h) : nil,
                replaceLayerId: target, parentId: nil)), in: document)
        }
        guard let ranges else { return nil }
        return run.run(.classes(.init(sourceLayerId: sourceID, kind: d.aspect ? .aspect : .slope, boundariesDeg: ranges,
            aoi: d.customArea ? .init(column: x, row: y, width: w, height: h) : nil,
            replaceLayerId: target, parentId: nil)), in: document)
    }

    @discardableResult func add() -> Bool {
        guard canAdd else { return false }
        let verb = draft.replace ? "Regenerate" : "Generate"
        let count = run.featureCount
        guard run.add(to: document, name: name, action: verb + (contours ? " Contours" : " Class Polygons")) else { return false }
        if let guidance, let count, let ranges, let layer = document.state.selectedLayerID {
            guidance.published(engine: document.engine, layer: layer, source: sourceID, count: count,
                               aspect: draft.aspect, boundaries: ranges)
        }
        return true
    }
}
