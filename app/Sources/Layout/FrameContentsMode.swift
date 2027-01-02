// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import CoreGraphics
import Foundation

/// Frame versus contents mode (#852, board 19). Moving a map frame and
/// panning its map are distinct modes: a double-click on a frame, Layout ▸
/// Edit Map Contents, the inspector's Edit Map Contents button or Return on
/// one selected frame enters contents mode, where a drag pans the map
/// inside the frame and a pinch over it zooms the map; the frame itself
/// never moves. Escape, or a press outside the frame, returns to frame mode
/// (D2: Escape here is presentation-only dismissal, never Stop).
///
/// Every change is the existing `Engine.art_frame_set` (`art.frame.set`)
/// through `setFrame`, one undo step per gesture ("Pan Map", "Zoom Map");
/// nothing reaches the engine while a gesture runs, an unmoved press sends
/// nothing, and Escape mid-gesture drops it. A frame that fits an extent
/// (#850) is sent its shown scale with the new centre, so it becomes a
/// fixed scale where it was, as typing a centre does. The project's map
/// view is never read or written.
extension LayoutWorkspaceModel {
    // MARK: Entering and leaving

    /// Contents mode while its frame is the selection: choosing another
    /// item (on the page or in Items on This Page) leaves it.
    var activeFrameContents: LayoutFrameContents? {
        guard let frameContents, document.state.selectedArtIDs == [frameContents.frameID] else { return nil }
        return frameContents
    }

    /// Double-click on the page at `viewPoint`: contents mode on the map
    /// frame there. `false` (and the click goes on as a click) over anything
    /// else, or for a locked frame (`errorMessage` says why).
    @discardableResult
    func enterFrameContents(atView viewPoint: CGPoint) -> Bool {
        guard let geometry = pageGeometry,
              let hit = hitItem(at: geometry.pagePoint(viewPoint), tolerancePt: Self.hitToleranceView / geometry.scale),
              let item = pageItems.first(where: { $0.id == hit }),
              item.kind == .frame || item.kind == .terrainFrame else { return false }
        if item.kind == .terrainFrame {
            if canSwitchSheet { selectItems([hit]); _ = enterTerrainFrame(hit) }
            return true
        }
        selectItems([hit])
        return enterFrameContents(hit)
    }

    /// Contents mode on the frame `artID`, which becomes the selection;
    /// `false`, with `errorMessage` saying why, for a locked frame or one
    /// whose view cannot be read.
    @discardableResult
    func enterFrameContents(_ artID: String) -> Bool {
        if pageItems.first(where: { $0.id == artID })?.kind == .terrainFrame {
            return enterTerrainFrame(artID)
        }
        drag = nil
        crop = nil
        guard let frame = frameRecord(artID) else { return false }
        if frame.locked { refuse("“\(frame.name)” is locked: unlock it to edit its map contents."); return false }
        guard let session = LayoutFrameContents(frame, items: pageItems) else {
            refuse("The map of “\(frame.name)” cannot be panned here; type its centre and scale in the inspector.")
            return false
        }
        // The page dispatches shape, text and anchor tools before frame
        // navigation. Resolve the active editor before giving Pan the drag.
        guard tool != .pen, chooseTool(.select) else { return false }
        selectItems([artID])
        frameContents = session
        clearError()
        return true
    }

    /// Leave contents mode; nothing is sent.
    func exitFrameContents() { frameContents = nil }

    /// Feature anchors and map navigation are separate tools inside the same frame.
    /// The editor receives trim-page coordinates, including the frame's position.
    func beginFrameAnchorEditing() {
        guard let frame = activeFrameContents, frame.terrain == nil, frame.gesture == nil,
              let page = selectedPage, frameAnchorEditor == nil else { return }
        let editor = RepresentationAnchorEditor(document: document)
        frameAnchorEditor = editor
        editor.activate(.frame(pageID: page.id, frameID: frame.frameID))
    }

    func endFrameAnchorEditing() {
        guard let frameAnchorEditor else { return }
        frameAnchorEditor.retire()
        self.frameAnchorEditor = nil
    }

