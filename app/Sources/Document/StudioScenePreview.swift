// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// One running projection and at most one pending replacement per viewport.
/// Stop invalidates publication immediately. A second request still waits
/// for the cancelled read or native completion fence to drain.
@MainActor
final class ScenePreviewQueue {
    private var pending: (@MainActor () async -> Void)?
    private var worker: Task<Void, Never>?

    func clear() { pending = nil }

    func submit(_ operation: @escaping @MainActor () async -> Void) -> Task<Void, Never> {
        pending = operation
        if let worker { return worker }
        let task = Task<Void, Never> { @MainActor [weak self] in
            while let next = self?.pending {
                self?.pending = nil
                await next()
            }
            self?.worker = nil
        }
        worker = task
        return task
    }
}

/// Keep diagnostics with the displayed frame, including while its replacement
/// is running or stopped. Do not retain an extra copy of the RGBA buffer.
struct ScenePreviewMetrics: Sendable {
    let backend: String
    let warning: String?
    let renderMicros: UInt64
    let reservedBytes: UInt64
    let details: String

    init(_ info: ScenePreviewImage) {
        backend = info.backend
        warning = info.warning
        renderMicros = info.renderMicros
        reservedBytes = info.reservedBytes
        let ms = (Double(info.renderMicros) / 1000).formatted(.number.precision(.fractionLength(1)))
        let spacing = info.focusSpacingM.map {
            "\($0.formatted()) m focus · \(info.spacingM.formatted()) m overview"
        } ?? "\(info.spacingM.formatted()) m"
        details = "\(info.triangles.formatted()) triangles · \(spacing) · \(ms) ms render · \(info.reservedBytes / 1_048_576) MiB frame and solve budget"
    }
}

/// The image, camera and depth solution change together. A late render
/// cannot overwrite a more recent choice or resurrect a closed window.
@MainActor @Observable
final class StudioPreviewModel {
    private(set) var frame: ScenePreviewRead?
    private(set) var image: CGImage?
    private(set) var metrics: ScenePreviewMetrics?
    private(set) var notice: String?
    private(set) var stopped = false
    var stopping: Bool { stopped && active != nil }
    private(set) var control: TerrainOperationControl?
    private(set) var crop: TerrainSceneExtent?
    private(set) var showColors = true
    private(set) var displayedRevision: UInt64?
    private(set) var camera: SceneCamera?
    var hit: ScenePoint?
    var picked = false
    private let queue = ScenePreviewQueue()
    private var ticket = UUID()
    private var active: TerrainOperationControl?
    private var dragSurface: SceneSurfaceRead?
    private var detail: (source: SceneSurfaceRead, window: SceneReadWindow, grid: SceneSurfaceRead)?

    typealias Projection = @MainActor (
        SceneSurfaceRead, SavedViewPose?, SceneSurfaceRead?, TerrainOperationControl
    ) async throws -> (ScenePreviewRead, ScenePreviewImage)

    static func project(_ overview: SceneSurfaceRead, _ pose: SavedViewPose?,
                        _ patch: SceneSurfaceRead?, _ control: TerrainOperationControl)
        async throws -> (ScenePreviewRead, ScenePreviewImage) {
        try await Task.detached(priority: .userInitiated) {
            let frame: ScenePreviewRead
            if let pose {
                frame = try overview.projectSceneView(pose: pose, detail: patch, control: control)
            } else {
                frame = try overview.preview(tilted: true, control: control)
            }
            return (frame, frame.image())
        }.value
    }

    private let projection: Projection
    init(project: @escaping Projection = StudioPreviewModel.project) {
        self.projection = project
    }

    func stop(byUser: Bool = false) {
        stopped = byUser
        notice = nil
        ticket = UUID()
        queue.clear()
        active?.cancel()
        control?.cancel()
        control = nil
        dragSurface = nil
        detail = nil
    }

    func retire() {
        stop()
        image = nil
        frame = nil
        metrics = nil
        camera = nil
        displayedRevision = nil
    }

