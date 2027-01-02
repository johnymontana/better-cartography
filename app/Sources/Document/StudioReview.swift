// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import MetalKit
import SwiftUI

/// A navigator visit is independent of the sheet parked on the Drawing Board.
/// Never use a previous visit's classification to show another sheet.
struct StudioSheetArtwork {
    struct Key: Equatable {
        let pageID: String
        let generation: Int
    }
    enum Kind { case checking, unavailable, plan, terrain }
    let key: Key
    let kind: Kind

    @MainActor init(key: Key, items: [LayoutArtItem]?) {
        self.key = key
        guard let items else { kind = .unavailable; return }
        kind = LayoutWorkspaceModel.showsTerrain(items) ? .terrain : .plan
    }

    func kind(for current: Key) -> Kind { key == current ? kind : .checking }
}

/// The parked editor remains the only owner of page selection, frame
/// contents and Undo. Proof navigation is transient to this window.
struct StudioReview: View {
    let model: LayoutWorkspaceModel
    let session: StudioProofSession
    let renderer: StudioMapRenderer
    let close: () -> Void
    let create: (LayoutPagePreset, Bool) -> Void
    @GestureState private var dragging = false
    @State private var creating = false
    @State private var positioning = false
    @State private var inspectedSheet: StudioSheetArtwork?
    @State private var paper = LayoutPagePreset.a4
    @State private var landscape = false

