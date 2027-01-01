import Observation
// A disposable study of three workspaces over one in-memory drawing.
import SwiftUI

enum Room: String, CaseIterable, Identifiable {
  case workbench = "Workbench"
  case drawing = "Drawing Board"
  case proof = "Proof Room"
  var id: Self { self }
  var icon: String {
    switch self {
    case .workbench: "map"
    case .drawing: "pencil.and.outline"
    case .proof: "rectangle.split.2x1"
    }
  }
}
enum Layer: String, CaseIterable, Identifiable {
  case lettering = "Place names"
  case summits = "Summits"
  case route = "Study route"
  case rivers = "Rivers"
  case lakes = "Lakes"
  case contours = "Contours"
  case relief = "Relief"
  case paper = "Paper"
  var id: Self { self }
  var info: String {
    switch self {
    case .lettering: "Local labels · USGS GNIS"
    case .summits: "5 editorial markers"
    case .route: "Illustrative path · 1 line"
    case .rivers: "24 lines · USGS NHD"
    case .lakes: "6 polygons · USGS NHD"
    case .contours: "100 m interval · 500 m index"
    case .relief: "USGS 3DEP · 30 m source"
    case .paper: "Document background"
    }
  }
  var icon: String {
    switch self {
    case .lettering: "textformat"
    case .summits: "triangle.fill"
    case .route: "point.topleft.down.to.point.bottomright.curvepath"
    case .rivers: "water.waves"
    case .lakes: "drop.fill"
    case .contours: "line.3.horizontal"
    case .relief: "mountain.2.fill"
    case .paper: "rectangle"
    }
  }
}
enum FocusTool: String, CaseIterable, Identifiable {
  case label = "Lettering"
  case pan = "Pan"
  case route = "Route"
  case light = "Relief"
  var id: Self { self }
  var symbol: String {
    switch self {
    case .label: "textformat"
    case .pan: "hand.draw"
    case .route: "pencil.tip"
    case .light: "sun.max"
    }
  }
}
enum Scope: String, CaseIterable {
  case all = "All rivers"
  case named = "By name"
  case rows = "Selected reaches"
}
enum Tab: String, CaseIterable {
  case style = "Style"
  case data = "Data"
  case history = "History"
  case brief = "Brief"
}
enum Treatment: String, CaseIterable {
  case original = "Original"
  case a = "A"
  case b = "B"
}
enum Detail: String, CaseIterable {
  case fit = "Fit sheets"
  case title = "Title"
  case map = "Map"
  case source = "Credit"
}
struct Heading: Equatable {
  var size = 18
  var ink = 0x283B39
  var colorName: String { ink == 0x283B39 ? "Charcoal" : "Lake blue" }
  var summary: String { "\(size) pt · \(colorName)" }
}
struct Letter: Identifiable, Equatable {
  let id: String
  var point: CGPoint
  var angle: Double
  var size: Double
  var font = "Georgia"
  var ink = 0x174e70
  var pinned = false
  init(_ name: String, _ x: Double, _ y: Double, _ a: Double, _ size: Double) {
    id = name
    point = .init(x: x, y: y)
    angle = a
    self.size = size
  }
  var face: String {
    switch font {
    case "Palatino": "Palatino-Italic"
    case "Baskerville": "Baskerville-Italic"
    case "Avenir Next": "AvenirNext-Italic"
    default: "Georgia-Italic"
    }
  }
  static let defaults = [
    Letter("Jenny Lake", 617, 528, -6, 9), Letter("Leigh Lake", 613, 413, -10, 8.5),
    Letter("Phelps Lake", 480, 865, -10, 8), Letter("Snake River", 698, 667, -48, 9),
    Letter("Jackson Lake", 665, 214, -58, 10),
  ]
}
struct Art: Equatable {
  var hidden: Set<Layer> = []
  var protected: Set<Layer> = [.summits]
  var river = 0x3f7fbf
  var riverWidth: Double = 0.8
  var riverAlpha: Double = 1
  var nameWidths: [String: Double] = [:]
  var rowWidths: [Int: Double] = [:]
  var dashed = false
  var lake = 0x8bc1cd
  var land = 0xf4efdf
  var peak = 0x423932
  var contourAlpha = 0.85
  var routeInk = 0xc44628
  var routeWidth: Double = 2.6
  var extensions: [CGPoint] = []
  var azimuth = 315.0
  var contrast = 1.0
  var shadows = 1.0
  var letters = Letter.defaults
  var halo = 1.0
  var heading = Heading()
  var title = "The Teton Range"
  var credited = false
  var brief = "Keep the relief quiet. Let water lead the eye. Leave room for the trail."
  func width(_ f: Feature) -> Double { rowWidths[f.id] ?? nameWidths[f.name] ?? riverWidth }
  mutating func setWidth(_ v: Double, target: WidthTarget) {
    switch target {
    case .all:
      riverWidth = v
      nameWidths.removeAll()
      rowWidths.removeAll()
    case .name(let n):
      nameWidths[n] = v
      for f in Geography.sample.rivers where f.name == n { rowWidths.removeValue(forKey: f.id) }
    case .rows(let ids): for id in ids { rowWidths[id] = v }
    }
  }
}
enum WidthTarget: Equatable {
  case all
  case name(String)
  case rows(Set<Int>)
  var features: [Feature] {
    let list = Geography.sample.rivers
    switch self {
    case .all: return list
    case .name(let n): return list.filter { $0.name == n }
    case .rows(let ids): return list.filter { ids.contains($0.id) }
    }
  }
  var text: String {
    switch self {
    case .all: "All 24 lines"
    case .name(let n): "\(n) · \(features.count) by name"
    case .rows(let ids): "\(ids.count) selected \(ids.count == 1 ? "reach" : "reaches")"
    }
  }
  func width(_ a: Art) -> Double { features.first.map { a.width($0) } ?? a.riverWidth }
}
struct Viewport {
  var center: CGPoint
  var width: CGFloat
  var zoom = 1.0
  static let work = Viewport(center: CGPoint(x: 510, y: 643), width: 952)
  static let draw = Viewport(center: CGPoint(x: 495, y: 476), width: 760)
  static let sheet = Viewport(center: CGPoint(x: 492, y: 590), width: 760)
}
enum Subject: Equatable {
  case river(WidthTarget)
  case label(Int)
  case light, title
  var room: Room {
    switch self {
    case .river: .workbench
    case .light, .label: .drawing
    case .title: .proof
    }
  }
  var name: String {
    switch self {
    case .river(let t): "Rivers › \(t.text)"
    case .label(let i): "\(Letter.defaults[i].id) › Placement"
    case .light: "Terrain › Contrast"
    case .title: "Page 1 › Title"
    }
  }
  var prompt: String {
    switch self {
    case .river: "Give these lines more weight. Keep my labels and color."
    case .label: "Follow the shore. Keep my type and color."
    case .light: "Soften the relief behind my lettering."
    case .title: "Try a stronger title. Keep the summit labels in place."
    }
  }
  var layer: Layer? {
    switch self {
    case .river: .rivers
    case .light: .relief
    case .label: .lettering
    case .title: nil
    }
  }
}
struct Proposal {
  var subject: Subject
  var revision: Int
  var value: Double
  var text: String
  var original: Art
  var before = false
  var parked = false
  func result() -> Art {
    var copy = original
    switch subject {
    case .river(let target): copy.setWidth(value, target: target)
    case .label(let index):
      let p = original.letters[index].point
      copy.letters[index].point = CGPoint(x: min(p.x + 5, 975), y: max(p.y - 18, 30))
      copy.letters[index].angle = value
    case .light: copy.contrast = value
    case .title: copy.heading = Heading(size: Int(value), ink: 0x1D6071)
    }
    return copy
  }
  var action: String {
    switch subject {
    case .river: "Change river width"
    case .label: "Move label"
    case .light: "Adjust relief"
    case .title: "Style title"
    }
  }
}
struct Change: Identifiable {
  let id = UUID()
  let name: String
  let old, new: Art
}
@MainActor @Observable final class Studio {
  let scene = SceneStudy()
  var currentRoom: Room { scene.presented ? scene.room : room }
  var canChangeSubject: Bool {
    !running && batch == nil && !showGuide && !showReset && !scene.confirmingReset
  }

