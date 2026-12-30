// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Zoom and pan reuse the plate data. Edits, including live frame changes,
/// must never put the previous page's separations back onto the canvas.
struct LayoutPlateRequest: Equatable, Sendable {
    let scene: String
    let pageID: String
    let overprint: Bool
    let hidden: Set<String>
}

struct LayoutPlateDraw: Equatable {
    let canvas: NativePlateCanvas
    static func == (lhs: Self, rhs: Self) -> Bool { lhs.canvas === rhs.canvas }
}

@MainActor @Observable
final class LayoutSeparations {
    var visible = false
    var overprint = false
    var hidden = Set<String>()
    private(set) var info: [NativeInkPlate] = []
    private(set) var warnings: [String] = []
    private(set) var failure: String?
    private(set) var loading = false
    private var result: LayoutPlateRequest?
    private var draw: LayoutPlateDraw?
    @ObservationIgnored private var planes: NativeSeparations?

    var enabled: Bool { overprint || !hidden.isEmpty }

    func isolate(_ id: String) {
        guard info.contains(where: { $0.id == id }) else { return }
        hidden = Set(info.map(\.id)).subtracting([id])
    }

    func request(_ page: LayoutPageDrawRequest) -> LayoutPlateRequest? {
        guard visible || enabled else { return nil }
        return LayoutPlateRequest(scene: page.sceneKey, pageID: page.page.id, overprint: overprint, hidden: hidden)
    }

    func display(_ request: LayoutPlateRequest?) -> LayoutPlateDraw? {
        guard enabled, let request, request == result else { return nil }
        return draw
    }

    func refresh(_ request: LayoutPlateRequest?, engine: Engine, capture: NativeProofPage? = nil) async {
        guard !Task.isCancelled else { return }
        let previous = result
        let cache = planes
        result = nil
        failure = nil
        draw = nil
        planes = nil
        warnings = []
        info = []
        loading = request != nil
        guard let request else { return }
        do {
            // Coalesce rapid edits before capturing the immutable scene.
            try await Task.sleep(for: .milliseconds(125))
            let set: NativeSeparations
            if let cache, previous?.scene == request.scene, previous?.overprint == request.overprint {
                set = cache
            } else {
                let control = try TerrainOperationControl.forPrintPreview()
                set = try await withTaskCancellationHandler {
                    try await Task.detached(priority: .userInitiated) {
                        try Task.checkCancellation()
                        if let capture { return try capture.separations(overprint: request.overprint) }
                        return try engine.pageSeparations(pageId: request.pageID, overprint: request.overprint, control: control)
                    }.value
                } onCancel: { control.cancel() }
            }
            try Task.checkCancellation()
            if capture == nil && (request.overprint || !request.hidden.isEmpty) {
                let preview = await Task.detached(priority: .userInitiated) {
                    set.preview(hidden: request.hidden.sorted())
                }.value
                try Task.checkCancellation()
                draw = LayoutPlateDraw(canvas: preview)
            }
            planes = set
            info = set.plates()
            warnings = set.warnings()
            result = request
        } catch {
            guard !Task.isCancelled else { return }
            failure = "Plate preview unavailable. " + String(describing: error)
        }
        loading = false
    }
}

@MainActor
struct LayoutSeparationsInspector: View {
    @Bindable var plates: LayoutSeparations

    // Conventional plate identifiers. A spot's alternate ink cannot be
    // inferred from its name, so use the spot symbol without guessing.
    @ViewBuilder private func marker(_ plate: NativeInkPlate) -> some View {
        let color: Color? = switch plate.id {
        case "process:Cyan": .cyan
        case "process:Magenta": Color(nsColor: .magenta)
        case "process:Yellow": .yellow
        case "process:Black": .black
        default: nil
        }
        if !plate.spot, let color {
            RoundedRectangle(cornerRadius: 2).fill(color)
                .overlay { RoundedRectangle(cornerRadius: 2).stroke(.secondary, lineWidth: 0.5) }
        } else {
            Image(systemName: "circle.inset.filled").foregroundStyle(.secondary)
        }
    }

    var body: some View {
        Section("Separations") {
            Toggle("Overprint preview", isOn: $plates.overprint)
            if plates.loading {
                ProgressView("Preparing plates…").controlSize(.small)
            }
            ForEach(plates.info, id: \.id) { plate in
                let hidden = plates.hidden.contains(plate.id)
                HStack {
                    marker(plate).frame(width: 10, height: 10).accessibilityHidden(true)
                    Text(plate.name + (plate.spot ? " (spot)" : ""))
                    Spacer()
                    Text(plate.coverage, format: .percent.precision(.fractionLength(1)))
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    Button("Solo") { plates.isolate(plate.id) }
                        .buttonStyle(.borderless)
                        .accessibilityLabel("Isolate " + plate.name)
                        .help("Show only " + plate.name)
                    Button {
                        if hidden { plates.hidden.remove(plate.id) }
                        else { plates.hidden.insert(plate.id) }
                    } label: {
                        Image(systemName: hidden ? "eye.slash" : "eye")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel((hidden ? "Show " : "Hide ") + plate.name)
                }
            }
            if plates.enabled {
                Button("Restore composite") { plates.overprint = false; plates.hidden = [] }
            }
            if let failure = plates.failure { Text(failure).foregroundStyle(.red) }
            ForEach(plates.warnings, id: \.self) { warning in
                Label(warning, systemImage: "exclamationmark.triangle").font(.callout)
            }
            Text("Average ink over the page. This screen preview approximates RGB artwork and omits trapping and halftones. Hidden plates still export.")
                .font(.caption).foregroundStyle(.secondary)
        }
        .onAppear { plates.visible = true }
        .onDisappear { plates.visible = false }
    }
}
