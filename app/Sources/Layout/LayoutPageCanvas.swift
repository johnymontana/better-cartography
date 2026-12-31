// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// Where a page sits in the Layout canvas: fitted with its bleed inside the
/// view, less a padding, at one uniform scale so the page keeps its aspect.
/// Pure geometry, in view points, y down like the page.
struct LayoutPageGeometry: Equatable {
    /// View points per page point.
    let scale: Double
    /// The trim box.
    let trim: CGRect
    /// The trim box less the margins.
    let margins: CGRect
    /// The trim box grown by the bleed on every side.
    let bleed: CGRect

    /// `nil` when the view or the page has no area.
    static func fit(_ page: LayoutPageSummary, in size: CGSize, padding: Double = 48) -> LayoutPageGeometry? {
        let w = page.width, h = page.height, b = max(0, page.bleedPt)
        let availableW = Double(size.width) - 2 * padding, availableH = Double(size.height) - 2 * padding
        guard w > 0, h > 0, availableW > 0, availableH > 0 else { return nil }
        let scale = min(availableW / (w + 2 * b), availableH / (h + 2 * b))
        guard scale.isFinite, scale > 0 else { return nil }
        let trim = CGRect(x: (Double(size.width) - w * scale) / 2, y: (Double(size.height) - h * scale) / 2,
                          width: w * scale, height: h * scale)
        let top = page.margin(.top) * scale, right = page.margin(.right) * scale
        let bottom = page.margin(.bottom) * scale, left = page.margin(.left) * scale
        let margins = CGRect(x: trim.minX + left, y: trim.minY + top,
                             width: max(0, trim.width - left - right), height: max(0, trim.height - top - bottom))
        return LayoutPageGeometry(scale: scale, trim: trim, margins: margins,
                                  bleed: trim.insetBy(dx: -b * scale, dy: -b * scale))
    }

    /// A ruler guide's line across the trim box.
    func line(_ guide: LayoutGuide) -> (CGPoint, CGPoint) {
        switch guide.axis {
        case .vertical:
            let x = trim.minX + guide.positionPt * scale
            return (CGPoint(x: x, y: trim.minY), CGPoint(x: x, y: trim.maxY))
        case .horizontal:
            let y = trim.minY + guide.positionPt * scale
            return (CGPoint(x: trim.minX, y: y), CGPoint(x: trim.maxX, y: y))
        }
    }
}

/// The Layout workspace's center (board 18): the selected page on the
/// pasteboard, with its artwork drawn by the engine from the display list a
/// page export draws (#843, `LayoutPageArtworkView`) between the paper and
/// the margin, bleed and ruler guides. Guides are workspace chrome and never
/// output. All three layers are placed by one `LayoutPageGeometry`, so the
/// artwork stays on the guides at every zoom.
@MainActor
struct LayoutPageCanvas: View {
    @Bindable var model: LayoutWorkspaceModel
    @State private var addingCustom = false
    @State private var showingGuides = false

    /// Keep the drop in the same view coordinates as the page and its overlays.
    private func pageLayers(_ page: LayoutPageSummary, in size: CGSize) -> some View {
        let pasteboard = model.pasteboard
        return ZStack {
            Canvas { context, size in
                guard let geometry = pasteboard.geometry(page, in: size) else { return }
                Self.drawPaper(&context, geometry: geometry)
            }
            LayoutPageArtworkView(model: model, request: model.drawRequest,
                                  crosshair: model.tool == .pen || model.tool.isShape || model.terrainPlacement != nil)
            if model.guidesVisible, let geometry = pasteboard.geometry(page, in: size) {
                Canvas { context, _ in Self.drawGuides(&context, page: page, geometry: geometry) }
                    .allowsHitTesting(false)
                LayoutRulers(geometry: geometry, unit: model.unit, feedback: model.snapFeedback,
                             gridSpacingPt: model.gridEnabled ? model.gridSpacingPt : nil, drag: model.guideDrag)
            }
            // The selection's bounds, handles and live outline (#849).
            LayoutSelectionOverlay(drawing: model.activeFrameAnchorEditor == nil
                ? (pasteboard.geometry(page, in: size).map(model.overlayDrawing) ?? LayoutSelectionDrawing())
                : LayoutSelectionDrawing())
                .allowsHitTesting(false)
            if let draft = model.shapeDrag, let geometry = pasteboard.geometry(page, in: size) {
                draft.preview(in: geometry)
                    .stroke(Color.accentColor, lineWidth: 1.5)
                    .allowsHitTesting(false)
            }
            // The pen's draft path (#858).
            LayoutPenOverlay(drawing: pasteboard.geometry(page, in: size)
                .map(model.penDrawing) ?? LayoutPenDrawing())
                .allowsHitTesting(false)
            // The anchor tool's nodes and handles (#861).
            LayoutNodeOverlay(drawing: pasteboard.geometry(page, in: size)
                .map { geometry in
                    model.activeFrameAnchorEditor?.drawing(transform: geometry.viewPoint) ?? model.nodeDrawing(geometry)
                } ?? LayoutNodeDrawing())
                .allowsHitTesting(false)
        }
        .frame(width: size.width, height: size.height)
        .dropDestination(for: LayoutSymbolDrag.self, action: { (items: [LayoutSymbolDrag], point: CGPoint) -> Bool in
            guard items.count == 1, let source = items.first,
                  let geometry = pasteboard.geometry(page, in: size) else { return false }
            return model.placeSymbol(source, on: page.id, at: geometry.pagePoint(point))
        })
    }

