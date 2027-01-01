// Better Cartography — proprietary, see app/LICENSE.
import Foundation

extension AnalysisSensitivity {
    struct Input: Sendable {
        let layer: MapDiagnostics.Layer
        let key, crs, suggestion, snapshot, document: String
        let count: Int64
        let geometry: String

        init(_ layer: MapDiagnostics.Layer, _ session: Session) throws {
            self.layer = layer
            let schema = try session.read("data.layer.describe", .object(["layer_id": .string(layer.id)]))
            let names = schema["columns"]?.arrayValue?.compactMap { column -> String? in
                guard let name = column["name"]?.stringValue, let type = column["data_type"]?.stringValue,
                      type == "VARCHAR" || type.contains("INT") else { return nil }
                let text = name.lowercased()
                return ["id", "key", "code"].contains(text) || text.hasSuffix("_id") ? name : nil
            } ?? []
            guard names.count == 1, let key = names.first, let crs = schema["crs"]?.stringValue,
                  let geometry = schema["geometry_type"]?.stringValue,
                  case .integer(let count) = schema["row_count"], count > 0 else {
                throw Block("Use a nonempty vector layer with one stable text or integer key named id, key, code or ending in _id.")
            }
            self.key = key
            self.crs = crs
            self.geometry = geometry.uppercased()
            self.count = count
            let projection = try session.read("data.projection.describe", .object([
                "layer_id": .string(layer.id), "key_column": .string(key)
            ]))
            guard let suggestion = projection["target_crs"]?.stringValue, projection["suggested"] == .bool(true),
                  let error = projection["max_sampled_scale_error"]?.doubleValue, error <= 0.01 else {
                throw Block("Check projection suitability for the complete input extent.")
            }
            self.suggestion = suggestion
            let facts = try Self.fingerprint(layer.id, key, session)
            self.snapshot = facts.snapshot
            self.document = facts.document
        }

        static func fingerprint(_ layer: String, _ key: String, _ session: Session) throws -> (document: String, snapshot: String) {
            let request: JSONValue = .object(["source": .string(layer), "key_column": .string(key), "coverage_tolerance": .null])
            let report = try session.read("data.geometry.check", .object(["request": request]))
            guard report["request"] == request, report["revision"]?.jsonText == String(session.revision),
                  report["findings"]?["invalid"] == .integer(0), report["findings"]?["empty_or_missing"] == .integer(0),
                  let document = report["document_id"]?.stringValue, let digest = report["snapshot"]?.stringValue,
                  !digest.isEmpty else { throw Block("Check missing or invalid geometry and both source snapshots.") }
            return (document, digest)
        }

        func verify(_ session: Session) throws {
            let current = try Self.fingerprint(layer.id, key, session)
            guard current.document == document, current.snapshot == snapshot else {
                throw Block("An input snapshot changed. Compare the current layers again.")
            }
        }

        func selection(_ pairs: [JSONValue], _ session: Session) throws -> (Set<Int64>, JSONValue) {
            guard !pairs.isEmpty else { return ([], .null) }
            let ids = Set(pairs.compactMap { pair -> Int64? in
                guard let values = pair.arrayValue, values.count == 2, values[0] == .string(layer.id),
                      case .integer(let row) = values[1] else { return nil }
                return row
            })
            guard ids.count == pairs.count, count <= 1000 else {
                throw Block("Use one primary selection in a table of up to 1,000 rows or clear the selection to compare full layers.")
            }
            let page = try session.read("table.page.query", .object(["layer_id": .string(layer.id), "limit": .integer(count)]))
            guard let column = page["columns"]?.arrayValue?.firstIndex(where: { $0["name"] == .string(key) }),
                  let records = page["rows"]?.arrayValue, records.count == count else { throw Block("Check the selected keys.") }
            let keys = records.compactMap { record -> String? in
                guard case .integer(let id) = record["feature_id"], ids.contains(id),
                      let values = record["cells"]?.arrayValue, values.indices.contains(column) else { return nil }
                return values[column].stringValue ?? values[column].jsonText
            }.sorted()
            let values: JSONValue = .array(keys.map(JSONValue.string))
            guard SpatialReview.matchesSelection(ids, key: key, keys: values, page: page),
                  keys.allSatisfy({ $0.rangeOfCharacter(from: .newlines) == nil }) else {
                throw Block("The feature selection no longer matches its stable keys.")
            }
            return (ids, values)
        }
    }

