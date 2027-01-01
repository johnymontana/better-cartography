// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Only installed package references can be previewed. No file path, preset
/// mutation, profile change or preflight acknowledgement is accepted here.
struct PressColorReview: Sendable {
    typealias Block = PageComposition.Block
    typealias Session = PageComposition.Dispatch
    typealias Status = PageComposition.Status
    let selection, info: JSONValue
    let page, source, intent: String
    let candidates: [String]
    let images: [String]

    static func matches(_ text: String) -> Bool {
        let question = #"the printer sent a different cmyk profile\. which map colo[u]?rs would change, and what should i check"#
        let request = #"(?:compare (?:my |the |these |two )?(?:press|cmyk) profiles|(?:check|review) (?:the |my )?press colo[u]?rs|what would change (?:with|under) a different cmyk profile)"#
        return text.range(of: #"^(?:(?:can|would|could) you )?(?:please )?(?:"# + request + "|" + question + #")[.?!]?$"#,
                          options: .regularExpression) != nil
    }

    static func inspect(_ layout: LayoutTarget, session: inout Session) throws -> Status {
        let selection: JSONValue = try session.call("host.selection.get")
        let info: JSONValue = try session.call("color.profile.get")
        guard let working = info["working_cmyk"], working["state"] == .string("ok"),
              let source = working["profile"]?.stringValue, let assets = info["icc_assets"]?.arrayValue else {
            throw Block("No usable working CMYK profile. Check the original color space with the printer before assigning a profile in Layout.")
        }
        let options = assets.compactMap { row -> String? in
            guard row["color_space"] == .string("cmyk"), row["state"] == .string("ok"),
                  let id = row["profile"]?.stringValue, id.hasPrefix("asset:"), id != source,
                  id.count <= 120, !id.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains)
            else { return nil }
            return id
        }
        guard !options.isEmpty && options.count <= 12 else {
            throw Block("Choose a different, valid CMYK ICC asset in the document. Check missing or invalid profiles in Layout.")
        }
        let pages: [PageComposition.Page] = try session.call("page.tree.list")
        let items: [PageComposition.Art] = try session.call("art.tree.list")
        let selected = Set(selection["selected_art_ids"]?.arrayValue?.compactMap(\.stringValue) ?? [])
        let art = items.filter { selected.contains($0.node.id) }
        let ids = Set(art.map(\.pageId) + [layout.pageID, selection["active_page_id"]?.stringValue].compactMap { $0 })
        guard ids.count <= 1, selection["stale"]?.arrayValue?.isEmpty == true, selected.count == art.count,
              selected.isEmpty && selection["active_page_id"]?.stringValue == nil || selection["revision"]?.jsonText == String(session.revision),
              let page = pages.first(where: { ids.contains($0.id) || (ids.isEmpty && pages.count == 1) }) else {
            throw Block("Select one current print page in Layout.")
        }
        let images = items.filter { $0.pageId == page.id && $0.node.kind.type == "image" }.map(\.node.id)
        let check = Self(selection: selection, info: info, page: page.id, source: source,
                         intent: layout.outputIntent, candidates: options, images: images)
        let question = PendingQuestion(question: "Page \(page.id) · working profile \(source). Which packaged CMYK profile did the printer supply? Preview document-wide paint changes only.",
                                       options: options + [PageComposition.cancel])
        return .review(.init(runID: session.bridge.turn.runID, revision: session.revision, pageID: page.id,
                             question: question, press: check))
    }

    func answer(_ target: String, session: inout Session) throws -> Status {
        guard candidates.contains(target) else { throw Block("Select an offered CMYK profile. No profile changed.") }
        let current: JSONValue = try session.call("host.selection.get")
        let settings: JSONValue = try session.call("color.profile.get")
        guard current == selection, settings == info else { throw Block("The selected page or profile changed. Review again.") }
        let swatches: [JSONValue] = try session.call("color.swatch.list")
        func preview(_ op: String, _ dispatch: inout Session) throws -> JSONValue {
            let row: JSONValue = try dispatch.call("color.profile.preview", .object(["operation": .string(op), "to": .string(target)]))
            guard row["operation"] == .string(op), row["applied"] == .bool(false),
                  row["from"] == info["color"], row["to"]?["working_cmyk"] == .string(target) else {
                throw Block("The color preview did not match the chosen profiles.")
            }
            return row
        }
        let assigned = try preview("assign", &session)
        let converted = try preview("convert", &session)
        var lines = ["Page \(page) · revision \(session.revision) · document colors",
                     "\(source) → \(target) · \(swatches.count) swatches in the document."]
        lines += try Self.describe(assigned, converted, settings: info)
        for id in images.prefix(4) {
            let result: JSONValue = try session.call("art.image.get", .object(["art_id": .string(id)]))
            guard result["page_id"] == .string(page), result["node"]?["id"] == .string(id), let image = result["image"] else {
                throw Block("Check the image reference on the selected page.")
            }
            let note = Self.imageNote(image, kind: result["node"]?["kind"])
            lines.append("Image \(id) · \(note). The app records the image profile but draws image pixels without color management.")
        }
        if images.count > 4 { lines.append("Review the remaining \(images.count - 4) images in Layout.") }
        let presets: [JSONValue] = try session.call("export.preset.list")
        let stored = presets.filter {
            $0["stored"] == .bool(true) && $0["preset"]?["pdfx"] == .string("x4")
                && $0["preset"]?["profile"]?["reference"] == .string(target)
        }
        if stored.count == 1, let name = stored[0]["name"]?.stringValue {
            let review: JSONValue = try session.call("export.preset.check", .object(["name": .string(name)]))
            guard review["settings"] == stored[0], review["page_ids"]?.arrayValue?.contains(.string(page)) == true,
                  review["preflight"]?["revision"]?.jsonText == String(session.revision),
                  review["preflight"]?["request"]?["output_intent"] == .string(target),
                  let findings = review["preflight"]?["findings"]?.arrayValue else {
                throw Block("Preset scope or output intent does not match this page. Review the preset in Layout.")
            }
            lines.append("Saved preset \(name.prefix(80)) · \(findings.count) findings across its pages.")
        } else {
            lines.append("No unique saved PDF/X-4 preset names this profile. Confirm preset and page order in Layout.")
        }
        lines.append(intent == target ? "Layout output intent matches the target." : "Layout output intent differs or is unset.")
        let scope: JSONValue = .object(["type": .string("page"), "page_id": .string(page)])
        let report: JSONValue = try session.call("page.preflight.run", .object([
            "scope": scope, "profile": .string("pdfx4"), "output_intent": .string(target)
        ]))
        guard report["request"]?["scope"] == scope, report["request"]?["profile"] == .string("pdfx4"),
              report["request"]?["output_intent"] == .string(target),
              report["revision"]?.jsonText == String(session.revision), let rows = report["findings"]?.arrayValue,
              session.monitor.currentRevision() == session.revision else { throw Block("Run the selected page check again.") }
        let errors = rows.filter { $0["severity"] == .string("error") }
        let warnings = rows.filter { $0["severity"] == .string("warning") }
        lines.append("Current page with proposed output intent · \(errors.count) blockers, \(warnings.count) warnings.")
        lines += (errors + warnings).prefix(6).map(PagePreflight.describe)
        lines.append("Review all findings in Layout. Check adjacent legend classes at final size with the designer, including spot separations and managed images. Obtain a physical proof and independent PDF/X-4 validation. No profile or file changed.")
        return .done(lines.joined(separator: "\n"))
    }

    static func imageNote(_ image: JSONValue, kind: JSONValue?) -> String {
        let profile = "source profile \(image["profile"]?.stringValue ?? "unspecified")"
        // A link never has a package asset. Only preflight checks the external resource.
        if kind?["link"]?.objectValue != nil {
            return "linked image · \(profile) · check availability in preflight"
        }
        return image["asset_present"] == .bool(true) ? profile : "missing image asset"
    }

    static func describe(_ assign: JSONValue, _ convert: JSONValue, settings: JSONValue) throws -> [String] {
        guard let reads = assign["values"]?.arrayValue, let changes = convert["values"]?.arrayValue,
              let skipped = convert["skipped"]?.arrayValue, convert["skipped"] == assign["skipped"],
              settings["working_cmyk_values"]?.doubleValue == Double(reads.count),
              settings["own_profile_values"]?.doubleValue == Double(skipped.count),
              reads.allSatisfy({ $0["before"] != nil && $0["before"] == $0["after"] }) else {
            throw Block("The profile inventories disagree. Inspect missing resources.")
        }
        var before: [JSONValue: JSONValue] = [:]
        for row in reads {
            guard let key = row["location"], let value = row["before"], before.updateValue(value, forKey: key) == nil else {
                throw Block("An affected paint cannot be identified.")
            }
        }
        var after: [JSONValue: JSONValue] = [:]
        for row in changes {
            guard let key = row["location"], let value = row["after"], before[key] == row["before"],
                  before[key] != nil, after.updateValue(value, forKey: key) == nil else {
                throw Block("The conversion results refer to different paints.")
            }
        }
        func label(_ row: JSONValue) -> String {
            let what = row["what"]?.stringValue ?? "paint"
            let name = String((row["name"]?.stringValue ?? "").prefix(56)).replacingOccurrences(of: "\n", with: " ")
            return "\(what) “\(name)”"
        }
        func inks(_ value: JSONValue) -> String {
            let pigment = value["alternate"] ?? value
            let channels = ["c", "m", "y", "k"].compactMap { pigment[$0]?.doubleValue }
            return channels.count == 4 ? channels.map { $0.formatted(.number.precision(.fractionLength(0...2))) }.joined(separator: "/") : "unresolved"
        }
        var lines = ["Assign keeps numbers and reinterprets \(reads.count) values. Convert aims to keep appearance and rewrites \(changes.count) values."]
        for row in reads.prefix(10) {
            guard let key = row["location"], let value = before[key] else { throw Block("Missing paint identity.") }
            let kind = value["model"] == .string("spot") ? " · spot alternate" : ""
            let result = after[key].map { " → " + inks($0) } ?? " · unchanged numbers"
            lines.append("\(label(row))\(kind) · CMYK \(inks(value))\(result)")
        }
        lines.append("Own profile · \(skipped.count) exempt values.")
        lines += skipped.prefix(6).map { label($0) + " · left unchanged" }
        if reads.count > 10 || skipped.count > 6 { lines.append("Partial list. Inspect the full preview in Layout.") }
        return lines
    }
}
