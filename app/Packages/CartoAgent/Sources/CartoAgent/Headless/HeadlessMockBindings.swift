// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Explicit-mock fixture arguments only. Actual providers never construct this
/// adapter; reading identities here neither invokes a model tool nor grants it
/// authority. Every model call still traverses the ordinary runner/engine.
actor HeadlessMockBindings {
    private let engine: Engine
    private let documentID: String
    private let output: URL?
    private(set) var plan: JSONValue?
    private var aliases: [String: String] = [:]
    private let ambiguous: Set<String>

    init(engine: Engine, output: URL? = nil) {
        self.engine = engine
        self.output = output
        self.documentID = engine.documentId()
        let grouped = Dictionary(grouping: engine.listLayers(), by: \.name)
        self.ambiguous = Set(grouped.filter { $0.value.count != 1 }.keys)
        self.aliases = grouped.compactMapValues { $0.count == 1 ? $0.first?.id : nil }
    }

    func resolve(_ argumentsJSON: String) throws -> String {
        guard engine.documentId() == documentID else { throw BindingError.documentChanged }
        let layers = engine.listLayers()
        let liveIDs = Set(layers.map(\.id))
        let names = Dictionary(grouping: layers, by: \.name).mapValues { $0.map(\.id) }
        let value = try replace(JSONValue.parse(argumentsJSON), names: names, liveIDs: liveIDs)
        return try Self.scriptArguments(value, engine: engine, output: output, plan: plan).jsonText
    }

    /// Reproduce the user's lock control when preparing a mock fixture. The
    /// model's argument resolver never enters this path or receives approval.
    func applyFixtureLock(_ turn: HeadlessTurn, beforeFirstPrompt: Bool) throws -> Bool {
        guard beforeFirstPrompt, case .manual(let operation, let arguments) = turn,
              operation == "art.lock.set" || operation == "layer.lock.set" else { return false }
        guard engine.documentId() == documentID else { throw BindingError.documentChanged }
        let idKey = operation == "art.lock.set" ? "art_id" : "layer_id"
        guard let fields = arguments.objectValue, Set(fields.keys) == [idKey, "locked"],
              fields["locked"] == .bool(true), fields[idKey]?.stringValue != nil else {
            throw HeadlessProtocolError.invalidTurn
        }
        // The CLI already resolved layer IDs. Artwork can be named by an
        // earlier manual turn, so resolve its unique identity at this revision.
        let resolved = try Self.scriptArguments(arguments, engine: engine, output: output)
        guard let id = resolved[idKey]?.stringValue, UUID(uuidString: id) != nil else {
            throw BindingError.invalidReference
        }
        if operation == "art.lock.set" {
            _ = try engine.artSetLocked(artId: id, locked: true)
        } else {
            _ = try engine.setLayerLocked(id: id, locked: true)
        }
        return true
    }

    /// Only a completed prompt's actual inspection result can supply a
    /// revision-bound plan. The acquisition call still needs its own approval.
    func recordPlan(_ result: JSONValue) {
        plan = result["dataset_id"] == .string("fixture.places") ? result : nil
    }

    /// Resolve only known identity fields of trusted scripted turns.
    /// Never rewrite user-authored labels or interpret JSON stored in strings.
    static func scriptArguments(_ value: JSONValue, engine: Engine,
                                output: URL?, plan: JSONValue? = nil) throws -> JSONValue {
        guard var fields = value.objectValue else { return value }
        if fields["layer_id"] == .string("$plan-layer-id") {
            // Only a verified mock acquisition can name the new layer. Use the
            // same live identity for the tool and its separate scripted approval.
            guard let plan, plan["dataset_id"] == .string("fixture.places"),
                  let name = plan["layer_name"]?.stringValue,
                  let planID = plan["plan_id"]?.stringValue, !planID.isEmpty else {
                throw BindingError.invalidReference
            }
            let matches = engine.listLayers().filter { $0.name == name }
            guard matches.count == 1, let layer = matches.first,
                  let source = try engine.layerSource(layerId: layer.id),
                  let snapshot = try JSONValue.parse(source)["snapshot"],
                  snapshot["dataset_id"] == plan["dataset_id"], snapshot["plan_id"] == .string(planID)
            else { throw BindingError.invalidReference }
            fields["layer_id"] = .string(layer.id)
            if fields["refresh_id"] == .string("$refresh-id") || fields["review"] == .string("$refresh-review") {
                guard fields["refresh_id"] == .string("$refresh-id"), fields["review"] == .string("$refresh-review"),
                      let text = try engine.catalogRefreshPreviewStaged() else { throw BindingError.invalidReference }
                let preview = try JSONValue.parse(text)
                let ids = try refreshIDs(preview, layerID: layer.id, revision: engine.revision())
                fields["refresh_id"] = .string(ids.refresh)
                fields["review"] = .object(["review_id": .string(ids.review), "decisions": .array([])])
            }
        }
        for (key, argument) in fields {
            guard let marker = argument.stringValue else { continue }
            switch key {
            case "page_id" where marker.hasPrefix("$page:"):
                let pages = try JSONValue.parse(engine.pageList()).arrayValue ?? []
                fields[key] = try identity(String(marker.dropFirst(6)), in: pages)
            case "art_id" where marker.hasPrefix("$art:"), "frame" where marker.hasPrefix("$art:"):
                let items = try JSONValue.parse(engine.artList(pageId: nil)).arrayValue ?? []
                fields[key] = try identity(String(marker.dropFirst(5)), in: items.compactMap { $0["node"] })
            case "path" where marker.hasPrefix("$output:"):
                let file = String(marker.dropFirst(8))
                guard let output, !file.isEmpty, !file.hasPrefix("."), file.utf8.count <= 128,
                      file.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || ".-_".contains($0)) })
                else { throw BindingError.invalidReference }
                fields[key] = .string(output.appendingPathComponent(file).path)
            case "plan" where marker == "$plan", "plan_id" where marker == "$plan-id":
                guard let plan, let id = plan["plan_id"], id.stringValue != nil else {
                    throw BindingError.invalidReference
                }
                fields[key] = key == "plan" ? plan : id
            default: break
            }
        }
        // Two typed nested locations in explicit mocks. Do not walk arbitrary
        // text or interpret nested plans, filenames or serialized arguments.
        for key in ["steps", "alternative_steps"] {
            guard let steps = fields[key]?.arrayValue else { continue }
            fields[key] = .array(try steps.map { step in
                guard var row = step.objectValue, let operation = row["operation"]?.stringValue,
                      ["art.node.set", "art.text.set", "page.setup.set"].contains(operation),
                      var args = row["arguments"]?.objectValue else { return step }
                let field = operation == "page.setup.set" ? "page_id" : "art_id"
                if let marker = args[field]?.stringValue, marker.hasPrefix(field == "page_id" ? "$page:" : "$art:") {
                    let ref = try scriptArguments(.object([field: .string(marker)]), engine: engine, output: nil)
                    args[field] = ref[field]
                }
                row["arguments"] = .object(args)
                return .object(row)
            })
        }
        if var pin = fields["record"]?.objectValue, pin["kind"] == .string("pin_artwork"),
           let ids = pin["value"]?.arrayValue {
            let items = try JSONValue.parse(engine.artList(pageId: nil)).arrayValue ?? []
            pin["value"] = .array(try ids.map { id in
                guard let marker = id.stringValue, marker.hasPrefix("$art:") else { return id }
                return try identity(String(marker.dropFirst(5)), in: items.compactMap { $0["node"] })
            })
            fields["record"] = .object(pin)
        }
        return .object(fields)
    }

    /// The pinned fixture accepts only its known identity warning. A new
    /// warning, changed data or a field conflict requires a new human decision.
    static func refreshIDs(_ preview: JSONValue, layerID: String, revision: UInt64) throws -> (refresh: String, review: String) {
        let warning = "Duplicate and missing IDs cannot be matched. Their incoming rows replace local rows without transferring edits."
        guard let rev = Int64(exactly: revision), preview["revision"] == .integer(rev),
              preview["layer_id"] == .string(layerID), preview["dataset_id"] == .string("fixture.places"),
              preview["applicable"] == .bool(true), preview["same_release"] == .bool(true),
              let counts = preview["counts"], counts["live_total"] == .integer(7), counts["candidate_total"] == .integer(7),
              counts["unchanged"] == .integer(4), counts["changed"] == .integer(0), counts["ambiguous"] == .integer(1),
              counts["unkeyed_live"] == .integer(1), counts["unkeyed_candidate"] == .integer(1),
              counts["added"] == .integer(0), counts["removed"] == .integer(0),
              let analysis = preview["analysis"], analysis["has_baseline"] == .bool(true),
              analysis["conflict_count"] == .integer(0), analysis["warnings"] == .array([.string(warning)]),
              let refresh = preview["refresh_id"]?.stringValue, !refresh.isEmpty,
              let review = analysis["review_id"]?.stringValue, !review.isEmpty
        else { throw BindingError.invalidReference }
        return (refresh, review)
    }

    private static func identity(_ name: String, in records: [JSONValue]) throws -> JSONValue {
        let matches = records.filter { $0["name"] == .string(name) }
        guard !name.isEmpty, matches.count == 1, let id = matches.first?["id"], id.stringValue != nil else {
            throw BindingError.invalidReference
        }
        return id
    }

    private func replace(_ value: JSONValue, names: [String: [String]], liveIDs: Set<String>) throws -> JSONValue {
        switch value {
        case .string("$document"): return .string(documentID)
        case .string(let marker) where marker.hasPrefix("$layer:"):
            let name = String(marker.dropFirst(7))
            guard !name.isEmpty, !ambiguous.contains(name) else { throw BindingError.ambiguousLayer(name) }
            if let id = aliases[name] {
                guard liveIDs.contains(id) else { throw BindingError.missingLayer(name) }
                return .string(id)
            }
            guard let matches = names[name], !matches.isEmpty else { throw BindingError.missingLayer(name) }
            guard matches.count == 1, let id = matches.first else { throw BindingError.ambiguousLayer(name) }
            aliases[name] = id
            return .string(id)
        case .array(let values): return .array(try values.map { try replace($0, names: names, liveIDs: liveIDs) })
        case .object(let fields): return .object(try fields.mapValues { try replace($0, names: names, liveIDs: liveIDs) })
        default: return value
        }
    }

    enum BindingError: Error, LocalizedError {
        case documentChanged, missingLayer(String), ambiguousLayer(String), invalidReference
        var errorDescription: String? {
            switch self {
            case .invalidReference: "Invalid script reference. Use one unique page or artwork name, a filename, or a verified acquisition plan."
            case .documentChanged: "Explicit mock binding belongs to another document; start a fresh case."
            case .missingLayer(let name): "Explicit mock layer reference is missing or deleted: \(name.prefix(128))."
            case .ambiguousLayer(let name): "Explicit mock layer reference must name one unique layer: \(name.prefix(128))."
            }
        }
    }
}
