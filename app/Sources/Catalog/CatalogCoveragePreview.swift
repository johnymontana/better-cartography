// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

/// The project map rendered for the chosen area kind, off the main thread
/// through the read-only `Engine.renderMapPng` (the same bounded preview as
/// `render.png.render`; it changes nothing and sends nothing). The rendered
/// extent is the area grown to the frame's aspect, so the outline is the
/// image edge. Dataset geometry is not drawn: coverage is the text fact.
@MainActor @Observable
final class CatalogCoveragePreviewModel {
    struct Key: Equatable { let kind: String; let extent: CatalogBbox?; let generation: Int }

    static let frame = CGSize(width: 480, height: 250)
    private(set) var image: NSImage?
    private(set) var error: String?
    @ObservationIgnored private var key: Key?
    @ObservationIgnored private let document: MapDocument

    init(document: MapDocument) { self.document = document }

    /// Read in a view body so a document refresh re-renders the preview.
    var documentGeneration: Int { document.state.refreshGeneration }

    func update(for kind: CatalogAreaKind) {
        let extent: CatalogBbox? = if case .currentView(let e) = kind { e } else { nil }
        let next = Key(kind: kind.name, extent: extent, generation: document.state.refreshGeneration)
        guard next != key else { return }
        key = next; error = nil
        let engine = document.engine
        let width = UInt32(Self.frame.width * 2), height = UInt32(Self.frame.height * 2)
        let view = extent.map { ViewExtent(minX: $0.minX, minY: $0.minY, maxX: $0.maxX, maxY: $0.maxY) }
        Task { [weak self] in
            let result = await Task.detached(priority: .utility) {
                Result { try engine.renderMapPng(width: width, height: height, extent: view) }
            }.value
            guard let self, self.key == next else { return }
            switch result {
            case .success(let data):
                let image = NSImage(data: data)
                image?.size = Self.frame
                self.image = image
            case .failure(let error):
                self.image = nil; self.error = CatalogText.message(error)
            }
        }
    }
}

struct CatalogCoveragePreview: View {
    let model: CatalogCoveragePreviewModel
    let areaKind: CatalogAreaKind

    var body: some View {
        ZStack {
            Rectangle().fill(Color(nsColor: .underPageBackgroundColor))
            if let image = model.image {
                Image(nsImage: image).resizable().aspectRatio(contentMode: .fit)
                    .overlay {
                        Rectangle().inset(by: 2)
                            .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                    }
            } else if let error = model.error {
                Label(error, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.secondary).padding()
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .frame(height: CatalogCoveragePreviewModel.frame.height)
        .clipShape(.rect(cornerRadius: 12))
        .overlay(alignment: .bottomLeading) {
            Text("Preview of your map · not downloaded")
                .font(.caption2.weight(.medium))
                .padding(.horizontal, 8).padding(.vertical, 4)
                .background(.regularMaterial, in: .capsule)
                .padding(10)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Coverage preview")
        .accessibilityValue("\(areaKind.title) of your map, outlined; not downloaded")
        .onAppear { model.update(for: areaKind) }
        .onChange(of: areaKind) { model.update(for: areaKind) }
        .onChange(of: model.documentGeneration) { model.update(for: areaKind) }
    }
}
