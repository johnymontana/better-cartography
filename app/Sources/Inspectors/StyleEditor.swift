// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

/// Restoring a class changes one label symbol. The feature override table,
/// rule bounds and adjacent artwork remain outside this edit.
struct LabelClassReset {
    let style: StyleRules
    let rule, symbol: Int
    let replacement: SymbolLayerSpec
    var scope: LabelRuleScope?
    var count: Int64 = 0

    func applying(to current: StyleRules) -> StyleRules? {
        guard current == style, current.rules.indices.contains(rule),
              current.rules[rule].layers.indices.contains(symbol),
              case .label = current.rules[rule].layers[symbol], case .label = replacement else { return nil }
        var result = current
        result.rules[rule].layers[symbol] = replacement
        return result
    }
}

/// Count rows matching the actual rule, independent of the table filter,
/// current viewport and diagnostic cap. Never call this a count of drawn names.
struct LabelRuleScope: Equatable, Sendable {
    let incarnation: String
    let revision: UInt64
    let layer: String
    let filter: String?

    func count(in engine: Engine) throws -> Int64 {
        guard current(in: engine) else { throw LabelReview.ReviewError.changed }
        let page = try engine.queryTable(layerId: layer, query: TableQuery(offset: 0, limit: 1, sort: nil, filter: filter))
        guard current(in: engine) else { throw LabelReview.ReviewError.changed }
        return page.total
    }

    func current(in engine: Engine) -> Bool {
        let owner = engine.documentLifecycleControl()
        return !owner.isClosed() && owner.incarnationId() == incarnation && revision == engine.revision()
    }
}

/// Edits one vector layer's style through the engine's typed records
/// (`Engine.styleRules`): the style-level options, the rule list, the
/// selected rule's filter, scale range and symbol-layer stack, and the
/// selected symbol layer's properties.
///
/// Every control edits a local copy of the style; the copy goes to the
/// engine in one `setStyleRules` call, one undo step, once the edits settle
/// (100 ms: a colour drag, stepper clicks or a list drag are one change).
/// Text fields hand their text on only on Return or when they lose focus.
struct StyleEditor: View {
    let layerID: String
    /// For the name Export Style… suggests.
    let layerName: String
    /// `DocumentState.refreshGeneration`; a change means the engine may have changed
    /// the style (undo, redo, a preset, another window), so it is read again.
    let revision: Int
    /// Locked itself or by a group: the style shows, but cannot be edited.
    let locked: Bool
    /// The last canvas render's warnings about this layer, without the
    /// `layer “…”: ` they start with: SQL that passes the check but fails
    /// for some feature (a cast) shows here.
    let warnings: [String]
    /// The document's column cache, for the SQL fields' completion.
    let schemas: LayerSchemaCache
    let document: MapDocument

    private static let debounceDelay = Duration.milliseconds(100)

    /// The style being edited: the engine's, plus any edit not yet sent.
    @State private var rules = StyleRules(
        rules: [], symbolLevels: false, obstacle: .off, generalize: true)
    /// The style as the engine last reported it; `nil` before the first
    /// read, or when it failed.
    @Environment(\.inspectorPresentationContext) private var presentation
    @State private var owner: DocumentLifecycleControl?
    @State private var committed: StyleRules?
    /// Indexes into `rules.rules` and the selected rule's `layers`.
    @State private var selectedRule: Int?
    @State private var selectedSymbolLayer: Int?
    /// A rule to start renaming in place (one just added).
    @State private var renamingRule: Int?
    @State private var scopeRequest = MetadataRequest()
    @State private var countedScope: LabelRuleScope?
    @State private var countedRows: Int64?
    private var labelScope: LabelRuleScope? {
        guard let i = selectedRule, let j = selectedSymbolLayer, rules.rules.indices.contains(i),
              rules.rules[i].layers.indices.contains(j), case .label = rules.rules[i].layers[j],
              let owner else { return nil }
        return LabelRuleScope(incarnation: owner.incarnationId(), revision: UInt64(clamping: document.state.revision),
                              layer: layerID, filter: rules.rules[i].filter)
    }

    private var matchingRows: Int64? { labelScope == countedScope ? countedRows : nil }

