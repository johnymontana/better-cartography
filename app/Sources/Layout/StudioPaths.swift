// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct LayoutGroupMask: Decodable, Equatable, Sendable {
    let by: String
    let kind: String?
    let invert: Bool?
    let clip: Bool?
}

struct PathScope {
    let origin: LayoutGestureOrigin
    let items: [LayoutArtItem]
    let children: [LayoutArtItem]
    var ids: [String] { items.map(\.id) }
    var operands: Bool {
        guard items.count >= 2, let top = items.last else { return false }
        return items.allSatisfy { $0.parentID == top.parentID && $0.canCompound }
    }
    var closedOperands: Bool { operands && items.allSatisfy(\.canBoolean) }
    var single: LayoutArtItem? { items.count == 1 ? items.first : nil }
}

enum StudioPathAction {
    case boolean(String)
    case compound(String)
    case separate
    case clip(String)
    case releaseClip
    case mask(String, kind: String, invert: Bool, clip: Bool)
    case releaseMask

    var title: String {
        switch self {
        case .boolean(let operation): operation.capitalized + " Paths"
        case .compound: "Make Compound Path"
        case .separate: "Release Compound Path"
        case .clip: "Make Clipping Group"
        case .releaseClip: "Release Clip"
        case .mask: "Set Group Mask"
        case .releaseMask: "Release Mask"
        }
    }

    func request(_ scope: PathScope) -> [String: Any]? {
        if scope.operands {
            switch self {
            case .boolean(let operation) where scope.closedOperands: return ["op": "boolean", "ids": scope.ids, "operation": operation]
            case .compound(let rule): return ["op": "compound", "ids": scope.ids, "rule": rule]
            default: return nil
            }
        }
        guard let item = scope.single else { return nil }
        if case .separate = self, item.kind == .path { return ["op": "separate", "id": item.id] }
        guard item.kind == .group else { return nil }
        switch self {
        case .clip(let by) where scope.children.contains(where: { $0.id == by }):
            return ["op": "clip", "id": item.id, "by": by]
        case .releaseClip: return ["op": "release_clip", "id": item.id]
        case .mask(let by, let kind, let invert, let clip) where scope.children.contains(where: { $0.id == by }):
            if item.groupMask?.by == by {
                return ["op": "change_mask", "id": item.id, "kind": kind, "invert": invert, "clip": clip]
            }
            return ["op": "mask", "id": item.id, "by": by, "kind": kind, "invert": invert, "clip": clip]
        case .releaseMask: return ["op": "release_mask", "id": item.id]
        default: return nil
        }
    }
}

extension LayoutWorkspaceModel {
    var pathScope: PathScope? {
        let items = selection.items
        guard !items.isEmpty, items.count == selection.ids.count, let origin = gestureOrigin() else { return nil }
        let children = items.count == 1 && items.first?.kind == .group
            ? pageItems.filter { $0.parentID == items.first?.id }.reversed().map { $0 } : []
        return PathScope(origin: origin, items: items, children: children)
    }

    @discardableResult
    func applyPathAction(_ action: StudioPathAction, scope: PathScope) -> Bool {
        guard canOpenPrecision, scope.origin.pageID == selectedPage?.id, Set(selection.ids) == Set(scope.ids),
              let object = action.request(scope) else {
            refuse("Check the page selection and finish the active edit first.")
            return false
        }
        var ids: [String] = []
        let changed = document.performScopedEngineEdit(action.title, expectedHistory: scope.origin.history,
                                                      onError: { self.fail($0) }) { engine, admission in
            let data = try JSONSerialization.data(withJSONObject: object)
            ids = try engine.artPathActionNative(admission: admission, expectedRevision: scope.origin.revision,
                                                 actionJson: String(decoding: data, as: UTF8.self))
            return !ids.isEmpty
        }
        if changed {
            clearError()
            selectNodes([])
            selectItems(ids)
        }
        return changed
    }
}

@MainActor
struct StudioPathInspector: View {
    @Bindable var model: LayoutWorkspaceModel
    let scope: PathScope

