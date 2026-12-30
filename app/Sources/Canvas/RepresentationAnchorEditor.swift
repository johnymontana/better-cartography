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
  struct ScaleDrawing: Decodable, Sendable {
    let name, key, keyColumn, token: String
    let minScale, maxScale: Double
    let edited: Bool
  }
  struct ScaleRange: Decodable, Sendable {
    let name: String
    let targetScale: Double
    let enabled: Bool
  }
  let ranges: [ScaleRange]
  let scaleDenominator: Double
  let drawing: ScaleDrawing?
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
  @ObservationIgnored var tableSelection: () -> CanvasSelection? = { nil }
  var canPickSelection: Bool {
    if case .map = surface {
      return !waitingForFrame && !inspecting && !hasDrag && tableSelection()?.ids.count == 1
    }
    return false
  }
  func inspectSelection() {
    guard canPickSelection, let selected = tableSelection(), currentOwner,
          !document.proposalModel.hasComparison else { return }
    clear()
    read(selector: [:], from: selected)
  }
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
    if let drawing = inspection?.drawing { return drawing.name }
    if inspection?.editBlocked != nil { return "Map layer" }
    return "All scales"
  }
  var space: String {
    let units: String
    if case .frame = surface { units = "Page pt" } else { units = "Map pt" }
    guard let inspection else { return units }
    return "\(units) · Source \(inspection.geometry.crs.name)"
  }
  var scaleSummary: String {
    guard let value = inspection?.scaleDenominator, value.isFinite, value > 0 else { return "Scale unavailable" }
    return "1∶" + value.formatted(.number.precision(.fractionLength(0...1)))
  }
  var deviation: String? {
    guard let distance = inspection?.deviationM else { return nil }
    return distance.formatted(.number.precision(.fractionLength(0...2))) + " m"
  }
  var selectionName: String? {
    guard let inspection else { return nil }
    return inspection.drawing?.key ?? inspection.geometry.key
  }
  var canChange: Bool {
    guard let inspection else { return false }
    return !hasDrag && !inspecting && !waitingForFrame && refusal == nil && currentOwner
      && !document.proposalModel.hasComparison && inspection.geometry.revision == document.engine.revision()
  }

  @discardableResult func selectVertex(_ index: Int) -> Bool {
    guard let info = inspection, !waitingForFrame, !inspecting, !hasDrag,
          info.drawnDisplay.vertices.indices.contains(index) else { return false }
    selectedIndex = index
    message = nil
    return true
  }

  /// One deliberate keyboard step. Applying mouse snap here could erase
  /// a displacement smaller than the pointer's six-point tolerance.
  func nudge(dx: Double, dy: Double) {
    guard canChange, let selectedIndex, let info = inspection, dx.isFinite, dy.isFinite,
          abs(dx) + abs(dy) == 1, info.drawnDisplay.vertices.indices.contains(selectedIndex) else { return }
    let p = info.drawnDisplay.vertices[selectedIndex].position
    let end = CGPoint(x: p.x + dx, y: p.y + dy)
    guard contains(end, in: info) else { message = "Keep the anchor inside the visible frame."; return }
    commit(["type": "move", "vertex": selectedIndex, "point": [end.x, end.y], "snap_radius": 0],
           label: "Nudge Representation Anchor")
  }
  func place(x: String, y: String) {
    guard canChange, let index = selectedIndex, let info = inspection,
          info.drawnDisplay.vertices.indices.contains(index) else { return }
    guard let x = Double(x), let y = Double(y), x.isFinite, y.isFinite,
          contains(CGPoint(x: x, y: y), in: info) else {
      message = "Enter finite coordinates inside the visible drawing."
      return
    }
    commit(["type": "move", "vertex": index, "point": [x, y], "snap_radius": 0],
           label: "Position Representation Anchor")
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
  func reset() {
    commit(["type": "reset"], label: inspection?.drawing == nil ? "Reset Representation to Source" : "Reset Scale Drawing")
  }

  private func read(selector: [String: Any], previous: RepresentationInspection? = nil,
                    from selection: CanvasSelection? = nil) {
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
          let request: String
          if let selection, let row = selection.ids.first {
            let info = try RepresentationInspection.decode(
              engine.featureGeometryInspectRow(layerId: selection.layer, rowid: row, frameId: nil))
            guard info.revision == revision else { return nil as AnchorInspection? }
            request = try Self.json(["surface": surface.arguments, "selector": [
              "type": "feature", "layer_id": selection.layer, "key": info.key
            ]])
          } else {
            request = payload
          }
          return try AnchorInspection.decode(engine.featureAnchorInspect(requestJson: request))
        }.value
        guard let self, generation == epoch, self.surface == surface, currentOwner else { return }
        inspecting = false
        if let selection, tableSelection() != selection {
          clear()
          message = "Selection changed. Choose the table row again."
          return
        }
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
        if (previous?.revision != revision && revision != allowedRefreshRevision) || record == nil ||
          (inspection?.drawing?.name != record?.drawing?.name) ||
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
      var arguments: [String: Any] = [
        "surface": surface.arguments, "document_id": info.documentId,
        "revision": info.revision, "base_hash": info.baseHash,
        "layer_id": info.layerId, "key": info.key, "action": action,
      ]
      if let drawing = inspection?.drawing { arguments["drawing_token"] = drawing.token }
      let request = try Self.json(arguments)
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
  nonisolated private static func json(_ object: [String: Any]) throws -> String {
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
  var selectScale: ((Double) -> Void)? = nil
  @State private var positionOpen = false
  @State private var x = ""
  @State private var y = ""
  @State private var positionRevision: UInt64?
  @State private var positionSurface: RepresentationAnchorSurface?
  @State private var positionIndex: Int?
  private var positionCurrent: Bool {
    editor.canChange && editor.inspection?.geometry.revision == positionRevision &&
      editor.surface == positionSurface && editor.selectedIndex == positionIndex &&
      Double(x)?.isFinite == true && Double(y)?.isFinite == true
  }
  private func nudge(_ direction: String, _ x: Double, _ y: Double) -> some View {
    Button { editor.nudge(dx: x, dy: y) } label: {
      Image(systemName: "arrow." + direction)
    }.accessibilityLabel("Move anchor \(direction) one point")
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      HStack {
        Label("Drawing", systemImage: "point.topleft.down.to.point.bottomright.curvepath").font(.headline)
        Text(editor.scopeName).fontWeight(.medium).lineLimit(1).truncationMode(.middle)
        Spacer(minLength: 4)
        if editor.inspection != nil { Text(editor.scaleSummary).monospacedDigit() }
      }
      if selectScale != nil {
        Button("Inspect Selected Table Row") { editor.inspectSelection() }
          .disabled(!editor.canPickSelection)
          .help("Select one visible feature in the attribute table, then return to Drawing Board")
        if editor.inspection == nil && !editor.canPickSelection {
          Text("Select one visible row in the attribute table for keyboard editing.")
            .font(.caption).foregroundStyle(.secondary)
        }
      }
      if editor.waitingForFrame || editor.inspecting {
        Text("Updating the map…").foregroundStyle(.secondary)
      } else if let selected = editor.inspection {
        Text("\(editor.layerName ?? "Feature") · \(selected.drawing?.keyColumn ?? selected.geometry.keyColumn ?? "Row ID") \(editor.selectionName ?? "")")
          .lineLimit(1).truncationMode(.middle).textSelection(.enabled)
        if let selectScale, !selected.ranges.isEmpty {
          Menu("View at Target Scale") {
            ForEach(Array(selected.ranges.enumerated()), id: \.offset) { _, range in
              Button("\(range.name) · 1∶\(range.targetScale.formatted())") { selectScale(range.targetScale) }
                .disabled(!range.enabled)
            }
          }
          .disabled(editor.hasDrag)
        }
        if let drawing = selected.drawing {
          Text("1∶\(drawing.minScale.formatted()) – 1∶\(drawing.maxScale.formatted()) · \(drawing.edited ? "Hand edited" : "Generated")")
        }
        Text(editor.space).foregroundStyle(.secondary)
        if let distance = editor.deviation {
          Text("Deviation from source  \(distance)").monospacedDigit()
            .help(selected.deviationNote).accessibilityHint(selected.deviationNote)
        } else {
          Text(selected.deviationNote)
        }
        HStack {
          Toggle("Show source", isOn: $editor.showSource)
            .help("Compare the magenta geographic path with the drawing")
          Toggle("Snap to source", isOn: $editor.snapToSource)
            .help("Snap a drag within six points of a source vertex")
        }.toggleStyle(.checkbox)
        if let refusal = editor.refusal {
          Label(refusal, systemImage: "lock").fixedSize(horizontal: false, vertical: true)
        } else {
          let points = selected.drawnDisplay.vertices
          if !points.isEmpty {
            HStack {
              let index = editor.selectedIndex
              Stepper("Anchor \(index.map { String($0 + 1) } ?? "–") of \(points.count)", onIncrement: {
                _ = editor.selectVertex(min((index ?? -1) + 1, points.count - 1))
              }, onDecrement: {
                _ = editor.selectVertex(max((index ?? points.count) - 1, 0))
              })
              if let index, points.indices.contains(index) {
                let p = points[index].position
                Text("\(p.x.formatted(.number.precision(.fractionLength(1)))) × \(p.y.formatted(.number.precision(.fractionLength(1)))) pt")
                  .foregroundStyle(.secondary).monospacedDigit()
              }
            }
            HStack(spacing: 5) {
              Text("1 pt")
              nudge("left", -1, 0)
              nudge("up", 0, -1)
              nudge("down", 0, 1)
              nudge("right", 1, 0)
              Button("Position…") {
                guard let index = editor.selectedIndex, points.indices.contains(index) else { return }
                let p = points[index].position
                x = String(p.x)
                y = String(p.y)
                positionRevision = selected.geometry.revision
                positionSurface = editor.surface
                positionIndex = index
                positionOpen = true
              }
              .alert("Position Anchor", isPresented: $positionOpen) {
                TextField("X (pt)", text: $x)
                TextField("Y (pt)", text: $y)
                Button("Position") { if positionCurrent { editor.place(x: x, y: y) } }
                  .disabled(!positionCurrent)
                Button("Cancel", role: .cancel) {}
              } message: {
                Text(editor.scopeName + " · " + editor.space + ". Enter X from the left and Y from the top.")
              }
            }.disabled(editor.selectedIndex == nil || !editor.canChange)
          }
        }
        Divider()
        Text("Editing this drawing leaves geographic data exports unchanged.")
          .font(.caption).foregroundStyle(.secondary)
        Button(selected.drawing == nil ? "Reset to Source" : "Reset Scale Drawing") { editor.reset() }
          .disabled(!editor.canChange || selected.drawing?.edited == false)
      } else {
        Text("Click a feature, then drag a square anchor or select a vertex to move it by one point.")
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