    private func countMatches() {
        scopeRequest.cancel()
        countedScope = nil
        countedRows = nil
        guard let scope = labelScope, ownsCurrentDocument else { return }
        let engine = document.engine
        scopeRequest.start(prepare: { try scope.count(in: engine) }, apply: { count in
            guard scope == labelScope, scope.current(in: engine) else { return }
            countedRows = count
            countedScope = scope
        }, failure: { _ in countedRows = nil })
    }

    @ViewBuilder private var classScope: some View {
        if let matchingRows {
            let selected = document.state.selectedFeatureLayerID == layerID ? document.state.selectedFeatureIDs.count : 0
            Text("\(matchingRows) matching features · \(selected) selected on layer")
                .font(.callout.weight(.medium)).monospacedDigit()
            Text("Font, halo and placement apply to the full class, regardless of table filters or selection. Rule scale limits drawing.")
                .font(.caption).foregroundStyle(.secondary)
        } else if scopeRequest.isLoading {
            Text("Counting matching features…").font(.callout)
        } else {
            Text("Count unavailable. Check the rule filter and source.").font(.callout)
            Button("Retry Count", action: countMatches)
        }
        if presentation?.hasPendingFields == true {
            Text("Finish or cancel the current field before restoring this class.").font(.caption)
        }
    }

