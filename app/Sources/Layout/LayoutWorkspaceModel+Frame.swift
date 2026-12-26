// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Map frames on the Layout page (#847, board 19): Add Map Frame, the frame
/// the inspector shows, and its edits. Every value comes from the engine:
/// a new frame's box, centre and page-fitting scale are `Session::add_frame`'s
/// defaults (`Engine.art_add_frame` with no box or view), the inspector reads
/// `Engine.art_frame_get`, the view goes through `Engine.art_frame_set`
/// (`art.frame.set`) and the box through `Engine.art_set` (`art.node.set`).
/// Each accepted edit is one undo step; an unchanged value is none. The
/// project's map view is never read or written here.
extension LayoutWorkspaceModel {
    /// Layout ▸ Add Map Frame and the sidebar's Map Frame button: a frame on
    /// the selected page's margin box showing the map view's centre at the
    /// smallest round scale that fits the view (the engine computes both),
    /// as one undo step; the new frame is selected. `nil` without a page or
    /// when the engine refused it (`errorMessage` says why).
    @discardableResult
    func addMapFrame() -> String? {
        guard let page = selectedPage else { return nil }
        var added: String?
        let changed = document.performEngineEdit("Add Map Frame", onError: { [weak self] in self?.fail($0) }) { engine in
            let json = try engine.artAddFrame(pageId: page.id, specJson: "{}")
            added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)))?.id
            return true
        }
        guard changed else { return nil }
        clearError()
        if let added { selectItems([added]) }
        return added
    }

    /// The Items on This Page list: select these items, as a click on the
    /// page does (the document's selection, pushed to the engine as host
    /// context).
    func selectItems(_ ids: [String]) {
        if ids != document.state.selectedArtIDs { document.state.selectedArtIDs = ids }
    }

    /// The one selected item when it is a map frame; `nil` otherwise.
    var selectedFrameItem: LayoutArtItem? {
        let items = selection.items
        guard items.count == 1, let item = items.first, item.kind == .frame else { return nil }
        return item
    }

    /// `Engine.art_frame_get` for `artID`, read again on each page change.
    func frameRecord(_ artID: String) -> LayoutFrameRecord? {
        let key = "\(artID)#\(document.state.pageGeneration)"
        if let cached = cachedFrame, cached.key == key { return cached.record }
        let record = (try? document.engine.artFrameGet(artId: artID)).flatMap(LayoutFrameRecord.decode)
        cachedFrame = (key, record)
        return record
    }

    /// Change the frame's view (`art.frame.set`) as one undo step named
    /// `actionName`. `true` when the engine accepted it, changed or not
    /// (unchanged is no step); `false` when it refused it, with
    /// `errorMessage` saying why.
    @discardableResult
    func setFrame(_ artID: String, _ patch: LayoutFramePatch, actionName: String) -> Bool {
        guard let json = patch.jsonText else { return true }
        return engineEdit(actionName) { try $0.artFrameSet(artId: artID, patchJson: json) }
    }

    /// Move or resize the frame's box (`art.node.set`'s `transform` and
    /// `size_pt`; a frame's transform is rigid, a move that keeps its turn,
    /// #895), as one undo step named `actionName`; `true` when accepted,
    /// changed or not.
    @discardableResult
    func setFrameBox(_ artID: String, _ patch: LayoutFrameBoxPatch, actionName: String) -> Bool {
        guard let json = patch.jsonText else { return true }
        return engineEdit(actionName) { try $0.artSet(artId: artID, patchJson: json) }
    }

    /// The inspector sends only an immediate toggle or style change. The
    /// engine owns the graph, validates cycles and journals one edit.
    @discardableResult
    func setIndicators(_ frame: LayoutFrameRecord, _ indicators: [LayoutFrameRecord.Indicator]) -> Bool {
        guard !document.isLocked, !frame.locked, frameRecord(frame.id) == frame,
              let data = try? JSONEncoder().encode(["extent_indicators": indicators]) else {
            refuse("Select the current unlocked locator frame.")
            return false
        }
        return engineEdit("Change Extent Indicators") {
            try $0.artSet(artId: frame.id, patchJson: String(decoding: data, as: UTF8.self))
        }
    }

    // MARK: Typed values (the inspector's fields)

    /// The Scale field: "25000", "25 000", "25,000" or "1:25 000" sets the
    /// frame's scale to 1 : 25 000 ("Change Frame Scale"). `false` when it
    /// is not a number (`errorMessage` says so) or the engine refused it.
    @discardableResult
    func commitFrameScale(_ artID: String, text: String) -> Bool {
        guard let n = LayoutFrameRecord.parseScale(text) else {
            refuse("“\(text)” is not a scale: type the N of 1 : N, like 25000 or 25 000.")
            return false
        }
        return setFrame(artID, .scale(n), actionName: "Change Frame Scale")
    }

    /// ADR 0015 keeps the signed angle as entered. The engine resolves
    /// the turn modulo 360 and refits a fitted view to its unchanged box.
    @discardableResult
    func commitFrameRotation(_ artID: String, text: String) -> Bool {
        guard let degrees = Double(text.trimmingCharacters(in: .whitespacesAndNewlines)), degrees.isFinite else {
            refuse("Enter the map rotation in degrees, such as 30 or -15.")
            return false
        }
        return setFrame(artID, LayoutFramePatch(rotationDeg: degrees), actionName: "Rotate Map Contents")
    }

    /// The Centre X or Y field (CRS units): the other coordinate is kept
    /// ("Change Frame Centre").
    @discardableResult
    func commitFrameCenter(_ artID: String, axis: Int, text: String) -> Bool {
        guard let frame = frameRecord(artID), frame.center.count == 2, (0...1).contains(axis) else { return false }
        guard let v = LayoutFrameRecord.parseCoordinate(text) else {
            refuse("“\(text)” is not a map coordinate: type a number in \(frame.crs) units.")
            return false
        }
        var center = frame.center
        center[axis] = v
        // A fitted frame (#850) takes a centre only with a scale: it becomes
        // a fixed scale at the scale it shows now.
        var patch = LayoutFramePatch.center(center)
        if frame.scalePolicy == "fit_extent" { patch.scaleDenominator = frame.scaleDenominator }
        return setFrame(artID, patch, actionName: "Change Frame Centre")
    }

    private func engineEdit(_ actionName: String, _ edit: (Engine) throws -> Bool) -> Bool {
        var refused = false
        document.performEngineEdit(actionName, onError: { [weak self] error in
            refused = true; self?.fail(error)
        }, edit)
        if !refused { clearError() }
        return !refused
    }
}

