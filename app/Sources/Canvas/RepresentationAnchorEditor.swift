// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

/// Map dimensions describe the settled canvas in logical points. Frame input
/// is always in trim-page points; the engine owns projection and rotation.
enum RepresentationAnchorSurface: Equatable, Sendable {
  case map(width: Int, height: Int)
  case frame(pageID: String, frameID: String)

  var arguments: [String: Any] {
    switch self {
    case .map(let width, let height): ["type": "map", "width": width, "height": height]
    case .frame(let page, let frame): ["type": "frame", "page_id": page, "frame_id": frame]
    }
  }
}

struct AnchorInspection: Decodable, Sendable {
  let geometry: RepresentationInspection
  let sourceDisplay, drawnDisplay: RepresentationPath
  let deviationM: Double?
  let deviationNote: String
  let editBlocked: String?
  let clipDisplay: [[Double]]?
  let ancestorClips: [RepresentationAnchorClip]?

  static func decode(_ json: String) throws -> Self? {
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return try decoder.decode(Self?.self, from: Data(json.utf8))
  }
}

extension RepresentationPath.Position {
  fileprivate var point: CGPoint { CGPoint(x: x, y: y) }
}

/// A shared map/frame gesture. A click inspects the feature named by the rendered
/// ink. Only mouse-up writes; the document's native history and Rust's CAS bind
/// the write to that precise feature, source hash, view and project revision.
@Observable @MainActor
final class RepresentationAnchorEditor {
  private let document: MapDocument
  private let followsCanvasFrames: Bool
  private(set) var waitingForFrame = false
  private(set) var surface: RepresentationAnchorSurface?
  private(set) var inspection: AnchorInspection?
  private(set) var selectedIndex: Int?
  private(set) var message: String?
  private(set) var inspecting = false
  var showSource = true
  var snapToSource = true
  private struct Drag {
    let index: Int
    let start: CGPoint
    let scale: Double
    var end: CGPoint
  }
  private var dragState: Drag?
  @ObservationIgnored private var generation = UUID()
  @ObservationIgnored private(set) var pending: Task<Void, Never>?
  @ObservationIgnored private var owner: DocumentLifecycleControl?
  @ObservationIgnored private var acceptedRevision: UInt64?
  @ObservationIgnored private var inspectedSurface: RepresentationAnchorSurface?
  @ObservationIgnored private var allowedRefreshRevision: UInt64?
  var hasDrag: Bool { dragState != nil }

  init(document: MapDocument, followsCanvasFrames: Bool = false) {
    self.document = document
    self.followsCanvasFrames = followsCanvasFrames
  }
  var layerName: String? {
    guard let info = inspection?.geometry else { return nil }
    return document.state.layers.first { $0.id == info.layerId }?.name ?? info.layerId
  }
  var refusal: String? { document.isLocked ? "The document is locked." : inspection?.editBlocked }
  var scopeName: String {
    if case .frame = surface { return "This frame" }
    return "Map layer"
  }
  func activate(_ newSurface: RepresentationAnchorSurface) {
    guard newSurface != surface else { return }
    // A change of chrome may resize the same map without changing its
    // revision. Retain identity, but never reuse hit coordinates.
    if followsCanvasFrames, case .map = newSurface, case .map = surface, currentOwner {
      suspendCanvasFrame()
      surface = newSurface
      return
    }
    retire()
    surface = newSurface
    owner = document.engine.documentLifecycleControl()
  }
  func retire() {
    clear()
    owner = nil
    surface = nil
    waitingForFrame = false
  }

  /// A settled viewport can display the previous revision briefly while the
  /// renderer builds the new one. Hide the handles during that interval, but
  /// keep the inspected identity so the user can continue after their own edit.
  func suspendCanvasFrame() {
    guard followsCanvasFrames, case .map = surface, !waitingForFrame else { return }
    waitingForFrame = true
    dragState = nil
    invalidatePending()
    acceptedRevision = inspection?.geometry.revision
  }