    private func pageDescription(_ page: LayoutPageSummary) -> String {
        Self.spokenSummary(page, unit: model.unit)
            + (model.selectedScene.map { ", \($0.spokenItems)" } ?? "")
            + (model.selection.isEmpty ? "" : "; " + model.selection.spokenSummary(unit: model.unit))
            + (model.activeCrop == nil ? "" : "; cropping, drag a crop handle or press Escape to finish")
            + (model.activeFrameContents?.terrain != nil ? ", editing terrain, drag to orbit, space-drag or arrows to pan, pinch to zoom, Escape to return" :
               model.activeFrameAnchorEditor != nil ? "; editing feature anchors in this map frame" :
                (model.activeFrameContents.map { LayoutWorkspaceModel.frameContentsSpoken($0.name) } ?? ""))
    }

    var body: some View {
        VStack(spacing: 0) {
            if let session = model.returnToPrint, let check = session.check, !check.review.owner.isClosed() {
                HStack {
                    Button("Return to Preflight") { model.resumePreflight() }
                        .keyboardShortcut("j", modifiers: [.command, .option])
                        .help("Return to the reviewed finding (⌥⌘J)")
                    Text(check.finding?.message ?? "Recheck the current document.").lineLimit(1)
                    Spacer()
                    Button { model.returnToPrint = nil } label: {
                        Label("Dismiss return to Preflight", systemImage: "xmark").labelStyle(.iconOnly)
                    }.buttonStyle(.plain)
                }.controlSize(.small).padding(8).background(.bar)
            }
            if let page = model.selectedPage {
                StudioPageBar(model: model, page: page, custom: { addingCustom = true })
                Group {
                    if model.terrainPlacement != nil {
                        HStack {
                            Label("Draw terrain frame", systemImage: "mountain.2")
                            Button("Cancel") { _ = model.canvasEscape() }
                        }
                    } else if let contents = model.activeFrameContents, let frame = contents.terrain {
                        TerrainContentsBar(model: model, contents: contents, frame: frame)
                    } else if let contents = model.activeFrameContents {
                        StudioFrameBar(model: model, contents: contents).id(contents.frameID)
                    } else {
                        ViewThatFits(in: .horizontal) {
                            pageTools.fixedSize()
                            ScrollView(.horizontal) { pageTools.fixedSize() }
                        }
                    }
                }
                .padding(.horizontal, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(height: 38)
                .background(.bar).overlay(alignment: .bottom) { Divider() }
            }
            pasteboardContent
        }
    }

    private var pageTools: some View {
        HStack(spacing: 8) {
            LayoutToolPalette(model: model)
            Menu {
                Button("Add Map Frame") { model.addMapFrame() }
                Button("Insert Terrain Frame…") { model.chooseTerrainFrame() }
                    .disabled(!model.canInsertTerrain)
                Button("Add Locator Frame") { model.addLocatorFrame() }
                    .disabled(!model.canAddLocatorFrame)
                    .help("Create an overview from the first map frame on this page")
                Divider()
                let targets = model.furnitureTargets
                if targets.isEmpty {
                    Text("Add a map frame to link a legend, scale or north arrow.")
                } else {
                    Text("Link to a map frame")
                }
                ForEach(PageFurniture.allCases, id: \.self) { type in
                    Menu("Add " + type.rawValue) {
                        ForEach(targets) { frame in
                            Button(frame.title) { model.addFurniture(type, to: frame) }
                        }
                    }
                    .disabled(targets.isEmpty || !model.canAddFurniture)
                }
            } label: {
                Label("Add Frame", systemImage: "map")
            }
            .fixedSize()
            .help("Add a frame, or choose a named frame for a legend, scale bar or north arrow.")
            .controlSize(.small)
            .disabled(!model.canSwitchSheet)
            Toggle(isOn: $model.snapping) { Image(systemName: "dot.scope") }
                .toggleStyle(.button)
                .accessibilityLabel("Snap to artwork and guides")
                .help("Snap to artwork and guides (⌘;). Hold Control to suppress snapping.")
            Button { model.guidesVisible = true; showingGuides = true } label: { Image(systemName: "ruler") }
                .accessibilityLabel("Rulers and Guides").help("Rulers, guides and grid spacing")
                .popover(isPresented: $showingGuides) { LayoutGuideControls(model: model) }
            Button { model.addRectangle() } label: {
                Label("Add Rectangle", systemImage: "rectangle")
            }
            .labelStyle(.iconOnly)
            .help("Add a 50 × 30 mm rectangle at the centre of the page")
            .buttonStyle(.bordered)
        }
    }

    private var pasteboardContent: some View {
        ZStack {
            Color(nsColor: .underPageBackgroundColor).ignoresSafeArea()
            if let page = model.selectedPage {
                GeometryReader { proxy in
                    let pasteboard = model.pasteboard
                    pageLayers(page, in: proxy.size)
                    .accessibilityElement()
                    // The page's own name ("Page 1", "Poster"), never "Page Page 1".
                    .accessibilityLabel(page.name)
                    .accessibilityValue(pageDescription(page))
                    .accessibilityAddTraits(.isImage)
                    .accessibilityAction(named: "Select All Items") { if model.frameAnchorEditor == nil { model.selectAll() } }
                    .accessibilityAction(named: "Delete Selected Items") { if model.activeFrameContents == nil { _ = model.deleteSelection() } }
                    .accessibilityAction(named: "Place Image") { PlaceImage.choose(into: model) }
                    // #852: the selected frame's map contents, or back to the frame.
                    .accessibilityAction(named: Text(model.selectedTerrainItem == nil ? "Edit Map Contents" : "Edit Terrain Contents")) {
                        model.toggleFrameContents()
                    }
                    // The accessible page summary and the two editable handles are siblings.
                    .overlay {
                        if let edit = model.gradientHandles,
                           model.selection.items.count == 1, model.selection.items.first?.id == edit.itemID,
                           let geometry = pasteboard.geometry(page, in: proxy.size) {
                            ArtworkGradientOverlay(model: model, state: edit, geometry: geometry)
                        }
                    }
                    .onAppear { model.canvasSize = proxy.size; model.pruneSelection() }
                    .onChange(of: proxy.size) { _, size in model.canvasSize = size }
                    .onChange(of: model.document.state.pageGeneration) { _, _ in
                        model.pruneSelection(); model.refreshCrop(); model.refreshFrameContents()
                    }
                    .onChange(of: model.document.state.refreshGeneration) { _, _ in
                        model.refreshFrameAnchorEditing()
                        if model.activeFrameContents?.terrain != nil { model.refreshFrameContents() }
                    }
                    .onChange(of: model.document.state.selectedArtIDs) { _, _ in
                        if model.activeFrameContents == nil { model.exitFrameContents() }
                    }
                    .onChange(of: page.id) { _, _ in
                        model.cancelDrag(); model.exitCrop(); model.exitFrameContents(); model.pruneSelection()
                    }
                    .overlay(alignment: .topLeading) {
                        if let geometry = pasteboard.geometry(page, in: proxy.size) {
                            if let item = model.selectedText, model.typographyTarget()?.record.text.layout.overset == true {
                                let bounds = geometry.viewRect(item.bounds)
                                Image(systemName: "plus.square.fill").foregroundStyle(.red)
                                    .background(.white).position(x: bounds.maxX, y: bounds.maxY)
                                    .accessibilityLabel("Overset text").allowsHitTesting(false)
                            }
                            LayoutTextOverlay(model: model, page: page, geometry: geometry, canvas: proxy.size)
                        }
                    }
                    .overlay(alignment: .top) {
                        if let review = model.penReview, let draft = model.penDraft {
                            VStack(alignment: .leading, spacing: 5) {
                                Text("Path retained · \(draft.nodes.count) anchors").font(.headline)
                                if let error = model.errorMessage { Text(error).foregroundStyle(.red) }
                                if review.origin != nil, model.ownsPenPage {
                                    Text("Review the anchors against the current page and guides.")
                                }
                                HStack {
                                    if review.origin != nil, model.ownsPenPage {
                                        Button("Add Reviewed Path") { model.addReviewedPenPath() }
                                    }
                                    Button("Discard Path") { model.discardPen(); model.clearError() }
                                }
                            }
                            .padding(8).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                            .padding(.top, 28)
                        } else if let editor = model.activeFrameAnchorEditor {
                            RepresentationAnchorBar(editor: editor).padding(.top, 16)
                        }
                    }
                    .overlay(alignment: .topTrailing) {
                        VStack(alignment: .trailing) {
                            if model.terrainKey != nil { TerrainDraftBadge() }
                            LayoutProofBadge(proof: model.document.proof)
                        }
                            .padding(.trailing, 16).padding(.top, 76).allowsHitTesting(false)
                    }
                    .overlay(alignment: .bottomLeading) {
                        if let feedback = model.snapFeedback {
                            let status = feedback.status(unit: model.unit)
                            if !status.isEmpty {
                                Text(status).font(.caption.monospacedDigit())
                                    .padding(.horizontal, 8).padding(.vertical, 4)
                                    .background(.regularMaterial, in: Capsule())
                                    .padding(.leading, 30).padding(.bottom, 16)
                                    .accessibilityLabel("Snap target, " + status)
                                    .allowsHitTesting(false)
                            }
                        }
                    }
                    .overlay(alignment: .bottomTrailing) {
                        LayoutZoomControl(model: model, page: page, size: proxy.size)
                            .padding(16)
                    }
                    // The anchor tool's path bar (#861, board 07).
                    .overlay(alignment: .top) {
                        if model.tool == .anchor, model.activeFrameContents == nil { LayoutPathBar(model: model).padding(.top, 72) }
                    }
                }
            } else if let message = model.pageListError {
                ContentUnavailableView("Pages Unavailable", systemImage: "exclamationmark.triangle",
                                       description: Text(message))
            } else {
                ContentUnavailableView {
                    Label("No Pages", systemImage: "doc.richtext")
                } description: {
                    Text("Add a page to set its size, margins and bleed.")
                } actions: {
                    LayoutAddPageMenu(model: model, custom: { addingCustom = true })
                        .fixedSize()
                }
            }
        }
        .overlay(alignment: .bottomLeading) {
            if let draft = model.textDraft {
                HStack {
                    Button("Discard Text Edit") { model.dismissText(); model.focusPageCanvas?() }
                    Button("Finish Editing") {
                        if model.finishTextEditing() { model.focusPageCanvas?() }
                    }
                    if model.selectedPage?.id != draft.pageID {
                        Button("Copy Draft") {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(draft.content, forType: .string)
                        }
                    }
                }.padding(6).cartoFloatingSurface(in: RoundedRectangle(cornerRadius: 8)).padding(12)
            } else if let error = model.errorMessage, model.penReview == nil,
                      model.artworkDialog == nil, model.activeFrameContents == nil || model.activeFrameContents?.terrain != nil {
                HStack(spacing: 8) {
                    Label(error, systemImage: "exclamationmark.triangle")
                        .font(.callout).fixedSize(horizontal: false, vertical: true)
                    Button { model.clearError() } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.borderless).accessibilityLabel("Dismiss layout error")
                }
                .padding(10).frame(maxWidth: 380, alignment: .leading)
                .cartoFloatingSurface(in: RoundedRectangle(cornerRadius: 10)).padding(12)
            } else if model.pageTerrain.preparing {
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Preparing terrain…")
                }.padding(8).cartoFloatingSurface(in: Capsule()).padding(16)
            } else if let warning = model.pageTerrain.warnings.first {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .font(.callout).fixedSize(horizontal: false, vertical: true)
                    .padding(10).frame(maxWidth: 380, alignment: .leading)
                    .cartoFloatingSurface(in: RoundedRectangle(cornerRadius: 10)).padding(12)
            }
        }
        .task(id: model.plateRequest) {
            await model.document.proof.plates.refresh(model.plateRequest, engine: model.document.engine)
        }
        .task(id: model.terrainKey) {
            await model.pageTerrain.prepare(model.terrainKey, model: model)
        }
        .sheet(item: $model.terrainPicker, onDismiss: { model.focusPageCanvas?() }) { draft in
            TerrainFrameSheet(model: model, draft: draft)
        }
        .sheet(item: $model.terrainReview, onDismiss: { model.focusPageCanvas?() }) { review in
            TerrainReviewSheet(model: model, review: review)
        }
        .sheet(item: $model.lettering, onDismiss: { model.focusPageCanvas?() }) { editor in
            TerrainLetteringSheet(model: model, editor: editor)
        }
        .sheet(item: $model.artworkDialog) { LayoutArtworkSheet(model: model, dialog: $0) }
        .sheet(isPresented: $addingCustom) { LayoutCustomPageSheet(model: model) }
    }

    static func draw(_ context: inout GraphicsContext, page: LayoutPageSummary, geometry g: LayoutPageGeometry) {
        drawPaper(&context, geometry: g)
        drawGuides(&context, page: page, geometry: g)
    }

    /// The white trim box and its shadow, under the artwork.
    static func drawPaper(_ context: inout GraphicsContext, geometry g: LayoutPageGeometry) {
        context.drawLayer { layer in
            layer.addFilter(.shadow(color: .black.opacity(0.22), radius: 16, y: 5))
            layer.fill(Path(g.trim), with: .color(.white))
        }
    }

    /// The bleed, margin and ruler guides and the trim outline, over the
    /// artwork.
    static func drawGuides(_ context: inout GraphicsContext, page: LayoutPageSummary, geometry g: LayoutPageGeometry) {
        if page.bleedPt > 0 {
            context.stroke(Path(g.bleed), with: .color(.red.opacity(0.6)),
                           style: StrokeStyle(lineWidth: 0.8, dash: [5, 4]))
        }
        if g.margins != g.trim {
            context.stroke(Path(g.margins), with: .color(.blue.opacity(0.45)),
                           style: StrokeStyle(lineWidth: 0.6, dash: [3, 3]))
        }
        for guide in page.guides {
            let (a, b) = g.line(guide)
            var path = Path(); path.move(to: a); path.addLine(to: b)
            context.stroke(path, with: .color(.cyan.opacity(0.8)), lineWidth: 0.6)
        }
        context.stroke(Path(g.trim), with: .color(.black.opacity(0.18)), lineWidth: 0.5)
    }

    /// VoiceOver's value for the page: "A2 landscape, 594 × 420 mm, margins
    /// 12 mm, bleed 3 mm".
    static func spokenSummary(_ page: LayoutPageSummary, unit: LayoutLengthUnit) -> String {
        let margins = page.uniformMargin.map { "margins \(unit.label($0))" }
            ?? "margins " + LayoutMarginSide.allCases.map { "\($0.title.lowercased()) \(unit.label(page.margin($0)))" }
                .joined(separator: ", ")
        return "\(page.sizeTitle), \(page.dimensions(in: unit)), \(margins), bleed \(unit.label(page.bleedPt))"
    }
}

