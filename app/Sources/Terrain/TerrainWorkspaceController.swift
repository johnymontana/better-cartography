// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

enum TerrainWorkspaceRecipe: String, CaseIterable, Identifiable {
    case samplePoints = "Sample Raster at Points"
    case extract = "Extract Features by Identifier"
    case surface = "Build Terrain Surface"
    case contours = "Generate Contours"
    case classes = "Generate Class Polygons"
    case prepareRaster = "Prepare Raster"
    case importDEM = "Import Elevation"
    case settings = "Edit Relief Settings"

    var id: Self { self }

    var tools: [String] {
        switch self {
        case .samplePoints: ["data.samples.query", "data.samples.preview", "data.samples.apply"]
        case .extract: ["data.result.preview", "data.result.apply"]
        case .prepareRaster: ["data.raster.preview_preparation", "data.raster.apply_preparation"]
        case .surface: ["terrain.surface.run"]
        case .contours: ["terrain.contours.run"]
        case .classes: ["terrain.classes.run"]
        case .importDEM: ["terrain.layer.import"]
        case .settings: ["terrain.pipeline.set"]
        }
    }

    var symbol: String {
        switch self {
        case .samplePoints: "scope"
        case .extract: "point.3.connected.trianglepath.dotted"
        case .prepareRaster: "square.grid.3x3"
        case .surface: "mountain.2"
        case .contours: "point.topleft.down.to.point.bottomright.curvepath"
        case .classes: "square.3.layers.3d"
        case .importDEM: "square.and.arrow.down"
        case .settings: "slider.horizontal.3"
        }
    }
}

@MainActor @Observable
final class TerrainWorkspaceController {
    let document: MapDocument
    let samples: PointSamplesModel
    let extract: SpatialResultModel
    let rasterPreparation: RasterPreparationModel
    let surface: TerrainSurfaceRecipeModel
    private(set) var recipe = TerrainWorkspaceRecipe.surface
    private(set) var sourceID: String?
    private(set) var issue: String?
    var goal = ""
    var goalFeedback: String?
    var editor: TerrainEditorController?
    var contourInfo: ContourSourceInfo?
    var classInfo: ClassSourceInfo?
    var classRequest = MetadataRequest()
    var active = false
    @ObservationIgnored private var manifest: CapabilityManifest?
    @ObservationIgnored var onChoose: ((TerrainWorkspaceRecipe, String?) -> Void)?
    @ObservationIgnored var onClose: (() -> Void)?
    @ObservationIgnored lazy var sidebar: NSViewController = NSHostingController(rootView: TerrainRecipeList(workspace: self))
    @ObservationIgnored lazy var center: NSViewController = NSHostingController(rootView: TerrainRecipeEditor(workspace: self))
    @ObservationIgnored lazy var results: NSViewController = NSHostingController(rootView: TerrainRecipeReview(workspace: self))

    init(document: MapDocument) {
        self.document = document
        samples = PointSamplesModel(document: document)
        extract = SpatialResultModel(document: document)
        rasterPreparation = RasterPreparationModel(document: document)
        surface = TerrainSurfaceRecipeModel(document: document)
    }

    /// Resolve bounded recipe names against the actual local tool manifest.
    /// No operation runs until the cartographer reviews it and chooses Run.
    func draftGoal() {
        let title = goal.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let proposed = TerrainWorkspaceRecipe.allCases.first(where: {
            $0.rawValue.caseInsensitiveCompare(title) == .orderedSame
        }) else {
            goalFeedback = "No available terrain recipe matches “\(title)”. Choose a recipe from the list."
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

    func select(_ choice: TerrainWorkspaceRecipe, sourceID requested: String?) {
        if recipe == .prepareRaster && choice != .prepareRaster { rasterPreparation.invalidate() }
        let previous = recipe
        if previous == .samplePoints && choice != .samplePoints { samples.invalidate() }
        if previous == .extract && choice != .extract { extract.retire() }
        recipe = choice
        let usesLayer = [.settings, .classes, .contours].contains(choice)
        let eligible = usesLayer ? eligibleLayers : []
        let initial = document.state.selectedLayerID.flatMap { selected in eligible.first { $0.id == selected } }
        let id = requested ?? initial?.id ?? eligible.first?.id
        if active, previous == choice, id == sourceID, choice != .surface { return }
        editor?.shutdown()
        editor = nil
        classRequest.cancel()
        classRequest = MetadataRequest()
        sourceID = id
        classInfo = nil
        contourInfo = nil
        issue = nil
        if choice == .samplePoints { samples.reload(); return }
        if choice == .extract { extract.reload(); return }
        if choice == .prepareRaster { rasterPreparation.reload(); return }
        if choice == .surface {
            if let requested { surface.reopen(layerID: requested) }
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

    func retire() {
        samples.invalidate()
        rasterPreparation.invalidate()
        active = false
        extract.retire()
        editor?.shutdown()
        editor = nil
        classRequest.cancel()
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
        if workspace.active {
            ScrollView([.horizontal, .vertical]) {
                VStack(alignment: .leading, spacing: 12) {
                    Text(workspace.recipe.rawValue).font(.title2.bold())
                    if ![.samplePoints, .extract, .prepareRaster, .surface, .importDEM].contains(workspace.recipe) {
                        Picker("Elevation input", selection: Binding(get: { workspace.sourceID ?? "" }, set: {
                            workspace.onChoose?(workspace.recipe, $0)
                        })) {
                            if workspace.sourceID == nil { Text("Choose an elevation input").tag("") }
                            ForEach(workspace.eligibleLayers, id: \.id) { layer in Text(layer.name).tag(layer.id) }
                        }
                    }
                    if let problem = workspace.issue { Text(problem).foregroundStyle(.red) }
                    switch workspace.recipe {
                    case .samplePoints: RasterPointSamplesForm(model: workspace.samples)
                    case .extract: SpatialResultForm(model: workspace.extract)
                    case .prepareRaster: RasterPreparationForm(model: workspace.rasterPreparation)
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
        if workspace.active {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Recipe results").font(.headline)
                    if workspace.recipe == .surface {
                        TerrainSurfaceRecipeResults(model: workspace.surface)
                    } else if workspace.recipe == .prepareRaster {
                        RasterPreparationReview(model: workspace.rasterPreparation)
                    } else if workspace.recipe == .samplePoints {
                        PointSamplesReview(model: workspace.samples)
                    } else if workspace.recipe == .extract {
                        Text("Choose a stable identifier such as a GNIS feature ID. Review the changes before adding or refreshing the result.")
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
