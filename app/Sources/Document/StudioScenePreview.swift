// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// The image, camera and depth solution change together. A late render
/// cannot overwrite a more recent choice or resurrect a closed window.
@MainActor @Observable
final class StudioPreviewModel {
    private(set) var frame: ScenePreviewRead?
    private(set) var image: CGImage?
    private(set) var backend = ""
    private(set) var notice: String?
    private(set) var control: TerrainOperationControl?
    var tilted = true
    private(set) var camera: SceneCamera?
    var hit: ScenePoint?
    var picked = false
    private var worker: Task<Void, Never>?
    private var ticket = UUID()

    func stop() {
        ticket = UUID()
        worker?.cancel()
        worker = nil
        control?.cancel()
        control = nil
    }

    @discardableResult
    func render(_ surface: SceneSurfaceRead, document: MapDocument,
                revision: UInt64, camera: SceneCamera? = nil,
                debounce: Bool = false) -> Task<Void, Never>? {
        stop()
        notice = nil
        hit = nil
        picked = false
        let token = ticket
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let tilt = tilted
        do {
            let stop = try TerrainOperationControl()
            control = stop
            let task = Task { [weak self] in
                do {
                    if debounce { try await Task.sleep(for: .milliseconds(35)) }
                    try Task.checkCancellation()
                    let (result, info) = try await Task.detached(priority: .userInitiated) {
                        let value: ScenePreviewRead
                        if let camera {
                            value = try surface.projectCamera(camera: camera, control: stop)
                        } else {
                            value = try surface.preview(tilted: tilt, control: stop)
                        }
                        return (value, value.image())
                    }.value
                    guard let self, self.ticket == token else { return }
                    self.control = nil
                    guard !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
                          engine.revision() == revision, !stop.isCancelled() else { return }
                    guard let image = sceneImage(info.rgba, width: info.width, height: info.height) else {
                        self.notice = "Couldn’t display the scene. Retry the preview."
                        return
                    }
                    self.image = image
                    self.frame = result
                    self.camera = result.camera()
                    self.backend = "\(info.backend) · \(info.triangles.formatted()) triangles"
                    self.notice = info.warning
                } catch {
                    guard let self, self.ticket == token else { return }
                    self.control = nil
                    self.notice = tableErrorMessage(error)
                }
            }
            worker = task
            return task
        } catch {
            notice = tableErrorMessage(error)
            return nil
        }
    }
}

