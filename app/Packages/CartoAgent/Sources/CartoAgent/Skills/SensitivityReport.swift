// Better Cartography — proprietary, see app/LICENSE.
import Foundation

extension AnalysisSensitivity {
    struct Report: Sendable {
        let request: JSONValue
        let snapshot, operationID: String
        let rows, total, matched: Int64
        let sourceSnapshot: String?
        let matches: Set<String>
        let sample: Set<String>?
        let note: String

        init(_ report: JSONValue, request: JSONValue, context: Context, revision: UInt64) throws {
            let total = context.count
            guard report["revision"]?.jsonText == String(revision), report["document_id"] == .string(context.source.document),
                  report["request"]?.jsonText == request.jsonText, report["conflicts"] == .array([]),
                  report["crs"] == .string("EPSG:\(context.epsg)"),
                  let snapshot = report["snapshot"]?.stringValue, !snapshot.isEmpty,
                  let operationID = report["operation_id"]?.stringValue, !operationID.isEmpty,
                  let process = report["process"], process["left_rows"] == .integer(total),
                  process["right_rows"] == .integer(context.other?.count ?? 0),
                  case .integer(let rows) = report["rows"], rows >= 0 else {
                throw Block("A preview has conflicting inputs, selection, projection or revision. Compare again.")
            }
            self.total = total
            self.request = request
            self.snapshot = snapshot
            self.operationID = operationID
            self.rows = rows
            let warnings = report["warnings"]?.arrayValue?.compactMap(\.stringValue) ?? []
            let warning = warnings.isEmpty ? "" : " · check \(warnings.count) warnings in Geoprocessing"
            if context.pair.kind == .boundary {
                guard let location = process["location"], case .integer(let matched) = location["matched"],
                      (0...total).contains(matched), location["unmatched"] == .integer(total - matched), rows == matched,
                      let keys = location["selected_keys"]?.arrayValue?.compactMap(\.stringValue),
                      Set(keys).count == matched, keys.count == matched else {
                    throw Block("Boundary matches could not be reconciled with the primary keys.")
                }
                self.sourceSnapshot = nil
                self.matched = matched
                self.matches = Set(keys)
                self.sample = nil
                self.note = "\(matched) matched" + warning
                return
            }
            guard let distance = process["distance"], let digest = distance["source_snapshot"]?.stringValue, !digest.isEmpty,
                  distance["method"] == .string("planar"), distance["unit"] == .string("metres"),
                  distance["projection"]?["target_crs"] == .string("EPSG:\(context.epsg)"),
                  let error = distance["projection"]?["max_sampled_scale_error"]?.doubleValue, error <= 0.01 else {
                throw Block("Check planar distance units, projected coverage and sampled scale error.")
            }
            sourceSnapshot = digest
            if context.pair.kind == .buffer {
                guard let collapsed = distance["collapsed_keys"]?.arrayValue,
                      let chord = distance["max_chord_error"]?.doubleValue else {
                    throw Block("Check the buffer approximation and collapsed shapes.")
                }
                matched = 0
                matches = []
                sample = nil
                note = "\(rows) shapes · \(collapsed.count) collapsed · chord error \(chord.formatted()) m" + warning
                return
            }
            guard rows == total, case .integer(let unmatched) = distance["unmatched"], (0...total).contains(unmatched),
                  let samples = distance["samples"]?.arrayValue, samples.count <= total,
                  let maximum = request["process"]?["operation"]?["maximum"]?.doubleValue else {
                throw Block("The nearest-distance receipt is incomplete.")
            }
            var sample = Set<String>(), matches = Set<String>()
            for row in samples {
                guard let key = row["key"]?.stringValue, sample.insert(key).inserted else { throw Block("Review duplicate site keys.") }
                if let measured = row["distance"]?.doubleValue {
                    guard (0...maximum).contains(measured), row["nearest"]?.stringValue != nil else {
                        throw Block("A reported distance exceeds the inclusive limit.")
                    }
                    matches.insert(key)
                } else if row["distance"] != .null || row["nearest"] != .null {
                    throw Block("An unmatched site has inconsistent distance evidence.")
                }
            }
            guard matches.count <= total - unmatched, sample.count - matches.count <= unmatched else {
                throw Block("The distance sample disagrees with complete totals.")
            }
            self.sample = sample
            self.matches = matches
            matched = total - unmatched
            note = "\(matched) matched" + warning
        }

        static func compare(_ a: Report, _ b: Report, pair: Scenarios) throws -> String {
            guard a.total == b.total, a.sourceSnapshot == b.sourceSnapshot, a.sample == b.sample else {
                throw Block("The reports refer to different input snapshots or samples.")
            }
            var lines = ["\(pair.labels[0]) · \(a.note)", "\(pair.labels[1]) · \(b.note)"]
            if pair.kind == .buffer {
                lines.append("These straight-line corridors use round caps and 16 segments per quadrant. Compare the shapes in Geoprocessing.")
                return lines.joined(separator: "\n")
            }
            let expands = pair.kind == .boundary || pair.limits[1] > pair.limits[0]
            let (small, large) = expands ? (a, b) : (b, a)
            guard small.matched <= large.matched, small.matches.isSubset(of: large.matches) else {
                throw Block("The two conditions disagree on shared features. Compare the input snapshots again.")
            }
            // The predicates are nested, so the intersection size is exact
            // from complete totals even when only 64 distance keys are shown.
            let gain = max(0, b.matched - a.matched), loss = max(0, a.matched - b.matched)
            lines.append("Both · \(small.matched)   Newly included · \(gain)   Removed · \(loss)   Neither · \(a.total - large.matched)")
            let partial = a.sample.map { $0.count < a.total } ?? false
            func keys(_ label: String, _ values: Set<String>) {
                guard !values.isEmpty else { return }
                let examples = values.sorted().prefix(5).map { String($0.prefix(48)) }.joined(separator: ", ")
                lines.append(label + (partial || values.count > 5 ? " examples · " : " · ") + examples)
            }
            keys("Stable", small.matches)
            keys("New", b.matches.subtracting(a.matches))
            keys("Removed", a.matches.subtracting(b.matches))
            if let sample = a.sample { keys("Excluded", sample.subtracting(large.matches)) }
            if partial { lines.append("Only sampled keys are shown. Counts cover the complete selection.") }
            lines.append(pair.kind == .nearest
                         ? "Planar straight-line distance ignores routes, barriers and travel time. Equality counts."
                         : "Points on a boundary qualify under covered by. Counts use unique primary features.")
            return lines.joined(separator: "\n")
        }
    }
}