    var activeFrameAnchorEditor: RepresentationAnchorEditor? {
        guard let frameAnchorEditor, let frame = activeFrameContents, let page = selectedPage,
              frameAnchorEditor.surface == .frame(pageID: page.id, frameID: frame.frameID) else { return nil }
        return frameAnchorEditor
    }

    func refreshFrameAnchorEditing() {
        guard let editor = activeFrameAnchorEditor else { endFrameAnchorEditing(); return }
        editor.refresh()
        if editor.surface == nil { endFrameAnchorEditing() }
    }

    /// A press beyond the selected frame leaves contents mode and resumes ordinary
    /// page selection. The engine checks the precise transformed frame when picking.
    func frameAnchorDown(at viewPoint: CGPoint) -> Bool {
        guard frameAnchorEditor != nil else { return false }
        guard let editor = activeFrameAnchorEditor, let frame = activeFrameContents, let geometry = pageGeometry else {
            exitFrameContents()
            return false
        }
        let point = geometry.pagePoint(viewPoint)
        guard frame.contains(point) else { exitFrameContents(); return false }
        editor.down(point, scale: geometry.scale)
        return true
    }

    /// Whether Layout ▸ Edit Map Contents and the accessibility action
    /// apply: one unlocked frame is selected, or contents mode is on.
    var canEditMapContents: Bool {
        if let current = activeFrameContents {
            return current.gesture == nil && activeFrameAnchorEditor?.hasDrag != true && !document.hasRegisteredDrafts
        }
        if let item = selectedTerrainItem {
            return !item.locked && !document.isLocked && canSwitchSheet && tool != .pen
        }
        guard tool != .pen, let item = selectedFrameItem else { return false }
        return !item.locked
    }

    /// Layout ▸ Edit Map Contents and the inspector's button: enter
    /// contents mode on the selected frame, or leave it when it is on.
    /// `false` when there was nothing to do (`errorMessage` says why).
    @discardableResult
    func toggleFrameContents() -> Bool {
        if activeFrameContents != nil {
            guard canEditMapContents else { return false }
            exitFrameContents()
            return true
        }
        guard tool != .pen, let item = selectedFrameItem ?? selectedTerrainItem else {
            refuse("Select one map frame to edit its map contents.")
            return false
        }
        return enterFrameContents(item.id)
    }

    /// After a page change (an undo, the CLI, the assistant): contents mode
    /// follows the frame's view as the engine now holds it, and ends when
    /// the frame is gone, locked or no longer selected. A running gesture
    /// is left to finish.
    func refreshFrameContents() {
        if let old = frameContents, let prior = old.terrain {
            guard let item = selectedTerrainItem, item.id == prior.artId, !document.isLocked,
                  old.terrainEpoch == session(), let epoch = old.terrainEpoch, let info = terrainInfo(item.id),
                  let next = LayoutFrameContents(terrain: info, item: item, items: pageItems, epoch: epoch)
            else { exitFrameContents(); return }
            if old.gesture != nil, info.revision == prior.revision { return }
            if old.gesture != nil { pageTerrain.clear() }
            if old != next { frameContents = next }
            return
        }
        guard let frameContents, frameContents.gesture == nil else { return }
        guard activeFrameContents != nil, let frame = frameRecord(frameContents.frameID), !frame.locked,
              let next = LayoutFrameContents(frame, items: pageItems)
        else { self.frameContents = nil; return }
        if next != frameContents { self.frameContents = next }
    }

    // MARK: Pan (a drag)

    /// A press in contents mode: inside the frame it starts a pan (`true`);
    /// outside, contents mode ends and the press is an ordinary one
    /// (`false`), as crop mode's does.
    func beginContentsPan(at viewPoint: CGPoint) -> Bool {
        if frameAnchorEditor != nil { return false }
        guard var session = activeFrameContents, let geometry = pageGeometry else { frameContents = nil; return false }
        let point = geometry.pagePoint(viewPoint)
        guard session.contains(point) else { frameContents = nil; return false }
        if session.terrain != nil {
            guard !document.hasRegisteredDrafts, !document.isLocked else { return true }
            session.terrainPanning = terrainSpace
        }
        session.beginPan(at: point, thresholdPt: Self.dragThresholdView / geometry.scale)
        frameContents = session
        return true
    }

