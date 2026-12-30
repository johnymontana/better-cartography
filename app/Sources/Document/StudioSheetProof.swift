// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Preview routing is local to this proof window. The working plate mask
/// is independent of the editor; ICC preferences remain document-specific.
struct StudioSheetProof: View {
    let model: LayoutWorkspaceModel
    let page: LayoutPageSummary
    @Bindable var session: StudioProofSession

    @Environment(\.displayScale) private var backing
    @State private var failure: (StudioPrintScene, String)?
    @State private var attempt = 0

    private var engine: Engine { model.document.engine }
    private var proof: LayoutProof { model.document.proof }

    var body: some View {
        GeometryReader { proxy in
            let pair = proxy.size.width >= 680
            let size = CGSize(width: pair ? (proxy.size.width - 12) / 2 : proxy.size.width,
                              height: max(1, proxy.size.height - 34))
            let request = reviewRequest
            let key = StudioPrintScene(owner: engine.documentLifecycleControl().incarnationId(),
                revision: UInt64(clamping: model.document.state.revision), scene: request.sceneKey)
            Group {
                if let capture = session.printCapture, capture.key == key {
                    views(capture, request: request, pair: pair, size: size)
                        .id(key.scene)
                } else if let (failed, message) = failure, failed == key {
                    ContentUnavailableView {
                        Label("Proof unavailable", systemImage: "printer")
                    } description: {
                        Text(message)
                    } actions: { Button("Try Again") { attempt += 1 } }
                } else {
                    ProgressView("Capturing sheet…")
                }
            }
            .task(id: Load(key: key, attempt: attempt)) { await open(key) }
            .onChange(of: size, initial: true) { session.size = size }
            .onChange(of: pair, initial: true) {
                session.proofPair = pair
                if pair { session.inspectDocument = false }
            }
        }
    }

    private struct Load: Equatable {
        let key: StudioPrintScene
        let attempt: Int
    }

    private func open(_ key: StudioPrintScene) async {
        guard !Task.isCancelled else { return }
        session.printCapture = nil
        failure = nil
        let source = engine, pageID = page.id
        do {
            let control = try TerrainOperationControl.forPrintPreview()
            let scene = try await withTaskCancellationHandler {
                try await Task.detached(priority: .userInitiated) {
                    try source.capturePrintPage(pageId: pageID, revision: key.revision, control: control)
                }.value
            } onCancel: { control.cancel() }
            try Task.checkCancellation()
            guard source.documentLifecycleControl().incarnationId() == key.owner,
                  !source.documentLifecycleControl().isClosed(), source.revision() == key.revision else { return }
            guard session.printReview, session.pageID == pageID else { return }
            session.printCapture = StudioPrintCapture(key: key, page: scene, original: LayoutPlateDraw(canvas: scene.artwork()))
        } catch {
            if !Task.isCancelled { failure = (key, error.localizedDescription) }
        }
    }

    private func views(_ capture: StudioPrintCapture, request: LayoutPageDrawRequest,
                       pair: Bool, size: CGSize) -> some View {
        let target = session.plates.request(request)
        return HStack(spacing: 12) {
            if pair || session.inspectDocument {
                pane("Document colors", size: size) {
                    StudioPagePreview(engine: engine, request: request.documentColors.displaying(capture.original), resolution: capture.resolution)
                }
            }
            if pair || !session.inspectDocument {
                pane(outputName, size: size) {
                    if let message = proof.problem {
                        ContentUnavailableView("Proof unavailable", systemImage: "printer", description: Text(message))
                    } else if session.plates.enabled {
                        if let region = StudioPlateRegion(request: request, key: capture.key, view: size,
                            backing: capture.resolution.scale(backing),
                            hidden: session.plates.hidden, overprint: session.plates.overprint) {
                            StudioPlateDetail(engine: engine, capture: capture, request: request, region: region)
                        } else {
                            Text("Fit the sheet or reduce the window to see the plates. Each side supports up to 4,096 pixels.")
                                .padding()
                        }
                    } else {
                        StudioPagePreview(engine: engine, request: request.displaying(capture.original), resolution: capture.resolution)
                    }
                }
            }
        }
        .id(capture.resolution.reduced)
        .overlay(alignment: .bottom) {
            if capture.resolution.reduced {
                Button("Reduced preview · Retry full resolution") { capture.resolution.retry() }
                    .controlSize(.small)
                    .help("Both previews share a lower resolution. Export resolution is unchanged.")
                    .padding(.bottom, 4)
            }
        }
        .task(id: target) { await session.plates.refresh(target, engine: engine, capture: capture.page) }
    }

    private var reviewRequest: LayoutPageDrawRequest {
        var result = model.proofRequest(page: page, camera: session.pageCamera, plates: session.plates)
        result.vision = session.vision
        return result
    }

    private var outputName: String {
        if proof.problem != nil { return "Proof unavailable" }
        var parts = [proof.name.map { "Proof · " + $0 } ?? "Soft proof off"]
        if session.plates.overprint { parts.append("Overprint") }
        if !session.plates.hidden.isEmpty { parts.append("\(session.plates.hidden.count) plates hidden") }
        if session.vision != .normal { parts.append(session.vision.rawValue) }
        return parts.joined(separator: " · ")
    }

    private func pane<Content: View>(_ name: String, size: CGSize, @ViewBuilder source: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(name).lineLimit(1).truncationMode(.middle).font(.callout.weight(.medium))
                .padding(.horizontal, 16).frame(height: 34).help(name)
            ZStack { source() }.frame(width: size.width, height: size.height).clipped()
        }
    }
}

extension LayoutPageDrawRequest {
    var documentColors: Self {
        var unproofed = self
        unproofed.proof = nil
        unproofed.plates = nil
        unproofed.vision = .normal
        return unproofed
    }
}
