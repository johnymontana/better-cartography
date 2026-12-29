// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

enum TerrainWorkspaceRecipe: String, CaseIterable, Identifiable {
    case surface = "Build Terrain Surface"
    case contours = "Generate Contours"
    case classes = "Generate Class Polygons"
    case importDEM = "Import Elevation"
    case settings = "Edit Relief Settings"
    case extract = "Extract Vector"
    case repair = "Check and Repair Geometry"
    case vectorTools = "Prepare Vector Layer"
    case sampleRaster = "Sample Raster at Points"

    var id: Self { self }
    var usesVectorEditor: Bool { [.extract, .repair, .vectorTools, .sampleRaster].contains(self) }

    var tools: [String] {
        switch self {
        case .surface: ["terrain.surface.run"]
        case .contours: ["terrain.contours.run"]
        case .classes: ["terrain.classes.run"]
        case .importDEM: ["terrain.layer.import"]
        case .settings: ["terrain.pipeline.set"]
        case .repair: ["data.geometry.check", "data.derived.describe", "data.derived.preview", "data.derived.apply", "data.derived.list"]
        case .vectorTools: ["data.projection.describe", "data.derived.describe", "data.derived.preview", "data.derived.apply", "data.derived.list"]
        case .extract, .sampleRaster: ["data.derived.describe", "data.derived.preview", "data.derived.apply", "data.derived.list"]
        }
    }

    var symbol: String {
        switch self {
        case .surface: "mountain.2"
        case .contours: "point.topleft.down.to.point.bottomright.curvepath"
        case .classes: "square.3.layers.3d"
        case .importDEM: "square.and.arrow.down"
        case .settings: "slider.horizontal.3"
        case .extract: "line.3.horizontal.decrease.circle"
        case .repair: "checkmark.diamond"
        case .vectorTools: "square.on.square.intersection.dashed"
        case .sampleRaster: "scope"
        }
    }
}

@MainActor @Observable
final class TerrainWorkspaceController {
    let document: MapDocument
    let surface: TerrainSurfaceRecipeModel
    let derived: DerivedVectorRecipeModel
    private(set) var recipe = TerrainWorkspaceRecipe.surface
    private(set) var sourceID: String?
    private(set) var issue: String?
    var goal = ""
    var goalFeedback: String?
    var editor: TerrainEditorController?
    var contourInfo: ContourSourceInfo?
    var classInfo: ClassSourceInfo?
    var classRequest = MetadataRequest()
    private(set) var active = false
    // A hidden recipe still owns its form and requests. In particular, removing
    // the Contour/Class form triggers onDisappear and discards its staged job.
    private(set) var mounted = false
    @ObservationIgnored private var manifest: CapabilityManifest?
    @ObservationIgnored var onChoose: ((TerrainWorkspaceRecipe, String?) -> Void)?
    var reviewFocus = 0
    @ObservationIgnored var onReview: (() -> Void)?
    @ObservationIgnored var onClose: (() -> Void)?
    @ObservationIgnored lazy var sidebar: NSViewController = NSHostingController(rootView: TerrainRecipeList(workspace: self))
    @ObservationIgnored lazy var center: NSViewController = NSHostingController(rootView: TerrainRecipeEditor(workspace: self))
    @ObservationIgnored lazy var results: NSViewController = NSHostingController(rootView: TerrainRecipeReview(workspace: self))

    init(document: MapDocument) {
        self.document = document
        surface = TerrainSurfaceRecipeModel(document: document)
        derived = DerivedVectorRecipeModel(document: document)
    }

    /// Resolve bounded recipe names against the actual local tool manifest.
    /// No operation runs until the cartographer reviews it and chooses Run.
    func draftGoal() {
        let title = goal.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let proposed = TerrainWorkspaceRecipe.allCases.first(where: {
            $0.rawValue.caseInsensitiveCompare(title) == .orderedSame
        }) else {
            goalFeedback = "No available recipe matches “\(title)”. Choose a recipe from the list."
            return
        }
        if manifest == nil { manifest = try? CapabilityManifest(json: document.engine.capabilitiesJson()) }
        let missing = proposed.tools.filter { manifest?.row(id: $0)?.isImplemented != true }
        guard missing.isEmpty else {
            goalFeedback = "Unavailable operations: " + missing.joined(separator: ", ")
            return
        }
        onChoose?(proposed, nil)
        if recipe == proposed { goalFeedback = "Drafted \(proposed.rawValue). Review the inputs before running." }
    }