/// A map frame as `Engine.art_frame_get` reports it (`FrameRecord`,
/// `schemas/art.schema.json`): its box on the page, its view as resolved
/// (centre in CRS units and the N of 1 : N the box shows, #850), its scale
/// policy, clip and rotation, and the CRS its map is drawn in (the frame's
/// own, #850, or the project's).
struct LayoutFrameRecord: Decodable, Equatable, Sendable {
    struct Indicator: Codable, Equatable, Sendable {
        struct Style: Codable, Equatable, Sendable {
            var color = "#b73a1f"
            var width_pt = 1.5
        }
        let of: String
        var style = Style()
    }
    let indicators: [Indicator]
    let id: String
    let name: String
    let locked: Bool
    /// `[a, b, c, d, e, f]`; a frame's is rigid, a translation and a turn
    /// of its box (#895): `e`, `f` are its top-left corner on the page.
    let transform: [Double]
    let width: Double
    let height: Double
    /// The centre the box shows, resolved (#850): a fit's centre under
    /// `fitExtent`.
    let center: [Double]
    /// The N of 1 : N the box shows, resolved (#850).
    let scaleDenominator: Double
    /// `fixed` or `fit_extent` (#850); a fitted frame's scale follows its box.
    let scalePolicy: String
    let rotationDeg: Double
    let clip: Bool
    let crs: String
    /// `[min_x, min_y, max_x, max_y]` in `crs` of the map the box shows.
    let extent: [Double]
    /// CRS units one point of the box spans (ADR 0015's m), as resolved;
    /// `nil` from an engine that does not report it (#852 pans by it).
    let unitsPerPoint: Double?

