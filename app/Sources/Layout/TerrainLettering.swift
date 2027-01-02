// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// Keep invalid intermediate input. Editing the wording alone must not
/// round a previously approved position to the field's display precision.
struct LetteringPoint: Equatable {
    var x = ""
    var y = ""
    private var original: CGPoint?

    init(_ value: [Double]? = nil) {
        if let point = Self.point(value) {
            original = point
            x = Self.display(point.x)
            y = Self.display(point.y)
        }
    }

    static func point(_ pair: [Double]?) -> CGPoint? {
        guard let pair, pair.count == 2, pair.allSatisfy(\.isFinite) else { return nil }
        return CGPoint(x: pair[0], y: pair[1])
    }

    static func display(_ value: Double) -> String { LayoutFrameRecord.formatCoordinate(value, places: 2) }

    var position: CGPoint? {
        func coordinate(_ field: String, source: Double?) -> Double? {
            if let source, Self.display(source) == field { return source }
            return LayoutFrameRecord.parseCoordinate(field)
        }
        guard let x = coordinate(self.x, source: original.map { Double($0.x) }), let y = coordinate(self.y, source: original.map { Double($0.y) }) else { return nil }
        return CGPoint(x: x, y: y)
    }

    var values: [Double]? { position.map { [$0.x, $0.y] } }
}

struct TerrainLetteringFields: Equatable {
    var text: String
    var priority: String
    var baseline: LetteringPoint
    var leader: Bool
    var elbow: Bool
    var bend: LetteringPoint

    init(_ item: TerrainLabelReview? = nil) {
        text = item?.text ?? ""
        priority = String(item?.priority ?? 0)
        baseline = LetteringPoint(item?.baselinePt)
        leader = item?.leader ?? true
        elbow = item?.bendPt != nil
        bend = LetteringPoint(item?.bendPt)
    }

    var problem: String? {
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || text.unicodeScalars.count > 256 ||
            text.rangeOfCharacter(from: .newlines) != nil { return "Use a single line of 1–256 characters." }
        guard let rank = Int32(priority), (-1000...1000).contains(rank) else {
            return "Enter a whole priority from −1000 to 1000."
        }
        if baseline.position == nil { return "Enter the text’s X and Y in points." }
        if leader && elbow && bend.position == nil { return "Enter the bend’s X and Y in points." }
        return nil
    }
}

extension TerrainLabelReview {
    var selectionID: String { id.map { "saved-" + $0 } ?? "feature-" + featureId }
    var canApprove: Bool {
        id != nil && !suppressed && !approved && leader && visibility == .clear && problem == nil &&
            LetteringPoint.point(anchorPt) != nil && LetteringPoint.point(leaderStartPt) != nil
    }
}

/// A review holds a single document incarnation and engine-solved layout.
/// A drag only changes draft fields. Each accepted action uses the exact
/// reviewed handle and one native Undo registration.
@MainActor @Observable
final class TerrainLettering: Identifiable {
    enum Handle { case text, bend }
    enum Action {
        case pin, approve, reset, suppress, detach
        case relink(String)

        var title: String {
            switch self {
            case .pin: "Pin Terrain Label"
            case .approve: "Approve Leader"
            case .reset: "Reset Label Placement"
            case .suppress: "Change Label Visibility"
            case .detach: "Detach Terrain Label"
            case .relink: "Relink Terrain Label"
            }
        }
    }

    let frame: TerrainFrameInfo
    private let owner: DocumentLifecycleControl
    private var revision: UInt64
    private var control: TerrainOperationControl?
    private var read: TerrainLabelRead?
    private(set) var stale = false
    private(set) var stopping = false
    private(set) var report: TerrainLabelReport?
    private(set) var selection = ""
    private(set) var error: String?
    private(set) var drag: Handle?
    private var ignoringDrag = false
    private var beforeDrag = TerrainLetteringFields()
    private var original = TerrainLetteringFields()
    var fields = TerrainLetteringFields()

    init(frame: TerrainFrameInfo, owner: DocumentLifecycleControl) {
        self.frame = frame
        self.owner = owner
        revision = frame.revision
    }

    var loading: Bool { control != nil }
    var changed: Bool { fields != original }
    var selected: TerrainLabelReview? { report?.labels.first { $0.selectionID == selection } }
    var ready: Bool { read != nil && !loading && !stale && drag == nil }
    var canManage: Bool { ready && !changed && selected?.id != nil }
    var canPin: Bool {
        guard ready, let item = selected, !item.suppressed, fields.problem == nil else { return false }
        return (!item.pinned || changed) && (item.id != nil || item.visibility == .clear)
    }
    var replacements: [TerrainLabelReview] {
        report?.labels.filter {
            $0.id == nil && !$0.suppressed && $0.visibility == .clear
        } ?? []
    }

    func select(_ token: String) {
        guard !changed, ready, let next = report?.labels.first(where: { $0.selectionID == token }) else { return }
        load(next)
    }

    private func load(_ item: TerrainLabelReview?) {
        selection = item?.selectionID ?? ""
        original = TerrainLetteringFields(item)
        fields = original
        drag = nil
        error = nil
    }

    func revertDraft() { fields = original; drag = nil; if !stale { error = nil } }

    func enableBend(_ enabled: Bool) {
        fields.elbow = enabled
        guard enabled, fields.bend.position == nil,
              let start = fields.baseline.position, let end = LetteringPoint.point(selected?.anchorPt) else { return }
        fields.bend = LetteringPoint([(start.x + end.x) / 2, (start.y + end.y) / 2])
    }

