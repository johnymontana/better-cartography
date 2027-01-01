// Better Cartography — proprietary, see app/LICENSE.
import AppKit

extension MapWindowController {
    /// The responder chain can reach either the canvas controller or its
    /// window. Both use the same owner and the same state at dispatch time.
    var hasMapCommandTarget: Bool {
        guard let window, window.attachedSheet == nil, let document = inspector?.document,
              !document.engine.documentLifecycleControl().isClosed() else { return false }
        return studio.mode != .proof && !isSceneVisible && !isCatalogVisible && !isProcessingVisible && !isLayoutVisible
    }

    var allowsCanvasInput: Bool {
        hasMapCommandTarget && overlay == nil && !hasPendingTableFilter &&
            inspector?.hasPendingEdits != true && layersContext?.hasPendingFields != true &&
            inspector?.document.proposalModel.hasComparison != true
    }

    var allowsCanvasTool: Bool { allowsCanvasInput && canvas?.hasActiveCanvasGesture != true }

    var allowsViewportCommand: Bool {
        guard let window, window.attachedSheet == nil, !(window.firstResponder is NSText),
              overlay == nil, studio.mode != .proof, !isCatalogVisible, !isProcessingVisible else { return false }
        if isLayoutVisible {
            guard let page = layoutWorkspace?.model else { return false }
            return !page.hasPreflightGesture && page.textDraft == nil && !page.typographyDraftPending
                && page.guideDrag == nil && page.activeFrameAnchorEditor?.hasDrag != true
        }
        return allowsCanvasTool
    }

    func allowsProofZoom(_ step: Int) -> Bool {
        guard studio.mode == .proof, let review = studio.review,
              let window, window.attachedSheet == nil, !(window.firstResponder is NSText),
              let model = layoutWorkspace?.model, !model.document.engine.documentLifecycleControl().isClosed()
        else { return false }
        return review.canNavigate(step, model: model)
    }

    func routeProofZoom(_ step: Int) -> Bool {
        guard studio.mode == .proof else { return false }
        guard allowsProofZoom(step), let review = studio.review, let model = layoutWorkspace?.model else { return true }
        if step == 0 { review.fit() }
        else { review.zoom(step > 0, page: review.pageID.flatMap { id in model.pages.first { $0.id == id } }) }
        return true
    }

    @IBAction func zoomToSelection(_ sender: Any?) {
        guard allowsViewportCommand, !isLayoutVisible else { return }
        canvas?.zoomToSelection()
    }

    @IBAction func choosePan(_ sender: Any?) {
        guard allowsCanvasTool else { return }
        canvas?.setLabelsMode(false)
    }

    @IBAction func chooseAnchors(_ sender: Any?) {
        guard allowsCanvasTool else { return }
        canvas?.setAnchorsMode()
    }

    func validateCanvasCommand(_ item: NSMenuItem) -> Bool? {
        switch item.action {
        case #selector(choosePan(_:)):
            item.state = canvas?.labelsMode == false && canvas?.anchorsMode == false ? .on : .off
        case #selector(toggleLabels(_:)):
            item.state = canvas?.labelsMode == true ? .on : .off
        case #selector(chooseAnchors(_:)):
            item.state = canvas?.anchorsMode == true ? .on : .off
        case #selector(zoomToSelection(_:)):
            return allowsViewportCommand && !isLayoutVisible && canvas?.canZoomToSelection == true
        case #selector(zoomIn(_:)), #selector(zoomOut(_:)), #selector(zoomToFit(_:)):
            if studio.mode == .proof {
                let step = item.action == #selector(zoomIn(_:)) ? 1 : item.action == #selector(zoomOut(_:)) ? -1 : 0
                return allowsProofZoom(step)
            }
            return allowsViewportCommand
        default:
            return nil
        }
        return allowsCanvasTool
    }
}
