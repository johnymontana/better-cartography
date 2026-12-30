// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Frame overrides and the locator frame (#859, board 19's Frame Overrides
/// and the sidebar's Add Locator Frame): how each layer shows in one frame,
/// hiding a layer or its labels in that frame only, and Layout ▸ Add Locator
/// Frame. Every value and rule is the engine's: the list is
/// `Engine.art_frame_overrides` (`art.frame_override.list`), a toggle is
/// `Engine.art_frame_override_set` (`art.frame_override.set`, which keeps the
/// other field and drops a value equal to the shared layers'), and the
/// locator's box, view and overrides are `Session::add_locator_frame`'s
/// (`art.frame_locator.add`). Each accepted change is one undo step; the
/// shared layers, the map view and the other frames are never touched.
extension LayoutWorkspaceModel {
    /// How each layer shows in the frame `artID`, read from the engine each
    /// time the document refreshes (an undo, a layer edit or the assistant
    /// changes it); `nil` when the engine refused (not a frame).
    func frameOverrides(_ artID: String) -> LayoutFrameOverrides? {
        _ = document.state.refreshGeneration
        return (try? document.engine.artFrameOverrides(artId: artID)).flatMap(LayoutFrameOverrides.decode)
    }

    /// Show or hide layer `row` in the frame `artID` (`visible`), or its
    /// labels (`labels`), as one undo step named as board 19's toggles do:
    /// "Hide Peaks in Frame", "Show Peaks Labels in Frame". `true` when the
    /// engine accepted it, changed or not; `false` when it refused it, with
    /// `errorMessage` saying why.
    @discardableResult
    func setFrameOverride(_ artID: String, layer row: LayoutFrameOverrideRow,
                          visible: Bool? = nil, labels: Bool? = nil) -> Bool {
        guard let json = LayoutFrameOverridePatch(visible: visible, labels: labels).jsonText else { return true }
        let actionName = LayoutFrameOverridePatch.actionName(layer: row.name, visible: visible, labels: labels)
        var refused = false
        document.performEngineEdit(actionName, onError: { [weak self] error in
            refused = true; self?.fail(error)
        }) { engine in
            try engine.artFrameOverrideSet(artId: artID, layerId: row.layerID, overrideJson: json)
        }
        if !refused { clearError() }
        return !refused
    }

    /// Whether the selected page has a map frame a locator can show.
    var canAddLocatorFrame: Bool { pageItems.contains { $0.kind == .frame } }

    /// Layout ▸ Add Locator Frame: a locator for the page's main map frame
    /// (its first, bottom-most frame, so a selected locator never gets a
    /// locator of its own) in the margin box's top-right corner at ten
    /// times its scale, labels off and point and line layers hidden, as one
    /// undo step; the locator is selected. `nil` without a page or a frame,
    /// or when the engine refused it (`errorMessage` says why).
    @discardableResult
    func addLocatorFrame() -> String? {
        guard let page = selectedPage, canAddLocatorFrame else { return nil }
        var added: String?
        let changed = document.performEngineEdit("Add Locator Frame", onError: { [weak self] in self?.fail($0) }) { engine in
            let json = try engine.artAddLocatorFrame(pageId: page.id, mainArtId: nil)
            added = (try? JSONDecoder().decode(LayoutArtItem.self, from: Data(json.utf8)))?.id
            return true
        }
        guard changed else { return nil }
        clearError()
        if let added { selectItems([added]) }
        return added
    }
}

/// One layer of a frame as `Engine.art_frame_overrides` reports it
/// (`FrameOverrideRow`, `schemas/art.schema.json`).
struct LayoutFrameOverrideRow: Decodable, Equatable, Sendable, Identifiable {
    let layerID: String
    let name: String
    let kind: String
    let depth: Int
    /// Whether the layer places labels at all (a labels toggle does anything).
    let labelsAvailable: Bool
    let sharedVisible: Bool
    let frameVisible: Bool
    let frameLabels: Bool
    let overridden: Bool

    var id: String { layerID }

    private enum CodingKeys: String, CodingKey {
        case layerID = "layer_id", name, kind, depth, labelsAvailable = "labels_available"
        case sharedVisible = "shared_visible", frameVisible = "frame_visible", frameLabels = "frame_labels"
        case overridden
    }
}

/// A frame's overrides (`FrameOverrides`): its layers in tree order and the
/// count of overrides whose layer was removed.
struct LayoutFrameOverrides: Decodable, Equatable, Sendable {
    let name: String
    let layers: [LayoutFrameOverrideRow]
    let missingLayers: [String]

    private enum CodingKeys: String, CodingKey { case name, layers, missingLayers = "missing_layers" }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        layers = try c.decode([LayoutFrameOverrideRow].self, forKey: .layers)
        missingLayers = try c.decodeIfPresent([String].self, forKey: .missingLayers) ?? []
    }

    /// The engine lists groups before their descendants. A checked child
    /// toggle cannot make a layer appear inside a hidden frame group.
    func visibleLayerIDs(inRange: Set<String>) -> Set<String>? {
        var groupVisibility: [Bool] = []
        var visible = Set<String>()
        var seen = Set<String>()
        for row in layers {
            guard (0...groupVisibility.count).contains(row.depth),
                  seen.insert(row.id).inserted else { return nil }
            groupVisibility.removeLast(groupVisibility.count - row.depth)
            let shown = row.frameVisible && inRange.contains(row.id) && (groupVisibility.last ?? true)
            if row.kind == "group" { groupVisibility.append(shown) }
            if shown { visible.insert(row.id) }
        }
        return visible
    }

    static func decode(_ json: String) -> LayoutFrameOverrides? {
        try? JSONDecoder().decode(LayoutFrameOverrides.self, from: Data(json.utf8))
    }
}

/// A change to one layer's override (`FrameLayerOverride`): absent fields
/// are kept by the engine.
struct LayoutFrameOverridePatch: Equatable, Sendable {
    var visible: Bool?
    var labels: Bool?

    /// The JSON, or `nil` when it changes nothing.
    var jsonText: String? {
        var object: [String: Any] = [:]
        if let visible { object["visible"] = visible }
        if let labels { object["labels"] = labels }
        guard !object.isEmpty,
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    /// "Hide Peaks in Frame", "Show Peaks Labels in Frame".
    static func actionName(layer: String, visible: Bool?, labels: Bool?) -> String {
        if let visible { return "\(visible ? "Show" : "Hide") \(layer) in Frame" }
        if let labels { return "\(labels ? "Show" : "Hide") \(layer) Labels in Frame" }
        return "Change \(layer) in Frame"
    }
}