    @ViewBuilder var body: some View {
        if scope.operands, let top = scope.items.last {
            Section("Combine paths") {
                LabeledContent("Keep appearance of", value: StudioArtworkScope.name(top))
                Text("Replace \(scope.items.count) selected items with one editable page path. Subtract cuts the front items out of the back one.")
                    .font(.caption).foregroundStyle(.secondary)
                HStack {
                    ForEach(["union", "subtract", "intersect", "exclude"], id: \.self) { op in
                        Button { model.applyPathAction(.boolean(op), scope: scope) } label: {
                            BooleanIcon(operation: op).frame(width: 26, height: 20)
                        }
                        .accessibilityLabel(op.capitalized + " Paths")
                        .help(op.capitalized + " Paths")
                    }
                }.buttonStyle(.bordered).disabled(!scope.closedOperands)
                if !scope.closedOperands {
                    Text("Close all paths for boolean operations. Open paths can form a compound path.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Menu("Make Compound Path") {
                    action("Even-Odd Fill", .compound("evenodd"))
                    action("Nonzero Winding", .compound("nonzero"))
                }
            }
            .disabled(!model.canOpenPrecision)
        } else if let item = scope.single {
            if item.kind == .group {
                groupControls(item).disabled(!model.canOpenPrecision)
            } else if item.kind == .path, let path = model.anchorPath {
                Section("Page path") {
                    LabeledContent(StudioArtworkScope.name(item), value: "\(path.nodes.count) anchors")
                    Button("Edit Anchors") { _ = model.chooseTool(.anchor) }
                        .disabled(!model.canOpenPrecision || model.tool == .anchor)
                    if Set(path.nodes.map(\.subpath)).count > 1 {
                        action("Release Compound Path", .separate).disabled(!model.canOpenPrecision)
                    }
                    if model.tool == .anchor {
                        let selected = path.nodes.firstIndex { $0.id == model.selectedNode?.id }
                        LabeledContent("Anchor number") {
                            LayoutCommitField(text: selected.map { String($0 + 1) } ?? "", accessibilityName: "Anchor number",
                                              prompt: "1–\(path.nodes.count)", commit: { draft in
                                guard let index = Int(draft.trimmingCharacters(in: .whitespacesAndNewlines)),
                                      index > 0, index <= path.nodes.count else {
                                    model.refuse("Choose an anchor from 1 to \(path.nodes.count).")
                                    return false
                                }
                                guard model.anchorPath?.artID == path.artID, let current = model.gestureOrigin(),
                                      scope.origin.history.incarnationId() == current.history.incarnationId(),
                                      current.pageID == scope.origin.pageID, current.revision == scope.origin.revision else {
                                    model.refuse("The page path changed. Select it again.")
                                    return false
                                }
                                model.selectNodes([path.nodes[index - 1].id])
                                return true
                            }, retainRejectedDraft: true, session: {
                                "\(scope.origin.history.incarnationId())/\(scope.origin.revision)/\(path.artID)"
                            }).frame(minWidth: 55, maxWidth: 95)
                        }
                    }
                    if model.tool == .anchor, let node = model.selectedNode {
                        if let p = node.inHandle { handle("Incoming", .inHandle, p, node.id) }
                        if let p = node.outHandle { handle("Outgoing", .outHandle, p, node.id) }
                        Text("Page coordinates · \(model.unit.spokenName). \(node.mode.help)").font(.caption)
                    }
                }
            }
        }
    }

    private func handle(_ name: String, _ part: LayoutNodePart, _ point: CGPoint, _ id: UInt32) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(name) handle").foregroundStyle(.secondary)
            HStack {
                coordinate("X", name, part, point.x, id)
                coordinate("Y", name, part, point.y, id)
                Text(model.unit.symbol)
            }
        }
    }

    private func coordinate(_ axis: String, _ name: String, _ part: LayoutNodePart, _ value: CGFloat, _ id: UInt32) -> some View {
        let origin = scope.origin
        let units = model.unit
        let token = "\(origin.history.incarnationId())/\(origin.revision)/\(origin.pageID)/\(scope.single?.id ?? "")/\(id)/\(part.rawValue)/\(axis)/\(units.symbol)"
        return HStack(spacing: 3) {
            Text(axis)
            LayoutCommitField(text: units.format(value), accessibilityName: "\(name) handle \(axis) in \(units.spokenName)",
                              commit: { draft in
                guard model.selectedNode?.id == id, model.anchorPath?.artID == scope.single?.id, model.unit == units else {
                    model.refuse("The path selection or unit changed. Check the handle again.")
                    return false
                }
                return model.commitNodeCoordinate(draft, vertical: axis == "Y", observed: origin, part: part)
            }, retainRejectedDraft: true, session: { token }).frame(minWidth: 42)
        }
    }

    private func action(_ title: String, _ command: StudioPathAction) -> some View {
        Button(title) { model.applyPathAction(command, scope: scope) }
    }

    private func member(_ id: String) -> String {
        guard let i = scope.children.firstIndex(where: { $0.id == id }) else { return "Missing child" }
        return "\(i + 1) · " + StudioArtworkScope.name(scope.children[i])
    }

    @ViewBuilder private func groupControls(_ group: LayoutArtItem) -> some View {
        let clips = scope.children.filter { $0.canClip && $0.id != group.groupMask?.by && $0.id != group.clipID }
        let masks = scope.children.filter { $0.canMask && $0.id != group.clipID && $0.id != group.groupMask?.by }
        Section("Clip and mask") {
            Text("\(StudioArtworkScope.name(group)) · \(scope.children.count) direct children, front first")
                .font(.caption).foregroundStyle(.secondary)
            if let by = group.clipID {
                LabeledContent("Clip", value: member(by))
                action("Release Clip", .releaseClip)
            }
            if !clips.isEmpty {
                Menu("Clip by Outline") {
                    ForEach(clips, id: \.id) { item in action(member(item.id), .clip(item.id)) }
                }
            } else if group.clipID == nil {
                Text("Choose a group with a closed shape or a path to create a clip.").font(.caption)
            }
            if let mask = group.groupMask {
                let mode = mask.kind ?? "luminance"
                let invert = mask.invert ?? false
                let clip = mask.clip ?? true
                LabeledContent("Mask", value: member(mask.by))
                Picker("Measure", selection: Binding(get: { mode }, set: { kind in
                    model.applyPathAction(.mask(mask.by, kind: kind, invert: invert, clip: kind == "alpha" || clip), scope: scope)
                })) {
                    Text("Luminance").tag("luminance")
                    Text("Alpha").tag("alpha")
                }
                Toggle("Invert mask", isOn: Binding(get: { invert }, set: { value in
                    model.applyPathAction(.mask(mask.by, kind: mode, invert: value, clip: clip), scope: scope)
                }))
                Toggle("Clip to mask", isOn: Binding(get: { clip }, set: { value in
                    model.applyPathAction(.mask(mask.by, kind: mode, invert: invert, clip: value), scope: scope)
                })).disabled(mode == "alpha").help("Alpha masks always clip.")
                action("Release Mask", .releaseMask)
            }
            if !masks.isEmpty {
                Menu("Mask by Artwork") {
                    ForEach(masks, id: \.id) { item in
                        Menu(member(item.id)) {
                            action("Luminance", .mask(item.id, kind: "luminance", invert: false, clip: true))
                            action("Alpha", .mask(item.id, kind: "alpha", invert: false, clip: true))
                        }
                    }
                }
            }
        }
    }
}

/// Small schematic operation symbols only. The page image remains engine-rendered.
private struct BooleanIcon: View {
    let operation: String
    var body: some View {
        Canvas { context, size in
            let a = Path(ellipseIn: CGRect(x: 1, y: 2, width: 16, height: 16))
            let b = Path(ellipseIn: CGRect(x: 9, y: 2, width: 16, height: 16))
            let region = switch operation {
            case "subtract": a.subtracting(b)
            case "intersect": a.intersection(b)
            case "exclude": a.symmetricDifference(b)
            default: a.union(b)
            }
            context.fill(region, with: .color(.primary))
            context.stroke(a, with: .color(.secondary), lineWidth: 0.8)
            context.stroke(b, with: .color(.secondary), lineWidth: 0.8)
        }
    }
}
