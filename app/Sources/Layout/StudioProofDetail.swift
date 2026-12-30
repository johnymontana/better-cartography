// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// One device-pixel rectangle per request. The same geometry is used even
/// when only one treatment fits. Native page comparison is composite RGB.
struct StudioDetailCrop: Equatable, Sendable {
    let owner: String
    let revision: UInt64
    let operation: String
    let page: String
    let backing: Double
    let zoom: Double
    let x, y, width, height: UInt32
    let presentation: String
    var scale: Double { zoom * backing }
    var size: CGSize { CGSize(width: Double(width) / backing, height: Double(height) / backing) }

    init?(owner: String, revision: UInt64, operation: String, page: LayoutPageSummary,
          backing: Double, zoom: Double, center: CGPoint, viewport: CGSize, presentation: String) {
        let scale = backing * zoom
        guard backing.isFinite, backing > 0, (0.125...64).contains(scale),
              page.width > 0, page.height > 0, page.width * scale <= 16_777_216,
              page.height * scale <= 16_777_216, center.x.isFinite, center.y.isFinite,
              viewport.width >= 1, viewport.height >= 1 else { return nil }
        self.owner = owner
        self.revision = revision
        self.operation = operation
        self.page = page.id
        self.backing = backing
        self.zoom = zoom
        self.presentation = presentation
        func axis(_ points: Double, _ length: Double, _ center: Double) -> (UInt32, UInt32) {
            let total = ceil(points * scale)
            let span = min(2048, total, max(1, floor(length * backing)))
            let start = min(total - span, max(0, (center * scale - span * 0.5).rounded()))
            return (UInt32(start), UInt32(span))
        }
        (x, width) = axis(page.width, viewport.width, center.x)
        (y, height) = axis(page.height, viewport.height, center.y)
    }

    var midpoint: CGPoint {
        CGPoint(x: (Double(x) + Double(width) / 2) / scale,
                y: (Double(y) + Double(height) / 2) / scale)
    }

    func request(_ variant: String) -> ProofRegion {
        ProofRegion(incarnation: owner, revision: revision, operation: operation, page: page,
                    variant: variant, x: x, y: y, width: width, height: height, scale: scale)
    }
}

/// Serialize the expensive part, including across closing and reopening
/// comparisons. Cancellation can signal the native read without this actor.
private actor StudioProofRaster {
    static let shared = StudioProofRaster()
    func render(_ engine: Engine, _ request: ProofRegion, control: TerrainOperationControl) throws -> CGImage {
        try Task.checkCancellation()
        let data = try engine.proofRegion(request: request, control: control)
        try Task.checkCancellation()
        let w = Int(request.width), h = Int(request.height)
        guard data.count == w * h * 4,
              let provider = CGDataProvider(data: data as CFData),
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let result = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32,
                                   bytesPerRow: w * 4, space: space,
                                   bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                                   provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        else { throw CocoaError(.fileReadCorruptFile) }
        return result
    }
}

@MainActor @Observable
final class StudioDetailCache {
    private(set) var crop: StudioDetailCrop?
    private(set) var images: [String: CGImage] = [:]
    private(set) var problem: String?
    private var generation = UUID()

    func read(_ requested: StudioDetailCrop, variants: [String], engine: Engine) async {
        guard !Task.isCancelled else { return }
        let ticket = UUID()
        generation = ticket
        problem = nil
        let owner = engine.documentLifecycleControl()
        guard !owner.isClosed(), owner.incarnationId() == requested.owner, engine.revision() == requested.revision else {
            images.removeAll()
            crop = requested
            problem = "Return to the current comparison."
            return
        }
        if crop != requested {
            images.removeAll()
            crop = requested
        }
        do {
            try await Task.sleep(for: .milliseconds(65))
            let control = try TerrainOperationControl()
            try await withTaskCancellationHandler {
                for name in variants where images[name] == nil {
                    try Task.checkCancellation()
                    guard ticket == generation else { return }
                    let result = try await StudioProofRaster.shared.render(engine, requested.request(name), control: control)
                    try Task.checkCancellation()
                    guard ticket == generation, engine.revision() == requested.revision,
                          engine.documentLifecycleControl().incarnationId() == requested.owner,
                          !engine.documentLifecycleControl().isClosed() else { return }
                    images[name] = result
                }
            } onCancel: { control.cancel() }
        } catch {
            if ticket == generation && !Task.isCancelled { problem = error.localizedDescription }
        }
    }
}

private struct StudioRegionLoad: Equatable {
    let crop: StudioDetailCrop
    let names: [String]
}

struct StudioProofDetail: View {
    let engine: Engine
    let page: LayoutPageSummary
    let record: AgentProposalRecord
    let owner: String
    let focus: CGPoint?
    @Binding var variant: String
    @Binding var original: Bool
    @Environment(\.displayScale) private var backing
    @State private var cache = StudioDetailCache()
    @State private var center: CGPoint?
    @State private var zoom = 2.0
    @State private var flip = false
    @GestureState private var translation = CGSize.zero

