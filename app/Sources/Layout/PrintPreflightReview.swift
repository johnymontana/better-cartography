// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Observation

struct PrintPreflightRequest: Hashable, Sendable {
    var profile = "pdfx4"
    var pageID: String?
    var outputIntent = ""

    var json: String {
        let scope: JSONValue = pageID.map { .object(["type": .string("page"), "page_id": .string($0)]) }
            ?? .object(["type": .string("document")])
        var arguments: [String: JSONValue] = ["profile": .string(profile), "scope": scope]
        let intent = outputIntent.trimmingCharacters(in: .whitespacesAndNewlines)
        if profile == "pdfx4", !intent.isEmpty { arguments["output_intent"] = .string(intent) }
        return JSONValue.object(arguments).jsonText
    }
}

struct PrintFindingTarget: Codable, Equatable, Sendable {
    let type: String
    let documentID: String?
    let pageID: String?
    let artID: String?
    enum CodingKeys: String, CodingKey {
        case type, documentID = "document_id", pageID = "page_id", artID = "art_id"
    }
}

struct PrintFinding: Decodable, Sendable {
    struct Remedy: Decodable, Sendable {
        let operationID: String
        enum CodingKeys: String, CodingKey { case operationID = "operation_id" }
        var title: String {
            switch operationID {
            case "art.text.set_frame": "Expand the text box"
            case "art.text.set", "page.attribution.set": "Use the resolved font"
            case "page.setup.set": "Set the required bleed"
            case "art.appearance.set": "Convert spot ink to process"
            case "page.attribution.add": "Add the attribution block"
            case "page.attribution.apply": "Update the attribution block"
            default: operationID
            }
        }
    }
    let code: String
    let severity: String
    let target: PrintFindingTarget
    let evidence: JSONValue
    let remedies: [Remedy]

    var message: String {
        if terrain {
            return evidence["message"]?.stringValue ?? "Review the terrain frame on the page before delivery."
        }
        switch code {
        case "TXT-01":
            return "\(count("visible_lines")) of \(count("line_count")) text lines fit in the frame."
        case "FX-01":
            if let detail = evidence["detail"]?.stringValue { return detail }
            let regions = evidence["rasterized_regions"]?.arrayValue ?? []
            let box = evidence["include_bleed"]?.boolValue == true ? "the media box" : "the trim box"
            return "\(regions.count) effect region(s) in \(box) at \(count("dpi")) dpi. See Evidence for page bounds and pixel dimensions."
        case "IMG-02":
            let ppi = evidence["effective_ppi"]?.arrayValue?.compactMap(\.doubleValue).min()
            let resolution = ppi.map { $0.formatted(.number.precision(.fractionLength(0...1))) } ?? "Unknown"
            return "\(resolution) ppi at this size. The profile requires \(count("required_ppi")) ppi. Place the image at a smaller size, relink a higher-resolution image, or accept the warning."
        case "FONT-01":
            let families = evidence["font_uses"]?.arrayValue?.compactMap { $0["requested"]?.stringValue } ?? []
            return "Review the printed fonts and glyphs for \(families.joined(separator: ", "))."
        case "BLEED-01":
            if evidence["reason"]?.stringValue == "preset_excludes_bleed" {
                return "Artwork reaches trim but this PDF/X-4 delivery excludes bleed. Include bleed in these export settings."
            }
            return "Artwork reaches the trim. Bleed is \(count("bleed_pt")) pt and this profile requires \(count("required_bleed_pt")) pt."
        case "CLR-01":
            if evidence["reason"]?.stringValue == "press_condition" {
                return "This preset requires a FOGRA39 CMYK press profile. The selected profile is “\(evidence["actual"]?.stringValue ?? "unknown")”."
            }
            if evidence["reason"]?.stringValue == "output_intent" {
                if let requested = evidence["requested"]?.stringValue {
                    return "The document cannot use “\(requested)” as its press profile. Choose an available ICC profile. See Evidence for the reason."
                }
                return "PDF/X-4 needs a press profile. Set a working CMYK profile for the document or specify a packaged ICC profile under Output intent."
            }
            return "A spot ink is incompatible with the selected output intent."
        case "ASSET-01":
            let asset = evidence["source_name"]?.stringValue ?? evidence["asset"]?.stringValue ?? "Artwork asset"
            return "\(asset) · \(evidence["reason"]?.stringValue?.replacingOccurrences(of: "_", with: " ") ?? "Review source")"
        case "LABEL-01":
            if evidence["reason"]?.stringValue == "map_data_unavailable" {
                return "Map data was unavailable. Label placement could not be checked."
            }
            return "Unplaced labels \(count("unplaced")), clipped labels \(count("clipped")). Review the affected features under Data → Label placement."
        case "ATTR-01":
            if evidence["stale"]?.boolValue == true { return "The attribution block is out of date." }
            if evidence["ink_box_fully_visible"]?.boolValue == false { return "The printed attribution is clipped." }
            return "Review the visible source credits for this frame."
        default: return code
        }
    }

    private func count(_ key: String) -> String {
        evidence[key]?.doubleValue?.formatted(.number.precision(.fractionLength(0...2))) ?? "unknown"
    }
}

struct PrintPreflightReport: Decodable, Sendable {
    struct Acceptance: Decodable, Sendable {
        let evidence_sha256: String?
        let code: String
        let target: PrintFindingTarget
    }
    let documentID: String
    let revision: UInt64
    let findings: [PrintFinding]
    let accepted: [Acceptance]
    enum CodingKeys: String, CodingKey {
        case documentID = "document_id", revision, findings, accepted = "accepted_warnings"
    }
    func isAccepted(_ finding: PrintFinding) -> Bool {
        finding.severity == "warning" && accepted.contains { $0.code == finding.code && $0.target == finding.target }
    }
}

