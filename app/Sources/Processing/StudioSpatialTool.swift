// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// These are the operation tags in carto-core/derived/process.rs.
/// Display simplification stays in Style and never alters the saved source.
enum StudioSpatialTool: String, CaseIterable, Identifiable {
    case extract, merge, clip, intersect, difference, dissolve, buffer, measure, nearest
    case byLocation = "by_location", nearestJoin = "nearest_join"

    var id: Self { self }
    var title: String {
        switch self {
        case .extract: "Extract by selection or field"
        case .merge: "Merge compatible layers"
        case .clip: "Clip to polygons"
        case .intersect: "Intersect with polygons"
        case .difference: "Difference from polygons"
        case .dissolve: "Dissolve by field"
        case .buffer: "Buffer"
        case .measure: "Measure length and area"
        case .nearest: "Nearest distance"
        case .byLocation: "Select or join by location"
        case .nearestJoin: "Join nearest feature"
        }
    }
    var group: String {
        switch self {
        case .extract, .merge, .dissolve: "Select and summarize"
        case .clip, .intersect, .difference: "Overlay"
        case .measure, .buffer, .nearest: "Distance"
        case .byLocation, .nearestJoin: "Spatial joins"
        }
    }

    static func parameters(_ request: DerivedVectorRequest) -> String {
        guard let process = request.process else {
            if let sample = request.sample { return "Band \(sample.band) · \(sample.sampling) · \(sample.scaling)" }
            return request.repair == true ? "Repair geometry" : "Extract features"
        }
        let op = process.operation
        var parts = [Self(rawValue: op.kind)?.title ?? op.kind, "EPSG:\(process.processingEpsg)"]
        if let setting = op.settings {
            let radius = setting.radius
            let value = radius.field ?? radius.expression ?? radius.value.map { String($0) } ?? "Unknown"
            parts.append("\(value.hasSuffix(".0") && radius.value != nil ? String(value.dropLast(2)) : value) \(unit(setting.unit))")
            parts.append("Planar · \(setting.cap) cap · \(setting.join) join")
            if setting.dissolve { parts.append("Dissolve") }
        }
        if let method = op.method { parts.append(method.capitalized) }
        if let u = op.unit { parts.append(unit(u)) }
        if let predicate = op.predicate { parts.append(predicate.replacingOccurrences(of: "_", with: " ")) }
        if let output = op.output { parts.append(output.mode.replacingOccurrences(of: "_", with: " ")) }
        if let filter = op.filter { parts.append([filter.field, filter.comparison, filter.value].compactMap { $0 }.joined(separator: " ")) }
        if let fields = op.groupBy, !fields.isEmpty { parts.append(fields.joined(separator: ", ")) }
        if let digits = process.decimalPlaces { parts.append("Precision · \(digits) decimal places") }
        return parts.joined(separator: " · ")
    }

    private static func unit(_ tag: String) -> String {
        switch tag {
        case "feet": "international feet"
        case "us_survey_feet": "US survey feet"
        default: tag
        }
    }
}

extension DerivedVectorRecipeModel {
    var studioBlocker: String? {
        if document.isLocked { return "Unlock the map to prepare a result." }
        if document.terrainRequests.isClosed { return "This map is closed." }
        if let listingError { return listingError }
        if !resultID.isEmpty {
            if selected == nil { return "Select an available recipe." }
            if document.state.isLocked(resultID) { return "Unlock the result layer to replace it." }
            return nil
        }
        if sourceID.isEmpty || !sources.contains(where: { $0.id == sourceID }) { return "Choose a local vector layer." }
        if keyColumn.isEmpty { return "Choose a unique key for the source." }
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return "Name the output layer." }
        if useKeys && listedKeys.isEmpty { return "Enter at least one key." }
        if processMode {
            if StudioSpatialTool(rawValue: spatial.kind) == nil { return "Choose a supported operation." }
            if (UInt32(spatial.epsg) ?? 0) == 0 { return "Enter a projected EPSG code." }
            if spatial.needsOther {
                guard sources.contains(where: { $0.id == spatial.other }), spatial.other != sourceID else {
                    return "Choose a different second layer."
                }
                if spatial.otherKey.isEmpty { return "Choose a unique key for the second layer." }
            }
            if spatial.input == nil { return "Check the distance, field or expression." }
        }
        if sampleMode, let sampleBandIssue { return sampleBandIssue }
        if sampleMode && input == nil { return "Choose a raster, band and valid sampling settings." }
        return nil
    }

    var guidance: String? {
        if listing.isLoading { return nil }
        if inspection != nil { return notice }
        if let blocker = studioBlocker {
            if let notice, sourceID.isEmpty { return notice }
            return blocker
        }
        return notice
    }

    var stageTitle: String {
        if listing.isLoading { return "Checking sources…" }
        if request.isLoading { return plan == nil ? "Checking inputs…" : "Preparing locally…" }
        if let preview {
            if !preview.conflicts.isEmpty { return "Review conflicts" }
            return "\(preview.rows.formatted()) \(preview.rows == 1 ? "feature" : "features") · Awaiting \(preview.request.replace == nil ? "Add" : "Replace")"
        }
        if let inspection { return "Geometry · \(inspection.findings.problemCount) \(inspection.findings.problemCount == 1 ? "finding" : "findings")" }
        if plan != nil { return "Estimate ready" }
        return "Set up recipe"
    }

    /// An inspection uses the complete source, even with a key list or
    /// an unfinished buffer. It never requests a derived output.
    var inspectionInput: DerivedVectorRequest? {
        guard repairMode || processMode else { return nil }
        if !resultID.isEmpty { return selected?.request }
        guard sources.contains(where: { $0.id == sourceID }), !keyColumn.isEmpty else { return nil }
        return DerivedVectorRequest(source: sourceID, keyColumn: keyColumn, keys: nil,
            name: name, replace: nil, repair: nil, process: nil, sample: nil)
    }

    var canInspect: Bool {
        inspectionInput != nil && !listing.isLoading && listingError == nil && !request.isLoading
            && !document.isLocked && !document.terrainRequests.isClosed
    }
}
