// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct ArtworkGradientOverlayState {
    let itemID: String
    let handles: ArtworkAppearanceRecord.Handles
    let revision: UInt64
    let owner: DocumentLifecycleControl
}

@MainActor
struct ArtworkGradientOverlay: View {
    @Bindable var model: LayoutWorkspaceModel
    let state: ArtworkGradientOverlayState
    let geometry: LayoutPageGeometry
    @State private var moving: String?
    @State private var motion: CGSize = .zero

    var body: some View {
        if state.handles.start_pt.count == 2, state.handles.end_pt.count == 2 {
            let a = position(state.handles.start_pt, handle: "start")
            let b = position(state.handles.end_pt, handle: "end")
            ZStack(alignment: .topLeading) {
                Path { p in p.move(to: a); p.addLine(to: b) }
                    .stroke(.primary, style: StrokeStyle(lineWidth: 1, dash: [4, 3]))
                    .allowsHitTesting(false)
                handle("start", point: a, original: state.handles.start_pt)
                handle("end", point: b, original: state.handles.end_pt)
            }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }

    private func position(_ xy: [Double], handle: String) -> CGPoint {
        let delta = moving == handle ? motion : .zero
        return CGPoint(x: geometry.trim.minX + xy[0] * geometry.scale + delta.width,
                       y: geometry.trim.minY + xy[1] * geometry.scale + delta.height)
    }

    private func handle(_ name: String, point: CGPoint, original: [Double]) -> some View {
        Circle().fill(name == "start" ? Color.white : Color.black)
            .overlay(Circle().stroke(Color.accentColor, lineWidth: 2))
            .frame(width: 14, height: 14)
            .contentShape(Rectangle().inset(by: -5))
            .accessibilityElement()
            .accessibilityLabel("Gradient " + name + " handle")
            .accessibilityValue("\(original[0]), \(original[1]) page points")
            .accessibilityAction(named: "Move left one page point") { finish(name, [original[0] - 1, original[1]]) }
            .accessibilityAction(named: "Move right one page point") { finish(name, [original[0] + 1, original[1]]) }
            .accessibilityAction(named: "Move up one page point") { finish(name, [original[0], original[1] - 1]) }
            .accessibilityAction(named: "Move down one page point") { finish(name, [original[0], original[1] + 1]) }
            .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global).onChanged { drag in
                moving = name
                motion = drag.translation
            }.onEnded { drag in
                moving = nil
                motion = .zero
                let xy = [original[0] + drag.translation.width / geometry.scale,
                          original[1] + drag.translation.height / geometry.scale]
                finish(name, xy)
            })
            .position(point)
    }

    private func finish(_ handle: String, _ point: [Double]) {
        let edit: [String: Any] = ["action": "move_handle", "slot_id": state.handles.slot_id,
                                   "handle": handle, "page_pt": point]
        model.document.applyArtworkAppearanceEdit(edit, label: "Move Gradient Handle", artID: state.itemID,
                                                 revision: state.revision, owner: state.owner) { error in
            model.refuse(tableErrorMessage(error))
        }
        model.appearanceGestureGeneration += 1
    }
}
