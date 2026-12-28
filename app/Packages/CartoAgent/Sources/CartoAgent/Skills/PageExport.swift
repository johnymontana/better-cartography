// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Only a fresh page review constructs this picker request. No authorization
/// survives cancellation, another goal or another document incarnation.
public struct PageDestination: Equatable, Sendable {
    public let runID: UUID
    public let pageID: String
    public let revision: UInt64
    public let format: String
    public let dpi: Int?
}

struct PageExport: Sendable {
    typealias Status = PageComposition.Status
    typealias Block = PageComposition.Block
    typealias Session = PageComposition.Dispatch
    static let operation = "export.page.run"
    let selection: PageDestination
    let size: [Double]

    struct Request: Sendable {
        let format: String
        let dpi: Int?

        init?(_ text: String) {
            let start = #"^(?:(?:can|could|would) you )?(?:please )?(?:export|save|print|write) "#
            let page = #"(?:this |the |my )?(?:whole |entire |selected |current |complete )?(?:layout page|layout|page)"#
            guard text.range(of: start + page + #"s?\b"#, options: .regularExpression) != nil else { return nil }
            let pattern = start + page + #" (?:as|to) (?:an? )?(pdf|svg|png)(?: at ([0-9]{1,4}) ?dpi)?[.!?]?$"#
            let regex = try? NSRegularExpression(pattern: pattern)
            if let match = regex?.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
               let range = Range(match.range(at: 1), in: text) {
                format = String(text[range])
                dpi = Range(match.range(at: 2), in: text).flatMap { Int(text[$0]) } ?? (format == "png" ? 150 : nil)
            } else {
                // Keep explicit unsupported layout requests away from the
                // generic map exporter. Never silently drop a qualifier.
                format = ""
                dpi = nil
            }
        }

        func review(_ layout: LayoutTarget, session: inout Session) throws -> Status {
            guard !format.isEmpty, dpi == nil || format == "png" && (1...2400).contains(dpi ?? 0) else {
                throw Block("Choose one whole page as PDF, SVG or PNG. PNG supports 1–2400 dpi. Use Layout for bleed, multiple pages or PDF/X.")
            }
            let proof = try PagePreflight.inspect(layout, proof: true, session: &session)
            guard proof.errors == 0, !proof.frameIDs.isEmpty else {
                return .blocked(proof.message + "\nResolve blockers and confirm a visible map frame before exporting.")
            }
            let selection = PageDestination(runID: session.bridge.turn.runID, pageID: proof.page.id,
                                            revision: session.revision, format: format, dpi: dpi)
            let plan = PageExport(selection: selection, size: proof.page.sizePt)
            let limitations: String
            if let dpi {
                limitations = "PNG · \(dpi) dpi · \(plan.pixels(dpi)) · flat image without georeferencing."
            } else if format == "pdf" {
                limitations = "Standard PDF with embedded font subsets. Use Layout for PDF/X-4."
            } else {
                limitations = "SVG at physical size. Check fonts and raster content in the target viewer."
            }
            let title = "One page at trim size, no bleed. \(limitations) Review before choosing a file. Replacing a file cannot be undone."
            var question = PendingQuestion(question: title + "\n\n" + proof.message, options: ["Choose destination…", "Cancel"])
            question.pageDestination = selection
            return .review(.init(runID: selection.runID, revision: selection.revision, pageID: proof.page.id,
                                 question: question, export: plan))
        }
    }

    func pixels(_ dpi: Int) -> String {
        let factor = Double(dpi) / 72
        let sides = size.map { String(Int(($0 * factor).rounded())) }
        return sides.joined(separator: " × ") + " px"
    }

    func delivery(to url: URL) throws -> Delivery {
        guard url.isFileURL, url.host == nil || url.host == "" || url.host == "localhost",
              url.path.hasPrefix("/"), url.pathExtension.lowercased() == selection.format,
              !url.hasDirectoryPath, !url.path.utf8.contains(0) else {
            throw Block("Select a local \(selection.format.uppercased()) filename.")
        }
        return Delivery(plan: self, path: url.path)
    }

    struct Delivery: Sendable {
        let plan: PageExport
        let path: String
        var selection: PageDestination { plan.selection }

