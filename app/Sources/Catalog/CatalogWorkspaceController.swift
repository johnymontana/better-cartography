// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// What the map window's center and sidebar show. Not persisted: every
/// window opens on the map. `layout` is offered only while
/// `LayoutWorkspacePreference` allows it (#841, D-7).
enum MapWorkspace: String, Sendable {
    case map, catalog, layout, processing, scenes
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
        recipes.inventory.refresh(model.document)
        recipes.refresh(area: model.areaKind)
        model.loadIndex()
        if model.page == nil { model.search() } else { model.documentChanged() }
        if let plan = recipes.plan, plan.area.frozenAtRevision != model.document.engine.revision() {
            recipes.refresh(area: model.areaKind)
        }
        preview.activate(for: model.areaKind)
        model.requestSearchFocus()
    }

    /// Back on the map: stop following the document.
    func deactivate() {
        model.isActive = false
        model.acs.cancel()
        preview.deactivate()
    }
}

/// The sidebar with its "Layers | Catalog | Layout" switch (Layout only
/// while the preference offers it, #841). Every child stays attached;
/// switching changes visibility only, so the layer list keeps its pending
/// rename and selection.
@MainActor
final class MapSidebarController: NSViewController {
    let layerList: NSViewController
    let catalog: NSViewController
    /// The Layout workspace's pages (#841).
    let layout: NSViewController?
    let processing: NSViewController?
    private(set) var workspace: MapWorkspace = .map
    /// Whether the Layout segment is offered.
    private(set) var layoutAvailable: Bool
    private let control = NSSegmentedControl(labels: ["Layers", "Catalog"], trackingMode: .selectOne, target: nil, action: nil)
    /// The user chose a segment; the window controller switches the workspace.
    var onChoose: ((MapWorkspace) -> Void)?

    init(layerList: NSViewController, catalog: NSViewController, layout: NSViewController? = nil,
         layoutAvailable: Bool = false, processing: NSViewController? = nil) {
        self.processing = processing
        self.layerList = layerList; self.catalog = catalog; self.layout = layout
        self.layoutAvailable = layoutAvailable && layout != nil
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not used") }

    var segmentedControl: NSSegmentedControl { control }
    /// The workspaces the control offers, in segment order.
    var segments: [MapWorkspace] {
        var items: [MapWorkspace] = [.map, .catalog]
        if layoutAvailable { items.append(.layout) }
        if processing != nil { items.append(.processing) }
        return items
    }

    override func loadView() {
        let root = NSView()
        control.target = self; control.action = #selector(choose(_:))
        control.controlSize = .small
        configureSegments()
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
        for child in [layerList, catalog] + [layout, processing].compactMap({ $0 }) {
            addChild(child)
            child.view.frame = content.bounds; child.view.autoresizingMask = [.width, .height]
            content.addSubview(child.view)
        }
        view = root
        show(workspace)
    }

    /// Offer or withdraw the Layout segment. The window controller leaves
    /// the Layout workspace before withdrawing it.
    func setLayoutAvailable(_ available: Bool) {
        let available = available && layout != nil
        guard available != layoutAvailable else { return }
        layoutAvailable = available
        guard isViewLoaded else { return }
        configureSegments()
        show(workspace == .layout && !available ? .map : workspace)
    }

    private func configureSegments() {
        let labels = segments.map { space in
            switch space {
            case .map: "Layers"
            case .catalog: "Catalog"
            case .layout: "Layout"
            case .processing: "Tools"
            case .scenes: "3D Scenes"
            }
        }
        control.segmentCount = labels.count
        for (index, label) in labels.enumerated() {
            control.setLabel(label, forSegment: index)
            control.setWidth(0, forSegment: index)
            control.setToolTip(segments[index] == .processing ? "Geoprocessing" : label, forSegment: index)
        }
    }

    func show(_ workspace: MapWorkspace) {
        self.workspace = workspace
        loadViewIfNeeded()
        control.selectedSegment = segments.firstIndex(of: workspace) ?? 0
        layerList.view.isHidden = workspace != .map
        layerList.view.setAccessibilityHidden(workspace != .map)
        catalog.view.isHidden = workspace != .catalog
        catalog.view.setAccessibilityHidden(workspace != .catalog)
        layout?.view.isHidden = workspace != .layout
        layout?.view.setAccessibilityHidden(workspace != .layout)
        processing?.view.isHidden = workspace != .processing
        processing?.view.setAccessibilityHidden(workspace != .processing)
    }

    @objc private func choose(_ sender: NSSegmentedControl) {
        let chosen = segments.indices.contains(sender.selectedSegment) ? segments[sender.selectedSegment] : .map
        if let onChoose { onChoose(chosen) } else { show(chosen) }
        // A refused switch leaves the control on the workspace still shown.
        control.selectedSegment = segments.firstIndex(of: workspace) ?? 0
    }
}

/// The window's center: the map (canvas and attribute table), the catalog
/// or the layout's page (#841). All stay attached; the Metal canvas is
/// hidden, never reparented.
@MainActor
final class MapCenterController: NSViewController {
    private(set) var review: NSViewController?
    let map: NSViewController
    let catalog: NSViewController
    let layout: NSViewController?
    let processing: NSViewController?
    private(set) var workspace: MapWorkspace = .map

    let scenes: NSViewController?

    init(map: NSViewController, catalog: NSViewController, layout: NSViewController? = nil,
         processing: NSViewController? = nil, scenes: NSViewController? = nil) {
        self.scenes = scenes
        self.processing = processing
        self.map = map; self.catalog = catalog; self.layout = layout
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not used") }

    override func loadView() {
        let root = NSView()
        for child in [map, catalog] + [layout, processing, scenes].compactMap({ $0 }) {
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
        for (space, child) in [(MapWorkspace.map, map), (.catalog, catalog), (.layout, layout), (.processing, processing), (.scenes, scenes)] {
            let hidden = review != nil || workspace != space
            child?.view.isHidden = hidden
            child?.view.setAccessibilityHidden(hidden)
        }
    }

    /// Leave the editor mounted behind a read-only review. Retire the
    /// review and its render task when the editor returns.
    func showReview(_ next: NSViewController?) {
        review?.view.removeFromSuperview()
        review?.removeFromParent()
        review = next
        if let next {
            addChild(next)
            next.view.frame = view.bounds
            next.view.autoresizingMask = [.width, .height]
            view.addSubview(next.view)
        }
        show(workspace)
    }
}
