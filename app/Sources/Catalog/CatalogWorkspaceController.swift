// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// What the map window's center and sidebar show. Not persisted: every
/// window opens on the map.
enum MapWorkspace: String, Sendable {
    case map, catalog
}

/// The Catalog workspace of one map window (#52, D4): the collections in the
/// sidebar, search/results/detail in the center and the acquisition plan in
/// the inspector. Its three hosting controllers live as long as the window,
/// so switching back and forth keeps the search, selection and plan.
@MainActor
final class CatalogWorkspaceController {
    let model: CatalogSearchModel
    let preview: CatalogCoveragePreviewModel
    /// The suggested basemap card (#361).
    let recipes: CatalogRecipeModel
    /// Compare up to three results side by side (#779).
    let compare: CatalogCompareModel
    let collections: NSViewController
    let center: NSViewController
    let plan: NSViewController
    /// The window's wrappers and toolbar button, set by MapWindowController.
    weak var sidebar: MapSidebarController?
    weak var mapCenter: MapCenterController?
    weak var addDataItem: NSToolbarItem?
    weak var addDataButton: NSButton?
    /// Whether the inspector (the acquisition plan) is requested while the
    /// catalog is shown; `nil` on the map. Never saved in MapShellPreferences.
    var inspectorRequest: Bool?
    /// The catalog opened the compact inspector overlay and closes it again.
    var openedInspectorOverlay = false

    init(document: MapDocument, client: (any CatalogEngineClient)? = nil,
         launcher: (any CatalogAcquisitionLauncher)? = nil,
         compareClient: (any CatalogCompareClient)? = nil) {
        let model = CatalogSearchModel(document: document, client: client ?? document.engine,
                                       launcher: launcher ?? EngineCatalogAcquisitionLauncher(engine: document.engine))
        let preview = CatalogCoveragePreviewModel(document: document)
        let recipes = CatalogRecipeModel(document: document, client: document.engine, launcher: document.engine)
        let compare = CatalogCompareModel(document: document, client: compareClient ?? document.engine)
        self.model = model; self.preview = preview; self.recipes = recipes; self.compare = compare
        model.interpreter = LocalModelCatalogInterpreter()
        collections = NSHostingController(rootView: CatalogCollectionsView(model: model))
        center = NSHostingController(rootView: CatalogWorkspaceView(model: model, preview: preview, recipes: recipes,
                                                                   compare: compare))
        plan = NSHostingController(rootView: CatalogPlanInspector(model: model))
        for controller in [collections, center, plan] { controller.view.setAccessibilityElement(false) }
    }

    /// The workspace is being shown: list the bundled datasets once, and
    /// catch up with document changes made while it was hidden (a hidden
    /// catalog neither searches, plans nor renders its preview).
    func activate() {
        model.isActive = true
        model.loadIndex()
        if model.page == nil { model.search() } else { model.documentChanged() }
        preview.activate(for: model.areaKind)
        model.requestSearchFocus()
    }

    /// Back on the map: stop following the document.
    func deactivate() {
        model.isActive = false
        preview.deactivate()
    }
}

/// The sidebar with its "Layers | Catalog" switch. Both children stay
/// attached; switching changes visibility only, so the layer list keeps its
/// pending rename and selection.
@MainActor
final class MapSidebarController: NSViewController {
    let layerList: NSViewController
    let catalog: NSViewController
    private(set) var workspace: MapWorkspace = .map
    private let control = NSSegmentedControl(labels: ["Layers", "Catalog"], trackingMode: .selectOne, target: nil, action: nil)
    /// The user chose a segment; the window controller switches the workspace.
    var onChoose: ((MapWorkspace) -> Void)?

    init(layerList: NSViewController, catalog: NSViewController) {
        self.layerList = layerList; self.catalog = catalog
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not used") }

    var segmentedControl: NSSegmentedControl { control }

    override func loadView() {
        let root = NSView()
        control.target = self; control.action = #selector(choose(_:))
        control.controlSize = .small
        control.selectedSegment = 0
        control.setAccessibilityLabel("Sidebar workspace")
        control.translatesAutoresizingMaskIntoConstraints = false
        let content = NSView(); content.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(control); root.addSubview(content)
        NSLayoutConstraint.activate([
            control.topAnchor.constraint(equalTo: root.safeAreaLayoutGuide.topAnchor, constant: 6),
            control.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 12),
            control.trailingAnchor.constraint(lessThanOrEqualTo: root.trailingAnchor, constant: -12),
            content.topAnchor.constraint(equalTo: control.bottomAnchor, constant: 6),
            content.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            content.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])
        for child in [layerList, catalog] {
            addChild(child)
            child.view.frame = content.bounds; child.view.autoresizingMask = [.width, .height]
            content.addSubview(child.view)
        }
        view = root
        show(workspace)
    }

    func show(_ workspace: MapWorkspace) {
        self.workspace = workspace
        loadViewIfNeeded()
        control.selectedSegment = workspace == .catalog ? 1 : 0
        layerList.view.isHidden = workspace != .map
        layerList.view.setAccessibilityHidden(workspace != .map)
        catalog.view.isHidden = workspace != .catalog
        catalog.view.setAccessibilityHidden(workspace != .catalog)
    }

    @objc private func choose(_ sender: NSSegmentedControl) {
        let chosen: MapWorkspace = sender.selectedSegment == 1 ? .catalog : .map
        if let onChoose { onChoose(chosen) } else { show(chosen) }
        // A refused switch leaves the control on the workspace still shown.
        control.selectedSegment = workspace == .catalog ? 1 : 0
    }
}

/// The window's center: the map (canvas and attribute table) or the
/// catalog. Both stay attached; the Metal canvas is hidden, never
/// reparented.
@MainActor
final class MapCenterController: NSViewController {
    let map: NSViewController
    let catalog: NSViewController
    private(set) var workspace: MapWorkspace = .map

    init(map: NSViewController, catalog: NSViewController) {
        self.map = map; self.catalog = catalog
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not used") }

    override func loadView() {
        let root = NSView()
        for child in [map, catalog] {
            addChild(child)
            child.view.frame = root.bounds; child.view.autoresizingMask = [.width, .height]
            root.addSubview(child.view)
        }
        view = root
        show(workspace)
    }

    func show(_ workspace: MapWorkspace) {
        self.workspace = workspace
        loadViewIfNeeded()
        map.view.isHidden = workspace != .map
        map.view.setAccessibilityHidden(workspace != .map)
        catalog.view.isHidden = workspace != .catalog
        catalog.view.setAccessibilityHidden(workspace != .catalog)
    }
}