  func selectScene(_ selected: Bool) {
    guard selected != scene.presented, canChangeSubject, let window = NSApp.keyWindow,
      window.attachedSheet == nil else { return }
    if (window.firstResponder as? any NSTextInputClient)?.hasMarkedText() == true {
      NSSound.beep()
      return
    }
    if selected {
      guard window.makeFirstResponder(nil) else { return }
      if activeReview { parkPreview() }
      scene.open()
    } else {
      scene.requestMap()
    }
  }

  var art = Art()
  var room: Room = .workbench
  var layer: Layer = .rivers
  var tool: FocusTool = .label
  var tab: Tab = .style
  var scope: Scope = .named
  var named = "Snake River"
  var work = Viewport.work
  var board = Viewport.draw
  var showLayers = true
  var showInspector = true
  var showTable = true
  var showGuide = false
  var showReset = false
  var label = 0
  var search = "Snake River"
  var rows: Set<Int> = [8, 22]
  var sortBy = "Name"
  var ascending = true
  var selected: Treatment = .b
  var printing = false
  var detail: Detail = .fit
  var applied = false
  var a = Heading(size: 24)
  var b = Heading(size: 32, ink: 0x1d6071)
  var plates: Set<String> = []
  var toast: String?
  var compare: Proposal?
  private var titleDraft: Heading?
  private var savedTitleState: (selection: Treatment, applied: Bool, printing: Bool)?
  var ask: Subject?
  var draft = ""
  var draftSubject: Subject?
  var running = false
  var info: String?
  var revision = 0
  var history: [Change] = []
  var undone: [Change] = []
  var batch: Art?
  var didEdit: Bool { art != Art() }
  private var timer: Task<Void, Never>?
  private var job: Task<Void, Never>?
  var filtered: [Feature] {
    let text = search.trimmingCharacters(in: .whitespacesAndNewlines)
    return Geography.sample.rivers.filter {
      text.isEmpty
        || [$0.name, $0.huc, $0.gnis].contains(where: { $0.localizedCaseInsensitiveContains(text) })
    }.sorted { a, b in
      let left = a.field(sortBy)
      let right = b.field(sortBy)
      return left == right ? a.id < b.id : ascending ? left < right : right < left
    }
  }
  var target: WidthTarget {
    switch scope {
    case .all: .all
    case .named: .name(named)
    case .rows: .rows(rows)
    }
  }
  var heading: Heading {
    switch selected {
    case .original: art.heading
    case .a: a
    case .b: b
    }
  }
  var activeReview: Bool {
    if let compare { return !compare.parked && room == compare.subject.room }
    return false
  }
  var stale: Bool {
    if let compare { return compare.revision != revision || batch != nil }
    return false
  }
  var visible: Art {
    guard let compare, activeReview, !stale, !compare.before else { return art }
    return compare.result()
  }
  func message(_ text: String) {
    timer?.cancel()
    toast = text
    timer = Task {
      try? await Task.sleep(for: .seconds(3.7))
      if !Task.isCancelled { toast = nil }
    }
  }
  func record(_ name: String, from before: Art) {
    guard before != art else { return }
    history.append(.init(name: name, old: before, new: art))
    undone = []
    revision += 1
  }
  func begin() { if batch == nil { batch = art } }
  func finish(_ name: String) {
    if let before = batch {
      batch = nil
      record(name, from: before)
    }
  }
  func edit(_ name: String, _ body: (inout Art) -> Void) {
    finish("Adjust map")
    let before = art
    body(&art)
    record(name, from: before)
  }
  func bind<V>(_ key: WritableKeyPath<Art, V>, _ name: String) -> Binding<V> {
    Binding(
      get: { self.art[keyPath: key] },
      set: { value in
        if self.batch != nil {
          self.art[keyPath: key] = value
        } else {
          self.edit(name) { $0[keyPath: key] = value }
        }
      })
  }
  func reverse(_ redo: Bool = false) {
    finish("Adjust map")
    guard let item = redo ? undone.popLast() : history.popLast() else { return }
    if redo {
      history.append(item)
      art = item.new
    } else {
      undone.append(item)
      art = item.old
    }
    revision += 1
    if item.old.heading != item.new.heading { applied = true }
    message((redo ? "Redid " : "Undid ") + item.name)
  }
  func jump(_ dest: Room) {
    if scene.presented { scene.select(dest); return }
    if dest != room {
      finish("Adjust map")
      if activeReview { parkPreview() }
      room = dest
      toast = nil
    }
  }
  func toggle(_ l: Layer) {
    let showing = art.hidden.contains(l)
    edit((showing ? "Show " : "Hide ") + l.rawValue) {
      if showing { $0.hidden.remove(l) } else { $0.hidden.insert(l) }
    }
  }
  func choose(_ t: FocusTool) {
    tool = t
    let l: Layer? = t == .label ? .lettering : t == .route ? .route : t == .light ? .relief : nil
    if let l, art.hidden.contains(l) { toggle(l) }
  }
  func selectLabel(_ index: Int) {
    label = index
    choose(.label)
    let p = art.letters[index].point
    if abs(p.x - board.center.x) > 260 / board.zoom || abs(p.y - board.center.y) > 120 / board.zoom
    {
      board.center = p
    }
  }
  func inspectLabel(_ i: Int) {
    jump(.drawing)
    selectLabel(i)
  }
  func zoom(_ factor: Double) {
    if room == .workbench {
      work.zoom = (work.zoom * factor).clamped(0.85, 4)
    } else if room == .drawing {
      board.zoom = (board.zoom * factor).clamped(0.85, 4)
    } else {
      detail = factor < 1 ? .fit : .map
    }
  }
  func home() {
    switch room {
    case .workbench: work = .work
    case .drawing: board = .draw
    case .proof: detail = .fit
    }
  }
  func locate() {
    let f = Geography.sample.rivers.filter { rows.contains($0.id) }
    guard !f.isEmpty else { return }
    let box = f.map { $0.path.boundingRect }.reduce(CGRect.null) { $0.union($1) }
    work = Viewport(
      center: CGPoint(x: box.midX, y: box.midY), width: 952,
      zoom: min(3.4, max(1, 450 / max(box.height, box.width, 1))))
  }
  func showTitlePreview(_ value: Double) {
    savedTitleState = (selected, applied, printing)
    titleDraft = b
    printing = false
    applied = false
    selected = .b
    b = Heading(size: Int(value), ink: 0x1d6071)
  }
  func parkPreview() {
    if let draft = titleDraft, let prior = savedTitleState {
      b = draft
      selected = prior.selection
      applied = prior.applied
      printing = prior.printing
      titleDraft = nil
      savedTitleState = nil
    }
    compare?.parked = true
  }
  func discardPreview() {
    parkPreview()
    compare = nil
  }
  func askHere() {
    if running {
      stop()
      return
    }
    if let p = compare {
      if activeReview { return }
      jump(p.subject.room)
      if p.subject == .title { showTitlePreview(p.value) }
      if case .label(let i) = p.subject {
        label = i
        tool = .label
        board.center = art.letters[i].point
      }
      if p.subject == .light { tool = .light }
      compare?.parked = false
      return
    }
    let item: Subject
    switch room {
    case .workbench:
      switch layer {
      case .rivers:
        guard !target.features.isEmpty else {
          message("Select a reach or change the width scope first.")
          return
        }
        item = .river(target)
      case .lettering:
        inspectLabel(label)
        item = .label(label)
      case .relief:
        jump(.drawing)
        choose(.light)
        item = .light
      default:
        message("Demo requests are available for Rivers, Place names, Relief and the page title.")
        return
      }
    case .drawing:
      guard tool == .light || tool == .label else {
        message("Choose Lettering or Relief to preview a suggestion.")
        return
      }
      item = tool == .light ? .light : .label(label)
    case .proof: item = .title
    }
    open(item)
  }
  func open(_ item: Subject) {
    guard !running, compare == nil else { return }
    if draftSubject != item {
      draft = item.prompt
      draftSubject = item
    }
    ask = item
    info = nil
  }
  func stop() {
    job?.cancel()
    running = false
    info = "Stopped. No changes made. Your request is still here."
    if ask == nil { message("Stopped · No changes made") }
  }
  func blocked(_ item: Subject) -> String? {
    if let l = item.layer, art.protected.contains(l) {
      return "\(l.rawValue) is protected. Change its shield in Layers to allow a preview."
    }
    if let l = item.layer, art.hidden.contains(l) {
      return "Show \(l.rawValue) in Layers before comparing."
    }
    if case .label(let i) = item, art.letters[i].pinned {
      return "\(art.letters[i].id) is pinned. Unpin it in Drawing Board before comparing."
    }
    return nil
  }
  func prepare() {
    guard let item = ask, !running else { return }
    if let warning = blocked(item) {
      info = warning
      return
    }
    let base = art
    let rev = revision
    let text = draft
    running = true
    info = nil
    job = Task {
      try? await Task.sleep(for: .seconds(1.15))
      guard !Task.isCancelled else { return }
      running = false
      let str = text.lowercased()
      let soften = [
        "light", "thin", "soft", "quiet", "subtle", "reduce", "less", "smaller", "finer",
      ].contains(where: str.contains)
      let number = str.split(whereSeparator: { !$0.isNumber && $0 != "." && $0 != "-" }).compactMap
      { Double($0) }.last
      let value: Double
      switch item {
      case .river(let t):
        value = (number ?? (t.width(base) + (soften ? -0.3 : 0.4))).clamped(0.2, 5)
      case .label(let i):
        value = (number ?? (str.contains("level") ? 0 : base.letters[i].angle - 8)).clamped(-90, 90)
      case .light: value = ((number.map { $0 / 100 }) ?? (soften ? 0.82 : 1.18)).clamped(0.6, 1.5)
      case .title: value = (number ?? (soften ? 21 : 32)).clamped(16, 34)
      }
      ask = nil
      compare = Proposal(
        subject: item, revision: rev, value: value, text: text, original: base,
        parked: item.room != room)
      if item == .title && room == .proof {
        showTitlePreview(value)
      }
    }
  }
  func reprepare() {
    guard let p = compare else { return }
    if let warning = blocked(p.subject) {
      message(warning)
      return
    }
    compare = Proposal(
      subject: p.subject, revision: revision, value: p.value, text: p.text, original: art)
  }
  func apply() {
    guard let p = compare, activeReview, !stale, !p.before, blocked(p.subject) == nil else {
      return
    }
    if p.subject == .title {
      applyTitle()
      return
    }
    compare = nil
    edit(p.action) { $0 = p.result() }
    message("\(p.action) · Applied")
  }
  func applyTitle() {
    let choice = heading
    if compare?.subject == .title {
      compare = nil
      titleDraft = nil
      savedTitleState = nil
    }
    if selected != .original {
      edit("Style page title") { $0.heading = choice }
      message("Applied \(selected.rawValue) · \(choice.summary)")
    } else {
      message("Original retained")
    }
    detail = .fit
    applied = true
  }
  func escape() {
    if ask != nil {
      ask = nil
    } else if activeReview {
      parkPreview()
      message("Preview parked · Resume in the toolbar")
    } else if room == .proof && detail != .fit {
      detail = .fit
    } else if room == .drawing {
      tool = .pan
    }
  }
  func reset() {
    timer?.cancel()
    job?.cancel()
    running = false
    batch = nil
    ask = nil
    compare = nil
    titleDraft = nil
    savedTitleState = nil
    draftSubject = nil
    info = nil
    art = Art()
    room = .workbench
    layer = .rivers
    tool = .label
    tab = .style
    work = .work
    board = .draw
    scope = .named
    named = "Snake River"
    rows = [8, 22]
    showLayers = true
    showInspector = true
    showTable = true
    sortBy = "Name"
    ascending = true
    label = 0
    search = "Snake River"
    detail = .fit
    printing = false
    selected = .b
    applied = false
    plates = []
    a = Heading(size: 24)
    b = Heading(size: 32, ink: 0x1d6071)
    revision = 0
    history = []
    undone = []
    toast = nil
  }
}
extension Double {
  func clamped(_ minValue: Double, _ maxValue: Double) -> Double {
    min(max(self, minValue), maxValue)
  }
  var tenth: String { String(format: "%.1f", self) }
  var whole: String { String(format: "%.0f", self) }
}
extension Color {
  init(ink: Int) {
    self.init(
      .sRGB, red: Double((ink >> 16) & 255) / 255, green: Double((ink >> 8) & 255) / 255,
      blue: Double(ink & 255) / 255)
  }
}
