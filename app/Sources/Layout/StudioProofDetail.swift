// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// One device-pixel rectangle per request. The same geometry is used even
/// when only one treatment fits. Native page comparison is composite RGB.
struct StudioDetailCrop: Equatable, Sendable {
    let generation: UInt64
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
          backing: Double, zoom: Double, center: CGPoint, viewport: CGSize, presentation: String, sheet: ProofSheet? = nil) {
        let widthPt = sheet?.width ?? page.width, heightPt = sheet?.height ?? page.height
        generation = sheet?.generation ?? 0
        let scale = backing * zoom
        guard backing.isFinite, backing > 0, (0.125...64).contains(scale),
              widthPt > 0, heightPt > 0, widthPt * scale <= 16_777_216,
              heightPt * scale <= 16_777_216, center.x.isFinite, center.y.isFinite,
              viewport.width >= 1, viewport.height >= 1 else { return nil }
        sheetWidth = widthPt
        sheetHeight = heightPt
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
        (x, width) = axis(widthPt, viewport.width, center.x)
        (y, height) = axis(heightPt, viewport.height, center.y)
    }

    var extent: CGSize {
        CGSize(width: sheetWidth, height: sheetHeight)
    }
    private let sheetWidth: Double
    private let sheetHeight: Double

    var midpoint: CGPoint {
        CGPoint(x: (Double(x) + Double(width) / 2) / scale,
                y: (Double(y) + Double(height) / 2) / scale)
    }

    func request(_ variant: String) -> ProofRegion {
        ProofRegion(generation: generation, incarnation: owner, revision: revision, operation: operation, page: page,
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
    @ObservationIgnored private var generation = UUID()
    @ObservationIgnored private var active: TerrainOperationControl?
    private let render: @MainActor (Engine, ProofRegion, TerrainOperationControl) async throws -> CGImage

    init(render: @escaping @MainActor (Engine, ProofRegion, TerrainOperationControl) async throws -> CGImage = {
        try await StudioProofRaster.shared.render($0, $1, control: $2)
    }) {
        self.render = render
    }

    private func supersede() {
        generation = UUID()
        active?.cancel()
        active = nil
        problem = nil
    }

    func retire() {
        supersede()
        crop = nil
        images.removeAll()
    }

    func read(_ requested: StudioDetailCrop, variants: [String], engine: Engine) async {
        guard !Task.isCancelled else { return }
        supersede()
        let ticket = generation
        let owner = engine.documentLifecycleControl()
        // Only one camera, three registered planes, each at most 2,048² RGBA.
        guard !variants.isEmpty, variants.allSatisfy({ ["A", "B", "Original"].contains($0) }),
              !owner.isClosed(), owner.incarnationId() == requested.owner, engine.revision() == requested.revision else {
            images.removeAll()
            crop = requested
            problem = "Return to the current comparison."
            return
        }
        if crop != requested {
            images.removeAll()
            crop = requested
        }
        guard variants.contains(where: { images[$0] == nil }) else { return }
        do {
            try await Task.sleep(for: .milliseconds(65))
            guard ticket == generation else { return }
            let control = try TerrainOperationControl()
            active = control
            defer { if ticket == generation { active = nil } }
            try await withTaskCancellationHandler {
                for name in variants where images[name] == nil {
                    try Task.checkCancellation()
                    guard ticket == generation else { return }
                    let result = try await render(engine, requested.request(name), control)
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

struct StudioDisplayedDetail: Equatable {
    let crop: StudioDetailCrop
    let variant: String
}

private struct StudioRegionLoad: Equatable {
    let crop: StudioDetailCrop
    let names: [String]
}

/// A keyboard alternative to panning. The request is a point on the sheet,
/// not a replacement for the rendered pixel crop (which clamps at edges).
struct DetailPosition: View {
    let page: CGSize
    let map: Bool
    let show: (CGPoint) -> Void
    @State private var x: String
    @State private var y: String
    @Environment(\.dismiss) private var dismiss

    init(page: CGSize, target: CGPoint, map: Bool = false, show: @escaping (CGPoint) -> Void) {
        self.page = page
        self.map = map
        self.show = show
        _x = State(initialValue: String(Double(target.x)))
        _y = State(initialValue: String(Double(target.y)))
    }

    nonisolated static func resolve(_ x: String, _ y: String, page: CGSize) -> CGPoint? {
        func point(_ raw: String) -> Double? {
            let separator = Locale.current.decimalSeparator ?? "."
            return Double(raw.trimmingCharacters(in: .whitespacesAndNewlines)
                .replacingOccurrences(of: separator, with: "."))
        }
        guard let x = point(x), let y = point(y), x.isFinite, y.isFinite,
              x >= 0, x <= page.width, y >= 0, y <= page.height else { return nil }
        return CGPoint(x: x, y: y)
    }

    var body: some View {
        let target = Self.resolve(x, y, page: page)
        let unit = map ? "%" : "pt"
        let spokenUnit = map ? "percent" : "points"
        let invalidX = Self.resolve(x, "0", page: page) == nil
        VStack(alignment: .leading, spacing: 12) {
            Text(map ? "Inspect a Map Position" : "Inspect a Page Point").font(.headline)
            Text("From top left · \(page.width.formatted()) × \(page.height.formatted()) \(unit)")
            Grid(alignment: .leading) {
                GridRow { Text("X, \(unit)"); TextField("From left in \(spokenUnit)", text: $x).accessibilityLabel("X from left in \(spokenUnit)") }
                GridRow { Text("Y, \(unit)"); TextField("From top in \(spokenUnit)", text: $y).accessibilityLabel("Y from top in \(spokenUnit)") }
            }.monospacedDigit()
            if target == nil {
                Text("Enter \(invalidX ? "X" : "Y") between 0 and \((invalidX ? page.width : page.height).formatted()) \(unit).")
                    .foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Inspect") {
                    // AppKit can retain the default button across updates.
                    // Read the live field bindings even on a Return key event.
                    if let point = Self.resolve(x, y, page: page) { show(point); dismiss() }
                }.keyboardShortcut(.defaultAction).disabled(target == nil)
            }
        }.padding(20).frame(width: 350)
    }
}

struct StudioProofDetail: View {
    let engine: Engine
    let page: LayoutPageSummary
    let record: AgentProposalRecord
    let session: StudioProofSession
    @State private var sheet: ProofSheet?
    @State private var failure: String?
    let owner: String
    let focus: CGPoint?
    @Binding var variant: String
    @Binding var original: Bool
    @Environment(\.displayScale) private var backing
    @State private var cache = StudioDetailCache()
    @State private var center: CGPoint?
    @State private var enteringPoint = false
    @State private var announcedDetail: StudioDisplayedDetail?
    @State private var zoom = 2.0
    @State private var flip = false
    @State private var fitsPair = false
    @GestureState private var translation = CGSize.zero

    var body: some View {
        Group {
            if let sheet {
                content(sheet)
            } else if let failure {
                ContentUnavailableView("Detail unavailable", systemImage: "doc.badge.ellipsis", description: Text(failure))
            } else {
                ProgressView("Opening detail…")
            }
        }
        .task {
            do {
                sheet = try engine.proofSheet(incarnation: owner, revision: record.baseRevision,
                                              operation: record.operationID, page: page.id)
            } catch { failure = error.localizedDescription }
        }
        .onDisappear { session.displayedDetail = nil; session.endDetailDrag() }
        .onChange(of: translation == .zero) { if translation == .zero { session.endDetailDrag() } }
    }

    private func content(_ sheet: ProofSheet) -> some View {
        VStack(spacing: 10) {
            HStack {
                Picker("Zoom", selection: $zoom) {
                    ForEach([1.0, 2, 4, 8], id: \.self) { factor in
                        Text(factor.formatted(.percent)).tag(factor)
                    }
                }.frame(width: 135)
                Menu("Region") {
                    Button("Inspect a Page Point…") { enteringPoint = true }
                    Divider()
                    Button("Top Left") { center = .zero }
                    Button("Top Right") { center = CGPoint(x: sheet.width, y: 0) }
                    if focus != nil { Button("Reviewed Artwork") { center = nil } }
                    Button("Center") { center = CGPoint(x: sheet.width / 2, y: sheet.height / 2) }
                    Button("Bottom Left") { center = CGPoint(x: 0, y: sheet.height) }
                    Button("Bottom Right") { center = CGPoint(x: sheet.width, y: sheet.height) }
                }.fixedSize()
                .sheet(isPresented: $enteringPoint) {
                    DetailPosition(page: CGSize(width: sheet.width, height: sheet.height),
                        target: center ?? focus ?? CGPoint(x: sheet.width / 2, y: sheet.height / 2)) { target in
                            center = target
                            announcedDetail = nil
                        }
                }
                Spacer()
                if fitsPair {
                    Toggle("One pane", isOn: $flip).toggleStyle(.button)
                        .help("Use Flip to inspect a single detail at full width")
                }
                Button("Flip") {
                    if original { original = false }
                    else { variant = variant == "A" ? "B" : "A" }
                }.help("Switch between A and B at the same position")
            }
            if sheet.raster {
                Text("Raster content uses the reviewed samples. Map rasters use at most 2 pixels per point.")
                    .font(.caption).fixedSize(horizontal: false, vertical: true)
            }
            GeometryReader { proxy in
                let pair = !flip && proxy.size.width >= 690
                let names = pair ? (original ? ["Original", variant] : ["A", "B"]) : [original ? "Original" : variant]
                let viewport = CGSize(width: pair ? (proxy.size.width - 16) / 2 : proxy.size.width,
                                      height: proxy.size.height - 48)
                if let crop = StudioDetailCrop(owner: owner, revision: record.baseRevision,
                    operation: record.operationID, page: page, backing: backing, zoom: zoom,
                    center: center ?? focus ?? CGPoint(x: sheet.width / 2, y: sheet.height / 2),
                    viewport: viewport, presentation: "Composite RGB", sheet: sheet) {
                    let choice = original ? "Original" : variant
                    let ready = cache.crop == crop && cache.problem == nil && cache.images[choice] != nil
                    let visible = ready ? StudioDisplayedDetail(crop: crop, variant: choice) : nil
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
                    .onChange(of: visible, initial: true) {
                        session.displayedDetail = visible
                        guard let visible, visible != announcedDetail,
                              let window = NSApp.keyWindow,
                              let doc = window.windowController?.document as? MapDocument, doc.engine === engine else { return }
                        announcedDetail = visible
                        NSAccessibility.post(element: window, notification: .announcementRequested,
                            userInfo: [.announcement: "Detail \(visible.variant) ready. X \(crop.x), Y \(crop.y), \(crop.width) by \(crop.height) pixels.",
                                       .priority: NSAccessibilityPriorityLevel.medium.rawValue])
                    }
                    .onDisappear {
                        cache.retire()
                        session.displayedDetail = nil
                    }
                    .task(id: StudioRegionLoad(crop: crop, names: names)) {
                        await cache.read(crop, variants: names, engine: engine)
                    }
                } else {
                    Text("Choose a smaller zoom or enlarge this window.")
                }
            }
            .onGeometryChange(for: Bool.self) { $0.size.width >= 690 } action: { fitsPair = $0 }
        }
        .padding(16)
    }

    private func move(_ crop: StudioDetailCrop, _ offset: CGSize) {
        let point = crop.midpoint
        center = CGPoint(x: min(crop.extent.width, max(0, point.x - offset.width / zoom)),
                         y: min(crop.extent.height, max(0, point.y - offset.height / zoom)))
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
                        .offset(session.detailCancelled ? .zero : translation)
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
                .onChanged { _ in session.beginDetailDrag() }
                .onEnded {
                    if !session.detailCancelled { move(crop, $0.translation) }
                    session.endDetailDrag()
                })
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
            .accessibilityAddTraits(.isImage)
            .accessibilityLabel("Page detail \(name)")
            .accessibilityValue(cache.crop == crop && cache.images[name] != nil ? "X \(crop.x), Y \(crop.y), \(crop.width) by \(crop.height) pixels" : "Rendering")
            .accessibilityAction(named: "Pan left") { move(crop, CGSize(width: 64, height: 0)) }
            .accessibilityAction(named: "Pan right") { move(crop, CGSize(width: -64, height: 0)) }
            .accessibilityAction(named: "Pan up") { move(crop, CGSize(width: 0, height: 64)) }
            .accessibilityAction(named: "Pan down") { move(crop, CGSize(width: 0, height: -64)) }
        }.frame(maxHeight: .infinity)
    }
}