    /// The pointer moved during a pan: only the overlay changes.
    func updateContentsPan(to viewPoint: CGPoint) {
        guard var session = frameContents, case .pan = session.gesture, let geometry = pageGeometry else { return }
        session.pan(to: geometry.pagePoint(viewPoint))
        previewTerrain(&session)
        frameContents = session
    }

    /// The button came up: one "Pan Map" step when the pointer moved past
    /// the drag threshold, none otherwise. Contents mode stays on, around
    /// the view the engine now holds. `false` when the engine refused it.
    @discardableResult
    func commitContentsPan() -> Bool {
        guard var session = frameContents, case .pan = session.gesture else { return true }
        if session.terrain != nil { return commitTerrain(session) }
        let patch = session.pendingPatch
        session.end()
        frameContents = session
        guard let patch else { return true }
        return commitContents(session.frameID, patch, actionName: "Pan Map")
    }

    /// An arrow key in contents mode: the map moves `dx`, `dy` box points
    /// (as a drag that far would move it), one "Pan Map" step per press.
    /// `true` whenever contents mode is on, so an arrow never nudges the
    /// frame then.
    @discardableResult
    func panContents(dx: Double, dy: Double) -> Bool {
        guard let session = activeFrameContents else { return false }
        if frameAnchorEditor != nil { return true }
        guard session.gesture == nil, dx != 0 || dy != 0 else { return true }
        if let info = session.terrain, let camera = info.pose?.camera {
            guard session.terrainEpoch == self.session(), !document.hasRegisteredDrafts else { return true }
            do {
                let next = try document.engine.artTerrainFrameNavigate(camera: camera,
                    panRight: dx / session.box.width, panDown: dy / session.box.width, orbitDeg: 0, pitchDeg: 0, zoom: 1)
                setTerrainFrame(info, camera: next, action: "Pan Terrain")
            } catch { fail(error) }
            return true
        }
        _ = commitContents(session.frameID, session.panPatch(dxPt: dx, dyPt: dy), actionName: "Pan Map")
        return true
    }

    // MARK: Zoom (a pinch)

    /// A pinch at `viewPoint` in contents mode, `magnification` as AppKit
    /// reports it (0.1 is 10 % larger). One that begins over the frame
    /// zooms its map about the map point under the pointer, sent as one
    /// "Zoom Map" step when the pinch ends; `false` for a pinch the
    /// pasteboard takes instead.
    @discardableResult
    func zoomContents(by magnification: Double, at viewPoint: CGPoint, phase: NSEvent.Phase) -> Bool {
        guard var session = activeFrameContents, let geometry = pageGeometry else { return false }
        if frameAnchorEditor != nil { return true }
        let ends = phase.contains(.ended) || phase.contains(.cancelled)
        if session.ignoringPinch {
            if phase.contains(.began) {
                session.ignoringPinch = false
                frameContents = session
            } else {
                // The rest of a pinch Escape dropped.
                if ends { session.ignoringPinch = false; frameContents = session }
                return true
            }
        }
        switch session.gesture {
        case .zoom:
            break
        case .pan:
            return false
        case nil:
            // A pinch starts over the frame; one AppKit reports without a
            // phase is a whole gesture.
            let point = geometry.pagePoint(viewPoint)
            guard phase.contains(.began) || phase.isEmpty, session.contains(point) else { return false }
            session.beginZoom(at: point)
        }
        if magnification.isFinite, magnification != 0 { session.zoom(by: magnification) }
        if !phase.contains(.cancelled) { previewTerrain(&session) }
        frameContents = session
        if ends || phase.isEmpty {
            if phase.contains(.cancelled) {
                if session.terrain != nil { pageTerrain.clear() }
                session.end()
                frameContents = session
            } else {
                commitContentsZoom()
            }
        }
        return true
    }

