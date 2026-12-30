// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import MetalKit
import SwiftUI

/// The parked editor remains the only owner of page selection, frame
/// contents and Undo. Proof navigation is transient to this window.
struct StudioReview: View {
    let model: LayoutWorkspaceModel
    let session: StudioProofSession
    let renderer: StudioMapRenderer
    let close: () -> Void
    let create: (LayoutPagePreset, Bool) -> Void
    @State private var start: LayoutPasteboard?
    @State private var mapStart: ProofMapCamera?
    @State private var creating = false
    @State private var paper = LayoutPagePreset.a4
    @State private var landscape = false

    private var document: MapDocument { model.document }
    private var pages: [LayoutPageSummary] { session.layoutAvailable ? model.pages : [] }
    private var page: LayoutPageSummary? { pages.first { $0.id == session.pageID } }
    private var hasArtwork: Bool { page != nil || (session.pageID == nil && !document.state.layers.isEmpty) }
    private var subject: String {
        guard session.pageID != nil else { return "Map review" }
        guard let page else { return "Page unavailable" }
        return "\(page.index + 1) · \(page.name)"
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button(action: close) {
                    Label(session.origin.title, systemImage: "chevron.backward")
                }
                .fixedSize()
                .help("Return to \(session.origin.title)")
                Divider().frame(height: 14)
                Text(document.displayName).lineLimit(1).truncationMode(.middle)
                Image(systemName: "chevron.forward").font(.caption).foregroundStyle(.tertiary)
                navigator
                if let frame = session.frame, session.entryPage == session.pageID, page != nil, !frame.isEmpty {
                    Label(frame, systemImage: "viewfinder").lineLimit(1)
                }
                Spacer(minLength: 6)
                Text("Rev. \(document.state.revision)").monospacedDigit().foregroundStyle(.secondary)
                    .fixedSize()
            }
            .padding(.horizontal, 14).padding(.vertical, 9).background(.bar)
            ZStack {
                Color(white: 0.28)
                preview
            }
            .environment(\.colorScheme, .dark)
            .contentShape(Rectangle())
            .clipped()
            .onGeometryChange(for: CGSize.self) { $0.size } action: { session.size = $0 }
            .simultaneousGesture(pan)
            .onChange(of: session.pageID) { start = nil; mapStart = nil }
            HStack(spacing: 10) {
                Button { session.zoom(false, page: page) } label: { Label("Zoom Out", systemImage: "minus.magnifyingglass") }
                    .labelStyle(.iconOnly).disabled(!hasArtwork || atMinimum)
                Button { session.fit() } label: { Text("Fit").frame(minWidth: 22) }
                    .disabled(!hasArtwork)
                Text(percent).monospacedDigit().frame(minWidth: 44)
                Button { session.zoom(true, page: page) } label: { Label("Zoom In", systemImage: "plus.magnifyingglass") }
                    .labelStyle(.iconOnly).disabled(!hasArtwork || atMaximum)
                Menu("Region") {
                    Button("Top Left") { inspect(0.25, 0.25) }
                    Button("Top Right") { inspect(0.75, 0.25) }
                    Button("Center") { inspect(0.5, 0.5) }
                    Button("Bottom Left") { inspect(0.25, 0.75) }
                    Button("Bottom Right") { inspect(0.75, 0.75) }
                }
                .fixedSize().disabled(!hasArtwork)
                Spacer(minLength: 6)
                ViewThatFits(in: .horizontal) {
                    Text(detail).fixedSize().foregroundStyle(.secondary)
                    Text("Read-only").fixedSize()
                }
                if session.pageID == nil {
                    Button("Create Page…") { creating = true }
                        .disabled(!session.layoutAvailable)
                        .help(session.layoutAvailable ? "Choose a paper size and enter Layout" : "Enable Show Layout workspace in Settings.")
                        .popover(isPresented: $creating) { createPage }
                }
            }
            .font(.callout).padding(.horizontal, 14).padding(.vertical, 9).background(.bar)
        }
        .controlSize(.small)
        .onChange(of: session.layoutAvailable) { if !session.layoutAvailable { creating = false } }
    }

    private var navigator: some View {
        Menu {
            Button { session.choose(nil) } label: {
                Label("Map review", systemImage: session.pageID == nil ? "checkmark" : "map")
            }
            Divider()
            if pages.isEmpty {
                Text(session.layoutAvailable ? "Create a page to review sheets" : "Enable Layout in Settings to review sheets")
            }
            ForEach(pages) { sheet in
                Button { session.choose(sheet.id) } label: {
                    Label("\(sheet.index + 1) · \(sheet.name)", systemImage: session.pageID == sheet.id ? "checkmark" : "doc")
                }
            }
        } label: {
            Text(subject).fontWeight(.medium).lineLimit(1)
        }
        .frame(minWidth: 106, idealWidth: 180, maxWidth: 240).layoutPriority(1)
        .accessibilityLabel("Review subject").accessibilityValue(subject)
    }

    private var createPage: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Create Page").font(.headline)
            Text("Adds a blank page and opens Layout. Your map stays in this document.")
                .fixedSize(horizontal: false, vertical: true)
            Picker("Paper", selection: $paper) {
                ForEach(LayoutPagePreset.allCases) { Text("\($0.name) · \($0.caption)").tag($0) }
            }
            Toggle("Landscape", isOn: $landscape)
            HStack {
                Button("Cancel") { creating = false }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Create Page") {
                    creating = false
                    create(paper, landscape)
                }.keyboardShortcut(.defaultAction)
            }
        }.padding(16).frame(width: 320).controlSize(.regular)
    }

    private var detail: String {
        if let page {
            return "\(model.unit.label(page.width)) × \(model.unit.label(page.height)) · \(model.unit.label(page.bleedPt)) bleed · Read-only"
        }
        if session.pageID != nil { return "Sheet unavailable · Choose a different sheet" }
        if !session.layoutAvailable { return "Show Layout in Settings for page tools" }
        return pages.isEmpty ? "Read-only · Create a page for print review" : "Map only · Choose a sheet for print review"
    }
    private var atMinimum: Bool {
        guard let page else { return session.mapCamera.zoom <= 1 }
        return (session.pageCamera.effectiveZoom(page, in: session.size) ?? 0) <= LayoutPasteboard.zoomRange.lowerBound
    }
    private var atMaximum: Bool {
        guard let page else { return session.mapCamera.zoom >= 16 }
        return (session.pageCamera.effectiveZoom(page, in: session.size) ?? 0) >= LayoutPasteboard.zoomRange.upperBound
    }
    private var percent: String {
        guard hasArtwork else { return "—" }
        if let page { return session.pageCamera.percentText(page, in: session.size) }
        return "\(Int(session.mapCamera.zoom * 100)) %"
    }

    private func inspect(_ x: Double, _ y: Double) {
        session.inspect(CGPoint(x: x, y: y), page: page)
    }

    private var pan: some Gesture {
        DragGesture(minimumDistance: 3)
            .onChanged { move in
                if let page {
                    if start == nil { start = session.pageCamera }
                    if let start {
                        session.pageCamera = start.panned(dx: move.translation.width, dy: move.translation.height,
                                                          page: page, in: session.size)
                    }
                } else if session.pageID == nil, session.mapCamera.zoom > 1 {
                    if mapStart == nil { mapStart = session.mapCamera }
                    guard let mapStart else { return }
                    let bounds = session.size
                    let scale = min((bounds.width - 56) / max(1, session.mapSize.width),
                                    (bounds.height - 56) / max(1, session.mapSize.height))
                    let width = max(1, session.mapSize.width * scale * mapStart.zoom)
                    let height = max(1, session.mapSize.height * scale * mapStart.zoom)
                    session.mapCamera = ProofMapCamera(zoom: mapStart.zoom, center: CGPoint(
                        x: mapStart.center.x - move.translation.width / width,
                        y: mapStart.center.y - move.translation.height / height))
                }
            }
            .onEnded { _ in start = nil; mapStart = nil }
    }

    @ViewBuilder private var preview: some View {
        if let page {
            let plates = session.plates
            let request = model.proofRequest(page: page, camera: session.pageCamera, plates: plates)
            let target = plates.request(request)
            ZStack {
                if !plates.enabled || request.plates != nil {
                    StudioPagePreview(engine: document.engine, request: request)
                        .id(request.sceneKey)
                } else if let failure = plates.failure {
                    ContentUnavailableView("Separations unavailable", systemImage: "printer",
                                           description: Text(failure))
                } else {
                    ProgressView("Preparing separations…")
                }
            }
            .task(id: target) { await plates.refresh(target, engine: document.engine) }
        } else if session.pageID != nil {
            ContentUnavailableView("Page unavailable", systemImage: "doc.badge.ellipsis",
                description: Text("Choose another sheet or return to the editor."))
        } else if document.state.layers.isEmpty {
            ContentUnavailableView("No layers to review", systemImage: "map",
                description: Text("Return to the editor to add data, or choose a sheet if available."))
        } else {
            StudioMapArtwork(document: document, size: session.mapSize, renderer: renderer, camera: session.mapCamera)
                .id(document.state.refreshGeneration)
                .padding(28)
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
    private struct Input: Equatable {
        let camera: ProofMapCamera
        let retry: Int
    }
    let camera: ProofMapCamera
    @State private var image: NSImage?
    @State private var rendered: ProofMapCamera?
    @State private var problem: String?
    @State private var retry = 0

    var body: some View {
        ZStack {
            if let image, rendered == camera {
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
        .task(id: Input(camera: camera, retry: retry)) {
            image = nil
            if camera.zoom != 1 {
                do { try await Task.sleep(for: .milliseconds(75)) } catch { return }
            }
            problem = nil
            let engine = document.engine, revision = engine.revision()
            let owner = engine.documentLifecycleControl()
            // render.png.render is local-only and bounded to 1024 px per side.
            let scale = 1024 / max(1, size.width, size.height)
            let w = UInt32(max(1, (size.width * scale).rounded()))
            let h = UInt32(max(1, (size.height * scale).rounded()))
            let fitted = fitViewExtent(extent: document.state.extent, width: Double(w), height: Double(h))
            let extent = camera.region(fitted)
            let result: Result<Data, Error>
            do {
                result = .success(try await renderer.render(engine: engine, width: w, height: h, extent: extent))
            } catch { result = .failure(error) }
            guard !Task.isCancelled, !owner.isClosed() else { return }
            guard revision == engine.revision(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId()
            else { problem = "The map changed while rendering."; return }
            do {
                image = NSImage(data: try result.get())
                rendered = camera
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

struct StudioPagePreview: View {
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
                if let geometry = request.pasteboard.geometry(request.page, in: size) {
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
        context.coordinator.request = request
    }
}
