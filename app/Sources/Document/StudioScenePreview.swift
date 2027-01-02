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
    private var ticket = UUID()

    func stop() {
        ticket = UUID()
        control?.cancel()
        control = nil
    }

    @discardableResult
    func render(_ surface: SceneSurfaceRead, document: MapDocument,
                revision: UInt64) -> Task<Void, Never>? {
        stop()
        notice = nil
        frame = nil
        image = nil
        let token = ticket
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let tilt = tilted
        do {
            let stop = try TerrainOperationControl()
            control = stop
            return Task { [weak self] in
                do {
                    let (result, info) = try await Task.detached(priority: .userInitiated) {
                        let value = try surface.preview(tilted: tilt, control: stop)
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
                    self.backend = "\(info.backend) · \(info.triangles.formatted()) triangles"
                    self.notice = info.warning
                } catch {
                    guard let self, self.ticket == token else { return }
                    self.control = nil
                    self.notice = tableErrorMessage(error)
                }
            }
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

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(scene.name).font(.headline).lineLimit(1)
                Spacer()
                Picker("View", selection: $preview.tilted) {
                    Text("Overhead").tag(false)
                    Text("25°").tag(true)
                }.pickerStyle(.segmented).frame(maxWidth: 230)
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
            if let image = preview.image {
                Image(decorative: image, scale: 1)
                    .resizable().aspectRatio(contentMode: .fit)
                    .background(.quaternary)
                    .accessibilityLabel("Terrain preview of \(scene.name)")
                Text(preview.backend).font(.caption).foregroundStyle(.secondary)
            } else {
                ContentUnavailableView(surface.control != nil ? "Verifying terrain" :
                    preview.control != nil ? "Building the preview" : "Preview unavailable",
                    systemImage: "mountain.2", description: Text("Use Retry to read the scene again."))
            }
        }
        .padding(16)
        .onAppear { refresh() }
        .onChange(of: surface.result != nil) { render() }
        .onChange(of: preview.tilted) { render() }
        .onDisappear { preview.stop(); surface.clear() }
    }

    private func refresh() {
        if surface.result != nil { render() }
        else { surface.inspect(document.engine, sceneID: scene.sceneId, revision: revision) }
    }

    private func render() {
        if let grid = surface.result { preview.render(grid, document: document, revision: revision) }
    }
}