    @discardableResult
    func render(_ surface: SceneSurfaceRead, document: MapDocument,
                revision: UInt64, camera: SceneCamera? = nil,
                crop: TerrainSceneExtent? = nil, showColors: Bool = true,
                debounce: Bool = false,
                project: Projection? = nil) -> Task<Void, Never>? {
        // During a continuous drag let one overview finish while replacing
        // the pending pose. A settled pose or different read supersedes both.
        if !debounce || dragSurface !== surface {
            ticket = UUID()
            active?.cancel()
            queue.clear()
        }
        dragSurface = debounce ? surface : nil
        if detail?.source !== surface { detail = nil }
        stopped = false
        notice = nil
        hit = nil
        picked = false
        let token = ticket
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let pose = camera.map { SavedViewPose(camera: $0, crop: crop, showColors: showColors) }
        do {
            let stop = try TerrainOperationControl()
            control = stop
            return queue.submit { [weak self] in
                guard let self, self.ticket == token else { return }
                self.active = stop
                defer {
                    self.active = nil
                    if self.control === stop { self.control = nil }
                }
                @MainActor func current() -> Bool {
                    self.ticket == token && !stop.isCancelled() && !owner.isClosed()
                        && owner.incarnationId() == engine.documentLifecycleControl().incarnationId()
                        && engine.revision() == revision
                }
                guard current(), surface.matchesDocument(owner: owner, revision: revision) else { return }
                do {
                    let window = debounce ? nil : pose.flatMap { surface.refinementWindow(pose: $0) }
                    let patch: SceneSurfaceRead?
                    if let window {
                        if let detail = self.detail, detail.source === surface, detail.window == window {
                            patch = detail.grid
                        } else {
                            self.detail = nil
                            patch = try await Task.detached(priority: .userInitiated) {
                                try engine.readSceneSurface(sceneId: surface.sceneId(), window: window,
                                                            expectedRevision: revision, control: stop)
                            }.value
                            guard current() else { return }
                        }
                    } else {
                        patch = nil
                    }
                    let (result, info) = try await (project ?? self.projection)(surface, pose, patch, stop)
                    guard current() else { return }
                    // Copy the image only after native completion and off the main actor.
                    let (camera, image, metrics) = try await Task.detached(priority: .userInitiated) {
                        guard !stop.isCancelled() else { throw CancellationError() }
                        let image = sceneImage(result.rgba(), width: info.width, height: info.height)
                        return (result.camera(), image, ScenePreviewMetrics(info))
                    }.value
                    guard current() else { return }
                    guard let image else {
                        self.notice = "Couldn’t display the scene. Retry the preview."
                        return
                    }
                    if let window, let patch { self.detail = (surface, window, patch) }
                    self.image = image
                    self.frame = result
                    self.camera = camera
                    self.displayedRevision = revision
                    self.crop = crop
                    self.showColors = showColors
                    self.metrics = metrics
                } catch {
                    guard current(), self.control === stop else { return }
                    self.notice = tableErrorMessage(error)
                }
            }
        } catch {
            stop()
            notice = tableErrorMessage(error)
            return nil
        }
    }
}


