// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// The main menu, built in code so there is no nib to keep in sync.
enum MainMenu {
    @MainActor
    static func build() -> NSMenu {
        let menu = NSMenu()
        menu.addItem(appMenu())
        menu.addItem(fileMenu())
        menu.addItem(editMenu())
        menu.addItem(viewMenu())
        menu.addItem(mapMenu())
        menu.addItem(layoutMenu())
        let library = NSMenu()
        library.addItem(withTitle: "Symbols…", action: #selector(MapWindowController.showSymbols(_:)), keyEquivalent: "")
        library.addItem(withTitle: "Graphic & Text Styles…", action: #selector(MapWindowController.showTextStyles(_:)), keyEquivalent: "")
        menu.addItem(item("Library", library))
        menu.addItem(windowMenu())
        menu.addItem(helpMenu())
        LayoutWorkspacePreference.updateMenu(menu)
        return menu
    }

    private static func item(_ title: String, _ submenu: NSMenu) -> NSMenuItem {
        let item = NSMenuItem()
        item.title = title
        item.submenu = submenu
        return item
    }

    @MainActor
    private static func appMenu() -> NSMenuItem {
        let m = NSMenu()
        m.addItem(withTitle: "About Better Cartography",
                  action: #selector(AppDelegate.showStudioAbout(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Settings…", action: #selector(AppDelegate.showSettings(_:)), keyEquivalent: ",")
        m.addItem(withTitle: "Models…", action: #selector(AppDelegate.showModels(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Hide Better Cartography", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        let hideOthers = m.addItem(withTitle: "Hide Others",
                                   action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
        hideOthers.keyEquivalentModifierMask = [.command, .option]
        m.addItem(withTitle: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Quit Better Cartography", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        return item("Better Cartography", m)
    }

    @MainActor
    private static func fileMenu() -> NSMenuItem {
        let m = NSMenu(title: "File")
        m.addItem(withTitle: "New Map", action: #selector(NSDocumentController.newDocument(_:)), keyEquivalent: "n")
        m.addItem(withTitle: "Open…", action: #selector(NSDocumentController.openDocument(_:)), keyEquivalent: "o")
        m.addItem(.separator())
        m.addItem(withTitle: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        m.addItem(withTitle: "Save…", action: #selector(NSDocument.save(_:)), keyEquivalent: "s")
        m.addItem(withTitle: "Save As…", action: #selector(NSDocument.saveAs(_:)), keyEquivalent: "S")
        m.addItem(withTitle: "Save As Portable…", action: #selector(MapDocument.saveAsPortable(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Duplicate", action: #selector(NSDocument.duplicate(_:)), keyEquivalent: "d")
        m.addItem(withTitle: "Revert to Saved…", action: #selector(NSDocument.revertToSaved(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Import Data…", action: #selector(MapDocument.importData(_:)), keyEquivalent: "i")
        m.addItem(withTitle: "Inspect and Import Local Data…", action: #selector(MapDocument.inspectLocalData(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Import Terrain…", action: #selector(MapDocument.importTerrain(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Generate Contours…", action: #selector(MapDocument.generateContours(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Generate Class Polygons…", action: #selector(MapDocument.generateTerrainClasses(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Add Tile Layer…", action: #selector(MapDocument.addTileLayer(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Add from URL…", action: #selector(MapDocument.addRasterURL(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Import Symbol…", action: #selector(MapDocument.importSymbol(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Import Editable SVG…", action: #selector(MapWindowController.importEditableSVG(_:)), keyEquivalent: "")
        // #874: ⇧⌘P is Place… while the Layout workspace is shown and Map ›
        // Projection… on the map; each is disabled where the other applies.
        m.addItem(withTitle: "Linked Images…", action: #selector(MapWindowController.manageLinkedImages(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Place Linked Image…", action: #selector(MapWindowController.placeLinkedImage(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Place…", action: #selector(MapWindowController.placeImage(_:)), keyEquivalent: "P")
        m.addItem(withTitle: "Export…", action: #selector(MapDocument.exportMap(_:)), keyEquivalent: "E")
        m.addItem(withTitle: "Export Geographic Data…", action: #selector(MapDocument.exportGeographicData(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Export GPX…", action: #selector(MapDocument.exportGPX(_:)), keyEquivalent: "")
        return item("File", m)
    }

    @MainActor
    private static func editMenu() -> NSMenuItem {
        let m = NSMenu(title: "Edit")
        m.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        m.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        m.addItem(.separator())
        m.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        m.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        let copySvg = m.addItem(withTitle: "Copy as SVG", action: #selector(MapDocument.copyAsSVG(_:)), keyEquivalent: "c")
        copySvg.keyEquivalentModifierMask = [.command, .option]
        m.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        let inPlace = m.addItem(withTitle: "Paste in Place", action: #selector(MapWindowController.pasteArtworkInPlace(_:)), keyEquivalent: "v")
        inPlace.keyEquivalentModifierMask = [.command, .shift]
        // `delete:` goes to the focused view: text fields delete the
        // selected text, the layer list the selected layers.
        m.addItem(withTitle: "Delete", action: #selector(NSText.delete(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        return item("Edit", m)
    }

    @MainActor
    private static func viewMenu() -> NSMenuItem {
        let m = NSMenu(title: "View")
        for mode in StudioMode.allCases {
            let item = m.addItem(withTitle: mode.title, action: #selector(MapWindowController.chooseStudioMode(_:)),
                                 keyEquivalent: mode.key)
            item.tag = mode.rawValue
        }
        m.addItem(.separator())
        m.addItem(withTitle: "Zoom to Fit", action: #selector(MapCanvasViewController.zoomToFit(_:)), keyEquivalent: "0")
        m.addItem(withTitle: "Zoom to Selection", action: #selector(MapWindowController.zoomToSelection(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Zoom In", action: #selector(MapCanvasViewController.zoomIn(_:)), keyEquivalent: "+")
        m.addItem(withTitle: "Zoom Out", action: #selector(MapCanvasViewController.zoomOut(_:)), keyEquivalent: "-")
        m.addItem(withTitle: "Go to Place…", action: #selector(MapWindowController.goToPlace(_:)), keyEquivalent: "G")
        m.addItem(.separator())
        m.addItem(withTitle: "Pan Tool", action: #selector(MapWindowController.choosePan(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Labels Tool", action: #selector(MapWindowController.toggleLabels(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Edit Anchors Tool", action: #selector(MapWindowController.chooseAnchors(_:)), keyEquivalent: "")
        let sidebar = m.addItem(withTitle: "Toggle Layers Sidebar",
                                action: #selector(MapWindowController.toggleLayersSidebar(_:)), keyEquivalent: "l")
        sidebar.keyEquivalentModifierMask = [.command, .control]
        m.addItem(withTitle: "3D Scenes", action: #selector(MapWindowController.toggleScenes(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Geoprocessing", action: #selector(MapWindowController.toggleProcessing(_:)), keyEquivalent: "")
        let catalog = m.addItem(withTitle: "Catalog", action: #selector(MapWindowController.toggleCatalog(_:)), keyEquivalent: "D")
        catalog.keyEquivalentModifierMask = [.command, .shift]
        // #841: the Layout workspace, hidden unless Settings › Show Layout
        // workspace (always on in Debug) offers it.
        let layout = m.addItem(withTitle: "Layout", action: #selector(MapWindowController.toggleLayout(_:)), keyEquivalent: "L")
        layout.keyEquivalentModifierMask = [.command, .shift]
        let table = m.addItem(withTitle: "Attribute Table",
                              action: #selector(MapWindowController.toggleAttributeTable(_:)), keyEquivalent: "t")
        table.keyEquivalentModifierMask = [.command, .option]
        m.addItem(.separator())
        m.addItem(withTitle: "Inspector", action: #selector(MapWindowController.toggleInspector(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Style", action: #selector(MapWindowController.showStyle(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Data", action: #selector(MapWindowController.showData(_:)), keyEquivalent: "")
        m.addItem(withTitle: "History", action: #selector(MapWindowController.showHistory(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Show Activity", action: #selector(MapWindowController.showActivity(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Show Assistant", action: #selector(MapWindowController.showAssistant(_:)), keyEquivalent: "")
        return item("View", m)
    }

    /// Map › Projection presets: menu title and the CRS handed to the engine.
    static let projectionPresets: [(title: String, crs: String)] = [
        ("Web Mercator", "EPSG:3857"),
        ("Equal Earth", "EPSG:8857"),
        ("WGS 84", "EPSG:4326"),
        ("Robinson", "ESRI:54030"),
    ]

    @MainActor
    private static func mapMenu() -> NSMenuItem {
        // Every item goes to `MapDocument.setProjection(_:)` through the
        // responder chain; presets carry their CRS in `representedObject`,
        // “Custom…” carries none and opens the picker on its Custom tab.
        // Projection… opens the picker (`MapDocument.chooseProjection(_:)`).
        let projection = NSMenu(title: "Projection")
        for preset in projectionPresets {
            let entry = projection.addItem(withTitle: "\(preset.title) (\(preset.crs))",
                                           action: #selector(MapDocument.setProjection(_:)), keyEquivalent: "")
            entry.representedObject = preset.crs
        }
        projection.addItem(.separator())
        projection.addItem(withTitle: "Custom…", action: #selector(MapDocument.setProjection(_:)), keyEquivalent: "")
        let m = NSMenu(title: "Map")
        m.addItem(item("Projection", projection))
        m.addItem(withTitle: "Projection…", action: #selector(MapDocument.chooseProjection(_:)), keyEquivalent: "P")
        m.addItem(withTitle: "Visibility Analysis Settings…", action: #selector(MapDocument.showVisibilitySettings(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Measurement Inspector…", action: #selector(MapDocument.showMeasurementInspector(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Thematic Classification…", action: #selector(MapDocument.showThematicInspector(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Scale Representations…", action: #selector(MapDocument.showScaleRepresentations(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Geographic Features…", action: #selector(MapDocument.showGeographicFeatures(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Ask Assistant", action: #selector(MapWindowController.askAssistant(_:)), keyEquivalent: "k")
        m.addItem(withTitle: "Apply Assistant Proposal", action: #selector(MapWindowController.applyAssistantProposal(_:)), keyEquivalent: "\r")
        m.addItem(withTitle: "Compare Before/After", action: #selector(MapWindowController.toggleAssistantComparison(_:)), keyEquivalent: "'")
        m.addItem(withTitle: "Stop Assistant", action: #selector(MapWindowController.stopAssistant(_:)), keyEquivalent: ".")
        m.addItem(withTitle: "Conversation History…", action: #selector(MapDocument.manageConversationHistory(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Layer Effects…", action: #selector(MapWindowController.editLayerEffects(_:)), keyEquivalent: "")
        return item("Map", m)
    }

    /// Layout (#847): page artwork commands, hidden with View › Layout
    /// (`LayoutWorkspacePreference.updateMenu`) and enabled on a page.
    @MainActor
    private static func layoutMenu() -> NSMenuItem {
        let m = NSMenu(title: "Layout")
        m.addItem(withTitle: "Add Map Frame", action: #selector(MapWindowController.addMapFrame(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Add Locator Frame", action: #selector(MapWindowController.addLocatorFrame(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Insert Terrain Frame…", action: #selector(MapWindowController.insertTerrainFrame(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Add Legend", action: #selector(MapWindowController.addLegend(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Add Scale Bar", action: #selector(MapWindowController.addScaleBar(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Add North Arrow", action: #selector(MapWindowController.addNorthArrow(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Edit Map Contents", action: #selector(MapWindowController.editMapContents(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Require Features…", action: #selector(MapWindowController.requireTerrainFeatures(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Review Routes…", action: #selector(MapWindowController.reviewTerrainRoutes(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Label Review…", action: #selector(MapWindowController.reviewTerrainLabels(_:)), keyEquivalent: "")
        m.addItem(withTitle: "Insert Osborne Fire Finder…", action: #selector(MapWindowController.insertFireFinder(_:)), keyEquivalent: "")
        // #855: ⇧⌘G is Go to Place… on the map, which Layout disables.
        m.addItem(.separator())
        m.addItem(withTitle: "Group", action: #selector(MapWindowController.groupLayoutItems(_:)), keyEquivalent: "g")
        m.addItem(withTitle: "Ungroup", action: #selector(MapWindowController.ungroupLayoutItems(_:)), keyEquivalent: "G")
        m.addItem(withTitle: "Transform and Align Selection…", action: #selector(MapWindowController.transformAndAlignArtwork(_:)), keyEquivalent: "")
        m.addItem(.separator()); m.addItem(withTitle: "Export…", action: #selector(MapWindowController.exportPages(_:)), keyEquivalent: "e")
        m.addItem(withTitle: "Artwork Effects…", action: #selector(MapWindowController.editArtworkEffects(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Snap to Guides and Artwork", action: #selector(MapWindowController.toggleLayoutSnapping(_:)), keyEquivalent: ";")
        return item("Layout", m)
    }

    @MainActor
    private static func windowMenu() -> NSMenuItem {
        let m = NSMenu(title: "Window")
        m.addItem(withTitle: "Welcome", action: #selector(AppDelegate.showWelcome(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Minimize", action: #selector(NSWindow.miniaturize(_:)), keyEquivalent: "m")
        m.addItem(withTitle: "Zoom", action: #selector(NSWindow.zoom(_:)), keyEquivalent: "")
        m.addItem(.separator())
        m.addItem(withTitle: "Bring All to Front", action: #selector(NSApplication.arrangeInFront(_:)), keyEquivalent: "")
        NSApp.windowsMenu = m
        return item("Window", m)
    }

    @MainActor
    private static func helpMenu() -> NSMenuItem {
        let m = NSMenu(title: "Help")
        m.addItem(withTitle: "Better Cartography Help", action: #selector(AppDelegate.showStudioHelp(_:)), keyEquivalent: "/")
        NSApp.helpMenu = m
        return item("Help", m)
    }
}