    /// The pinch ended: one "Zoom Map" step (centre and scale) when it
    /// changed the scale, none otherwise. The engine refuses a scale
    /// outside 1 : 1 to 1 : 10¹⁰, and its words are shown.
    @discardableResult
    func commitContentsZoom() -> Bool {
        guard var session = frameContents, case .zoom = session.gesture else { return true }
        if session.terrain != nil { return commitTerrain(session) }
        let patch = session.pendingPatch
        session.end()
        frameContents = session
        guard let patch else { return true }
        return commitContents(session.frameID, patch, actionName: "Zoom Map")
    }

    // MARK: Escape

    /// Escape in contents mode: a running pan or pinch goes with nothing
    /// sent, else contents mode ends. `false` outside contents mode.
    @discardableResult
    func cancelFrameContents() -> Bool {
        guard var session = activeFrameContents else { frameContents = nil; return false }
        if let editor = frameAnchorEditor {
            if !editor.cancel() { endFrameAnchorEditing() }
            return true
        }
        if let gesture = session.gesture {
            if session.terrain != nil { pageTerrain.clear() }
            if case .zoom = gesture { session.ignoringPinch = true }
            session.end()
            frameContents = session
        } else {
            frameContents = nil
        }
        return true
    }

    // MARK: The canvas's keys and pinch

    /// Return: finishes the pen's path (#858); with no draft, enters
    /// contents mode on the one selected frame. `false` when it did
    /// neither, so the key goes on.
    func canvasReturn() -> Bool {
        if terrainPlacement != nil { return true }
        if finishPen() { return true }
        guard penDraft == nil, tool != .pen, activeFrameContents == nil,
              let item = selectedFrameItem ?? selectedTerrainItem, !item.locked else { return false }
        return enterFrameContents(item.id)
    }

    /// An arrow key: pans the map in contents mode, else nudges the
    /// selection (#849).
    func canvasNudge(dx: Double, dy: Double) -> Bool {
        if terrainPlacement != nil { return true }
        return activeFrameContents != nil ? panContents(dx: dx, dy: dy) : nudge(dx: dx, dy: dy)
    }

    /// A pinch: contents mode's over its frame, else the pasteboard's zoom.
    func canvasMagnify(by magnification: Double, at viewPoint: CGPoint, phase: NSEvent.Phase) {
        if zoomContents(by: magnification, at: viewPoint, phase: phase) { return }
        if magnification.isFinite, magnification != 0 { magnify(by: magnification, at: viewPoint) }
    }

    // MARK: Presentation

    /// What the overlay draws in contents mode: the frame's heavier edge
    /// without handles, and during a gesture the map's current box shifted
    /// or scaled, clipped to the frame (the map redraws on release).
    func frameContentsDrawing(_ session: LayoutFrameContents, geometry g: LayoutPageGeometry) -> LayoutSelectionDrawing {
        var drawing = LayoutSelectionDrawing()
        let rect = g.viewRect(session.box)
        drawing.contentsEdge = rect
        drawing.contentsTurn = CGAffineTransform(translationX: rect.midX, y: rect.midY)
            .rotated(by: session.boxAngle).translatedBy(x: -rect.midX, y: -rect.midY)
        if session.terrain == nil { drawing.preview = session.previewRect.map { g.viewRect($0) } }
        return drawing
    }

    /// Board 19's badge: "Editing contents of Main Map — drag pans the map,
    /// Escape returns".
    static func frameContentsBadge(_ name: String) -> String {
        "Editing contents of \(name) — drag pans the map, Escape returns"
    }

    /// VoiceOver's addition to the canvas's value in contents mode.
    static func frameContentsSpoken(_ name: String) -> String {
        "; editing contents of \(name), drag or use the arrow keys to pan the map, pinch to zoom, press Escape to return to the frame"
    }

    private func commitContents(_ artID: String, _ patch: LayoutFramePatch, actionName: String) -> Bool {
        let accepted = setFrame(artID, patch, actionName: actionName)
        // Around the view the engine now holds: moved, or as it was when it
        // refused.
        if frameContents?.frameID == artID, frameContents?.gesture == nil, let frame = frameRecord(artID) {
            frameContents = LayoutFrameContents(frame, items: pageItems)
        }
        return accepted
    }
}

