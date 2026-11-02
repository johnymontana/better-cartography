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
        Section("Typography · " + target.record.text.node.name) {
            Text(target.scope).font(.callout).foregroundStyle(.secondary)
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
            let selection = target.record.text.selection
            Menu {
                ForEach(library.styles.filter { $0.style.kind == "character" }) { entry in
                    Button(entry.style.name) { apply(entry) }
                }
            } label: {
                LabeledContent("Character style", value: selection.mixed_style ? "Mixed" :
                    (library.styles.first { $0.id == selection.char_style }?.style.name ?? "None"))
            }.disabled(!library.styles.contains { $0.style.kind == "character" } || isPath)
            ForEach(library.fonts.fonts.filter { $0.substituted && $0.objects.contains(target.record.text.node.id) }) { font in
                Label("“\(font.requested.family)” is unavailable. Drawn in \(font.resolved_family ?? "an unresolved family").", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            }
            if library.fonts.truncated_fonts > 0 || library.fonts.fonts.contains(where: { $0.truncated_objects > 0 }) {
                Text("The document font report lists a limited number of uses.").font(.caption)
            }
        }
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
        if target.record.text.layout.overset {
            Section("Text frame") {
                let layout = target.record.text.layout
                Label("Overset · \(layout.visible_line_count) of \(layout.line_count) lines visible", systemImage: "plus.square.fill").foregroundStyle(.red)
                if let frame = target.record.text.selection.expanded_frame {
                    Button("Expand Box") {
                        if send(["action": .string("set_frame"), "frame": frame], label: "Expand Text Box"), target.fromEditor {
                            model.dismissText()
                        }
                    }
                }
            }
        }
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
            }, session: { model.typographyTarget()?.key })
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