  func settleCanvasFrame(_ displayed: RepresentationAnchorSurface) {
    activate(displayed)
    waitingForFrame = false
    refresh()
  }
  private func invalidatePending() {
    generation = UUID()
    pending?.cancel()
    pending = nil
    inspecting = false
  }
  private func clear() {
    invalidatePending()
    inspection = nil
    dragState = nil
    selectedIndex = nil
    message = nil
    acceptedRevision = nil
    inspectedSurface = nil
    allowedRefreshRevision = nil
  }
  private var currentOwner: Bool {
    guard let owner, !owner.isClosed() else { return false }
    return owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId()
  }
  func refresh() {
    guard surface != nil, !waitingForFrame else { return }
    guard currentOwner, !document.proposalModel.hasComparison else {
      retire()
      return
    }
    let revision = document.engine.revision()
    if acceptedRevision == revision, inspecting || inspection == nil || inspectedSurface == surface { return }
    guard let info = inspection?.geometry else {
      if acceptedRevision != nil { clear() }
      return
    }
    dragState = nil
    // An anonymous row number may have been reassigned by a source refresh.
    // Only our own accepted geometry edit can safely carry it forward.
    guard info.revision == revision || info.keyColumn != nil || allowedRefreshRevision == revision else {
      clear()
      message = "Map changed. Click the feature again."
      return
    }
    read(
      selector: ["type": "feature", "layer_id": info.layerId, "key": info.key],
      previous: info)
  }
  func down(_ point: CGPoint, scale: Double = 1) {
    guard !waitingForFrame, !inspecting, scale.isFinite, scale > 0, currentOwner, !document.proposalModel.hasComparison,
      surface != nil
    else { return }
    if let info = inspection, info.geometry.revision == document.engine.revision(),
      contains(point, in: info),
      let vertex = nearest(in: info.drawnDisplay, point: point, radius: 6 / scale, visibleIn: info)
    {
      selectedIndex = vertex
      message = nil
      if let refusal {
        message = refusal
        return
      }
      dragState = Drag(index: vertex, start: point, scale: scale, end: point)
      return
    }
    clear()
    read(selector: [
      "type": "hit", "point": [Double(point.x), Double(point.y)], "tolerance": 5 / scale,
    ])
  }
  func drag(to point: CGPoint) {
    guard var d = dragState else { return }
    d.end = point
    dragState = d
  }
  func up(at point: CGPoint? = nil) {
    guard let d = dragState else { return }
    let end = point ?? d.end
    dragState = nil
    guard hypot(d.start.x - end.x, d.start.y - end.y) * d.scale > 2 else { return }
    guard let inspection, contains(end, in: inspection) else {
      message = "The anchor must stay inside the visible frame."
      return
    }
    commit(
      [
        "type": "move", "vertex": d.index, "point": [Double(end.x), Double(end.y)],
        "snap_radius": snapToSource ? 6 / d.scale : 0,
      ], label: "Move Representation Anchor")
  }
  @discardableResult func cancel() -> Bool {
    if dragState != nil {
      dragState = nil
      message = "Drag cancelled."
      return true
    }
    if inspection != nil || inspecting {
      clear()
      return true
    }
    return false
  }
  func reset() { commit(["type": "reset"], label: "Reset Representation to Source") }