    var body: some View {
        VStack(spacing: 10) {
            HStack {
                Picker("Zoom", selection: $zoom) {
                    ForEach([1.0, 2, 4, 8], id: \.self) { factor in
                        Text(factor.formatted(.percent)).tag(factor)
                    }
                }.frame(width: 135)
                Menu("Region") {
                    Button("Top Left") { center = .zero }
                    Button("Top Right") { center = CGPoint(x: page.width, y: 0) }
                    if focus != nil { Button("Reviewed Artwork") { center = nil } }
                    Button("Center") { center = CGPoint(x: page.width / 2, y: page.height / 2) }
                    Button("Bottom Left") { center = CGPoint(x: 0, y: page.height) }
                    Button("Bottom Right") { center = CGPoint(x: page.width, y: page.height) }
                }.fixedSize()
                Spacer()
                Toggle("One pane", isOn: $flip).toggleStyle(.button)
                    .help("Narrow windows always use a single registered view")
                Button("Flip") {
                    if original { original = false }
                    else { variant = variant == "A" ? "B" : "A" }
                }.help("Switch between A and B at the same position")
            }
            GeometryReader { proxy in
                let pair = !flip && proxy.size.width >= 690
                let names = pair ? (original ? ["Original", variant] : ["A", "B"]) : [original ? "Original" : variant]
                let viewport = CGSize(width: pair ? (proxy.size.width - 16) / 2 : proxy.size.width,
                                      height: proxy.size.height - 48)
                if let crop = StudioDetailCrop(owner: owner, revision: record.baseRevision,
                    operation: record.operationID, page: page, backing: backing, zoom: zoom,
                    center: center ?? focus ?? CGPoint(x: page.width / 2, y: page.height / 2),
                    viewport: viewport, presentation: "Composite RGB") {
                    VStack(spacing: 6) {
                        if let issue = cache.problem, cache.crop == crop {
                            ContentUnavailableView("Detail unavailable", systemImage: "doc.badge.ellipsis",
                                description: Text(issue))
                        } else {
                            HStack(spacing: 16) {
                                ForEach(names, id: \.self) { name in
                                    pane(name, crop: crop).frame(width: viewport.width)
                                }
                            }
                        }
                        Text("\(pair ? "Linked" : "Flip") · \(crop.presentation) · \(crop.width) × \(crop.height) px · \(backing.formatted())× display")
                            .font(.caption.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                            .help("At most 2,048 pixels per side at the requested resolution. Drag or use arrow keys to pan.")
                            .accessibilityHint("Each side is limited to 2,048 pixels. Pan to inspect more of the page.")
                    }
                    .frame(width: proxy.size.width, height: proxy.size.height)
                    .task(id: StudioRegionLoad(crop: crop, names: names)) {
                        await cache.read(crop, variants: names, engine: engine)
                    }
                } else {
                    Text("Choose a smaller zoom or enlarge this window.")
                }
            }
        }
        .padding(16)
    }

    private func move(_ crop: StudioDetailCrop, _ offset: CGSize) {
        let point = crop.midpoint
        center = CGPoint(x: min(page.width, max(0, point.x - offset.width / zoom)),
                         y: min(page.height, max(0, point.y - offset.height / zoom)))
    }

    private func pane(_ name: String, crop: StudioDetailCrop) -> some View {
        let selected = name == (original ? "Original" : variant)
        return VStack(alignment: .leading, spacing: 6) {
            Button {
                original = name == "Original"
                if !original { variant = name }
            } label: {
                Label(name, systemImage: selected ? "checkmark.circle.fill" : "circle")
            }.buttonStyle(.plain).accessibilityLabel("Detail \(name)")
                .accessibilityAddTraits(selected ? .isSelected : [])
            ZStack {
                if cache.crop == crop, let result = cache.images[name] {
                    Image(decorative: result, scale: backing)
                        .interpolation(.none)
                        .offset(translation)
                        .overlay { if selected { Rectangle().stroke(.tint, lineWidth: 2) } }
                } else {
                    ProgressView("Rendering \(name)…")
                }
            }
            .frame(width: crop.size.width, height: crop.size.height)
            .clipped()
            .contentShape(Rectangle())
            .gesture(DragGesture()
                .updating($translation) { value, state, _ in state = value.translation }
                .onEnded { move(crop, $0.translation) })
            .focusable()
            .onMoveCommand { direction in
                switch direction {
                case .left: move(crop, CGSize(width: 64, height: 0))
                case .right: move(crop, CGSize(width: -64, height: 0))
                case .up: move(crop, CGSize(width: 0, height: 64))
                case .down: move(crop, CGSize(width: 0, height: -64))
                default: break
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Page detail \(name)")
            .accessibilityValue("X \(crop.x), Y \(crop.y), \(crop.width) by \(crop.height) pixels")
            .accessibilityAction(named: "Pan left") { move(crop, CGSize(width: 64, height: 0)) }
            .accessibilityAction(named: "Pan right") { move(crop, CGSize(width: -64, height: 0)) }
            .accessibilityAction(named: "Pan up") { move(crop, CGSize(width: 0, height: 64)) }
            .accessibilityAction(named: "Pan down") { move(crop, CGSize(width: 0, height: -64)) }
        }.frame(maxHeight: .infinity)
    }
}