/// Contents mode on one map frame (#852): where its box lies on the page,
/// the view the engine holds (centre, scale, CRS units per box point) and
/// the pan or pinch running over it. Pure: the engine owns the view, so
/// this only computes the patch a gesture would send and the outline the
/// overlay draws while it runs.
struct LayoutFrameContents: Equatable, Sendable {
    enum Gesture: Equatable, Sendable {
        /// A drag from `start` to `current` (page points); it counts once
        /// it has moved `thresholdPt`.
        case pan(start: CGPoint, current: CGPoint, thresholdPt: Double, moved: Bool)
        /// A pinch about `anchor` (page points) over the map point
        /// `anchorMap`, by `factor` so far (2 is twice as large).
        case zoom(anchor: CGPoint, anchorMap: [Double], factor: Double)
    }

    let frameID: String
    let name: String
    /// Axis-aligned around the actual centre on paper. Rotate around that
    /// centre by boxAngle to obtain the four edges drawn by the renderer.
    let box: CGRect
    let boxAngle: CGFloat
    /// The view the engine holds: centre in CRS units and the N of 1 : N.
    let center: [Double]
    let scaleDenominator: Double
    /// CRS units per box point (ADR 0015's m).
    let unitsPerPoint: Double
    /// Inverse of the view turn in ADR 0015, for gesture offsets in the box.
    private let inverseViewTurn: CGAffineTransform
    /// `fit_extent` frames are sent their shown scale with a new centre.
    let fitted: Bool
    let crs: String
    private(set) var gesture: Gesture?
    /// Escape dropped a pinch: its remaining events are swallowed.
    var ignoringPinch = false
    private(set) var terrain: TerrainFrameInfo?
    private(set) var terrainEpoch: String?
    var draftCamera: SceneCamera?
    var terrainPanning = false

    /// A frame remains rigid through its ancestor groups (ADR 0015).
    /// The world transform turns the paper box. The view turns its map again.
    init?(_ frame: LayoutFrameRecord, items: [LayoutArtItem]) {
        guard let m = frame.unitsPerPoint, m.isFinite, m > 0, frame.center.count == 2,
              frame.center.allSatisfy(\.isFinite), frame.scaleDenominator.isFinite, frame.scaleDenominator > 0,
              frame.width > 0, frame.height > 0 else { return nil }
        frameID = frame.id
        name = frame.name
        guard let pose = Self.placement(frame.id, transform: frame.transform, items: items) else { return nil }
        boxAngle = atan2(pose.b, pose.a)
        let middle = CGPoint(x: frame.width / 2, y: frame.height / 2).applying(pose)
        box = CGRect(x: middle.x - frame.width / 2, y: middle.y - frame.height / 2,
                     width: frame.width, height: frame.height)
        center = frame.center
        scaleDenominator = frame.scaleDenominator
        unitsPerPoint = m
        let degrees = frame.rotationDeg.truncatingRemainder(dividingBy: 360)
        inverseViewTurn = CGAffineTransform(rotationAngle: -boxAngle - CGFloat(degrees * Double.pi / 180))
        fitted = frame.scalePolicy == "fit_extent"
        crs = frame.crs
    }

    init?(terrain info: TerrainFrameInfo, item: LayoutArtItem, items: [LayoutArtItem], epoch: String) {
        guard item.id == info.artId, item.isSelectable, !info.viewLocked, info.problem == nil,
              let camera = info.pose?.camera, info.width > 0, info.height > 0,
              let pose = Self.placement(item.id, transform: item.transform, items: items) else { return nil }
        terrain = info
        terrainEpoch = epoch
        frameID = item.id
        name = item.name
        boxAngle = atan2(pose.b, pose.a)
        let middle = CGPoint(x: info.width / 2, y: info.height / 2).applying(pose)
        box = CGRect(x: middle.x - info.width / 2, y: middle.y - info.height / 2,
                     width: info.width, height: info.height)
        inverseViewTurn = CGAffineTransform(rotationAngle: -boxAngle)
        center = [camera.targetEM, camera.targetNM]
        unitsPerPoint = camera.widthM / info.width
        scaleDenominator = 1
        fitted = false
        crs = ""
    }