    var x: Double { transform.count == 6 ? transform[4] : 0 }
    var y: Double { transform.count == 6 ? transform[5] : 0 }
    /// `[a, b, c, d]`: the box's turn on the page (#895), kept when it moves.
    var linear: [Double]? { transform.count == 6 ? Array(transform[0..<4]) : nil }

    private enum CodingKeys: String, CodingKey {
        case node, crs, extent, center, scaleDenominator = "scale_denominator", scalePolicy = "scale_policy"
        case unitsPerPoint = "units_per_point"
    }
    private enum NodeKeys: String, CodingKey { case id, name, locked, transform, kind }
    private enum KindKeys: String, CodingKey { case w, h, view, clip }
    private enum ViewKeys: String, CodingKey {
        case indicators = "extent_indicators"
        case center, scaleDenominator = "scale_denominator", rotationDeg = "rotation_deg"
    }

    init(from decoder: any Decoder) throws {
        let record = try decoder.container(keyedBy: CodingKeys.self)
        let node = try record.nestedContainer(keyedBy: NodeKeys.self, forKey: .node)
        let kind = try node.nestedContainer(keyedBy: KindKeys.self, forKey: .kind)
        let view = try kind.nestedContainer(keyedBy: ViewKeys.self, forKey: .view)
        indicators = try view.decodeIfPresent([Indicator].self, forKey: .indicators) ?? []
        id = try node.decode(String.self, forKey: .id)
        name = try node.decode(String.self, forKey: .name)
        locked = try node.decode(Bool.self, forKey: .locked)
        transform = try node.decode([Double].self, forKey: .transform)
        width = try kind.decode(Double.self, forKey: .w)
        height = try kind.decode(Double.self, forKey: .h)
        clip = try kind.decodeIfPresent(Bool.self, forKey: .clip) ?? true
        // The resolved values when the engine reports them (#850), else the
        // view's own.
        center = try record.decodeIfPresent([Double].self, forKey: .center)
            ?? view.decode([Double].self, forKey: .center)
        scaleDenominator = try record.decodeIfPresent(Double.self, forKey: .scaleDenominator)
            ?? view.decode(Double.self, forKey: .scaleDenominator)
        scalePolicy = try record.decodeIfPresent(String.self, forKey: .scalePolicy) ?? "fixed"
        rotationDeg = try view.decodeIfPresent(Double.self, forKey: .rotationDeg) ?? 0
        crs = try record.decode(String.self, forKey: .crs)
        extent = try record.decode([Double].self, forKey: .extent)
        unitsPerPoint = try record.decodeIfPresent(Double.self, forKey: .unitsPerPoint)
    }

    /// "Fixed scale" or "Fit to extent", as board 19's picker names them.
    var scalePolicyTitle: String { scalePolicy == "fit_extent" ? "Fit to extent" : "Fixed scale" }

    static func decode(_ json: String) -> LayoutFrameRecord? {
        try? JSONDecoder().decode(LayoutFrameRecord.self, from: Data(json.utf8))
    }

    /// "1 : 25 000", grouped by thin spaces as board 19's list shows it.
    static func scaleText(_ denominator: Double) -> String {
        "1 : " + formatDenominator(denominator)
    }

    /// `25000` as "25 000" (digits grouped in threes by spaces); a
    /// fractional N keeps up to three decimals.
    static func formatDenominator(_ n: Double) -> String {
        let text = formatCoordinate(n, places: 3)
        let parts = text.split(separator: ".", maxSplits: 1)
        var whole = String(parts.first ?? "0")
        let negative = whole.hasPrefix("-")
        if negative { whole.removeFirst() }
        var grouped = ""
        for (i, c) in whole.enumerated() {
            if i > 0, (whole.count - i) % 3 == 0 { grouped.append(" ") }
            grouped.append(c)
        }
        if negative { grouped = "-" + grouped }
        return parts.count == 2 ? grouped + "." + parts[1] : grouped
    }

