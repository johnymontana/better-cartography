// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Preview routing is local to this proof window. The working plate mask
/// is independent of the editor; ICC preferences remain document-specific.
struct StudioSheetProof: View {
    let model: LayoutWorkspaceModel
    let page: LayoutPageSummary
    @Bindable var session: StudioProofSession

    private var engine: Engine { model.document.engine }
    private var proof: LayoutProof { model.document.proof }

    var body: some View {
        GeometryReader { proxy in
            let pair = proxy.size.width >= 680
            let size = CGSize(width: pair ? (proxy.size.width - 12) / 2 : proxy.size.width,
                              height: max(1, proxy.size.height - 34))
            let request = reviewRequest
            let target = session.plates.request(request)
            HStack(spacing: 12) {
                if pair || session.inspectDocument {
                    pane("Document colors", size: size) {
                        StudioPagePreview(engine: engine, request: request.documentColors)
                            .id(request.sceneKey)
                    }
                }
                if pair || !session.inspectDocument {
                    pane(outputName, size: size) {
                        if let message = proof.problem {
                            ContentUnavailableView("Proof unavailable", systemImage: "printer", description: Text(message))
                        } else if session.plates.enabled && request.plates == nil {
                            if let failure = session.plates.failure {
                                ContentUnavailableView("Separations unavailable", systemImage: "printer", description: Text(failure))
                            } else {
                                ProgressView("Preparing separations…")
                            }
                        } else {
                            StudioPagePreview(engine: engine, request: request)
                                .id(request.sceneKey)
                        }
                    }
                }
            }
            .task(id: target) { await session.plates.refresh(target, engine: engine) }
            .onChange(of: size, initial: true) { session.size = size }
            .onChange(of: pair, initial: true) {
                session.proofPair = pair
                if pair { session.inspectDocument = false }
            }
        }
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
