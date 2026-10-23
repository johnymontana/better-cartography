import AppKit
import SwiftUI

@main
struct ConceptApp: App {
    @State private var model: ConceptModel
    private let launch: ConceptLaunchOptions

    init() {
        do { launch = try ConceptLaunchOptions(arguments: ProcessInfo.processInfo.arguments) }
        catch {
            FileHandle.standardError.write(Data("CartographyConcept: \(error)\n".utf8))
            exit(64)
        }
        _model = State(initialValue: ConceptModel())
        NSApplication.shared.setActivationPolicy(.regular)
        if ProcessInfo.processInfo.arguments.contains("--dark") {
            NSApplication.shared.appearance = NSAppearance(named: .darkAqua)
        }
        DispatchQueue.main.async { NSApplication.shared.activate() }
    }

    var body: some Scene {
        WindowGroup("Larkspur Range") {
            ContentView(model: model)
                .background(ConceptWindow(requestedSize: launch.windowSize) { size in
                    model.windowWidth = size.width
                    model.windowHeight = size.height
                    model.reconcilePanels()
                })
        }
        .windowToolbarStyle(.unified)
        .defaultSize(width: 1440, height: 900)
        .commands {
            CommandGroup(replacing: .undoRedo) {
                Button(model.undoTitle) { model.undo() }
                    .keyboardShortcut("z", modifiers: .command)
                    .disabled(!model.canUndo)
                Button(model.redoTitle) { model.redo() }
                    .keyboardShortcut("z", modifiers: [.command, .shift])
                    .disabled(!model.canRedo)
            }
            CommandMenu("Assistant") {
                Button("Ask Assistant…") { model.focusComposer() }
                    .keyboardShortcut("k", modifiers: .command)
                Divider()
                Button("Apply Proposal") { model.apply() }
                    .disabled(model.proposal == nil || model.isStale)
                Button("Compare Before and After") { model.showAfter.toggle() }
                    .keyboardShortcut("'", modifiers: .command)
                    .disabled(model.proposal == nil)
                Button("Discard Proposal") { model.discard() }
                    .disabled(model.proposal == nil)
                Divider()
                Button("Stop") { model.stop() }
                    .keyboardShortcut(".", modifiers: .command)
                    .disabled(!model.isBusy)
            }
            CommandMenu("Process") {
                Button("Run Recipe") { model.runRecipe() }
                    .keyboardShortcut("r", modifiers: .command)
                    .disabled(model.workspace != .processing || !model.canRun)
                Button("Stop Processing") { model.stopRun() }
                    .disabled(!model.isRunning)
                Button("Add Results to Map") { model.addResultToMap() }
                    .disabled(model.result == nil || model.resultIsStale || model.recipe.output == nil)
            }
            CommandMenu("Path") {
                Button("Edit Anchors") { model.selection = .trail; model.tool = .direct }
                    .keyboardShortcut("a", modifiers: [.command, .option])
                Divider()
                ForEach(NodeKind.allCases) { kind in
                    Button("Convert to \(kind.name)") {
                        if let n = model.selectedNode { model.routeCommand("Convert to \(kind.name)") { $0.setKind(n, kind) } }
                    }
                    .disabled(model.selectedNode == nil || !model.isEditingNodes)
                }
                Button("Delete Anchor") {
                    if let n = model.selectedNode { model.routeCommand("Delete Anchor") { $0.deleteNode(n) }; model.selectedNode = nil }
                }
                .disabled(model.selectedNode == nil || !model.isEditingNodes)
                Button("Reverse Direction") { model.routeCommand("Reverse Direction") { $0.reverse() } }
                Divider()
                Toggle("Show Source Geometry", isOn: Bindable(model).showSource)
                Toggle("Snap to Source", isOn: Bindable(model).snapToSource)
            }
            CommandMenu("Layout") {
                Button("Show Layout") { model.workspace = .layout }
                    .keyboardShortcut("l", modifiers: [.command, .shift])
                Divider()
                Button("Add Locator Frame") { model.addLocatorFrame() }
                    .disabled(model.workspace != .layout)
                Divider()
                Button("Export…") { model.showExport = true }
                    .keyboardShortcut("e", modifiers: .command)
                Button("Freeze High Route to Artwork…") { model.showFreeze = true }
                Divider()
                Button(model.proof.on ? "Turn Proof Off" : "Proof Colors") { model.proof.on.toggle() }
                    .keyboardShortcut("p", modifiers: [.command, .shift])
            }
            CommandGroup(after: .sidebar) {
                Button("Toggle Layers") { model.toggleSidebar() }
                    .keyboardShortcut("s", modifiers: [.command, .option])
                Button(model.workspace == .catalog ? "Show Map" : "Show Catalog") {
                    model.workspace = model.workspace == .catalog ? .map : .catalog
                }
                .keyboardShortcut("d", modifiers: [.command, .shift])
                Button("Show Geoprocessing") { model.workspace = .processing }
                    .keyboardShortcut("g", modifiers: [.command, .shift])
                Button("Toggle Inspector") { model.toggleInspector() }
                    .keyboardShortcut("i", modifiers: [.command, .option])
            }
        }
    }
}