    func movedCamera(_ engine: Engine) throws -> SceneCamera? {
        guard let camera = terrain?.pose?.camera else { return nil }
        var right = 0.0, down = 0.0, orbit = 0.0, pitch = 0.0, zoom = 1.0
        switch gesture {
        case let .pan(start, current, _, true):
            let d = CGPoint(x: current.x - start.x, y: current.y - start.y).applying(inverseViewTurn)
            if terrainPanning {
                right = d.x / box.width
                down = d.y / box.width
            } else {
                orbit = d.x / box.width * 180
                pitch = -d.y / box.height * 90
            }
        case .zoom(_, _, let factor): zoom = factor
        default: return nil
        }
        let next = try engine.artTerrainFrameNavigate(camera: camera, panRight: right, panDown: down,
                                                       orbitDeg: orbit, pitchDeg: pitch, zoom: zoom)
        return next == camera ? nil : next
    }

    private static func placement(_ frame: String, transform values: [Double], items: [LayoutArtItem]) -> CGAffineTransform? {
        func affine(_ t: [Double]) -> CGAffineTransform? {
            guard t.count == 6, t.allSatisfy(\.isFinite) else { return nil }
            return CGAffineTransform(a: t[0], b: t[1], c: t[2], d: t[3], tx: t[4], ty: t[5])
        }
        guard var transform = affine(values) else { return nil }
        var parent = items.first { $0.id == frame }?.parentID
        var seen: Set<String> = [frame]
        while let id = parent {
            guard seen.insert(id).inserted, let group = items.first(where: { $0.id == id }),
                  let pose = affine(group.transform) else { return nil }
            transform = transform.concatenating(pose)
            parent = group.parentID
        }
        return transform
    }

    /// Undo the paper rotation only. The map rotation cannot affect the hit region.
    private func boxPoint(_ p: CGPoint) -> CGPoint {
        let delta = CGPoint(x: p.x - box.midX, y: p.y - box.midY)
            .applying(CGAffineTransform(rotationAngle: -boxAngle))
        return CGPoint(x: box.midX + delta.x, y: box.midY + delta.y)
    }

    func contains(_ point: CGPoint) -> Bool { box.contains(boxPoint(point)) }

    // MARK: Pure arithmetic

    /// The centre after the map is dragged `dxPt`, `dyPt` box points: the
    /// map follows the pointer, so the centre moves the other way; page y
    /// points down and CRS y up. Δcentre = (−dx·m, +dy·m).
    static func pannedCenter(_ c: [Double], dxPt: Double, dyPt: Double, unitsPerPoint m: Double) -> [Double] {
        [c[0] - dxPt * m, c[1] + dyPt * m]
    }

    /// A zoom by `factor` about the map point `p`: N' = N / f and
    /// c' = p + (c − p) · (N' / N), so `p` stays under the pointer.
    static func zoomed(center c: [Double], scale n: Double, about p: [Double], factor f: Double) -> (center: [Double], scale: Double) {
        let ratio = 1 / f
        return ([p[0] + (c[0] - p[0]) * ratio, p[1] + (c[1] - p[1]) * ratio], n * ratio)
    }

    /// The map point (CRS units) under page point `p`.
    func mapPoint(_ p: CGPoint) -> [Double] {
        let d = CGPoint(x: p.x - box.midX, y: p.y - box.midY).applying(inverseViewTurn)
        return [center[0] + Double(d.x) * unitsPerPoint, center[1] - Double(d.y) * unitsPerPoint]
    }

    /// The patch an arrow's pan sends.
    func panPatch(dxPt: Double, dyPt: Double) -> LayoutFramePatch {
        let d = CGPoint(x: dxPt, y: dyPt).applying(inverseViewTurn)
        var patch = LayoutFramePatch.center(Self.pannedCenter(center, dxPt: Double(d.x), dyPt: Double(d.y),
                                                             unitsPerPoint: unitsPerPoint))
        if fitted { patch.scaleDenominator = scaleDenominator }
        return patch
    }

