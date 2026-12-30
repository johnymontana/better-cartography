// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation

/// Groups of page items and the Items on This Page tree (#855): Group
/// (⌘G) and Ungroup (⇧⌘G), show, lock and rename from the list, drag to
/// reorder or to move into or out of a group, and isolation. Every edit is
/// one engine call (`art_group`, `art_ungroup`, `art_reparent`, `art_set`,
/// `art_set_locked`) as one undo step; the engine refuses a locked item or
/// group with the reason, which `errorMessage` shows.
extension LayoutWorkspaceModel {
    /// The items the canvas targets: the page's top level, or the isolated
    /// group's children.
    var scopeItems: [LayoutArtItem] {
        pageItems.filter { $0.parentID == isolatedGroupID }
    }

    var isolatedGroup: LayoutArtItem? {
        isolatedGroupID.flatMap { id in pageItems.first { $0.id == id } }
    }

    /// Leave an isolated group that is gone or no longer a group.
    func pruneIsolation() {
        if isolatedGroupID != nil, isolatedGroup?.kind != .group { isolatedGroupID = nil }
    }

    /// Isolate group `id`: the canvas then targets its children.
    func isolate(_ id: String) {
        guard pageItems.contains(where: { $0.id == id && $0.kind == .group }) else { return }
        drag = nil
        isolatedGroupID = id
        expandedItemGroups.insert(id)
        selectItems([])
    }

    /// A double-click at `viewPoint`: on a group, isolate it. `false` when
    /// there was no group there (the click is then an ordinary press).
    @discardableResult
    func isolate(at viewPoint: CGPoint) -> Bool {
        guard let geometry = pageGeometry,
              let hit = hitItem(at: geometry.pagePoint(viewPoint),
                                tolerancePt: Self.hitToleranceView / geometry.scale),
              pageItems.first(where: { $0.id == hit })?.kind == .group else { return false }
        isolate(hit)
        return true
    }

    /// Escape in isolation: up one group. `false` when not isolated.
    @discardableResult
    func exitIsolation() -> Bool {
        guard let group = isolatedGroup else { isolatedGroupID = nil; return false }
        isolatedGroupID = group.parentID
        selectItems([group.id])
        return true
    }

    // MARK: Group and ungroup

    /// Group can run: one or more selected items that share a parent.
    var canGroup: Bool {
        let items = selection.items
        guard let first = items.first, canOpenPrecision else { return false }
        return items.allSatisfy { $0.parentID == first.parentID }
    }

    /// Ungroup can run: one selected group (one engine step, so one undo
    /// step that is never half done).
    var canUngroup: Bool {
        canOpenPrecision && selection.items.count == 1 && selection.items.first?.kind == .group
    }

    /// ⌘G: the selected items into a new group, one undo step; the group
    /// is selected.
    @discardableResult
    func groupSelection() -> Bool {
        group(selection.items.map(\.id))
    }

    /// `ids` into a new group, one undo step "Group".
    @discardableResult
    func group(_ ids: [String]) -> Bool {
        guard !ids.isEmpty, canOpenPrecision else { return false }
        var groupID: String?
        let changed = engineEdit("Group") { engine in
            let record = try engine.artGroup(artIds: ids, name: nil)
            groupID = Self.recordID(record)
            return true
        }
        if changed, let groupID { selectItems([groupID]) }
        return changed
    }

    /// ⇧⌘G: the selected group's children in its place, one undo step;
    /// the children are selected.
    @discardableResult
    func ungroupSelection() -> Bool {
        guard canUngroup, let group = selection.items.first(where: { $0.kind == .group }) else { return false }
        var children: [String] = []
        let changed = engineEdit("Ungroup") { engine in
            children = LayoutArtItem.decodeList(try engine.artUngroup(artId: group.id)).map(\.id)
            return true
        }
        if changed { selectItems(children) }
        return changed
    }

    // MARK: The list's toggles, rename and drag

    @discardableResult
    func setVisible(_ item: LayoutArtItem, _ visible: Bool) -> Bool {
        guard item.visible != visible else { return true }
        return engineEdit(visible ? "Show Item" : "Hide Item") { engine in
            try engine.artSet(artId: item.id, patchJson: visible ? #"{"visible":true}"# : #"{"visible":false}"#)
        }
    }

    @discardableResult
    func setLocked(_ item: LayoutArtItem, _ locked: Bool) -> Bool {
        engineEdit(locked ? "Lock Item" : "Unlock Item") { engine in
            try engine.artSetLocked(artId: item.id, locked: locked)
        }
    }

    @discardableResult
    func rename(_ item: LayoutArtItem, to name: String) -> Bool {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, name != item.name,
              let data = try? JSONSerialization.data(withJSONObject: ["name": name]),
              let json = String(data: data, encoding: .utf8) else { return false }
        return engineEdit("Rename Item") { engine in try engine.artSet(artId: item.id, patchJson: json) }
    }

    /// Item `id` dropped on the row of `targetID` (the list shows the top
    /// of each stack first): above the row is in front of it, below behind
    /// it, into a group on top of its children. One `art_reparent`, one undo
    /// step "Move Item"; the engine keeps it where it is on the page and
    /// refuses locks, cycles and other pages with the reason.
    @discardableResult
    func dropItem(_ id: String, on targetID: String, placement: DropPlacement) -> Bool {
        let items = pageItems
        guard id != targetID, let dragged = items.first(where: { $0.id == id }),
              let target = items.first(where: { $0.id == targetID }) else { return false }
        let parent: String?
        var index: Int
        switch placement {
        case .into:
            guard target.kind == .group else { return false }
            parent = target.id
            index = items.count { $0.parentID == target.id }
        case .before, .after:
            parent = target.parentID
            // Bottom first: in front of the target is one above its index.
            index = target.index + (placement == .before ? 1 : 0)
            // The engine counts the new siblings without the dragged item.
            if dragged.parentID == parent, dragged.index < index { index -= 1 }
        }
        return engineEdit("Move Item") { engine in
            let before = engine.revision()
            _ = try engine.artReparent(artId: id, parentId: parent, index: UInt32(max(index, 0)))
            return engine.revision() != before
        }
    }

    // MARK: Helpers

    /// One engine edit as one undo step named `actionName`; `false`, with
    /// the engine's reason in `errorMessage`, when it was refused.
    private func engineEdit(_ actionName: String, _ edit: (Engine) throws -> Bool) -> Bool {
        var refused = false
        let changed = document.performEngineEdit(actionName, onError: { [weak self] error in
            refused = true; self?.fail(error)
        }, edit)
        if !refused { clearError() }
        return changed
    }

    private static func recordID(_ json: String) -> String? {
        (try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
            .flatMap { $0["node"] as? [String: Any] }?["id"] as? String
    }
}
