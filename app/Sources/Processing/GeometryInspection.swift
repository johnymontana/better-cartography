// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct GeometryInspectionInput: Encodable, Sendable {
    let source, keyColumn: String
    let coverageTolerance: Double?
}

struct GeometryIssue: Decodable, Equatable, Sendable {
    let key: String
    let neighbor: String?
    let rowId: Int64
    let reason: String
    let bounds: [Double]?

    var title: String {
        switch reason {
        case "invalid_holes": "Invalid polygon holes"
        case "duplicate_geometry": "Another feature has identical coordinates"
        case "duplicate_vertices": "Repeated neighboring vertices"
        case "collapsed": "Geometry collapses to a lower dimension"
        case "empty": "Empty geometry"
        case "missing": "Missing geometry"
        case "narrow_gap": "Narrow gap between polygons"
        case "overlap": "Overlapping polygons"
        case "unmatched_edge": "Shared edges do not match"
        case "self_intersection": "Self-intersecting ring"
        default: reason.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
}

struct GeometryInspection: Decodable, Sendable {
    struct Findings: Decodable, Sendable {
        let rows, invalid, emptyOrMissing, problemCount: UInt64
        let coverageChecked: Bool
        let diagnostics: [GeometryIssue]
        let warnings: [String]
    }
    let documentId, crs, snapshot: String
    let revision: UInt64
    let findings: Findings
}

struct GeometryRepairReview: Decodable, Sendable {
    struct Shape: Decodable, Sendable {
        let geometryType: String
        let pieces: UInt64
        let area, length: Double

        var summary: String {
            "\(geometryType) · \(pieces.formatted()) pieces · area \(area.formatted()) · length \(length.formatted())"
        }
    }
    struct Change: Decodable, Sendable {
        let key: String
        let before, after: Shape?
        let collapsedPieces: UInt64
        let emptyOrMissing: Bool
    }
    let algorithm: String
    let changed, collapsed, emptyOrMissing: UInt64
    let changes: [Change]
}

struct GeometryCheckSettings: View {
    @Bindable var model: DerivedVectorRecipeModel

    var body: some View {
        GroupBox("Inspect the whole source") {
            VStack(alignment: .leading, spacing: 8) {
                Text("Check up to 4,096 features for invalid, missing or repeated geometry. Select a diagnostic in Recipe results to locate the feature.")
                Toggle("Check shared polygon edges", isOn: $model.coverage)
                if model.coverage {
                    LabeledContent("Gap width") {
                        TextField("Gap width", text: $model.tolerance)
                            .accessibilityLabel("Gap width in source coordinates")
                    }
                    Text("Zero checks edge agreement and overlaps. Enter a positive width in source coordinates to include narrow gaps. Supports up to 128 individually valid polygons.")
                        .font(.caption)
                }
                Button("Check Geometry") { model.checkGeometry() }
                    .disabled(!model.canInspect)
            }.padding(6)
        }
    }
}

struct GeometryCheckResults: View {
    let model: DerivedVectorRecipeModel
    let inspection: GeometryInspection

    var body: some View {
        let result = inspection.findings
        VStack(alignment: .leading, spacing: 9) {
            Text("Geometry check").font(.headline)
            LabeledContent("Source features", value: result.rows.formatted())
            LabeledContent("Invalid", value: result.invalid.formatted())
            LabeledContent("Missing or empty", value: result.emptyOrMissing.formatted())
            LabeledContent("Coverage", value: result.coverageChecked ? "Checked" : "Unchecked")
            LabeledContent("Diagnostics", value: result.problemCount.formatted())
            Text("Source bounds in \(inspection.crs)").font(.caption)
            ForEach(result.warnings.indices, id: \.self) { i in
                Text(result.warnings[i]).font(.caption)
            }
            ForEach(result.diagnostics.indices, id: \.self) { i in
                let issue = result.diagnostics[i]
                Divider()
                Text(issue.title).bold()
                Text(issue.neighbor.map { issue.key + " · " + $0 } ?? issue.key)
                    .font(.body.monospaced()).textSelection(.enabled)
                if let bounds = issue.bounds {
                    Text(bounds.map { String($0) }.joined(separator: ", ")).font(.caption)
                }
                HStack {
                    Button("Select") { model.selectIssue(issue, zoom: false) }
                        .accessibilityLabel("Select feature \(issue.key)")
                    Button("Zoom") { model.selectIssue(issue, zoom: true) }
                        .disabled(issue.bounds == nil)
                        .accessibilityLabel("Zoom to feature \(issue.key)")
                }
                if model.resultID.isEmpty {
                    Button("Use Only This Key") { model.useIssue(issue) }
                        .accessibilityLabel("Use only \(issue.key) in the recipe")
                }
            }
        }
    }
}

struct GeometryChanges: View {
    let review: GeometryRepairReview

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Text(review.algorithm).font(.caption)
            LabeledContent("Repaired features", value: review.changed.formatted())
            LabeledContent("With collapsed pieces", value: review.collapsed.formatted())
            LabeledContent("Empty or missing", value: review.emptyOrMissing.formatted())
            Text("Length includes linework and polygon perimeters. Area uses squared source units.")
                .font(.caption)
            DisclosureGroup("Feature changes (\(review.changes.count))") {
                ForEach(review.changes, id: \.key) { change in
                    VStack(alignment: .leading, spacing: 5) {
                        Text(change.key).bold().textSelection(.enabled)
                        Text("Before  \(change.before?.summary ?? "Missing")")
                        Text("After  \(change.after?.summary ?? "Missing")")
                        if change.collapsedPieces > 0 {
                            Text("\(change.collapsedPieces) lower-dimensional pieces")
                        }
                        if change.emptyOrMissing { Text("Unchanged") }
                    }.frame(maxWidth: .infinity, alignment: .leading).font(.callout)
                    Divider()
                }
            }
        }
    }
}