    @State private var inspectedClass: LabelClassRequest?
    @State private var classReset: LabelClassReset?
    @State private var widthReview: StrokeWidthReview?
    @State private var pendingSave = PendingDocumentEdit()
    @State private var defaults = SymbolDefaults()
    @State private var swatches: [Swatch] = []
    @State private var presets: [StylePresetSummary] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header.disabled(presentation?.hasPendingFields == true)
            if let draft = document.state.parkedWidth {
                VStack(alignment: .leading, spacing: 5) {
                    Label("Parked width · \(draft.input.width) pt", systemImage: "bookmark")
                        .fontWeight(.medium)
                    Text("\(draft.input.name) · \(draft.matched) of \(draft.total) features")
                        .lineLimit(2).truncationMode(.middle)
                    if let problem = draft.unavailable(in: document.state) {
                        Text(problem).foregroundStyle(.secondary)
                    } else if draft.layer != layerID {
                        Text("Select \(document.state.layers.first { $0.id == draft.layer }?.name ?? "the original layer") to review.")
                            .foregroundStyle(.secondary)
                    } else if committed != nil && draft.width(in: rules) == nil {
                        Text("The stroke changed. Keep your new style and discard the draft to start again.")
                            .foregroundStyle(.secondary)
                    }
                    HStack {
                        if draft.layer == layerID && draft.unavailable(in: document.state) == nil {
                            Button("Refresh Width…") {
                                widthReview = draft.resume(in: document, current: rules, name: layerName)
                            }
                            .disabled(locked || !ownsCurrentDocument || committed != rules ||
                                      presentation?.hasPendingFields == true || draft.width(in: rules) == nil)
                        }
                        Button("Discard") {
                            if document.state.parkedWidth?.id == draft.id { document.state.parkedWidth = nil }
                        }
                        .accessibilityLabel("Discard parked width")
                    }
                }
                .font(.callout).padding(9).frame(maxWidth: .infinity, alignment: .leading)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
            }
            if committed != nil {
                if rules.rules.contains(where: { $0.layers.contains(where: { if case .label = $0 { true } else { false } }) }) {
                    LabelDiagnosticsView(document: document, layerID: layerID, inspect: { row in
                        guard row.layerId == layerID, rules.rules.indices.contains(row.rule),
                              rules.rules[row.rule].layers.indices.contains(row.symbol),
                              case .label = rules.rules[row.rule].layers[row.symbol],
                              ownsCurrentDocument, presentation?.hasPendingFields != true, committed == rules else { return }
                        selectedRule = row.rule
                        selectedSymbolLayer = row.symbol
                    }, canChangeClass: rules == committed && ownsCurrentDocument, request: inspectedClass)
                }
                DisclosureGroup {
                    styleOptions.padding(.vertical, 5).disabled(locked)
                } label: {
                    HStack {
                        Text("Drawing options").fontWeight(.medium)
                        Spacer()
                        Text(rules.symbolLevels ? "Symbol levels" : "By feature")
                            .foregroundStyle(.secondary).font(.caption)
                    }
                }
                Group {
                    RuleList(
                        rules: edited.rules, selection: ruleSelection, renaming: $renamingRule,
                        addRule: addRule)
                        .disabled(renamingRule == nil && presentation?.hasPendingFields == true)
                    if let index = selectedRule, rules.rules.indices.contains(index) {
                        let rule = edited.rules.element(index, fallback: rules.rules[index])
                        RuleDetail(rule: rule)
                            .id(index)
                        StudioSymbolSample(engine: document.engine, layerID: layerID, rule: rules.rules[index],
                                           position: index, generation: revision, pending: rules != committed)
                        SymbolLayerStack(
                            layers: rule.layers, selection: $selectedSymbolLayer,
                            newLayer: newSymbolLayer)
                            .disabled(presentation?.hasPendingFields == true)
                        if let layer = selectedSymbolLayer, rules.rules[index].layers.indices.contains(layer) {
                            if case let .stroke(stroke) = rules.rules[index].layers[layer] {
                                HStack {
                                    let current = rules.rules[index]
                                    Text(current.filter != nil || current.minScale != nil || current.maxScale != nil
                                         ? "Rule limits" : stroke.width.constantValue == nil ? "Width by SQL" : "All features")
                                        .font(.callout).foregroundStyle(.secondary)
                                    Spacer()
                                    Button("Scope Width…", systemImage: "scope") {
                                        widthReview = StrokeWidthReview(document: document, layerID: layerID,
                                            layerName: layerName, style: rules, rule: index, pass: layer, width: stroke.width)
                                    }
                                    .disabled(rules != committed || presentation?.hasPendingFields == true || !ownsCurrentDocument)
                                    .help("Review all features, an exact name or selected rows before changing this stroke.")
                                }
                            }
                            if case .label = rules.rules[index].layers[layer] {
                                VStack(alignment: .leading, spacing: 6) {
                                    StudioHeading("Label class · Rule \(index + 1) · Symbol \(layer + 1)")
                                    classScope
                                    Button("Restore Class Defaults…") {
                                        guard let replacement = newSymbolLayer(.label), let matchingRows, let labelScope else { return }
                                        classReset = LabelClassReset(style: rules, rule: index, symbol: layer, replacement: replacement,
                                                                     scope: labelScope, count: matchingRows)
                                    }.disabled(presentation?.hasPendingFields == true || rules != committed || !ownsCurrentDocument || matchingRows == nil)
                                }
                            }
                            SymbolLayerControls(
                                layer: rule.layers.element(layer, fallback: rules.rules[index].layers[layer]),
                                defaults: defaults, swatches: swatches)
                                .disabled(labelScope != nil && matchingRows == nil)
                                // New property state (the last constant of a
                                // property in SQL) per symbol layer.
                                .id("\(index)/\(layer)")
                        }
                    }
                }
                .disabled(locked)
            }
            if !warnings.isEmpty {
                RenderWarnings(warnings: warnings)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .environment(\.styleSQLContext,
                     StyleSQLContext(layerID: layerID, engine: document.engine, schemas: schemas, finishField: flush))
        .environment(\.pendingDocumentEdits, document.pendingEdits)
        .alert("Restore this label class?", isPresented: Binding(get: { classReset != nil },
                      set: { if !$0 { classReset = nil } }), presenting: classReset) { reset in
            Button("Restore Class Defaults") {
                guard ownsCurrentDocument, !locked, presentation?.hasPendingFields != true,
                      let scope = reset.scope, scope == labelScope, scope.current(in: document.engine),
                      let next = reset.applying(to: rules), committed == rules else { return }
                edited.wrappedValue = next
                flush()
            }
            Button("Cancel", role: .cancel) {}
        } message: { reset in
            Text("Replace label settings and text source for \(reset.count) matching features in Rule \(reset.rule + 1) · Symbol \(reset.symbol + 1). Keep filters, scale, other symbols and feature overrides.")
        }
        .sheet(item: $widthReview) { review in
            StrokeWidthEditor(review: review) { widthReview = nil }
        }
        .onChange(of: revision, initial: true) { load() }
        .onChange(of: document.state.labelClassRequest, initial: true) {
            guard let request = document.state.labelClassRequest, request.target.layerID == layerID else { return }
            document.state.labelClassRequest = nil
            guard request.target == document.state.selectedLabel, request.revision == document.state.revision,
                  request.incarnation == document.engine.documentLifecycleControl().incarnationId(),
                  ownsCurrentDocument, presentation?.hasPendingFields != true, committed == rules,
                  rules.rules.indices.contains(request.rule),
                  rules.rules[request.rule].layers.indices.contains(request.symbol),
                  case .label = rules.rules[request.rule].layers[request.symbol] else { return }
            selectedRule = request.rule
            selectedSymbolLayer = request.symbol
            inspectedClass = request
        }
        .onChange(of: labelScope, initial: true) { countMatches() }
        .onDisappear {
            scopeRequest.cancel()
            if presentation?.suppressesImplicitCommit != true { flush() }
        }
    }