        var arguments: JSONValue {
            var fields: [String: JSONValue] = [
                "page_id": .string(selection.pageID), "path": .string(path),
                "format": .string(selection.format), "include_bleed": .bool(false)
            ]
            if let dpi = selection.dpi { fields["dpi"] = .integer(Int64(dpi)) }
            return .object(fields)
        }

        func matches(_ call: AgentToolCompletion) -> Bool {
            call.key.runID == selection.runID && call.operationID == PageExport.operation &&
                call.expectedRevision == selection.revision && arguments.jsonText.utf8.elementsEqual(call.arguments.jsonText.utf8)
        }

        private static let uncertain = "Page export unconfirmed. Check History and the destination before retrying. No automatic retry was made."

        /// Page export runs inline. A file receipt and a matching, published
        /// terminal registry record are both required, even without a job relay.
        func verify(pending: AgentToolCompletion, outcome: Outcome, monitor: AgentRunMonitor, bridge: ToolBridge) async -> Status {
            await bridge.turn.withActionSlot { revision in
                guard matches(pending), revision == selection.revision,
                      case .success(let actual, let result, _) = outcome, actual == revision,
                      let jobID = result["job_id"]?.stringValue, !jobID.isEmpty else {
                    return .blocked("\(outcome.tag). \(Self.uncertain)")
                }
                var session = Session(bridge: bridge, monitor: monitor, revision: revision)
                guard let registry: JSONValue = try? session.call("job.registry.list", .object(["job_id": .string(jobID)])),
                      registry["document_id"] == .string(monitor.documentID),
                      monitor.currentRevision() == revision,
                      let message = receipt(result, registry: registry, key: pending.key) else {
                    return .blocked(Self.uncertain)
                }
                if result["warnings"]?.arrayValue?.contains(where: { warning in
                    let text = warning.stringValue?.lowercased() ?? ""
                    return text.contains("terrain") && (text.contains("not drawn") || text.contains("requires a prepared"))
                }) == true {
                    return .blocked("Terrain was omitted. The published file is incomplete.\n" + message)
                }
                return .done(message)
            }
        }

        func receipt(_ result: JSONValue, registry: JSONValue, key: OperationKey) -> String? {
            guard key.runID == selection.runID, let jobs = registry["jobs"]?.arrayValue, jobs.count == 1,
                  jobs[0]["details_omitted"] == .bool(false), let record = jobs[0]["record"],
                  let job = result["job_id"]?.stringValue, !job.isEmpty, record["id"] == .string(job),
                  record["idempotency_key"] == .string(key.description),
                  record["operation_id"] == .string(PageExport.operation), record["state"] == .string("completed"),
                  let outputs = record["outputs"]?.arrayValue, outputs.count == 1,
                  outputs[0]["published"] == .bool(true), outputs[0]["path"]?.stringValue?.utf8.elementsEqual(path.utf8) == true,
                  result["file"]?.stringValue?.utf8.elementsEqual(path.utf8) == true,
                  result["format"] == .string(selection.format), result["page_id"] == .string(selection.pageID),
                  result["include_bleed"] == .bool(false),
                  let size = result["size_pt"]?.arrayValue, size.count == 2,
                  size.compactMap(\.doubleValue) == plan.size,
                  let warnings = result["warnings"]?.arrayValue, warnings.allSatisfy({ $0.stringValue != nil }) else { return nil }
            var details = selection.format.uppercased()
            if let dpi = selection.dpi {
                guard result["dpi"]?.doubleValue == Double(dpi),
                      result["width_px"]?.doubleValue == (plan.size[0] * Double(dpi) / 72).rounded(),
                      result["height_px"]?.doubleValue == (plan.size[1] * Double(dpi) / 72).rounded() else { return nil }
                details += " · \(plan.pixels(dpi)) · \(dpi) dpi"
            }
            let problems = warnings.compactMap(\.stringValue)
            let note = problems.isEmpty ? "No export warnings." :
                "\(problems.count) export warnings. Review the file before delivery.\n" + problems.prefix(8).map { String($0.prefix(300)) }.joined(separator: "\n")
            return "\(details) saved to \(path)\nPage \(selection.pageID) · revision \(selection.revision) · job \(job)\n\(note)"
        }
    }
}