    private var document: MapDocument { model.document }
    private var pageError: String? { session.layoutAvailable ? model.pageListError : nil }
    private var pages: [LayoutPageSummary] { session.layoutAvailable ? model.pages : [] }
    private var page: LayoutPageSummary? { pages.first { $0.id == session.pageID } }
    private var otherSheet: StudioSheetArtwork.Key? {
        guard let page, page.id != model.selectedPage?.id else { return nil }
        return .init(pageID: page.id, generation: document.state.pageGeneration)
    }
    private var sheetKind: StudioSheetArtwork.Kind {
        if let otherSheet { return inspectedSheet?.kind(for: otherSheet) ?? .checking }
        guard let page else { return .unavailable }
        if page.itemCount > 0 && model.pageItems.isEmpty { return .unavailable }
        return LayoutWorkspaceModel.showsTerrain(model.pageItems) ? .terrain : .plan
    }
    private var terrainDraft: Bool { sheetKind == .terrain }
    private var draftReady: Bool {
        guard let key = model.terrainKey, key.page == page?.id else { return false }
        return model.pageTerrain.ready == key
    }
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
                    let current = model.selectedPage?.id == page?.id
                        ? model.pageItems.first { $0.id == frame && $0.kind == .frame } : nil
                    Label(current?.name ?? "Frame unavailable", systemImage: "viewfinder").lineLimit(1)
                        .help("Frame " + frame)
                }
                Spacer(minLength: 6)
                if let page {
                    if session.terrainProof.open {
                        Button("Back to Draft") {
                            if !session.cancelPan() { session.terrainProof.close() }
                        }.keyboardShortcut(.cancelAction)
                    } else if !session.comparing && terrainDraft {
                        Button("Prepare 300 ppi") {
                            session.endPan()
                            session.terrainProof.prepare(pageID: page.id, engine: document.engine)
                        }
                        .help("Prepare \(page.dimensions(in: .inches)) at 300 ppi in private temporary storage. Review detail without exporting.")
                    }
                    if !session.terrainProof.open {
                        if session.printReview {
                            Button("Close Print Review") {
                                if !session.cancelPan() { session.endPrintReview() }
                            }.keyboardShortcut(.cancelAction)
                        } else if session.comparing {
                            // NSWindow can remain first responder while the editor
                            // is parked. Give this visible action the cancel key.
                            Button("Close Comparison") {
                                if !session.cancelPan() { session.comparing = false }
                            }
                                .keyboardShortcut(.cancelAction)
                                .help("Return to page review. Keep the treatments for later.")
                        } else {
                            Button("Print Review") { session.printReview = true }
                                .help("Compare document colors with an output profile and inspect plates")
                            Button("Compare…") { session.comparing = true }
                                .disabled(sheetKind != .plan && !(terrainDraft && draftReady))
                                .help("Compare manual title treatments or review a staged page proposal")
                        }
                    }
                } else if model.titlePreview.hasProposal {
                    Button("Discard Title Comparison") {
                        Task { await model.titlePreview.discard() }
                    }.disabled(model.titlePreview.isBusy)
                        .help(model.titlePreview.message ?? "Discard the parked comparison without editing this map")
                }
                Text("Rev. \(document.state.revision)").monospacedDigit().foregroundStyle(.secondary)
                    .fixedSize()
            }
            .padding(.horizontal, 14).padding(.vertical, 9).background(.bar)
            if session.terrainProof.open, let page {
                StudioTerrainProofView(model: model, session: session, page: page, proof: session.terrainProof)
            } else if session.comparing, let page {
                StudioTreatments(model: model, page: page, session: session)
                    .id(page.id)
                    .overlay(alignment: .topLeading) {
                        if terrainDraft { TerrainDraftBadge().padding(14) }
                    }
            } else if session.printReview, let page {
                HStack(spacing: 0) {
                    VStack(spacing: 0) {
                        printArtwork(page)
                            .background(Color(white: 0.28))
                            .environment(\.colorScheme, .dark)
                            .contentShape(Rectangle())
                            .simultaneousGesture(pan)
                            .onChange(of: dragging) {
                                if !dragging { session.cancelPan(); session.endPan() }
                            }
                        controls
                    }
                    Divider()
                    VStack(alignment: .leading, spacing: 0) {
                        HStack {
                            Label("Print review", systemImage: "printer").font(.headline)
                            Spacer()
                            if !session.proofPair && sheetKind == .plan {
                                Button("Flip") { session.inspectDocument.toggle() }
                                    .help("Switch between document and output preview")
                            }
                        }.padding(12)
                        StudioPrintInspector(model: model, session: session)
                    }
                    .frame(width: 298).background(.bar)
                }
            } else {
                artwork
            }
        }
        .controlSize(.small)
        .task(id: otherSheet) {
            guard let key = otherSheet else { inspectedSheet = nil; return }
            let engine = document.engine
            let items = await Task.detached { () -> [LayoutArtItem]? in
                guard let json = try? engine.artList(pageId: key.pageID) else { return nil }
                return try? JSONDecoder().decode([LayoutArtItem].self, from: Data(json.utf8))
            }.value
            guard !Task.isCancelled, key == otherSheet else { return }
            inspectedSheet = StudioSheetArtwork(key: key, items: items)
        }
        .onChange(of: session.layoutAvailable) { if !session.layoutAvailable { creating = false } }
        .onChange(of: document.state.refreshGeneration) {
            if let key = session.terrainProof.key, !key.matches(document.engine) { session.terrainProof.changed() }
        }
        .onChange(of: document.state.sourceGeneration) { session.terrainProof.changed() }
        .onChange(of: page?.id) {
            if session.terrainProof.key?.page != page?.id { session.terrainProof.close() }
        }
        .onDisappear { session.terrainProof.close() }
    }

    @ViewBuilder private func draftPreview(_ page: LayoutPageSummary) -> some View {
        switch sheetKind {
        case .checking:
            ProgressView("Checking page artwork…")
        case .unavailable:
            ContentUnavailableView("Page artwork unavailable", systemImage: "doc.badge.ellipsis",
                description: Text("Choose another sheet or return to the Drawing Board."))
        case .terrain:
            if draftReady {
                let request = LayoutPageDrawRequest(page: page, pasteboard: session.pageCamera,
                    generation: document.state.pageGeneration, mapGeneration: document.state.refreshGeneration,
                    terrainGeneration: model.pageTerrain.generation)
                StudioPagePreview(engine: document.engine, request: request)
                    .id(request.sceneKey)
            } else if model.pageTerrain.preparing && model.terrainKey?.page == page.id {
                ProgressView("Preparing terrain…")
            } else {
                ContentUnavailableView("Draft preview unavailable", systemImage: "mountain.2",
                    description: Text("Open “\(page.name)” on the Drawing Board to prepare its terrain, then return to Proof Room."))
            }
        case .plan:
            EmptyView()
        }
    }

    @ViewBuilder private func printArtwork(_ page: LayoutPageSummary) -> some View {
        if sheetKind != .plan {
            // A terrain screen draft cannot be used for print capture or
            // plate review. Never substitute a captured page from a prior visit.
            VStack(alignment: .leading, spacing: 0) {
                if terrainDraft {
                    Label("Draft · Screen colors only · No separations", systemImage: "mountain.2")
                        .font(.callout.weight(.medium)).padding(.horizontal, 14).frame(height: 34)
                }
                ZStack { draftPreview(page) }
                    .frame(maxWidth: .infinity, maxHeight: .infinity).clipped()
                    .onGeometryChange(for: CGSize.self) { $0.size } action: { session.size = $0 }
            }
        } else {
            StudioSheetProof(model: model, page: page, session: session)
        }
    }

    @ViewBuilder private var artwork: some View {
        ZStack {
            Color(white: 0.28)
            preview
            if sheetKind == .plan, let problem = document.proof.problem {
                VStack {
                    Label(problem, systemImage: "exclamationmark.triangle")
                    Button("Choose a Profile…") { session.printReview = true }
                }
                .padding(12).frame(maxWidth: 360).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
            }
        }
        .environment(\.colorScheme, .dark)
        .overlay(alignment: .topTrailing) {
            if terrainDraft { TerrainDraftBadge().padding(14) }
        }
        .contentShape(Rectangle())
        .clipped()
        .onGeometryChange(for: CGSize.self) { $0.size } action: { session.size = $0 }
        .simultaneousGesture(pan)
        .onChange(of: dragging) {
            if !dragging { session.cancelPan(); session.endPan() }
        }
        controls
    }

    private var controls: some View {
        HStack(spacing: 10) {
            Button { session.zoom(false, page: page) } label: { Label("Zoom Out", systemImage: "minus.magnifyingglass") }
                .labelStyle(.iconOnly).disabled(!session.canNavigate(-1, model: model))
            Button { session.fit() } label: { Text("Fit").frame(minWidth: 22) }
                .disabled(!session.canNavigate(0, model: model))
            Text(percent).monospacedDigit().frame(minWidth: 44)
            Button { session.zoom(true, page: page) } label: { Label("Zoom In", systemImage: "plus.magnifyingglass") }
                .labelStyle(.iconOnly).disabled(!session.canNavigate(1, model: model))
            Menu("Region") {
                Button(page == nil ? "Inspect a Map Position…" : "Inspect a Page Point…") { positioning = true }
                Divider()
                Button("Top Left") { inspect(0.25, 0.25) }
                Button("Top Right") { inspect(0.75, 0.25) }
                Button("Center") { inspect(0.5, 0.5) }
                Button("Bottom Left") { inspect(0.25, 0.75) }
                Button("Bottom Right") { inspect(0.75, 0.75) }
            }
            .fixedSize().disabled(!hasArtwork)
            .sheet(isPresented: $positioning) {
                if let page {
                    let zoom = session.pageCamera.zoom ?? 1
                    let pan = session.pageCamera.pan
                    let size = CGSize(width: page.width, height: page.height)
                    let focus = CGPoint(x: min(page.width, max(0, page.width / 2 - pan.width / zoom)),
                                        y: min(page.height, max(0, page.height / 2 - pan.height / zoom)))
                    DetailPosition(page: size, target: focus) { point in
                        session.inspect(CGPoint(x: point.x / page.width, y: point.y / page.height),
                                        page: page, preserveZoom: true)
                    }
                } else {
                    let focus = session.mapCamera.center
                    DetailPosition(page: CGSize(width: 100, height: 100),
                                   target: CGPoint(x: focus.x * 100, y: focus.y * 100), map: true) { point in
                        session.inspect(CGPoint(x: point.x / 100, y: point.y / 100), page: nil, preserveZoom: true)
                    }
                }
            }
            Spacer(minLength: 6)
            ViewThatFits(in: .horizontal) {
                Text(detail).fixedSize().foregroundStyle(.secondary)
                Text(session.printReview ? "Preview" : "Read-only").fixedSize()
            }
            if session.pageID == nil && pageError == nil {
                Button("Create Page…") { creating = true }
                    .disabled(!session.layoutAvailable)
                    .help(session.layoutAvailable ? "Choose a paper size and enter Layout" : "Enable Show Layout workspace in Settings.")
                    .popover(isPresented: $creating) { createPage }
            }
        }
        .font(.callout).padding(.horizontal, 14).padding(.vertical, 9).background(.bar)
    }

    private var navigator: some View {
        Menu {
            Button { session.choose(nil) } label: {
                Label("Map review", systemImage: session.pageID == nil ? "checkmark" : "map")
            }
            Divider()
            if pageError != nil {
                Text("Pages unavailable. Reopen the document to try again.")
            } else if pages.isEmpty {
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
            return "\(model.unit.label(page.width)) × \(model.unit.label(page.height)) · \(model.unit.label(page.bleedPt)) bleed · \(session.printReview ? "Preview" : "Read-only")"
        }
        if pageError != nil { return "Pages unavailable · Reopen the document to retry" }
        if session.pageID != nil { return "Sheet unavailable · Choose a different sheet" }
        if !session.layoutAvailable { return "Show Layout in Settings for page tools" }
        return pages.isEmpty ? "Read-only · Create a page for print review" : "Map only · Choose a sheet for print review"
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
            .updating($dragging) { _, active, _ in active = true }
            .onChanged { session.pan(by: $0.translation, page: page) }
            .onEnded { _ in session.endPan() }
    }

    @ViewBuilder private var preview: some View {
        if let page, sheetKind != .plan {
            draftPreview(page)
        } else if let page {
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
                description: Text(pageError ?? "Choose another sheet or return to the editor."))
        } else if document.state.layers.isEmpty {
            ContentUnavailableView("No layers to review", systemImage: "map",
                description: Text(pageError ?? "Return to the editor to add data, or choose a sheet if available."))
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
    var resolution: StudioProofResolution? = nil
    @Environment(\.displayScale) private var backing
    @State private var problem: String?

    var body: some View {
        if let problem {
            ContentUnavailableView {
                Label("Page preview unavailable", systemImage: "doc.badge.ellipsis")
            } description: {
                Text(problem)
            } actions: {
                Button("Try Again") {
                    resolution?.retry()
                    self.problem = nil
                }
            }
        } else {
            Canvas { context, size in
                if let geometry = request.pasteboard.geometry(request.page, in: size) {
                    LayoutPageCanvas.drawPaper(&context, geometry: geometry)
                }
            }
            GeometryReader { bounds in
                let factor = resolution?.scale(backing) ?? backing
                let size = CGSize(width: max(1, (bounds.size.width * factor).rounded()),
                                  height: max(1, (bounds.size.height * factor).rounded()))
                StudioPageArtwork(engine: engine, request: request, pixels: resolution == nil ? nil : size) { message in
                    if resolution?.recover(from: message) != true { problem = message }
                }
                .accessibilityLabel("Page preview, \(request.page.name)")
            }
        }
    }
}

/// Use the existing display-list renderer without installing the editor's
/// drops, gestures, selection handles, focus callback or live pasteboard.
private struct StudioPageArtwork: NSViewRepresentable {
    let engine: Engine
    let request: LayoutPageDrawRequest

    let pixels: CGSize?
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

    static func dismantleNSView(_ view: MTKView, coordinator: LayoutPageRenderer) {
        view.delegate = nil
        coordinator.requestDisplay = nil
        coordinator.onRenderFailure = nil
    }

    func updateNSView(_ view: MTKView, context: Context) {
        if let pixels {
            view.autoResizeDrawable = false
            if view.drawableSize != pixels {
                view.drawableSize = pixels
                view.needsDisplay = true
            }
        }
        context.coordinator.request = request
    }
}