    // MARK: - Header and style-level options

    private var header: some View {
        HStack(spacing: 6) {
            StudioHeading("Style")
            Spacer()
            Menu("Preset") {
                ForEach(PresetGroup.all, id: \.geometry) { group in
                    let matching = presets.filter { $0.geometry == group.geometry }
                    if !matching.isEmpty {
                        Section(group.title) {
                            ForEach(matching, id: \.id) { preset in
                                Button(preset.name) { apply(preset) }
                                    .help(preset.description)
                            }
                        }
                    }
                }
            }
            .menuStyle(.button)
            .fixedSize()
            .disabled(locked || committed == nil)
            .help("Replace the style with one of the library’s")
            Menu {
                Button("Export Style…", action: exportStyle)
                Button("Import Style…", action: importStyle)
                    .disabled(locked)
            } label: {
                Image(systemName: "ellipsis.circle")
            }
            .menuStyle(.button)
            .menuIndicator(.hidden)
            .fixedSize()
            .disabled(committed == nil)
            .accessibilityLabel("Style actions")
            .help("Export or import the style as JSON")
        }
    }

    private var styleOptions: some View {
        VStack(alignment: .leading, spacing: 6) {
            Toggle("Symbol levels", isOn: edited.symbolLevels)
                .help("Draw one symbol layer at a time across all rules and features, so the "
                    + "first layers (casings) lie under all the second ones (fills)")
            Toggle("Simplify when zoomed out", isOn: edited.generalize)
                .help("Draw lines and polygons simplified for the scale, by less than a pixel, "
                    + "so large layers stay fast at small scales; off draws every vertex")
            Picker("Blocks labels", selection: edited.obstacle) {
                Text("Off").tag(ObstacleMode.off)
                Text("Outlines only").tag(ObstacleMode.outline)
                Text("Fills and outlines").tag(ObstacleMode.full)
            }
            .help("Keep other layers’ labels off this layer’s strokes, or off its strokes and "
                + "out of its filled polygons")
        }
    }

    // MARK: - Editing

    /// The edited style: a write changes the copy and schedules the commit.
    private var edited: Binding<StyleRules> {
        Binding(get: { rules }, set: { next in
            // Coalesce a drag or repeated steps, never two different
            // properties submitted before the first debounce fired.
            if let committed, committed != rules,
               StudioStyleHistory.name(from: committed, to: rules) != StudioStyleHistory.name(from: rules, to: next) {
                let previous = rules
                flush()
                guard self.committed == previous else { return }
            }
            rules = next
            scheduleCommit()
        })
    }

    /// Selecting another rule shows its stack, with nothing selected in it.
    private var ruleSelection: Binding<Int?> {
        Binding(get: { selectedRule }, set: { index in
            if index != selectedRule { selectedSymbolLayer = nil }
            selectedRule = index
        })
    }

