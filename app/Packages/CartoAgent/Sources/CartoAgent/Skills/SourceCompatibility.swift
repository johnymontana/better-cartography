// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A comparison of two deliveries. A catalog descriptor describes what
/// could be acquired today. It cannot fill a gap in an older delivery.
enum SourceCompatibility {
    typealias Session = MapCheck.Session
    typealias Block = MapCheck.Block

    static func matches(_ goal: String) -> Bool {
        let pattern = #"^(?:(?:check|review) (?:the )?source compatibility|are (?:these|the selected|my) (?:two )?(?:layers|sources|datasets) compatible|can (?:i|we) (?:compare|join) (?:last year['’]s )?(?:these |the selected )?(?:district counts|counts|sources|layers|datasets)(?: with (?:these |the |this year's )?(?:district )?boundaries)?)(?: (?:across|for|in) (?:the )?(?:entire |whole )?(?:county|city|study area|state|region))?[.!?]?$"#
        return SkillDiscovery.intent(goal).range(of: pattern, options: .regularExpression) != nil
    }

    static func clean(_ s: String) -> String {
        String(s.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }.prefix(100))
    }

    struct Bounds: Equatable {
        let w, s, e, n: Double

        init?(_ value: JSONValue?) {
            guard let w = value?["west"]?.doubleValue, let e = value?["east"]?.doubleValue,
                  let s = value?["south"]?.doubleValue, let n = value?["north"]?.doubleValue,
                  w >= -180, w < e, e <= 180, s >= -90, s < n, n <= 90 else { return nil }
            self.w = w
            self.s = s
            self.e = e
            self.n = n
        }

        var text: String { "\(w), \(s) to \(e), \(n)" }
        func contains(_ other: Self) -> Bool { w <= other.w && s <= other.s && e >= other.e && n >= other.n }
    }

    struct Evidence: Sendable {
        let report: String
        let blockers: [String]
        let fields: Set<String>
        let release: String?
        let dataset: String?
        let delivered: Bounds?

        init(title: String, schema: JSONValue, snapshot: JSONValue?, descriptor: JSONValue?) {
            let columns = schema["columns"]?.arrayValue ?? []
            fields = Set(columns.compactMap { $0["name"]?.stringValue }.filter { $0 != schema["geometry_column"]?.stringValue })
            dataset = snapshot?["dataset_id"]?.stringValue
            release = snapshot?["release"]?["id"]?.stringValue
            let releaseDate = snapshot?["release"]?["date"]?.stringValue
            let retrieval = snapshot?["retrieved_on"]?.stringValue
            let requested = Bounds(snapshot?["requested_area"]?["bounds"])
            let delivered = Bounds(snapshot?["delivered_area"])
            self.delivered = delivered
            let completion = snapshot?["completeness"]?["kind"]?.stringValue ?? "unknown"
            let geometry = schema["geometry_type"]?.stringValue ?? "unknown geometry"
            let crs = schema["crs"]?.stringValue ?? "unknown CRS"
            var lines = [title + " · \(clean(geometry)) · \(clean(crs))"]
            var risks: [String] = []
            lines.append("Dataset \(clean(dataset ?? "local")) · release \(clean(release ?? "unknown"))" +
                         (releaseDate.map { " (\(clean($0)))" } ?? "") + " · retrieved \(clean(retrieval ?? "unknown")).")
            let scenes = snapshot?["imagery"]?["scenes"]?.arrayValue ?? []
            let dates = scenes.compactMap { $0["datetime"]?.stringValue }.sorted()
            if let first = dates.first, let last = dates.last, dates.count == scenes.count {
                lines.append("Scene observations \(clean(first)) to \(clean(last)).")
            } else {
                lines.append("Observation period unknown. Check the source notes.")
            }
            lines.append("WGS 84 bounds · requested \(requested?.text ?? "unknown") · delivered \(delivered?.text ?? "unknown") · completeness \(clean(completion)).")
            if snapshot == nil {
                risks.append("Missing local provenance. Obtain the source edition, dates, area and delivery record.")
            } else {
                if completion != "complete" { risks.append("Incomplete or unknown delivery. Check the missing districts.") }
                if let requested, let delivered {
                    if !delivered.contains(requested) {
                        risks.append("Delivered bounds fall short of the request. Verify edge districts.")
                    }
                } else { risks.append("Coverage unknown. Obtain the delivery footprint.") }
                if snapshot?["transformations"]?.arrayValue?.contains(.string("cut features to the area")) == true {
                    risks.append("Clipped to the requested area. Verify the original district totals.")
                }
                if let descriptor, let current = descriptor["release"]?["id"]?.stringValue {
                    lines.append("Current catalog release \(clean(current)).")
                    if current != release { risks.append("Release differs from the catalog. Check the vintage history.") }
                } else { risks.append("The recorded release could not be checked in this catalog.") }
                let notes = [snapshot?["release"]?["note"]?.stringValue].compactMap { $0 } +
                    (snapshot?["transformations"]?.arrayValue ?? []).compactMap(\.stringValue)
                if notes.contains(where: { $0.range(of: #"\b(split|merged|redistricted|redrawn)\b"#,
                                                         options: [.caseInsensitive, .regularExpression]) != nil }) {
                    risks.append("Possible boundary change in the record. Check a district crosswalk.")
                }
            }
            if release == nil || retrieval == nil { risks.append("Edition or retrieval date unverified.") }
            report = (lines + risks).joined(separator: "\n")
            blockers = risks
        }
    }

    /// Overlapping envelopes cannot prove compatibility, but disjoint ones
    /// rule out coverage of a shared area even after a reader confirms it.
    static func conflicts(_ a: Evidence, _ b: Evidence) -> [String] {
        var risks: [String] = []
        if a.dataset != nil && a.dataset == b.dataset && a.release != b.release {
            risks.append("Different releases of one dataset. Check boundary changes and definitions.")
        }
        if let x = a.delivered, let y = b.delivered,
           x.e <= y.w || y.e <= x.w || x.n <= y.s || y.n <= x.s {
            risks.append("Delivered bounds do not overlap. Verify both sources cover the same area before comparing.")
        }
        return risks
    }

    struct Plan: Sendable {
        let selection: JSONValue
        let report: String
        let issues: Bool
        var periods: [String]?
    }

    static func read(_ layer: MapDiagnostics.Layer, catalog: JSONValue, session: Session) throws -> Evidence {
        let id = JSONValue.string(layer.id)
        let args = JSONValue.object(["layer_id": id])
        guard catalog["unreadable"]?.arrayValue?.contains(where: { $0["layer_id"] == id }) == false else {
            throw Block("A source record is unreadable. Inspect the original delivery.")
        }
        let schema = try session.read("data.layer.describe", args)
        let record = try session.read("catalog.source.describe", args)
        let listed = catalog["sources"]?.arrayValue?.filter { $0["layer_id"] == id } ?? []
        var descriptor: JSONValue?
        if record != .null {
            guard listed.count == 1, record["layer_id"] == id, let snapshot = record["snapshot"],
                  let dataset = snapshot["dataset_id"]?.stringValue,
                  listed[0]["source"]?["dataset_id"] == .string(dataset),
                  listed[0]["source"]?["release_id"] == snapshot["release"]?["id"] else {
                throw Block("The source list and delivery record disagree. Inspect the selected layer.")
            }
            if record["provider_name"]?.stringValue != nil {
                let current = try session.read("catalog.dataset.describe", .object(["dataset_id": .string(dataset)]))
                if current["id"] == .string(dataset), current["provider_id"] == snapshot["provider_id"] {
                    descriptor = current
                }
            }
        } else if !listed.isEmpty { throw Block("The selected layer no longer has its listed source.") }
        return Evidence(title: clean(layer.name) + " · " + layer.id, schema: schema,
                        snapshot: record["snapshot"], descriptor: descriptor)
    }

    static let split = "District split"
    static let compatible = "Same boundaries and full coverage"
    static let unknown = "Unknown"
    static let cancel = "Cancel"

    static func inspect(_ goal: String, plan: Plan?, reply: String, session: Session) throws -> MapCheck.Result {
        let selected = try session.read("host.selection.get")
        if var plan {
            guard selected == plan.selection else { throw Block("The selection changed. Check the sources again.") }
            if reply == cancel { return .done("Cancelled. No comparison, join or credit edit was made.") }
            if reply == split {
                return .done(plan.report + "\nA district split breaks direct comparisons. Obtain a dated crosswalk or aggregate to stable boundaries. Check denominators again.")
            }
            if let periods = plan.periods {
                let same = periods[0] == periods[1]
                let verdict: String
                if reply != compatible {
                    verdict = "Coverage or boundaries still unverified. Check the full area and crosswalk."
                } else if !same {
                    verdict = "Observation periods differ. Avoid a same-period claim. Check whether a time comparison is intended."
                } else if plan.issues {
                    verdict = "The supplied dates agree, but delivery gaps remain. Resolve the flags before joining."
                } else {
                    verdict = "Candidate for a same-period join, based on your boundary and coverage confirmation. Verify key uniqueness, units and definitions before joining."
                }
                return .done(plan.report + "\nReader-supplied observation years \(periods.joined(separator: " / ")). " + verdict)
            }
            guard reply.range(of: #"^(?:18|19|20)\d{2} */ *(?:18|19|20)\d{2}$"#, options: .regularExpression) != nil else {
                return .done(plan.report + "\nComparability unresolved. Supply both observation periods, full-area coverage and boundary history.")
            }
            plan.periods = reply.components(separatedBy: "/").map { $0.trimmingCharacters(in: .whitespaces) }
            let next = PendingQuestion(question: "Do both records document the same district boundaries and full coverage of the requested area?",
                                       options: [compatible, split, unknown, cancel])
            return .ask(.init(revision: session.revision, question: next, compatibility: plan))
        }
        let ids = selected["selected_layer_ids"]?.arrayValue ?? []
        guard selected["stale"]?.arrayValue?.isEmpty == true,
              ids.isEmpty || (ids.count == 2 && selected["revision"]?.jsonText == String(session.revision)) else {
            throw Block("Attach a current selection of two sources.")
        }
        let layers = try MapDiagnostics.tree(session).filter { $0.kind == "vector" && (ids.isEmpty || ids.contains(.string($0.id))) }
        guard layers.count == 2 else { throw Block("Select two district or count layers and attach them for comparison.") }
        let catalog = try session.read("catalog.source.list")
        let a = try read(layers[0], catalog: catalog, session: session)
        let b = try read(layers[1], catalog: catalog, session: session)
        let common = a.fields.intersection(b.fields).sorted().prefix(5).map(clean)
        var parts = ["Source review · revision \(session.revision) · \(clean(SkillDiscovery.intent(goal)))",
                     a.report, b.report,
                     "Shared fields · \(common.isEmpty ? "none" : common.joined(separator: ", ")). Matching names or bounding boxes cannot establish common geography."]
        let risks = conflicts(a, b)
        parts.append(contentsOf: risks)
        let report = parts.joined(separator: "\n")
        let plan = Plan(selection: selected, report: report, issues: !risks.isEmpty || !a.blockers.isEmpty || !b.blockers.isEmpty)
        let question = PendingQuestion(question: report + "\nEnter both documented observation years in this order (e.g. 2019 / 2019). A release or retrieval date alone is insufficient.",
                                       options: [split, unknown, cancel])
        return .ask(.init(revision: session.revision, question: question, compatibility: plan))
    }
}