@MainActor
struct StudioScenePreview: View {
    let document: MapDocument
    let scene: TerrainSceneSummary
    let revision: UInt64
    @State private var surface = SceneSurfaceModel()
    @State private var preview = StudioPreviewModel()
    @State private var pan = false
    @State private var dragBase: ScenePreviewRead?
    @State private var cancelled = false
    @State private var detailed = false
    @FocusState private var focused: Bool

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text(scene.name).font(.headline).lineLimit(1)
                    Spacer()
                    if surface.control != nil || preview.control != nil {
                        ProgressView().controlSize(.small)
                        Button("Stop") {
                            if surface.control != nil { surface.clear() }
                            preview.stop()
                        }
                    } else {
                        Button("Retry", systemImage: "arrow.clockwise") { refresh() }
                    }
                }
                if let message = surface.error ?? preview.notice {
                    TerrainDiagnosticsView(messages: [message], maximumHeight: 72)
                }
                if let image = preview.image, let camera = preview.camera {
                    HStack {
                        Picker("Drag", selection: $pan) {
                            Text("Orbit").tag(false)
                            Text("Pan").tag(true)
                        }.pickerStyle(.segmented).frame(maxWidth: 178)
                        Spacer()
                        Button("−") { move(zoom: 0.8) }.accessibilityLabel("Zoom out")
                        Button("+") { move(zoom: 1.25) }.accessibilityLabel("Zoom in")
                        Button("Reset") { reset() }
                    }
                    canvas(image)
                    Text(preview.backend).font(.caption).foregroundStyle(.secondary)
                    if let hit = preview.hit {
                        HStack {
                            Text("E \(hit.eastM.formatted()) m · N \(hit.northM.formatted()) m · \(hit.heightM.formatted()) m original")
                                .monospacedDigit().textSelection(.enabled)
                            Spacer()
                            Button("Set target") {
                                var pose = camera
                                pose.targetEM = hit.eastM
                                pose.targetNM = hit.northM
                                pose.targetHM = hit.heightM
                                render(pose)
                            }
                        }
                    } else if preview.picked {
                        Text("Unknown elevation · sky or gap")
                    } else {
                        Text("Drag or use the arrow keys to move. Click to inspect. Return picks the centre. Escape cancels a drag.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                    HStack {
                        Button("Overhead") { set(camera, \.depressionDeg, 90) }
                        Button("25°") { set(camera, \.depressionDeg, 25) }
                        Spacer()
                        Button("1×") { set(camera, \.exaggeration, 1) }
                        Button("2×") { set(camera, \.exaggeration, 2) }
                    }
                    Text("Heading \(camera.headingDeg.formatted())° · Depression \(camera.depressionDeg.formatted())° · Height \(camera.exaggeration.formatted())×")
                        .monospacedDigit()
                    DisclosureGroup("Camera settings", isExpanded: $detailed) {
                        SceneCameraEditor(camera: camera) { render($0) }
                    }
                } else {
                    ContentUnavailableView(surface.control != nil ? "Verifying terrain" :
                        preview.control != nil ? "Building the preview" : "Preview unavailable",
                        systemImage: "mountain.2", description: Text("Use Retry to read the scene again."))
                }
            }.padding(16)
        }
        .onAppear { refresh() }
        .onChange(of: surface.result != nil) { if surface.result != nil { render(preview.camera) } }
        .onDisappear { preview.stop(); surface.clear() }
    }

    private func canvas(_ image: CGImage) -> some View {
        Image(decorative: image, scale: 1)
            .resizable().aspectRatio(contentMode: .fit)
            .background(.quaternary)
            .overlay {
                GeometryReader { box in
                    Color.clear.contentShape(Rectangle())
                        .gesture(DragGesture(minimumDistance: 3)
                            .onChanged { drag in
                                guard !cancelled, box.size.width > 0 else { return }
                                focused = true
                                if dragBase == nil { dragBase = preview.frame }
                                dragTo(drag.translation, box.size.width, final: false)
                            }.onEnded { drag in
                                if !cancelled { dragTo(drag.translation, box.size.width, final: true) }
                                dragBase = nil
                                cancelled = false
                            })
                        .onTapGesture { point in
                            focused = true
                            guard box.size.width > 0, box.size.height > 0 else { return }
                            pick(point.x / box.size.width, point.y / box.size.height)
                        }
                }
            }
            .focusable().focused($focused)
            .accessibilityLabel("Terrain preview of \(scene.name)")
            .accessibilityHint("Arrow keys use the selected orbit or pan tool. Return inspects the centre.")
            .onKeyPress(.return) { pick(0.5, 0.5); return .handled }
            .onKeyPress(.escape) {
                guard let dragBase else { return .ignored }
                cancelled = true
                render(dragBase.camera())
                return .handled
            }
            .onMoveCommand { direction in
                switch direction {
                case .up: move(dy: -0.04)
                case .down: move(dy: 0.04)
                case .left: move(dx: -0.04)
                case .right: move(dx: 0.04)
                default: break
                }
            }
    }

    private func pick(_ x: CGFloat, _ y: CGFloat) {
        guard let image = preview.image, let frame = preview.frame, preview.control == nil else { return }
        let col = min(image.width - 1, max(0, Int(x * CGFloat(image.width))))
        let row = min(image.height - 1, max(0, Int(y * CGFloat(image.height))))
        preview.hit = frame.pick(x: UInt32(col), y: UInt32(row))
        preview.picked = true
    }

    private func dragTo(_ delta: CGSize, _ width: CGFloat, final: Bool) {
        guard width > 0 else { return }
        move(dx: Double(delta.width / width), dy: Double(delta.height / width), debounce: !final)
    }

    private func move(dx: Double = 0, dy: Double = 0, zoom: Double = 1, debounce: Bool = false) {
        guard let frame = dragBase ?? preview.frame,
              let pose = try? frame.navigate(panRight: pan ? dx : 0, panDown: pan ? dy : 0,
                  orbitDeg: pan ? 0 : dx * 180, pitchDeg: pan ? 0 : dy * 90, zoom: zoom) else { return }
        render(pose, debounce: debounce)
    }

    private func set(_ camera: SceneCamera, _ path: WritableKeyPath<SceneCamera, Double>, _ value: Double) {
        var next = camera
        next[keyPath: path] = value
        render(next)
    }

    private func refresh() {
        if surface.result != nil { render(preview.camera) }
        else { surface.inspect(document.engine, sceneID: scene.sceneId, revision: revision) }
    }

    private func reset() { render(nil) }

    private func render(_ camera: SceneCamera?, debounce: Bool = false) {
        if let grid = surface.result {
            preview.render(grid, document: document, revision: revision, camera: camera, debounce: debounce)
        }
    }
}

private struct SceneCameraEditor: View {
    let camera: SceneCamera
    let apply: (SceneCamera) -> Void
    @State private var draft: SceneCamera
    init(camera: SceneCamera, apply: @escaping (SceneCamera) -> Void) {
        self.camera = camera
        self.apply = apply
        _draft = State(initialValue: camera)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                GridRow {
                    field("Easting (m)", $draft.targetEM)
                    field("Northing (m)", $draft.targetNM)
                }
                GridRow {
                    field("Target height (m)", $draft.targetHM)
                    field("Pivot (m)", $draft.pivotM)
                }
                GridRow {
                    field("Heading (° from north)", $draft.headingDeg)
                    field("Depression (10–90°)", $draft.depressionDeg)
                }
                GridRow {
                    field("Width (m)", $draft.widthM)
                    field("Height (0.5–4×)", $draft.exaggeration)
                }
            }
            Button("Apply camera") { apply(draft) }
        }.padding(.top, 8)
        .onChange(of: camera) { draft = camera }
    }

    private func field(_ name: String, _ value: Binding<Double>) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(name).font(.caption)
            TextField(name, value: value, format: .number.precision(.fractionLength(0...6)))
                .monospacedDigit().accessibilityLabel(name)
        }
    }
}