    func move(_ handle: Handle, by delta: CGSize) {
        guard !ignoringDrag, !stale, !loading, selected?.suppressed == false,
              delta.width.isFinite, delta.height.isFinite else { return }
        if drag == nil { beforeDrag = fields; drag = handle }
        guard drag == handle else { return }
        let source = handle == .text ? beforeDrag.baseline : beforeDrag.bend
        guard let p = source.position else { return }
        let next = LetteringPoint([p.x + delta.width, p.y + delta.height])
        if handle == .text { fields.baseline = next } else { fields.bend = next }
    }

    func endMove(cancel: Bool = false) {
        if cancel, drag != nil { fields = beforeDrag }
        ignoringDrag = cancel && drag != nil
        drag = nil
    }

    func stop() {
        guard let control else { return }
        stopping = true
        control.cancel()
    }

    // AppKit can keep a dismissed sheet alive through later page changes.
    // Release its read and prevent its canvas from submitting more frames.
    func retire() {
        stale = true
        read = nil
        stop()
    }

    @discardableResult
    func validate(in layout: LayoutWorkspaceModel) -> Bool {
        guard layout.lettering === self, !stale else { return false }
        guard !owner.isClosed(), layout.session() == owner.incarnationId(), layout.isShown,
              !layout.document.isLocked, !layout.document.hasRegisteredDrafts,
              layout.selectedPage?.id == frame.pageId, layout.selectedTerrainItem?.id == frame.artId,
              layout.selectedTerrainItem?.isSelectable == true, layout.activeFrameContents?.gesture == nil,
              layout.document.engine.revision() == revision else {
            retire()
            error = "This frame or its source changed. Copy any draft wording, then reopen Label Review."
            return false
        }
        return true
    }

    @discardableResult
    func refresh(in layout: LayoutWorkspaceModel, saved: String? = nil, feature: String? = nil) -> Task<Void, Never>? {
        guard !loading, !changed, validate(in: layout) else { return nil }
        let operation: TerrainOperationControl
        do { operation = try TerrainOperationControl.forSceneMaterial() }
        catch { self.error = tableErrorMessage(error); return nil }
        control = operation
        stopping = false
        error = nil
        let engine = layout.document.engine, id = frame.artId, expected = revision
        return Task { [weak self, weak layout] in
            let result = await Task.detached(priority: .userInitiated) {
                try engine.reviewTerrainLabels(artId: id, expectedRevision: expected, control: operation)
            }.result
            guard let self, let layout, self.control === operation else { return }
            defer { self.control = nil; self.stopping = false }
            guard self.validate(in: layout) else { return }
            guard !self.stopping else { self.error = "Label review stopped."; return }
            switch result {
            case .failure(let error):
                self.error = tableErrorMessage(error)
            case .success(let read):
                let report = read.report()
                guard report.artId == id, report.revision == expected else {
                    self.error = "The layout changed. Reopen Label Review."
                    return
                }
                self.read = read
                self.report = report
                if let saved {
                    self.load(report.labels.first { $0.id == saved })
                    if self.selected == nil { self.error = "This label is no longer in the current frame. Run preflight again." }
                }
                else if let feature { self.load(report.labels.first { $0.featureId == feature }) }
                else { self.load(report.labels.first { $0.id != nil && !$0.approved && !$0.suppressed } ?? report.labels.first) }
            }
        }
    }

    func edit(for action: Action) -> TerrainLabelEdit? {
        guard let item = selected else { return nil }
        if case .pin = action {
            guard canPin, let point = fields.baseline.values, let rank = Int32(fields.priority) else { return nil }
            return .pin(id: item.id, featureId: item.featureId, text: fields.text, priority: rank, baselinePt: point,
                        bendPt: fields.leader && fields.elbow ? fields.bend.values : nil, leader: fields.leader)
        }
        guard canManage, let id = item.id else { return nil }
        switch action {
        case .pin: return nil
        case .approve:
            guard item.canApprove, let point = item.anchorPt else { return nil }
            return .approve(id: id, anchorPt: point)
        case .reset: return .reset(id: id)
        case .suppress: return .suppress(id: id, suppressed: !item.suppressed)
        case .detach: return .detach(id: id)
        case .relink(let key):
            guard replacements.contains(where: { $0.featureId == key }) else { return nil }
            return .relink(id: id, featureId: key)
        }
    }

    @discardableResult
    func commit(_ action: Action, in layout: LayoutWorkspaceModel) -> Bool {
        guard validate(in: layout), let read, let item = selected, let edit = edit(for: action) else { return false }
        let accepted = layout.document.performScopedEngineEdit(action.title, expectedHistory: owner,
            onError: { self.error = tableErrorMessage($0) }) { engine, admission in
            try engine.artTerrainLabelSet(admission: admission, read: read, edit: edit)
        }
        guard accepted else { return false }
        self.read = nil
        report = nil
        revision = layout.document.engine.revision()
        load(nil)
        if case .detach = action { layout.lettering = nil }
        else { refresh(in: layout, saved: item.id, feature: item.featureId) }
        return true
    }
}

extension LayoutWorkspaceModel {
    /// A missing view can still have pinned wording to recover.
    var canReviewLettering: Bool {
        guard canSwitchSheet, isShown, !document.isLocked, let item = selectedTerrainItem,
              item.isSelectable, let frame = terrainInfo(item.id), !frame.viewLocked else { return false }
        return true
    }

    func reviewLettering(labelID: String? = nil) {
        guard canReviewLettering, let item = selectedTerrainItem, let frame = terrainInfo(item.id),
              let origin = gestureOrigin(), origin.revision == frame.revision else {
            refuse("Choose an unlocked terrain frame and finish pending edits first.")
            return
        }
        let draft = TerrainLettering(frame: frame, owner: origin.history)
        lettering = draft
        clearError()
        draft.refresh(in: self, saved: labelID)
    }
}
