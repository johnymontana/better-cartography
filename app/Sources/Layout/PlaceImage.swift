// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import UniformTypeIdentifiers

/// File ▸ Place… (⇧⌘P, #874): choose PNG, JPEG or TIFF files in the open
/// panel and put them on the Layout workspace's selected page
/// (`LayoutWorkspaceModel.placeImages`, `art.image.add`). The open panel is
/// the file-access consent: only the files chosen there are read. The menu
/// item is enabled only while the Layout workspace shows a page; there
/// ⇧⌘P is Place…, and Map ▸ Projection… (⇧⌘P on the map) is disabled
/// (`MapDocument.validateMenuItem`).
@MainActor
enum PlaceImage {
    /// The file types the panel offers; the engine checks the bytes.
    static let contentTypes: [UTType] = [.png, .jpeg, .tiff]

    /// The open panel, then the chosen files on the selected page.
    static func choose(into model: LayoutWorkspaceModel) {
        guard model.selectedPage != nil else { NSSound.beep(); return }
        let panel = NSOpenPanel()
        panel.title = "Place Image"
        panel.message = "Embed selected PNG, JPEG or TIFF images in this document. For a file reference, use Place Linked Image."
        panel.prompt = "Place"
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = contentTypes
        guard panel.runModal() == .OK else { return }
        model.placeImages(panel.urls)
    }
}

extension MapWindowController {
    /// Enabled while the Layout workspace shows a page.
    var canPlaceImage: Bool { studio.mode != .proof && isLayoutVisible && layoutWorkspace?.model.selectedPage != nil }

    @IBAction func placeImage(_ sender: Any?) {
        guard canPlaceImage, let model = layoutWorkspace?.model else { NSSound.beep(); return }
        PlaceImage.choose(into: model)
    }
}