  private func read(selector: [String: Any], previous: RepresentationInspection? = nil) {
    guard let surface, currentOwner else { return }
    invalidatePending()
    let epoch = generation
    let engine = document.engine
    let revision = engine.revision()
    let payload: String
    do { payload = try Self.json(["surface": surface.arguments, "selector": selector]) } catch {
      message = tableErrorMessage(error)
      return
    }
    acceptedRevision = revision
    inspecting = true
    pending = Task { [weak self] in
      do {
        let record = try await Task.detached(priority: .userInitiated) {
          try AnchorInspection.decode(engine.featureAnchorInspect(requestJson: payload))
        }.value
        guard let self, generation == epoch, self.surface == surface, currentOwner else { return }
        inspecting = false
        guard engine.revision() == revision else {
          clear()
          message = "Map changed. Click the feature again."
          return
        }
        if let record {
          guard record.geometry.revision == revision,
            previous.map({
              $0.identity == record.geometry.identity && $0.baseHash == record.geometry.baseHash
            }) != false
          else {
            clear()
            message = "The source changed. Click the feature again."
            return
          }
        }
        if previous?.revision != revision || record == nil ||
          selectedIndex.map({ record?.drawnDisplay.vertices.indices.contains($0) != true }) == true {
          selectedIndex = nil
        }
        inspection = record
        inspectedSurface = surface
        message = record == nil ? "No editable feature at that location." : nil
      } catch {
        guard let self, generation == epoch else { return }
        clear()
        message = tableErrorMessage(error)
      }
    }
  }
  private func commit(_ action: [String: Any], label: String) {
    guard let surface, let info = inspection?.geometry, let owner, currentOwner,
      !document.proposalModel.hasComparison, !waitingForFrame, !inspecting
    else { return }
    if let refusal {
      message = refusal
      return
    }
    do {
      let request = try Self.json([
        "surface": surface.arguments, "document_id": info.documentId,
        "revision": info.revision, "base_hash": info.baseHash,
        "layer_id": info.layerId, "key": info.key, "action": action,
      ])
      var reason: String?
      let changed = document.performScopedEngineEdit(
        label, expectedHistory: owner,
        onError: { reason = tableErrorMessage($0) }
      ) { engine, admission in
        try engine.featureAnchorEdit(admission: admission, requestJson: request)
      }
      if changed {
        allowedRefreshRevision = info.revision &+ 1
        if followsCanvasFrames { suspendCanvasFrame() } else { refresh() }
      } else {
        message = reason ?? "The feature already uses that geometry."
      }
    } catch { message = tableErrorMessage(error) }
  }
  private static func json(_ object: [String: Any]) throws -> String {
    String(decoding: try JSONSerialization.data(withJSONObject: object), as: UTF8.self)
  }
  private func nearest(in path: RepresentationPath, point: CGPoint, radius: Double, visibleIn inspection: AnchorInspection) -> Int? {
    var best: Int?
    var distance = radius
    for (i, v) in path.vertices.enumerated() {
      let p = v.position.point
      let d = hypot(p.x - point.x, p.y - point.y)
      if (d < distance || (best == nil && d == distance)), contains(p, in: inspection) {
        distance = d
        best = i
      }
    }
    return best
  }
  private func polygon(_ points: [[Double]], transform: (CGPoint) -> CGPoint) -> CGPath? {
    guard points.count >= 3, points.allSatisfy({ $0.count == 2 }) else { return nil }
    let p = CGMutablePath()
    for (i, xy) in points.enumerated() {
      let a = transform(CGPoint(x: xy[0], y: xy[1]))
      if i == 0 { p.move(to: a) } else { p.addLine(to: a) }
    }
    p.closeSubpath()
    return p
  }
  private func contains(_ point: CGPoint, in info: AnchorInspection) -> Bool {
    if let clip = info.clipDisplay, polygon(clip, transform: { $0 })?.contains(point) != true { return false }
    return info.ancestorClips?.allSatisfy { $0.contains(point) } != false
  }
  func drawing(transform: (CGPoint) -> CGPoint) -> LayoutNodeDrawing {
    guard let inspection, !waitingForFrame, !inspecting else { return LayoutNodeDrawing() }
    var drawing = LayoutNodeDrawing()
    if let clip = inspection.clipDisplay { drawing.clipPath = polygon(clip, transform: transform) }
    drawing.ancestorClips = inspection.ancestorClips?.map { $0.transformed(transform) } ?? []
    func outline(_ path: RepresentationPath, drawn: Bool) -> CGPath {
      let outline = CGMutablePath()
      var last: RepresentationPath.Address?
      let vertices = path.vertices
      var snap: CGPoint?
      if drawn, snapToSource, let d = dragState,
        let i = nearest(in: inspection.sourceDisplay, point: d.end, radius: 6 / d.scale, visibleIn: inspection)
      {
        // Snap to the magenta source vertex as drawn. The engine accounts
        // for any separate symbol offset when it converts the drop to a path.
        snap = inspection.sourceDisplay.vertices[i].position.point
      }
      for (i, vertex) in vertices.enumerated() {
        let base = vertex.position.point
        let at = transform(drawn && dragState?.index == i ? (snap ?? dragState?.end ?? base) : base)
        if drawn {
          drawing.corners.append(at)
          if i == selectedIndex { drawing.selected.append(at) }
        }
        let newPart = last?.part != vertex.id.part || last?.ring != vertex.id.ring
        if newPart || path.kind == .multiPoint || path.kind == .point {
          if last != nil, path.kind.hasRings { outline.closeSubpath() }
          outline.move(to: at)
        } else {
          outline.addLine(to: at)
        }
        if !drawn, path.kind == .point || path.kind == .multiPoint {
          outline.addEllipse(in: CGRect(x: at.x - 3, y: at.y - 3, width: 6, height: 6))
        }
        last = vertex.id
      }
      if last != nil, path.kind.hasRings { outline.closeSubpath() }
      return outline
    }
    drawing.outline = outline(inspection.drawnDisplay, drawn: true)
    if showSource { drawing.sourceOutline = outline(inspection.sourceDisplay, drawn: false) }
    return drawing
  }
}

