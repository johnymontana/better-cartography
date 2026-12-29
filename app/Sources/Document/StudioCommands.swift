// Better Cartography — proprietary, see app/LICENSE.
import AppKit

extension MapWindowController {
    /// The responder chain can reach either the canvas controller or its
    /// window. Both use the same owner and the same state at dispatch time.
    var hasMapCommandTarget: Bool {
        guard let window, window.attachedSheet == nil, let document = inspector?.document,
              !document.engine.documentLifecycleControl().isClosed() else { return false }
        return studio.mode != .proof && !isCatalogVisible && !isProcessingVisible && !isLayoutVisible
    }

    var allowsCanvasTool: Bool {
        hasMapCommandTarget && overlay == nil && !hasPendingTableFilter &&
            inspector?.hasPendingEdits != true && layersContext?.hasPendingFields != true &&
            canvas?.hasActiveCanvasGesture != true && inspector?.document.proposalModel.hasComparison != true
    }

    var allowsViewportCommand: Bool {
        guard let window, window.attachedSheet == nil, !(window.firstResponder is NSText),
              overlay == nil, studio.mode != .proof, !isCatalogVisible, !isProcessingVisible else { return false }
        if isLayoutVisible { return layoutWorkspace?.model.hasPreflightGesture == false && layoutWorkspace?.model.textDraft == nil }
        return hasMapCommandTarget && canvas?.hasActiveCanvasGesture != true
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
        case #selector(zoomIn(_:)), #selector(zoomOut(_:)), #selector(zoomToFit(_:)):
            return allowsViewportCommand
        default:
            return nil
        }
        return allowsCanvasTool
    }
}
