// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

/// The project map rendered for the chosen area kind, off the main thread
/// through the read-only `Engine.renderMapPng` (the same bounded preview as
/// `render.png.render`; it changes nothing and sends nothing). The rendered
/// extent is the area grown, never shrunk, to the frame's aspect around its
/// centre (`Bbox::fit_aspect`), so the outline is the area's rectangle inside
/// that wider image, not the image edge. Dataset geometry is not drawn:
/// coverage is the text fact.
@MainActor @Observable
final class CatalogCoveragePreviewModel {
    struct Key: Equatable {
        let kind: CatalogAreaKind
        let extent: CatalogBbox?
        let generation: Int
        var outline: CatalogAreaOutline? = nil
    }

    nonisolated static let frame = CGSize(width: 480, height: 250)
    private(set) var image: NSImage?
    private(set) var error: String?
    /// The area's share of the rendered image's width and height (each in
    /// 0…1, centred): the outline drawn over the preview.
    private(set) var areaFraction = CGSize(width: 1, height: 1)
    /// A corridor's or polygon's rings (#778) in the rendered image, each
    /// point a fraction (0…1) of its width and height, y down; empty for a
    /// rectangle, which `areaFraction` outlines.
    private(set) var outlineRings: [[CGPoint]] = []
    @ObservationIgnored private var key: Key?
    @ObservationIgnored private let document: MapDocument
    /// Whether the catalog is shown: hidden, a pan or edit renders nothing;
    /// `activate(for:)` renders what changed meanwhile.
    @ObservationIgnored private(set) var isActive = false
    /// Renders started, for tests.
    @ObservationIgnored private(set) var renderCount = 0
    @ObservationIgnored private var rendering: Task<Void, Never>?
    @ObservationIgnored private var pending: (generation: Int, view: ViewExtent?)?
    typealias Render = @MainActor (ViewExtent?) async throws -> Data
    @ObservationIgnored private let render: Render

    func settle() async { await rendering?.value }

    func activate(for kind: CatalogAreaKind) {
        // Reopening after a failed render can try the same map again.
        if !isActive, error != nil { key = nil }
        isActive = true
        update(for: kind)
    }
    func deactivate() {
        isActive = false
        if pending != nil { pending = nil; key = nil }
    }

    init(document: MapDocument, render: Render? = nil) {
        self.document = document
        let engine = document.engine
        let width = UInt32(Self.frame.width * 2), height = UInt32(Self.frame.height * 2)
        self.render = render ?? { view in
            try await Task.detached(priority: .utility) {
                try engine.renderMapPng(width: width, height: height, extent: view)
            }.value
        }
    }

    /// Read in a view body so a document refresh re-renders the preview.
    var documentGeneration: Int { document.state.refreshGeneration }

    /// The same kind with the outline it was last given, so re-showing the
    /// catalog (`activate(for:)`) keeps a corridor's outline.
    func update(for kind: CatalogAreaKind) {
        update(for: kind, outline: lastOutline?.kind == kind ? lastOutline?.outline : nil)
    }
    @ObservationIgnored private var lastOutline: (kind: CatalogAreaKind, outline: CatalogAreaOutline)?

    /// `outline` is the plan's `area_outline` for `kind` (a corridor or a
    /// polygon, in the map CRS); the render is its extent and the rings
    /// are stroked over it. Until the plan has one nothing is outlined.
    func update(for kind: CatalogAreaKind, outline: CatalogAreaOutline?) {
        if let outline { lastOutline = (kind, outline) }
        else if lastOutline?.kind == kind { lastOutline = nil }
        // Hidden, nothing is mapped or rendered; `activate(for:)` catches up.
        guard isActive else { return }
        let engine = document.engine
        var placeError: String?
        let extent: CatalogBbox?
        switch kind {
        case .currentView(let e): extent = e
        case .place(let name, _, let b):
            // The place's lon/lat bounds in the map CRS (#56): an inspection.
            let bounds = LonLatBounds(west: b.west, south: b.south, east: b.east, north: b.north)
            switch Result(catching: { try engine.mapExtentOfLonlat(bounds: bounds) }) {
            case .success(let e?): extent = CatalogBbox(minX: e.minX, minY: e.minY, maxX: e.maxX, maxY: e.maxY)
            case .success(nil): extent = nil; placeError = "“\(name)” lies beyond the edge of the map projection"
            case .failure(let failure): extent = nil; placeError = CatalogText.message(failure)
            }
        case .typedBounds(let b) where b.west > b.east:
            extent = nil; placeError = "The bounds cross 180°; the plan says how to split them"
        case .typedBounds(let b):
            // Typed bounds map like a place: an inspection.
            let bounds = LonLatBounds(west: b.west, south: b.south, east: b.east, north: b.north)
            switch Result(catching: { try engine.mapExtentOfLonlat(bounds: bounds) }) {
            case .success(let e?): extent = CatalogBbox(minX: e.minX, minY: e.minY, maxX: e.maxX, maxY: e.maxY)
            case .success(nil): extent = nil; placeError = "The bounds lie beyond the edge of the map projection"
            case .failure(let failure): extent = nil; placeError = CatalogText.message(failure)
            }
        case .routeCorridor, .selectedPolygon:
            // Without the plan's outline (not planned yet, planned for another
            // distance, or blocked) the shape is unknown here: say so rather
            // than outline the whole map as if it were the area.
            extent = outline?.extent
            if outline == nil { placeError = Self.outlinePending }
        default: extent = nil
        }
        let shaped = outline != nil && extent != nil
        let next = Key(kind: kind, extent: extent, generation: document.state.refreshGeneration,
                       outline: shaped ? outline : nil)
        guard next != key else { return }
        // Never draw the new outline over a map rendered for a different
        // extent. An older request can still complete after returning to A
        // from B, so compare the render generation as well as its inputs.
        key = next
        renderCount += 1
        pending = nil
        image = nil
        error = placeError
        outlineRings = []
        guard placeError == nil else { return }
        if let outline, shaped {
            outlineRings = CatalogAreaChoices.project(outline, into: Self.frame).map { ring in
                ring.map { CGPoint(x: $0.x / Self.frame.width, y: $0.y / Self.frame.height) }
            }
        }
        let view = extent.map { ViewExtent(minX: $0.minX, minY: $0.minY, maxX: $0.maxX, maxY: $0.maxY) }
        let area = view ?? document.state.extent
        areaFraction = Self.fraction(areaWidth: area.maxX - area.minX, areaHeight: area.maxY - area.minY)
        // The synchronous engine call keeps its terrain allocation until it
        // returns. Keep just the latest area waiting behind that one render.
        pending = (renderCount, view)
        guard rendering == nil else { return }
        rendering = Task { [weak self, render] in
            defer { self?.rendering = nil }
            while let request = self?.pending {
                self?.pending = nil
                do {
                    let data = try await render(request.view)
                    guard self?.renderCount == request.generation else { continue }
                    guard let image = NSImage(data: data) else {
                        self?.error = "The map preview could not be displayed."
                        continue
                    }
                    image.size = Self.frame
                    self?.image = image
                } catch {
                    guard self?.renderCount == request.generation else { continue }
                    self?.error = CatalogText.message(error)
                }
            }
        }
    }
}

