// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The Layout workspace in the assistant's context (#911): the page it
/// shows is the document's active page (`DocumentState.activePageID`),
/// which `HostContextSync` pushes as `active_page_id` beside the selected
/// page items, so the engine's project card can name the page, the
/// selection's kinds, locks and frames by id.
extension LayoutWorkspaceModel {
    /// Set `DocumentState.activePageID` to the page shown, or to `nil`
    /// while the window shows another workspace. Writes only on a change,
    /// so observers of the document state are not woken for nothing.
    func publishActivePage() {
        let id = isShown ? selectedPage?.id : nil
        if document.state.activePageID != id { document.state.activePageID = id }
    }
}