    var eligibleLayers: [LayerSummary] {
        document.state.layers.filter { layer in
            if layer.kind == "terrain" { return true }
            guard layer.kind == "vector" else { return false }
            switch recipe {
            case .contours: return (try? document.engine.contourSourceInfo(layerId: layer.id).generated) == true
            case .classes: return (try? document.engine.classSourceInfo(layerId: layer.id).generated) == true
            default: return false
            }
        }
    }

    func resumesVector(_ choice: TerrainWorkspaceRecipe, sourceID requested: String?) -> Bool {
        guard mounted, choice == recipe, recipe.usesVectorEditor else { return false }
        return requested == nil || requested == (derived.resultID.isEmpty ? derived.sourceID : derived.resultID)
    }

    func needsChoice(_ choice: TerrainWorkspaceRecipe, sourceID requested: String?) -> Bool {
        guard mounted, recipe.usesVectorEditor, !resumesVector(choice, sourceID: requested) else { return false }
        let defaultName = derived.sampleMode ? "Sampled points" : derived.processMode ? "Processed features" :
            derived.repairMode ? "Repaired geometry" : "Vector extract"
        return derived.request.isLoading || derived.plan != nil || derived.inspection != nil ||
            !derived.keyColumn.isEmpty || !derived.keys.isEmpty || derived.useKeys || derived.coverage ||
            derived.tolerance != "0" || derived.spatial != SpatialOptions() || derived.sampling != RasterSampleDraft() ||
            derived.name != defaultName || !derived.resultID.isEmpty || (!active && !derived.sourceID.isEmpty)
    }

    func select(_ choice: TerrainWorkspaceRecipe, sourceID requested: String?) {
        if resumesVector(choice, sourceID: requested) { return }
        let previous = recipe
        recipe = choice
        let usesLayer = [.settings, .classes, .contours].contains(choice)
        let eligible = usesLayer ? eligibleLayers : []
        let initial = document.state.selectedLayerID.flatMap { selected in eligible.first { $0.id == selected } }
        let id = requested ?? initial?.id ?? eligible.first?.id
        if active, previous == choice, id == sourceID, choice != .surface, !choice.usesVectorEditor { return }
        if [.extract, .repair, .vectorTools, .sampleRaster].contains(previous) { derived.retire() }
        editor?.shutdown()
        editor = nil
        classRequest.cancel()
        classRequest = MetadataRequest()
        sourceID = id
        classInfo = nil
        contourInfo = nil
        issue = nil
        if choice == .surface {
            if let requested { surface.reopen(layerID: requested) }
            return
        }
        if [.extract, .repair, .vectorTools, .sampleRaster].contains(choice) {
            derived.setRepairMode(choice == .repair, process: choice == .vectorTools, sample: choice == .sampleRaster)
            let selected = document.state.layers.first { $0.kind == "vector" && $0.id == document.state.selectedLayerID }
            derived.refresh(selecting: requested ?? selected?.id)
            return
        }
        guard let id else { return }
        do {
            switch recipe {
            case .contours: contourInfo = try document.engine.contourSourceInfo(layerId: id)
            case .classes: classInfo = try document.engine.classSourceInfo(layerId: id)
            case .settings: editor = TerrainEditorController(document: document, layerID: id)
            default: break
            }
        } catch { issue = CatalogText.message(error) }
    }

    func present(_ choice: TerrainWorkspaceRecipe?, sourceID: String?) {
        if !mounted || choice != nil || sourceID != nil {
            select(choice ?? recipe, sourceID: sourceID)
        }
        mounted = true
        active = true
    }

    func hide() { active = false }