    struct Context: Sendable {
        let source: Input
        let other: Input?
        let rows: Set<Int64>
        let selection, keys: JSONValue
        let pair: Scenarios
        let epsg: Int64
        var count: Int64 { rows.isEmpty ? source.count : Int64(rows.count) }
        var description: String {
            var lines = ["Primary · \(source.layer.title) · \(source.key) · \(count) features"]
            if let other { lines.append("Second · \(other.layer.title) · \(other.key) · all \(other.count) features") }
            lines.append("Planar · EPSG \(epsg) · full precision")
            return lines.joined(separator: "\n")
        }

        static func read(_ goal: String, _ pair: Scenarios, _ session: Session) throws -> Self? {
            let selection = try session.read("host.selection.get")
            // Removed layers and features leave the active lists and move to stale.
            // Never turn that empty selection into a whole-layer comparison.
            guard let ids = selection["selected_layer_ids"]?.arrayValue,
                  let pairs = selection["selected_feature_ids"]?.arrayValue,
                  let stale = selection["stale"]?.arrayValue,
                  !stale.contains(where: { $0["kind"] == .string("layer") || $0["kind"] == .string("feature") })
            else { return nil }
            let layers = try MapDiagnostics.tree(session).filter { $0.kind == "vector" }
            guard ids.count <= 1, ids.isEmpty && pairs.isEmpty || selection["revision"]?.jsonText == String(session.revision) else { return nil }
            let text = SkillDiscovery.intent(goal)
            let candidates = layers.filter {
                ids.isEmpty ? layers.count == 1 || text.contains($0.name.lowercased()) : ids.first == .string($0.id)
            }
            guard candidates.count == 1, let active = candidates.first else { return nil }
            let source = try Input(active, session)
            let other: Input?
            if pair.kind == .buffer { other = nil }
            else {
                let options = layers.filter { $0.id != active.id && (layers.count == 2 || text.contains($0.name.lowercased())) }
                guard options.count == 1, let target = options.first else { return nil }
                other = try Input(target, session)
            }
            guard other == nil || other?.document == source.document else { throw Block("Both inputs must share a document.") }
            if pair.kind == .boundary {
                guard source.geometry == "POINT", let other, ["POLYGON", "MULTIPOLYGON"].contains(other.geometry) else {
                    throw Block("For boundary inclusion, select points as the primary layer and one polygon layer.")
                }
            }
            // Preserve native projected coordinates where the engine can
            // check distortion. Otherwise require a shared local suggestion.
            let projected = source.crs == "EPSG:3857" && (other == nil || other?.crs == source.crs)
            let target = projected ? source.crs : source.suggestion
            guard projected || other == nil || other?.suggestion == target, target.hasPrefix("EPSG:"),
                  let epsg = Int64(target.dropFirst(5)), epsg > 0 else {
                throw Block("Check both extents and choose a common local projection in Geoprocessing.")
            }
            let (rows, keys) = try source.selection(pairs, session)
            let context = Self(source: source, other: other, rows: rows, selection: selection, keys: keys, pair: pair, epsg: epsg)
            guard pair.kind == .boundary || context.count <= 256 else {
                throw Block("Select at most 256 primary features for a distance comparison.")
            }
            return context
        }

        func checkSelection(_ session: Session) throws {
            guard try session.read("host.selection.get") == selection else {
                throw Block("The selection changed. Compare the current features again.")
            }
        }

        func preview(_ index: Int, _ session: Session) throws -> Report {
            let process: JSONValue = .object(["processing_epsg": .integer(epsg), "decimal_places": .null,
                                              "operation": try pair.operation(index, other: other)])
            let request: JSONValue = .object(["source": .string(source.layer.id), "key_column": .string(source.key),
                                               "name": .string("Comparison result"), "keys": keys, "replace": .null, "process": process])
            let args: JSONValue = .object(["request": request])
            let estimate = try session.read("data.derived.describe", args)
            guard estimate["source_rows"] == .integer(source.count), estimate["crs"] == .string("EPSG:\(epsg)"),
                  estimate["columns"]?.arrayValue?.contains(.string(source.key)) == true else {
                throw Block("The estimated input changed. Check the key, projection and row count.")
            }
            return try Report(session.read("data.derived.preview", args), request: request, context: self, revision: session.revision)
        }
    }
}