/// The same controls accompany map and frame content editing. The source
/// overlay and snapping are presentation choices, never project mutations.
struct RepresentationAnchorBar: View {
  @Bindable var editor: RepresentationAnchorEditor
  var body: some View {
    VStack(alignment: .leading, spacing: 5) {
      HStack {
        Image(systemName: "point.topleft.down.to.point.bottomright.curvepath")
        Text("Edit Anchors").font(.headline)
        Text(editor.scopeName).foregroundStyle(.secondary)
      }
      if editor.waitingForFrame {
        Text("Updating the map…").foregroundStyle(.secondary)
      } else if let selected = editor.inspection {
        Text("\(editor.layerName ?? "Feature") · \(selected.geometry.key)")
          .lineLimit(1).truncationMode(.middle)
        if let distance = selected.deviationM {
          Text(
            "Geometry deviation from source: \(distance.formatted(.number.precision(.fractionLength(0...2)))) m"
          )
          .help(selected.deviationNote)
        } else {
          Text(selected.deviationNote)
        }
        HStack {
          Toggle("Show source geometry", isOn: $editor.showSource)
          Toggle("Snap to source", isOn: $editor.snapToSource)
        }.toggleStyle(.checkbox)
        HStack {
          Button("Reset to Source") { editor.reset() }
            .disabled(editor.refusal != nil || editor.inspecting || editor.hasDrag)
          if let refusal = editor.refusal { Text(refusal).foregroundStyle(.secondary) }
        }
      } else {
        Text(
          editor.inspecting ? "Inspecting feature…" : "Click a feature, then drag a square anchor."
        )
        .foregroundStyle(.secondary)
      }
      if let message = editor.message { Text(message).foregroundStyle(.secondary) }
    }
    .font(.callout)
    .padding(8)
    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
    .accessibilityElement(children: .contain)
  }
}

/// The canvas owns mouse input, including where it passes over a node.
struct MapRepresentationDrawing: View {
  @Bindable var editor: RepresentationAnchorEditor
  var body: some View { LayoutNodeOverlay(drawing: editor.drawing { $0 }).allowsHitTesting(false) }
}
final class MapRepresentationOverlayHost: NSHostingView<MapRepresentationDrawing> {
  override func hitTest(_ point: NSPoint) -> NSView? { nil }
}
