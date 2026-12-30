// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import MetalKit
import SwiftUI

/// Preview the editor's committed subject. There is no synthetic page, alternate
/// session or editable responder in this view. Keep the original target ID so
/// removal cannot silently substitute the next page in the document.
struct StudioReview: View {
    let model: LayoutWorkspaceModel
    let pageID: String?
    let canvasSize: CGSize
    let renderer: StudioMapRenderer
    private var document: MapDocument { model.document }

    var body: some View {
        VStack(spacing: 0) {
            ZStack {
                Color(white: 0.26)
                if let pageID {
                    if let request = model.drawRequest, request.page.id == pageID {
                        StudioPagePreview(engine: document.engine, request: request)
                            .id(request.sceneKey)
                    } else {
                        ContentUnavailableView("Page unavailable", systemImage: "doc.badge.ellipsis",
                            description: Text("Return to Workbench to choose a page."))
                    }
                } else if document.state.layers.isEmpty {
                    ContentUnavailableView("No layers to review", systemImage: "map",
                        description: Text("Use Add Data to bring layers into this map."))
                } else {
                    StudioMapArtwork(document: document, size: canvasSize, renderer: renderer)
                        .id(document.state.refreshGeneration)
                        .padding(28)
                }
            }
            .environment(\.colorScheme, .dark)
            HStack(spacing: 10) {
                if let pageID {
                    Label(model.selectedPage?.id == pageID ? model.selectedPage?.name ?? "Page" : "Page unavailable",
                          systemImage: "doc")
                } else {
                    Label("Map review", systemImage: "map")
                    Divider().frame(height: 12)
                    Text(document.state.layers.count == 1 ? "1 layer" : "\(document.state.layers.count) layers").foregroundStyle(.secondary)
                }
                Spacer()
                Label("Read-only preview", systemImage: "eye").foregroundStyle(.secondary)
            }
            .font(.callout)
            .padding(.horizontal, 16).padding(.vertical, 8)
            .background(.bar)
        }
    }
}

/// Limit this window to one in-flight FFI preview. A superseded request can
/// finish, but cancelled requests waiting their turn never enter the engine.
actor StudioMapRenderer {
    func render(engine: Engine, width: UInt32, height: UInt32, extent: ViewExtent) throws -> Data {
        try Task.checkCancellation()
        return try engine.renderMapPng(width: width, height: height, extent: extent)
    }
}

private struct StudioMapArtwork: View {
    let document: MapDocument
    let size: CGSize
    let renderer: StudioMapRenderer
    @State private var image: NSImage?
    @State private var problem: String?
    @State private var retry = 0

    var body: some View {
        ZStack {
            if let image {
                StudioMapImage(image: image)
                    .aspectRatio(image.size.width / image.size.height, contentMode: .fit)
                    .shadow(color: .black.opacity(0.35), radius: 8, y: 3)
                    .accessibilityLabel("Current map preview")
            } else if let problem {
                ContentUnavailableView {
                    Label("Map preview unavailable", systemImage: "map")
                } description: {
                    Text(problem)
                } actions: {
                    Button("Try Again") { retry += 1 }
                }
            } else {
                ProgressView("Rendering map…")
            }
        }
        .task(id: retry) {
            problem = nil
            let engine = document.engine, revision = engine.revision()
            let owner = engine.documentLifecycleControl()
            // render.png.render is local-only and bounded to 1024 px per side.
            let scale = 1024 / max(1, size.width, size.height)
            let w = UInt32(max(1, (size.width * scale).rounded()))
            let h = UInt32(max(1, (size.height * scale).rounded()))
            let extent = document.state.extent
            let result: Result<Data, Error>
            do {
                result = .success(try await renderer.render(engine: engine, width: w, height: h, extent: extent))
            } catch { result = .failure(error) }
            guard !Task.isCancelled, !owner.isClosed() else { return }
            guard revision == engine.revision(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId()
            else { problem = "The map changed while rendering."; return }
            do {
                image = NSImage(data: try result.get())
                if image == nil { problem = "The preview image could not be opened." }
            } catch { problem = error.localizedDescription }
        }
    }
}

private struct StudioMapImage: NSViewRepresentable {
    let image: NSImage

    func makeNSView(context: Context) -> NSImageView {
        let view = NSImageView()
        view.imageScaling = .scaleProportionallyUpOrDown
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.setContentCompressionResistancePriority(.defaultLow, for: .vertical)
        view.setAccessibilityLabel("Current map preview")
        return view
    }

    func updateNSView(_ view: NSImageView, context: Context) { view.image = image }
}

private struct StudioPagePreview: View {
    let engine: Engine
    let request: LayoutPageDrawRequest
    @State private var problem: String?

    var body: some View {
        if let problem {
            ContentUnavailableView {
                Label("Page preview unavailable", systemImage: "doc.badge.ellipsis")
            } description: {
                Text(problem)
            } actions: {
                Button("Try Again") { self.problem = nil }
            }
        } else {
            Canvas { context, size in
                if let geometry = LayoutPasteboard.fit.geometry(request.page, in: size) {
                    LayoutPageCanvas.drawPaper(&context, geometry: geometry)
                }
            }
            StudioPageArtwork(engine: engine, request: request) { problem = $0 }
                .accessibilityLabel("Page preview, \(request.page.name)")
        }
    }
}

/// Use the existing display-list renderer without installing the editor's
/// drops, gestures, selection handles, focus callback or live pasteboard.
private struct StudioPageArtwork: NSViewRepresentable {
    let engine: Engine
    let request: LayoutPageDrawRequest

    let onFailure: (String) -> Void

    func makeCoordinator() -> LayoutPageRenderer {
        let renderer = LayoutPageRenderer(engine: engine)
        renderer.onRenderFailure = onFailure
        return renderer
    }

    func makeNSView(context: Context) -> MTKView {
        let view = MTKView(frame: .zero, device: CanvasGPU.device)
        view.colorPixelFormat = .bgra8Unorm
        view.framebufferOnly = false
        view.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        view.isPaused = true
        view.enableSetNeedsDisplay = true
        view.layer?.isOpaque = false
        view.clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        view.delegate = context.coordinator
        context.coordinator.requestDisplay = { [weak view] in view?.needsDisplay = true }
        return view
    }

    func updateNSView(_ view: MTKView, context: Context) {
        context.coordinator.request = LayoutPageDrawRequest(page: request.page, pasteboard: .fit,
            generation: request.generation, mapGeneration: request.mapGeneration, proof: request.proof,
            plates: request.plates)
    }
}
