// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

@MainActor
struct LayoutTypographyInspector: View {
    let model: LayoutWorkspaceModel
    let target: TypographyTarget
    let library: TypographyLibrary

    var body: some View {
        composition
        Section("Character") {
            Text(target.scope).font(.callout).foregroundStyle(.secondary).lineLimit(3)
            if pathSelection {
                Text("Path text uses one character style. Finish editing and select the whole object to change its type.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let sample = typeSample { sample.lineLimit(1).accessibilityLabel("Character sample") }
            ForEach(target.record.text.selection.substitutions) { font in
                Label("“\(font.requested.family)” unavailable. Drawn in \(font.resolved_family ?? "an unresolved family"). Choose a font for this range to replace it.", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            }
            Menu {
                ForEach(NSFontManager.shared.availableFontFamilies.sorted(), id: \.self) { family in
                    Button(family) { set("font", .string(family)) }
                }
            } label: {
                LabeledContent("Font", value: value("font")?.stringValue ?? "Mixed")
            }.accessibilityLabel("Font family")
            reset("font", title: "Font")
            numeric("size_pt", "Size")
            numeric("tracking_pt", "Tracking")
            Picker("Weight", selection: Binding(get: { Int(value("weight")?.doubleValue ?? 0) }, set: { weight in
                if weight > 0 { set("weight", .integer(Int64(weight))) }
            })) {
                let weight = Int(value("weight")?.doubleValue ?? 0)
                if weight == 0 { Text("Mixed").tag(0) }
                else if weight % 100 != 0 || weight > 900 { Text(String(weight)).tag(weight) }
                ForEach(1...9, id: \.self) { i in Text(String(i * 100)).tag(i * 100) }
            }
            reset("weight", title: "Weight")
            Picker("Slant", selection: Binding(get: { value("italic")?.boolValue.map { $0 ? 1 : 0 } ?? -1 }, set: {
                if $0 >= 0 { set("italic", .bool($0 == 1)) }
            })) {
                if value("italic") == nil { Text("Mixed").tag(-1) }
                Text("Upright").tag(0)
                Text("Italic").tag(1)
            }
            reset("italic", title: "Slant")
            let selection = target.record.text.selection
            Menu {
                ForEach(library.styles.filter { $0.style.kind == "character" }) { entry in
                    Button(entry.style.name) { apply(entry) }
                }
            } label: {
                LabeledContent("Character style", value: selection.mixed_style ? "Mixed" :
                    (library.styles.first { $0.id == selection.char_style }?.style.name ?? "None"))
            }.disabled(!library.styles.contains { $0.style.kind == "character" } || isPath)
        }
        .disabled(pathSelection)
        Section("Paragraph · entire text block") {
            Menu {
                ForEach(library.styles.filter { $0.style.kind == "paragraph" }) { entry in
                    Button(entry.style.name) { apply(entry) }
                }
            } label: {
                LabeledContent("Paragraph style", value: target.record.text.paragraph_style?.name ?? "None")
            }.disabled(!library.styles.contains { $0.style.kind == "paragraph" })
            ForEach(["font","size_pt","weight","italic","tracking_pt","fill"], id: \.self) { property in
                reset(property, title: property.replacingOccurrences(of: "_pt", with: "").capitalized, paragraph: true)
            }
            numeric("leading_pt", "Leading", paragraph: true)
            Picker("Alignment", selection: Binding(get: { value("align", paragraph: true)?.stringValue ?? "left" }, set: {
                set("align", .string($0), paragraph: true)
            })) {
                Text("Left").tag("left"); Text("Centre").tag("center"); Text("Right").tag("right")
            }
            reset("align", title: "Alignment", paragraph: true)
            numeric("space_before_pt", "Space before", paragraph: true)
            numeric("space_after_pt", "Space after", paragraph: true)
            numeric("indent_pt", "Indent", paragraph: true)
            Button("Graphic & Text Styles…") { model.showTypeLibrary = true }
        }
    }

    var pathSelection: Bool { isPath && target.fromEditor }

    private var typeSample: Text? {
        guard let family = value("font")?.stringValue, let weight = value("weight")?.doubleValue,
              let italic = value("italic")?.boolValue, !target.record.excerpt.isEmpty,
              target.record.text.selection.substitutions.isEmpty else { return nil }
        let face = LayoutTitleTextView.editorFont(family, size: 17, weight: weight, italic: italic)
        return Text(String(target.record.excerpt.prefix(48))).font(Font(face))
    }

    private var isPath: Bool { target.record.text.node.kind["frame"]?.objectValue?["type"]?.stringValue == "on_path" }

    func value(_ key: String, paragraph: Bool = false) -> JSONValue? {
        if !paragraph { return target.record.text.selection.common[key] }
        let value = target.record.text.node.kind[key]
        if value == nil && ["space_before_pt","space_after_pt","indent_pt"].contains(key) { return .integer(0) }
        return value
    }

    @ViewBuilder private func numeric(_ key: String, _ title: String, paragraph: Bool = false) -> some View {
        let shown = value(key, paragraph: paragraph)?.doubleValue.map {
            $0.formatted(.number.locale(Locale(identifier: "en_US_POSIX")).grouping(.never).precision(.fractionLength(0...6)))
        }
        LabeledContent(title + " (pt)") {
            LayoutCommitField(text: shown ?? "", accessibilityName: title + " in points",
                              prompt: key == "leading_pt" ? "Automatic" : "Mixed", commit: { draft in
                guard let number = Double(draft.trimmingCharacters(in: .whitespacesAndNewlines)), number.isFinite else {
                    model.refuse("Enter a finite number of points for " + title.lowercased() + ".")
                    return false
                }
                return set(key, .number(number), paragraph: paragraph)
            }, retainRejectedDraft: true, session: { model.typographyTarget()?.key })
            .frame(minWidth: 52, maxWidth: 90)
            .disabled(isPath && paragraph && key != "align")
        }
        reset(key, title: title, paragraph: paragraph)
    }

    @ViewBuilder private func reset(_ key: String, title: String, paragraph: Bool = false) -> some View {
        if (paragraph ? target.record.text.overrides ?? [] : target.record.text.selection.overrides).contains(key) {
            LabeledContent {
                Button("Reset") {
                    var edit = ["action": JSONValue.string("reset"), "property": .string(key)]
                    if !paragraph { edit["range"] = target.bytes }
                    send(edit, label: "Reset " + title + " Override")
                }.accessibilityLabel("Reset " + title + " override")
            } label: { Label(title + " override", systemImage: "smallcircle.filled.circle") }
        }
    }

    @discardableResult func set(_ key: String, _ value: JSONValue, paragraph: Bool = false) -> Bool {
        if !paragraph && pathSelection {
            model.refuse("Select the entire path text object to change character formatting.")
            return false
        }
        var edit: [String: JSONValue] = ["action": .string("set_range"), "props": .object([key:value])]
        if !paragraph && !(isPath && !target.fromEditor) { edit["range"] = target.bytes }
        return send(edit, label: "Format Page Text")
    }

    func apply(_ entry: TypographyLibrary.Entry) {
        var edit: [String: JSONValue] = ["action": .string("apply"), "style_id": .string(entry.id)]
        if entry.style.kind == "character" { edit["range"] = target.bytes }
        send(edit, label: "Apply " + entry.style.name)
    }

    @discardableResult func send(_ edit: [String: JSONValue], label: String) -> Bool {
        var edit = edit
        edit["art_id"] = .string(target.record.text.node.id)
        return model.applyType(edit, label: label, revision: target.record.revision, owner: target.owner, selection: target)
    }
}

// Area dimensions are local typographic points. Keep the frame type, vertical
// alignment and inset exactly as authored, including unrecognised fields.
extension TypographyTarget {
    var frame: [String: JSONValue]? {
        guard let obj = record.text.node.kind["frame"]?.objectValue, obj["type"]?.stringValue == "area" else { return nil }
        return obj
    }

    func framePoints(_ key: String) -> Double? { frame?[key]?.doubleValue }

    var frameDescription: String {
        switch record.text.node.kind["frame"]?.objectValue?["type"]?.stringValue {
        case "area": "Area text"
        case "on_path": "Text on path"
        default: "Point text"
        }
    }
}

extension LayoutTypographyInspector {
    @ViewBuilder var composition: some View {
        let text = target.record.text
        let layout = text.layout
        Section {
            HStack(alignment: .firstTextBaseline) {
                Label(target.frameDescription, systemImage: target.frame == nil ? "textformat" : "text.below.photo")
                Spacer()
                if isPath {
                    Text("\(layout.visible_glyph_count) of \(layout.glyph_count) glyphs").monospacedDigit()
                } else {
                    Text("\(layout.visible_line_count) of \(layout.line_count) lines").monospacedDigit()
                }
            }.font(.callout).foregroundStyle(.secondary)
            if layout.overset {
                Label("Overset text", systemImage: "plus.square.fill")
                    .fontWeight(.medium).foregroundStyle(.red)
                if let height = text.selection.expanded_frame?.objectValue?["h"]?.doubleValue {
                    Button("Expand Box to \(height.formatted(.number.precision(.fractionLength(0...2)))) pt") {
                        _ = fitBox()
                    }.help("Use the height measured by the layout engine. Keep width, inset and selection.")
                } else if isPath {
                    Text("Check the source path, lengthen it or reduce the type size to fit the glyphs.").font(.caption)
                } else {
                    Text("Enlarge the frame or reduce the type size to show the hidden lines.").font(.caption)
                }
            }
            if target.frame != nil {
                dimension("w", "Width")
                dimension("h", "Height")
            }
        } header: {
            Text(text.node.name).font(.headline)
        }
    }

    @ViewBuilder private func dimension(_ key: String, _ name: String) -> some View {
        if let points = target.framePoints(key) {
            LabeledContent(name + " (pt)") {
                LayoutCommitField(text: points.formatted(.number.locale(Locale(identifier: "en_US_POSIX"))
                    .grouping(.never).precision(.fractionLength(0...6))), accessibilityName: "Text box " + name.lowercased() + " in points",
                    commit: { draft in
                        guard let value = Double(draft.trimmingCharacters(in: .whitespacesAndNewlines)) else {
                            model.refuse("Enter text box " + name.lowercased() + " in points.")
                            return false
                        }
                        return resizeBox(key, points: value)
                    }, retainRejectedDraft: true, session: { model.typographyTarget()?.key })
                    .frame(minWidth: 56, maxWidth: 90)
            }
        }
    }

    func resizeBox(_ key: String, points: Double) -> Bool {
        guard var frame = target.frame, ["w", "h"].contains(key), points.isFinite, points > 0 else {
            model.refuse("Enter a positive text box " + (key == "w" ? "width" : "height") + " in points.")
            return false
        }
        frame[key] = .number(points)
        return send(["action": .string("set_frame"), "frame": .object(frame)], label: "Resize Text Box")
    }

    func fitBox() -> Bool {
        guard let frame = target.record.text.selection.expanded_frame else { return false }
        return send(["action": .string("set_frame"), "frame": frame], label: "Expand Text Box")
    }
}