    /// A new rule above the selected one (drawn after it), with a copy of its
    /// symbol (none when no rule is selected), every feature and every
    /// scale, renamed in place.
    private func addRule() {
        let source = selectedRule.flatMap { rules.rules.indices.contains($0) ? rules.rules[$0] : nil }
        let layers = source?.layers ?? []
        let names = Set(rules.rules.map(\.name))
        var number = rules.rules.count + 1
        while names.contains("Rule \(number)") { number += 1 }
        let rule = StyleRule(name: "Rule \(number)", filter: nil, minScale: nil, maxScale: nil, layers: layers)
        let index = selectedRule.map { min($0 + 1, rules.rules.count) } ?? rules.rules.count
        edited.wrappedValue.rules.insert(rule, at: index)
        selectedRule = index
        selectedSymbolLayer = nil
        renamingRule = index
    }

    /// A symbol layer of `kind` with the engine's defaults for this layer
    /// (a label reads its name column), or `nil` when the engine fails.
    private func newSymbolLayer(_ kind: SymbolLayerKind) -> SymbolLayerSpec? {
        defaults.layer(kind) ?? (try? document.engine.newSymbolLayer(layerId: layerID, kind: kind))
    }

    private func scheduleCommit() {
        pendingSave.schedule(in: document.pendingEdits, after: Self.debounceDelay, action: flush)
    }

    /// Send the edited style now: one engine call, one undo step. Runs when
    /// the edits settle, when the editor goes away (another selection) and
    /// before a preset or an import replaces the style. A style the engine
    /// refuses (a reversed scale range) is reported, and the editor goes
    /// back to the engine's.
    private func flush() {
        pendingSave.cancel()
        guard let owner, ownsCurrentDocument, let committed, rules != committed else { return }
        let edit = rules
        document.performScopedEngineEdit(StudioStyleHistory.name(from: committed, to: edit), expectedHistory: owner) { engine, admission in
            try engine.setStyleRulesNative(admission: admission, layerId: layerID, expected: committed, rules: edit)
        }
        guard ownsCurrentDocument else { return }
        let current = try? document.engine.styleRules(layerId: layerID)
        self.committed = current
        if let current, current != rules { show(current) }
    }

    /// Read the style from the engine. Skipped when it is what this view last
    /// committed, so a settled edit does not reset a picker the user is still
    /// dragging; an outside change (undo) drops any edit not yet committed.
    private func load() {
        if owner == nil { owner = document.engine.documentLifecycleControl() }
        guard ownsCurrentDocument else { return }
        let current = try? document.engine.styleRules(layerId: layerID)
        if committed != nil && current == committed { return }
        let opening = committed == nil
        if opening {
            defaults = SymbolDefaults(engine: document.engine, layerID: layerID)
            swatches = document.engine.swatches()
            presets = document.engine.listStylePresets()
        }
        committed = current
        pendingSave.cancel()
        if let current {
            show(current)
            // A single stroke is unambiguous even when the rule also labels
            // features. Do not guess between multiple line treatments.
            if opening, let selectedRule {
                let symbols = current.rules[selectedRule].layers
                let strokes = symbols.indices.filter { if case .stroke = symbols[$0] { true } else { false } }
                if strokes.count == 1 { selectedSymbolLayer = strokes.first }
            }
        }
    }

    /// A retained lifecycle callback still owns the prior local rules after
    /// Revert. It cannot turn them into a command in the replacement document.
    private var ownsCurrentDocument: Bool {
        guard let owner else { return false }
        let current = document.engine.documentLifecycleControl()
        return !current.isClosed() && current.sharesHistoryWith(other: owner)
    }

    /// Show `style`, keeping the selection where it still exists; at first
    /// the top rule (drawn last, listed first) is selected.
    private func show(_ style: StyleRules) {
        rules = style
        if let index = selectedRule, !style.rules.indices.contains(index) { selectedRule = nil }
        if selectedRule == nil, !style.rules.isEmpty { selectedRule = style.rules.count - 1 }
        if let index = selectedRule, let layer = selectedSymbolLayer,
           !style.rules[index].layers.indices.contains(layer) {
            selectedSymbolLayer = nil
        }
        if let rename = renamingRule, !style.rules.indices.contains(rename) { renamingRule = nil }
    }

    // MARK: - Presets, export and import