    /// What the running gesture would send now: `nil` for an unmoved press
    /// or an unchanged pinch.
    var pendingPatch: LayoutFramePatch? {
        switch gesture {
        case let .pan(start, current, _, moved):
            let dx = Double(current.x - start.x), dy = Double(current.y - start.y)
            guard moved, dx != 0 || dy != 0 else { return nil }
            return panPatch(dxPt: dx, dyPt: dy)
        case let .zoom(_, anchorMap, factor):
            guard factor.isFinite, factor > 0, factor != 1 else { return nil }
            let next = Self.zoomed(center: center, scale: scaleDenominator, about: anchorMap, factor: factor)
            return LayoutFramePatch(center: next.center, scaleDenominator: next.scale)
        case nil:
            return nil
        }
    }

    /// The map's current box moved or scaled as the gesture would leave
    /// it, clipped to the frame; `nil` without a running, moved gesture.
    var previewRect: CGRect? {
        let moved: CGRect
        switch gesture {
        case let .pan(start, current, _, didMove):
            guard didMove else { return nil }
            let delta = CGPoint(x: current.x - start.x, y: current.y - start.y)
                .applying(CGAffineTransform(rotationAngle: -boxAngle))
            moved = box.offsetBy(dx: delta.x, dy: delta.y)
        case let .zoom(pointer, _, factor):
            let anchor = boxPoint(pointer)
            guard factor.isFinite, factor > 0, factor != 1 else { return nil }
            // Zooming in, the part of the map that will fill the frame;
            // zooming out, where the map shown now will sit. Either is
            // the box scaled about the anchor by the smaller of f and 1/f.
            let s = min(factor, 1 / factor)
            moved = CGRect(x: Double(anchor.x) + (Double(box.minX) - Double(anchor.x)) * s,
                           y: Double(anchor.y) + (Double(box.minY) - Double(anchor.y)) * s,
                           width: Double(box.width) * s, height: Double(box.height) * s)
        case nil:
            return nil
        }
        let clipped = moved.intersection(box)
        return clipped.isNull || clipped.isEmpty ? nil : clipped
    }

    /// The live readout beside the badge: the centre and scale the gesture
    /// would send, "Centre 512 300, 4 812 000 · 1 : 25 000"; `nil` when no
    /// gesture would send anything.
    var readout: String? {
        guard let patch = pendingPatch else { return nil }
        let c = patch.center ?? center
        let n = patch.scaleDenominator ?? scaleDenominator
        // Decimals down to about one box point of the map.
        let places = max(0, min(6, Int((-log10(unitsPerPoint * n / scaleDenominator)).rounded(.up))))
        let x = LayoutFrameRecord.formatCoordinate(c[0], places: places)
        let y = LayoutFrameRecord.formatCoordinate(c[1], places: places)
        return "Centre \(x), \(y) · \(crs) · \(LayoutFrameRecord.scaleText(n))"
    }

    // MARK: Gestures

    mutating func beginPan(at point: CGPoint, thresholdPt: Double) {
        ignoringPinch = false
        gesture = .pan(start: point, current: point, thresholdPt: thresholdPt, moved: false)
    }

    /// The pointer at `point` (page points): the drag counts once it has
    /// moved the threshold, and from then on all of it does.
    mutating func pan(to point: CGPoint) {
        guard case let .pan(start, _, threshold, moved) = gesture else { return }
        let far = hypot(Double(point.x - start.x), Double(point.y - start.y)) >= threshold
        gesture = .pan(start: start, current: point, thresholdPt: threshold, moved: moved || far)
    }

    mutating func beginZoom(at point: CGPoint) {
        gesture = .zoom(anchor: point, anchorMap: mapPoint(point), factor: 1)
    }

    /// A pinch event of `magnification` (AppKit's: 0.1 is 10 % larger).
    mutating func zoom(by magnification: Double) {
        guard case let .zoom(anchor, anchorMap, factor) = gesture else { return }
        let next = factor * (1 + magnification)
        guard next.isFinite, next > 0 else { return }
        gesture = .zoom(anchor: anchor, anchorMap: anchorMap, factor: next)
    }

    mutating func end() { gesture = nil; draftCamera = nil }
}