/// One review per document. Only the Rust inspector determines findings,
/// accepted evidence and available corrections. An open/revert gets a new key
/// even if its package identity and revision match the old map.
@MainActor @Observable
final class PrintPreflightReview {
    struct Key: Equatable {
        let incarnation: String
        let revision: Int
        let pageGeneration: Int
        let request: PrintPreflightRequest
    }
    struct Result {
        let key: Key
        let json: String
        let report: PrintPreflightReport
    }
    var request = PrintPreflightRequest()
    private(set) var result: Result?
    private(set) var error: String?
    private(set) var acting = false
    @ObservationIgnored private var reading: (key: Key, id: UUID, task: Task<Void, Never>)?
    private var readID = UUID()
    private var receiptLifetime: String?
    private var receipts: [PrintPreflightRequest: String] = [:]

    func beginNavigation(available: Bool) -> Bool {
        error = available ? nil : "Finish or cancel the current edit before locating artwork."
        return available
    }

    private func refusePendingCorrection() {
        error = "Finish or cancel the current edit before applying a preflight correction."
    }

    func key(_ document: MapDocument) -> Key {
        Key(incarnation: document.engine.documentLifecycleControl().incarnationId(), revision: document.state.revision,
            pageGeneration: document.state.pageGeneration, request: request)
    }

    private func matches(_ key: Key, _ document: MapDocument) -> Bool {
        let live = document.engine.documentLifecycleControl()
        return !live.isClosed() && key == self.key(document)
    }

    func refresh(_ document: MapDocument, for key: Key) async {
        guard matches(key, document) else { return }
        if let reading, reading.key == key, readID == reading.id {
            await reading.task.value
            return
        }
        reading?.task.cancel()
        let id = UUID()
        readID = id
        let task = Task { await load(document, key: key, id: id) }
        reading = (key, id, task)
        await task.value
        if reading?.id == id { reading = nil }
    }

    private func load(_ document: MapDocument, key: Key, id: UUID) async {
        let lifetime = "\(key.incarnation)/\(key.revision)"
        if lifetime != receiptLifetime { receipts.removeAll(); receiptLifetime = lifetime }
        error = nil
        do {
            try await Task.sleep(for: .milliseconds(180))
            guard matches(key, document), readID == id else { return }
            let engine = document.engine, previous = receipts[key.request], input = key.request.json
            let json = try await Task.detached(priority: .utility) {
                try engine.preflightRefresh(requestJson: input, previousJson: previous)
            }.value
            guard !Task.isCancelled, readID == id, matches(key, document) else { return }
            try publish(json, key: key, document)
        } catch {
            guard !Task.isCancelled, readID == id, matches(key, document) else { return }
            result = nil
            self.error = tableErrorMessage(error)
        }
    }

    private func publish(_ json: String, key: Key, _ document: MapDocument) throws {
        let report = try JSONDecoder().decode(PrintPreflightReport.self, from: Data(json.utf8))
        let live = document.engine.documentLifecycleControl()
        guard report.documentID == live.documentId(), report.revision == UInt64(key.revision),
              report.revision == document.engine.revision(), matches(key, document) else { return }
        result = Result(key: key, json: json, report: report)
        receipts[key.request] = report.accepted.isEmpty ? nil : json
    }

    func accept(_ row: Int, from shown: Result, in document: MapDocument) async {
        guard !acting, matches(shown.key, document), result?.json == shown.json,
              shown.report.findings.indices.contains(row) else { return }
        let finding = shown.report.findings[row]
        guard finding.severity == "warning" else { return }
        acting = true
        defer { acting = false }
        do {
            let engine = document.engine
            let target = String(decoding: try JSONEncoder().encode(finding.target), as: UTF8.self)
            let json = try await Task.detached(priority: .userInitiated) {
                try engine.preflightAcceptWarning(reportJson: shown.json, code: finding.code, targetJson: target)
            }.value
            guard matches(shown.key, document) else { return }
            readID = UUID()
            try publish(json, key: shown.key, document)
            error = nil
        } catch {
            if matches(shown.key, document) { self.error = tableErrorMessage(error) }
        }
    }

    func apply(row: Int, choice: Int, from shown: Result, in document: MapDocument,
               canApply: @MainActor () -> Bool = { true }) async {
        guard !acting, matches(shown.key, document), result?.json == shown.json,
              shown.report.findings.indices.contains(row),
              shown.report.findings[row].remedies.indices.contains(choice) else { return }
        guard !document.hasRegisteredDrafts, canApply() else { refusePendingCorrection(); return }
        let title = shown.report.findings[row].remedies[choice].title
        let engine = document.engine, history = engine.documentLifecycleControl()
        acting = true
        defer { acting = false }
        do {
            let correction = try await Task.detached(priority: .userInitiated) {
                try engine.preflightPrepareRemedy(reportJson: shown.json, row: UInt32(row), choice: UInt32(choice))
            }.value
            guard matches(shown.key, document), !Task.isCancelled else { return }
            guard !document.hasRegisteredDrafts, canApply() else { refusePendingCorrection(); return }
            error = nil
            document.performScopedEngineEdit(title, expectedHistory: history, onError: { self.error = tableErrorMessage($0) }) { engine, admission in
                try engine.preflightApplyRemedy(admission: admission, remedy: correction)
            }
        } catch {
            if matches(shown.key, document) { self.error = tableErrorMessage(error) }
        }
    }
}