    /// A typed scale: "25000", "25 000", "25,000", "1:25000" or
    /// "1 : 25 000"; `nil` when it is not a positive finite number.
    static func parseScale(_ text: String) -> Double? {
        var t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if let colon = t.firstIndex(of: ":") {
            let lead = t[..<colon].trimmingCharacters(in: .whitespaces)
            guard lead == "1" else { return nil }
            t = String(t[t.index(after: colon)...])
        }
        let digits = t.filter { !" ,\u{00A0}\u{202F}_'".contains($0) }
        guard !digits.isEmpty, digits.allSatisfy({ $0.isNumber || $0 == "." }),
              let n = Double(digits), n.isFinite, n > 0 else { return nil }
        return n
    }

    /// A typed CRS coordinate: a finite number, "." decimals; spaces and
    /// thin spaces between digit groups are ignored.
    static func parseCoordinate(_ text: String) -> Double? {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
            .filter { !" \u{00A0}\u{202F}".contains($0) }
        guard let v = Double(t), v.isFinite else { return nil }
        return v
    }

    /// A CRS coordinate to `places` decimals of its unit (six: a
    /// millionth of a degree is 0.1 m), without trailing zeros.
    static func formatCoordinate(_ v: Double, places: Int = 6) -> String {
        var text = String(format: "%.\(places)f", v)
        if text.contains(".") {
            while text.hasSuffix("0") { text.removeLast() }
            if text.hasSuffix(".") { text.removeLast() }
        }
        return text == "-0" ? "0" : text
    }
}

/// A change to a frame's view (`FramePatch`): absent fields are unchanged.
struct LayoutFramePatch: Equatable, Sendable {
    var center: [Double]?
    var scaleDenominator: Double?
    var rotationDeg: Double?
    var clip: Bool?

    static func scale(_ n: Double) -> LayoutFramePatch { LayoutFramePatch(scaleDenominator: n) }
    static func center(_ c: [Double]) -> LayoutFramePatch { LayoutFramePatch(center: c) }
    static func clip(_ on: Bool) -> LayoutFramePatch { LayoutFramePatch(clip: on) }

    /// The `FramePatch` JSON, or `nil` when it changes nothing.
    var jsonText: String? {
        var object: [String: Any] = [:]
        if let center { object["center"] = center }
        if let scaleDenominator { object["scale_denominator"] = scaleDenominator }
        if let rotationDeg { object["rotation_deg"] = rotationDeg }
        if let clip { object["clip"] = clip }
        guard !object.isEmpty,
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

/// A change to a frame's box through `art.node.set` (`ArtPatch`): its
/// top-left corner (`transform` `[a, b, c, d, x, y]`, keeping the box's
/// turn `[a, b, c, d]`, #895; unturned without one) or its `size_pt`.
/// Never a scale: a frame's transform is rigid (ADR 0015).
struct LayoutFrameBoxPatch: Equatable, Sendable {
    var origin: [Double]?
    var size: [Double]?
    /// The `[a, b, c, d]` of the frame's transform an `origin` keeps: its
    /// turn on the page. `nil` (or not four values) is unturned.
    var linear: [Double]? = nil

    static func x(_ x: Double, of f: LayoutFrameRecord) -> LayoutFrameBoxPatch {
        .init(origin: [x, f.y], linear: f.linear)
    }
    static func y(_ y: Double, of f: LayoutFrameRecord) -> LayoutFrameBoxPatch {
        .init(origin: [f.x, y], linear: f.linear)
    }
    static func width(_ w: Double, of f: LayoutFrameRecord) -> LayoutFrameBoxPatch { .init(size: [w, f.height]) }
    static func height(_ h: Double, of f: LayoutFrameRecord) -> LayoutFrameBoxPatch { .init(size: [f.width, h]) }

    var jsonText: String? {
        var object: [String: Any] = [:]
        if let origin, origin.count == 2 {
            let turn = linear.flatMap { $0.count == 4 ? $0 : nil } ?? [1, 0, 0, 1]
            object["transform"] = turn + [origin[0], origin[1]]
        }
        if let size, size.count == 2 { object["size_pt"] = size }
        guard !object.isEmpty,
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
