// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Both panes, including the separation job, share a single captured
/// display list. A display or camera change requests only the visible ink.
struct StudioPrintScene: Equatable {
    let owner: String
    let revision: UInt64
    let scene: String
}

/// Both Metal presentations and the plate sampler use the same scale.
/// A retry replaces both views together, without recapturing the document.
@MainActor @Observable
final class StudioProofResolution {
    private(set) var reduced = false

    func retry() { reduced = false }

    func recover(from message: String) -> Bool {
        guard !reduced, message.contains("terrain memory budget exceeded") ||
            message.contains("terrain canvas submission allowance exhausted") else { return false }
        reduced = true
        return true
    }

    func scale(_ backing: CGFloat) -> CGFloat { reduced ? backing / 2 : backing }
}

@MainActor
struct StudioPrintCapture {
    let resolution = StudioProofResolution()
    let key: StudioPrintScene
    let page: NativeProofPage
    let original: LayoutPlateDraw
}

struct StudioPlateRegion: Equatable {
    let area: PlateWindow
    let hidden: [String]
    let overprint: Bool
    let scene: StudioPrintScene

    init?(request: LayoutPageDrawRequest, key: StudioPrintScene, view: CGSize, backing: Double,
          hidden: Set<String>, overprint: Bool) {
        guard view.width >= 1, view.height >= 1, backing > 0, backing.isFinite,
              let placement = request.pasteboard.geometry(request.page, in: view) else { return nil }
        let visible = placement.trim.intersection(CGRect(origin: .zero, size: view))
        let pixels = (view.width * backing).rounded() / view.width
        let w = ceil(visible.width * pixels), h = ceil(visible.height * pixels)
        guard !visible.isNull, (1...4096).contains(w), (1...4096).contains(h) else { return nil }
        area = PlateWindow(x: (visible.minX - placement.trim.minX) / placement.scale,
                           y: (visible.minY - placement.trim.minY) / placement.scale,
                           width: UInt32(w), height: UInt32(h), scale: placement.scale * pixels)
        self.hidden = hidden.sorted()
        self.overprint = overprint
        scene = key
    }
}

private actor StudioPlateWorker {
    static let shared = StudioPlateWorker()
    func draw(_ region: StudioPlateRegion, page: NativeProofPage, control: TerrainOperationControl) throws -> LayoutPlateDraw {
        try Task.checkCancellation()
        let image = try page.plateRegion(area: region.area, overprint: region.overprint, hidden: region.hidden, control: control)
        try Task.checkCancellation()
        return LayoutPlateDraw(canvas: image)
    }
}

struct StudioPlateDetail: View {
    let engine: Engine
    let capture: StudioPrintCapture
    let request: LayoutPageDrawRequest
    let region: StudioPlateRegion
    @State private var rendered: (StudioPlateRegion, LayoutPlateDraw)?
    @State private var problem: (StudioPlateRegion, String)?
    @State private var ticket = UUID()

    var body: some View {
        ZStack {
            if let (shown, image) = rendered, shown == region {
                StudioPagePreview(engine: engine, request: request.displaying(image), resolution: capture.resolution)
            } else if let (failed, message) = problem, failed == region {
                ContentUnavailableView("Plate unavailable", systemImage: "printer", description: Text(message))
            } else {
                ProgressView("Preparing plate detail…")
            }
        }
        .task(id: region) {
            guard !Task.isCancelled else { return }
            let id = UUID()
            ticket = id
            problem = nil
            rendered = nil
            do {
                try await Task.sleep(for: .milliseconds(100))
                let control = try TerrainOperationControl()
                let image = try await withTaskCancellationHandler {
                    try await StudioPlateWorker.shared.draw(region, page: capture.page, control: control)
                } onCancel: { control.cancel() }
                try Task.checkCancellation()
                guard ticket == id, !engine.documentLifecycleControl().isClosed(),
                      engine.revision() == region.scene.revision else { return }
                rendered = (region, image)
            } catch {
                if ticket == id && !Task.isCancelled && !capture.resolution.recover(from: error.localizedDescription) {
                    problem = (region, error.localizedDescription)
                }
            }
        }
    }
}

extension LayoutPageDrawRequest {
    func displaying(_ image: LayoutPlateDraw) -> Self {
        var copy = self
        copy.plates = image
        return copy
    }
}
