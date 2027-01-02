// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// The frame rotates with the sheet. Type stays upright, and a drag is
/// converted back into frame points before it reaches the draft.
struct LetteringGeometry {
    let box: CGRect
    let turn: CGFloat
    let viewport: CGSize
    let scale: Double

    init(frame: LayoutFrameContents, viewport: CGSize) {
        box = frame.box
        turn = frame.boxAngle
        self.viewport = viewport
        let bounds = frame.box.applying(CGAffineTransform(rotationAngle: frame.boxAngle))
        let fit = min((viewport.width - 12) / bounds.width, (viewport.height - 12) / bounds.height)
        scale = min(LayoutPasteboard.zoomRange.upperBound, max(0.001, fit))
    }

    func view(_ point: CGPoint) -> CGPoint {
        let offset = CGPoint(x: point.x - box.width / 2, y: point.y - box.height / 2)
            .applying(CGAffineTransform(rotationAngle: turn))
        return CGPoint(x: viewport.width / 2 + scale * offset.x, y: viewport.height / 2 + scale * offset.y)
    }

    func local(_ translation: CGSize) -> CGSize {
        let v = CGPoint(x: translation.width / scale, y: translation.height / scale)
            .applying(CGAffineTransform(rotationAngle: -turn))
        return CGSize(width: v.x, height: v.y)
    }

    func board(page: LayoutPageSummary) -> LayoutPasteboard {
        LayoutPasteboard(zoom: scale, pan: CGSize(width: (page.width / 2 - box.midX) * scale,
                                                height: (page.height / 2 - box.midY) * scale))
    }
}

@MainActor
struct TerrainLetteringCanvas: View {
    let model: LayoutWorkspaceModel
    let editor: TerrainLettering
    let label: TerrainLabelReview

    var body: some View {
        GeometryReader { proxy in
            if let page = model.selectedPage, let item = model.selectedTerrainItem, let epoch = model.session(),
               let contents = LayoutFrameContents(terrain: editor.frame, item: item, items: model.pageItems, epoch: epoch),
               let key = model.terrainKey, model.pageTerrain.ready == key, !editor.stale {
                let g = LetteringGeometry(frame: contents, viewport: proxy.size)
                let request = LayoutPageDrawRequest(page: page, pasteboard: g.board(page: page),
                    generation: model.document.state.pageGeneration, mapGeneration: model.document.state.refreshGeneration,
                    terrainGeneration: model.pageTerrain.generation)
                ZStack(alignment: .topLeading) {
                    // The page is the actual display list. Only the editing
                    // controls and the unapproved proposal live above it.
                    StudioPagePreview(engine: model.document.engine, request: request)
                        .allowsHitTesting(false)
                    if !label.suppressed {
                        preview(g)
                    }
                }
                .frame(width: proxy.size.width, height: proxy.size.height)
                .coordinateSpace(name: "Frame lettering")
            } else if model.pageTerrain.preparing {
                ProgressView("Preparing frame…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Text(model.pageTerrain.warnings.first ?? "Reopen the frame to update its preview.")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }

    @ViewBuilder private func preview(_ g: LetteringGeometry) -> some View {
        let fields = editor.fields
        let bend = fields.leader && fields.elbow ? fields.bend.position : nil
        let approved = label.approved && !editor.changed
        if fields.leader, !approved, let previous = LetteringPoint.point(label.approvedAnchorPt) {
            Image(systemName: "circle.dashed").font(.system(size: 20)).foregroundStyle(.white)
                .shadow(radius: 1).position(g.view(previous))
                .accessibilityLabel("Previously approved endpoint")
        }
        if fields.leader, label.visibility == .clear, label.problem == nil,
           let target = LetteringPoint.point(label.anchorPt) {
            if !approved, let start = LetteringPoint.point(label.leaderStartPt),
               let previous = LetteringPoint.point(label.baselinePt), let baseline = fields.baseline.position {
                let origin = CGPoint(x: start.x + baseline.x - previous.x, y: start.y + baseline.y - previous.y)
                Path { path in
                    path.move(to: g.view(origin))
                    if let bend { path.addLine(to: g.view(bend)) }
                    path.addLine(to: g.view(target))
                }.stroke(.indigo, style: StrokeStyle(lineWidth: 1.5, dash: [5, 3]))
                    .shadow(color: .white, radius: 1).allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
            Circle().strokeBorder(approved ? Color.green : .indigo, lineWidth: 2.5)
                .frame(width: 12, height: 12).background(.white.opacity(0.7), in: Circle())
                .position(g.view(target))
                .accessibilityLabel(approved ? "Approved endpoint" : "Proposed endpoint")
        }
        if let baseline = fields.baseline.position {
            let point = g.view(baseline)
            let size = CGFloat(max(10, 11 * g.scale))
            let ascent = NSFont(name: "Helvetica", size: size)?.ascender ?? size
            let draft = editor.changed || label.id == nil || label.visibility != .clear || label.problem != nil
            if let bounds = label.boundsPt, bounds.count == 4,
               let source = LetteringPoint.point(label.baselinePt), fields.text == label.text {
                let center = CGPoint(x: (bounds[0] + bounds[2]) / 2 + baseline.x - source.x,
                                     y: (bounds[1] + bounds[3]) / 2 + baseline.y - source.y)
                RoundedRectangle(cornerRadius: 2).stroke(.indigo, lineWidth: 1.5)
                    .frame(width: max(8, bounds[2] - bounds[0]) * g.scale, height: max(8, bounds[3] - bounds[1]) * g.scale)
                    .contentShape(Rectangle()).gesture(move(.text, geometry: g))
                    .rotationEffect(.radians(g.turn)).position(g.view(center))
                    .accessibilityHidden(true)
            }
            Text(fields.text.isEmpty ? "Label" : fields.text)
                .font(.custom("Helvetica", fixedSize: size).weight(.medium))
                .lineLimit(1).fixedSize()
                .foregroundStyle(draft ? Color.black : .clear)
                .padding(.horizontal, 5).padding(.vertical, 4)
                .background(draft ? Color.white.opacity(0.94) : Color.clear, in: RoundedRectangle(cornerRadius: 4))
                .overlay(RoundedRectangle(cornerRadius: 4).stroke(draft ? Color.indigo : Color.clear, lineWidth: 1.5))
                .contentShape(Rectangle())
                .gesture(move(.text, geometry: g))
                .offset(x: point.x - 5, y: point.y - ascent - 4)
                .accessibilityLabel("Text position, \(fields.text)")
                .accessibilityHint("Drag here or use Text X and Y in points.")
        }
        if let bend {
            RoundedRectangle(cornerRadius: 3).fill(.white).stroke(.indigo, lineWidth: 2)
                .frame(width: 13, height: 13).padding(6).contentShape(Rectangle())
                .gesture(move(.bend, geometry: g))
                .position(g.view(bend))
                .accessibilityLabel("Leader bend")
                .accessibilityHint("Drag here or use Bend X and Y in points.")
        }
    }

    private func move(_ handle: TerrainLettering.Handle, geometry: LetteringGeometry) -> some Gesture {
        DragGesture(minimumDistance: 2, coordinateSpace: .named("Frame lettering"))
            .onChanged { value in editor.move(handle, by: geometry.local(value.translation)) }
            .onEnded { _ in editor.endMove() }
    }
}