    func retire() {
        active = false
        mounted = false
        editor?.shutdown()
        editor = nil
        classRequest.cancel()
        derived.retire()
    }
}

private struct TerrainRecipeList: View {
    @Bindable var workspace: TerrainWorkspaceController
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text("Geoprocessing").font(.headline)
                ForEach(TerrainWorkspaceRecipe.allCases) { recipe in
                    Button {
                        workspace.onChoose?(recipe, nil)
                    } label: {
                        Label(recipe.rawValue, systemImage: recipe.symbol)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .buttonStyle(.borderless)
                    .accessibilityAddTraits(workspace.recipe == recipe ? .isSelected : [])
                }
                Divider()
                TextField("Recipe goal", text: $workspace.goal, prompt: Text("Enter a recipe name"))
                    .onSubmit { workspace.draftGoal() }
                Button("Draft Recipe") { workspace.draftGoal() }
                    .disabled(workspace.goal.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                if let feedback = workspace.goalFeedback { Text(feedback).font(.caption) }
            }.padding(12)
        }
    }
}

private struct TerrainRecipeEditor: View {
    @Bindable var workspace: TerrainWorkspaceController
    private var document: MapDocument { workspace.document }
    var body: some View {
        if workspace.mounted, workspace.recipe.usesVectorEditor {
            StudioRecipeEditor(workspace: workspace)
        } else if workspace.mounted {
            ScrollView([.horizontal, .vertical]) {
                VStack(alignment: .leading, spacing: 12) {
                    Text(workspace.recipe.rawValue).font(.title2.bold())
                    if [.contours, .classes, .settings].contains(workspace.recipe) {
                        Picker("Elevation input", selection: Binding(get: { workspace.sourceID ?? "" }, set: {
                            workspace.onChoose?(workspace.recipe, $0)
                        })) {
                            if workspace.sourceID == nil { Text("Choose an elevation input").tag("") }
                            ForEach(workspace.eligibleLayers, id: \.id) { layer in Text(layer.name).tag(layer.id) }
                        }
                    }
                    if let problem = workspace.issue { Text(problem).foregroundStyle(.red) }
                    switch workspace.recipe {
                    case .extract, .repair, .vectorTools, .sampleRaster: EmptyView()
                    case .surface: TerrainSurfaceRecipeForm(model: workspace.surface)
                    case .importDEM: TerrainImportSheet(document: document) { workspace.onClose?() }
                    case .contours:
                        if let id = workspace.sourceID, let info = workspace.contourInfo {
                            ContourSheet(document: document, sourceID: id, sourceInfo: info) { workspace.onClose?() }
                                .id(id)
                        } else { missingInput }
                    case .classes:
                        if let id = workspace.sourceID, let info = workspace.classInfo {
                            TerrainClassSheet(document: document, sourceID: id, sourceInfo: info,
                                              sourceName: document.state.layers.first { $0.id == id }?.name ?? id,
                                              request: workspace.classRequest) { workspace.onClose?() }
                                .id(id)
                        } else { missingInput }
                    case .settings:
                        if let editor = workspace.editor {
                            TerrainSettingsSheet(document: document, model: editor) { workspace.onClose?() }.id(editor.layerID)
                        } else { missingInput }
                    }
                }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
    private var missingInput: some View {
        VStack(alignment: .leading) {
            Text("This recipe needs a prepared elevation layer.")
            Button("Import Elevation…") { workspace.onChoose?(.importDEM, nil) }
        }
    }
}

private struct TerrainRecipeReview: View {
    @Bindable var workspace: TerrainWorkspaceController
    var body: some View {
        if workspace.active, workspace.recipe.usesVectorEditor {
            StudioRecipeReview(workspace: workspace)
        } else if workspace.active {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Recipe results").font(.headline)
                    if workspace.recipe == .surface {
                        TerrainSurfaceRecipeResults(model: workspace.surface)
                    } else if workspace.recipe == .settings {
                        Text("Relief settings edit the selected layer. Each accepted edit is undoable.")
                    } else {
                        Text("Run the recipe to inspect its prepared result. Choose Add to Map to publish it.")
                    }
                }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}