/// The physical-size strip at the canvas's corner: "A2 landscape · 594 × 420
/// mm · bleed 3 mm".
@MainActor
struct LayoutPageStrip: View {
    let page: LayoutPageSummary
    let unit: LayoutLengthUnit

    static func text(_ page: LayoutPageSummary, unit: LayoutLengthUnit) -> String {
        var parts = [page.sizeTitle, page.dimensions(in: unit)]
        if page.bleedPt > 0 { parts.append("bleed \(unit.label(page.bleedPt))") }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "ruler").accessibilityHidden(true)
            Text(Self.text(page, unit: unit))
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 10).padding(.vertical, 6)
        .cartoFloatingSurface(in: Capsule())
        .accessibilityElement(children: .combine)
    }
}

/// The pasteboard's zoom beside the size strip: −, the zoom shown (a click
/// fits the page), +. The View menu's Zoom In, Zoom Out and Zoom to Fit
/// (⌘+, ⌘−, ⌘0) do the same while the layout is shown.
@MainActor
struct LayoutZoomControl: View {
    let model: LayoutWorkspaceModel
    let page: LayoutPageSummary
    let size: CGSize

    var body: some View {
        HStack(spacing: 2) {
            Button { model.zoom(in: false) } label: { Image(systemName: "minus") }
                .help("Zoom Out (⌘−)").accessibilityLabel("Zoom Out")
            Button { model.fitPage() } label: {
                Text(model.pasteboard.percentText(page, in: size)).monospacedDigit().frame(minWidth: 44)
            }
            .help("Fit Page (⌘0)")
            .accessibilityLabel("Zoom")
            .accessibilityValue(model.pasteboard.percentText(page, in: size))
            .accessibilityHint("Fits the page")
            Button { model.zoom(in: true) } label: { Image(systemName: "plus") }
                .help("Zoom In (⌘+)").accessibilityLabel("Zoom In")
        }
        .buttonStyle(.borderless)
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 8).padding(.vertical, 4)
        .cartoFloatingSurface(in: Capsule())
    }
}