extension CatalogCoveragePreviewModel {
    /// Shown for a corridor or polygon until the plan outlines it.
    nonisolated static let outlinePending =
        "The outline appears when the plan is ready; a blocked area says why in the plan"

    /// The share of a `frame`-aspect image that an area of this size covers
    /// once grown to that aspect around its centre, as the engine renders it.
    nonisolated static func fraction(areaWidth: Double, areaHeight: Double, frame: CGSize = frame) -> CGSize {
        guard areaWidth.isFinite, areaHeight.isFinite, areaWidth > 0, areaHeight > 0,
              frame.width > 0, frame.height > 0 else { return CGSize(width: 1, height: 1) }
        let ratio = areaWidth / areaHeight, aspect = frame.width / frame.height
        return ratio < aspect ? CGSize(width: ratio / aspect, height: 1) : CGSize(width: 1, height: aspect / ratio)
    }
}

struct CatalogCoveragePreview: View {
    let model: CatalogCoveragePreviewModel
    let areaKind: CatalogAreaKind
    /// The plan's outline of a corridor or polygon (#778).
    var outline: CatalogAreaOutline? = nil

    var body: some View {
        ZStack {
            Rectangle().fill(Color(nsColor: .underPageBackgroundColor))
            if let image = model.image {
                Image(nsImage: image).resizable().aspectRatio(contentMode: .fit)
                    .overlay {
                        GeometryReader { geometry in
                            if model.outlineRings.isEmpty {
                                let size = CGSize(width: geometry.size.width * model.areaFraction.width,
                                                  height: geometry.size.height * model.areaFraction.height)
                                Rectangle().inset(by: 2)
                                    .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, dash: [6, 4]))
                                    .frame(width: size.width, height: size.height)
                                    .position(x: geometry.size.width / 2, y: geometry.size.height / 2)
                            } else {
                                // Board 04: the corridor's buffer, tinted and outlined.
                                let path = CatalogAreaOutlineShape(rings: model.outlineRings).path(in: CGRect(origin: .zero, size: geometry.size))
                                path.fill(Color.accentColor.opacity(0.18), style: FillStyle(eoFill: true))
                                path.stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, lineJoin: .round, dash: [6, 4]))
                            }
                        }
                    }
            } else if let error = model.error {
                Label(error, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.secondary).padding()
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .aspectRatio(480.0 / 250.0, contentMode: .fit)
        .frame(maxHeight: CatalogCoveragePreviewModel.frame.height)
        .clipShape(.rect(cornerRadius: 12))
        .overlay(alignment: .bottomLeading) {
            Text("Requested area · your map")
                .font(.caption2.weight(.medium))
                .padding(.horizontal, 8).padding(.vertical, 4)
                .background(.regularMaterial, in: .capsule)
                .padding(10)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Coverage preview")
        .accessibilityValue(model.image != nil
            ? "\(areaKind.title) of your map, outlined; not downloaded"
            : "\(areaKind.title) · \(model.error ?? "Rendering your map…")")
        .onAppear { model.update(for: areaKind, outline: outline) }
        .onChange(of: areaKind) { model.update(for: areaKind, outline: outline) }
        .onChange(of: outline) { model.update(for: areaKind, outline: outline) }
        .onChange(of: model.documentGeneration) { model.update(for: areaKind, outline: outline) }
    }
}