@MainActor
struct StudioScenePreview: View {
    let model: StudioSceneModel
    private var document: MapDocument { model.document }
    let scene: TerrainSceneSummary
    let revision: UInt64
    @State private var surface = SceneSurfaceModel()
    @State private var preview = StudioPreviewModel()
    @State private var pan = false
    @State private var dragBase: ScenePreviewRead?
    @State private var cancelled = false
    @State private var detailed = false
    @State private var pendingPose: SavedViewPose?
    @FocusState private var focused: Bool

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text(scene.name).font(.headline).lineLimit(1)
                    Spacer()
                    if let metrics = preview.metrics {
                        Text(metrics.backend).font(.caption).foregroundStyle(.secondary)
                            .help(metrics.details)
                    }
                    if preview.stopping {
                        ProgressView().controlSize(.small)
                        Text("Stopping…")
                    } else if surface.control != nil || preview.control != nil {
                        ProgressView().controlSize(.small)
                        Button("Stop") {
                            if surface.control != nil { surface.clear() }
                            dragBase = nil
                            preview.stop(byUser: true)
                        }
                    } else {
                        let needsRetry = preview.image == nil || preview.stopped || preview.notice != nil || preview.metrics?.warning != nil || surface.error != nil
                        Button(needsRetry ? "Retry" : "Refresh", systemImage: "arrow.clockwise") { refresh() }
                    }
                }
                DisclosureGroup("Surface appearance") {
                    StudioSurfaceAppearance(model: model, scene: scene)
                }
                if let message = surface.error ?? preview.notice {
                    TerrainDiagnosticsView(messages: [message], maximumHeight: 72)
                }
                if let warning = preview.metrics?.warning {
                    TerrainDiagnosticsView(messages: [warning], maximumHeight: 72)
                }
                if preview.stopped && !preview.stopping && preview.image != nil {
                    Text("Preview stopped. Showing the last completed view.").foregroundStyle(.secondary)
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
                        .disabled(preview.displayedRevision != revision)
                        .opacity(preview.displayedRevision == revision ? 1 : 0.45)
                    if preview.displayedRevision != revision {
                        Text("Previous revision · refresh terrain to continue").foregroundStyle(.secondary)
                    }
                    if let metrics = preview.metrics {
                        Text(metrics.details).font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    }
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
                    StudioSavedViews(document: document, sceneID: scene.sceneId, camera: camera,
                        currentCrop: preview.crop, showColors: preview.showColors, readOnly: model.preventsEdits, apply: apply)
                        .disabled(preview.displayedRevision != revision || preview.control != nil)
                    DisclosureGroup("Camera settings", isExpanded: $detailed) {
                        SceneCameraEditor(camera: camera) { render($0) }
                    }
                } else {
                    if surface.control == nil && preview.control == nil && !preview.stopping {
                        ContentUnavailableView(preview.stopped ? "Preview stopped" : "Preview unavailable",
                            systemImage: "mountain.2", description: Text("Use Retry to read the scene again."))
                    } else if !preview.stopping {
                        Text(surface.control != nil ? "Verifying terrain…" : "Building the preview…")
                            .foregroundStyle(.secondary)
                    }
                }
            }.padding(16)
        }
        .onAppear {
            model.activePreview = preview
            refresh()
        }
        .onChange(of: revision) {
            preview.stop()
            dragBase = nil
            surface.inspect(document.engine, sceneID: scene.sceneId, revision: revision)
        }
        .onChange(of: surface.result.map { ObjectIdentifier($0) }) {
            guard surface.result != nil else { return }
            if let pendingPose { apply(pendingPose.camera, pendingPose.crop, pendingPose.showColors) }
            else if let camera = preview.camera { render(camera) }
            else { reset() }
        }
        .onDisappear {
            if model.activePreview === preview { model.activePreview = nil }
            dragBase = nil
            preview.retire()
            surface.clear()
        }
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

    private func reset() {
        if let saved = try? document.engine.sceneViews(sceneId: scene.sceneId),
           let view = saved.views.first(where: { $0.isDefault }) {
            apply(view.pose.camera, view.pose.crop, view.pose.showColors)
        } else if let grid = surface.result {
            preview.render(grid, document: document, revision: revision)
        }
    }

    private func apply(_ camera: SceneCamera, _ crop: TerrainSceneExtent?, _ showColors: Bool) {
        // An edit can complete before SwiftUI receives the new document revision.
        guard document.engine.revision() == revision, let grid = surface.result else {
            pendingPose = SavedViewPose(camera: camera, crop: crop, showColors: showColors)
            return
        }
        pendingPose = nil
        preview.render(grid, document: document, revision: revision, camera: camera,
                       crop: crop, showColors: showColors)
    }

    private func render(_ camera: SceneCamera?, debounce: Bool = false) {
        if let grid = surface.result {
            preview.render(grid, document: document, revision: revision, camera: camera,
                           crop: preview.crop, showColors: preview.showColors, debounce: debounce)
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
