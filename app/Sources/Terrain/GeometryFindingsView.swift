// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

struct RepairGeometryDraft: Encodable {
    let operation_id: String
    let source: String
    let name: String
    let key_column: String
    let coverage_gap_width: Double?
    let replace: String?
}

struct GeometryInspectionInfo: Decodable, Sendable {
    let revision: UInt64
    let crs: String
    let report: GeometryCheckReport
}
struct GeometryCheckReport: Decodable, Sendable {
    struct Finding: Decodable, Sendable {
        let source_key: String
        let code: String
        let detail: String
        let location: [Double]?
    }
    struct Facts: Decodable, Sendable {
        let family: String
        let components: Int
        let empty: Bool
        let planar_area: Double
        let planar_length: Double
    }
    struct Change: Decodable, Sendable {
        let source_key: String
        let before: Facts
        let after: Facts
    }
    struct Coverage: Decodable, Sendable {
        let state: String
        let reason: String?
        let valid: Bool?
        let gap_width: Double?
    }
    let engine: String
    let inspected: Int
    let individual_invalid: Int
    let coverage: Coverage
    let findings: [Finding]
    let repairs: [Change]
}

struct GeometryFindingsView: View {
    let report: GeometryCheckReport
    let crs: String
    let locate: (GeometryCheckReport.Finding) -> Void
    @State private var findingIndex = 0
    @State private var changeIndex = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Geometry diagnostics").font(.headline)
            Text("\(report.inspected) features inspected · \(report.individual_invalid) individually invalid")
            Text("GEOS \(report.engine) · \(crs)").font(.caption).textSelection(.enabled)
            if report.coverage.state == "checked", let valid = report.coverage.valid {
                Text(valid ? "Coverage passed at the requested tolerance." : "Coverage has invalid edges at the requested tolerance.")
            } else if let reason = report.coverage.reason {
                Text("Coverage unavailable · " + reason)
            } else {
                Text("Polygon coverage was not requested.")
            }
            if !report.findings.isEmpty {
                let position = min(findingIndex, report.findings.count - 1)
                let finding = report.findings[position]
                Stepper("Finding \(position + 1) of \(report.findings.count)", value: $findingIndex, in: 0...(report.findings.count - 1))
                Text(finding.source_key + " · " + finding.code.replacingOccurrences(of: "_", with: " ")).bold()
                Text(finding.detail).textSelection(.enabled)
                if let bounds = finding.location, bounds.count == 4 {
                    Text(bounds.map { $0.formatted(.number.precision(.fractionLength(0...6))) }.joined(separator: ", ")).font(.caption).textSelection(.enabled)
                    Button("Show Finding on Map") { locate(finding) }
                }
            }
            if !report.repairs.isEmpty {
                let position = min(changeIndex, report.repairs.count - 1)
                let change = report.repairs[position]
                Stepper("Repair \(position + 1) of \(report.repairs.count)", value: $changeIndex, in: 0...(report.repairs.count - 1))
                Text(change.source_key).bold()
                Text("\(change.before.family) (\(change.before.components) parts) → \(change.after.family) (\(change.after.components) parts)")
                if change.before.empty || change.after.empty { Text(change.after.empty ? "Result is empty." : "Input was empty.") }
                Text("Planar area \(change.before.planar_area.formatted()) → \(change.after.planar_area.formatted()) square source units")
                Text("Planar length \(change.before.planar_length.formatted()) → \(change.after.planar_length.formatted()) source units")
            }
        }
    }
}