    private func apply(_ preset: StylePresetSummary) {
        flush()
        document.performEngineEdit("Apply “\(preset.name)” Style") { engine in
            try engine.applyStylePreset(layerId: layerID, presetId: preset.id)
        }
    }

    private func exportStyle() {
        flush()
        let json: String
        do {
            json = try document.engine.getStyle(layerId: layerID)
        } catch {
            document.presentError(error)
            return
        }
        let panel = NSSavePanel()
        panel.title = "Export Style"
        panel.allowedContentTypes = [.json]
        panel.nameFieldStringValue = "\(layerName) style.json"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try Data(json.utf8).write(to: url, options: .atomic)
        } catch {
            document.presentError(error)
        }
    }

    /// Replace the style with a JSON file's; the engine validates it, and its
    /// objection is shown as a sheet.
    private func importStyle() {
        let panel = NSOpenPanel()
        panel.title = "Import Style"
        panel.message = "Choose a style JSON file, as Export Style… or `carto style get` writes it"
        panel.allowedContentTypes = [.json]
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let json: String
        do {
            json = try String(contentsOf: url, encoding: .utf8)
        } catch {
            document.presentError(error)
            return
        }
        flush()
        document.performEngineEdit("Import Style") { engine in
            try engine.setStyle(layerId: layerID, json: json)
        }
    }
}

/// The last render's warnings about the layer, under the editor.
struct RenderWarnings: View {
    let warnings: [String]

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            StudioHeading("Last render")
            ForEach(Array(warnings.enumerated()), id: \.offset) { _, warning in
                StudioNotice(text: warning)
            }
        }
    }
}

/// The preset menu's sections, by the geometry `StylePresetSummary` names.
private struct PresetGroup {
    let geometry: String
    let title: String

    static let all = [
        PresetGroup(geometry: "polygon", title: "Polygons"),
        PresetGroup(geometry: "line", title: "Lines"),
        PresetGroup(geometry: "point", title: "Points"),
    ]
}

/// The engine's new symbol layers for one layer (`Engine.newSymbolLayer`):
/// what a stack's "+" adds, and the constant a property switched back from
/// SQL gets when it had none.
struct SymbolDefaults {
    private var layers: [SymbolLayerKind: SymbolLayerSpec] = [:]

    init() {}

    init(engine: Engine, layerID: String) {
        for kind in SymbolLayerKind.all {
            layers[kind] = try? engine.newSymbolLayer(layerId: layerID, kind: kind)
        }
    }

    func layer(_ kind: SymbolLayerKind) -> SymbolLayerSpec? { layers[kind] }

    var fillColor: StyleColor {
        if case let .fill(color, _) = layers[.fill], let c = color.constantValue { return c }
        return .black
    }

    /// Also a marker's outline when it is turned on.
    var stroke: StrokeSpec {
        if case let .stroke(stroke) = layers[.stroke] { return stroke }
        return StrokeSpec(
            color: .constant(.black), width: .constant(1), dash: nil, gradient: nil, cap: .round,
            join: .round, offset: .constant(0), smooth: 0, arrows: nil)
    }

    var markerSize: Double {
        if case let .marker(_, size, _, _, _, _, _, _) = layers[.marker], let v = size.constantValue { return v }
        return 6
    }

    var markerFill: StyleColor {
        if case let .marker(_, _, fill, _, _, _, _, _) = layers[.marker], let c = fill.constantValue { return c }
        return .black
    }

    var markerOutline: StrokeSpec {
        if case let .marker(_, _, _, stroke?, _, _, _, _) = layers[.marker] { return stroke }
        return self.stroke
    }

    var label: LabelSpec? {
        if case let .label(label) = layers[.label] { return label }
        return nil
    }
}

extension Binding {
    /// The element at `index`, or `fallback` once there is none (a rule
    /// removed while a control still shows it); writes to a missing element
    /// are dropped.
    func element<Element>(_ index: Int, fallback: Element) -> Binding<Element> where Value == [Element] {
        Binding<Element>(
            get: { wrappedValue.indices.contains(index) ? wrappedValue[index] : fallback },
            set: { if wrappedValue.indices.contains(index) { wrappedValue[index] = $0 } })
    }
}
