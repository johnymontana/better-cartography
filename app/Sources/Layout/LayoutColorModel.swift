// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Observation
import SwiftUI

/// Keep tagged process colours intact, including a spot's alternate.
/// All colour validation and profile conversion belong to the engine.
struct LayoutInk: Equatable {
    var mode = "RGB", alternate = "RGB"
    var ink = ""
    var tint = 100.0
    var hex = "#27467f"
    var c = 0.0, m = 0.0, y = 0.0, k = 0.0
    var profile: String?
    var process: String { mode == "Spot" ? alternate : mode }

    init() {}

    init(_ value: JSONValue) {
        self.init()
        if case let .string(s) = value { hex = s; return }
        guard case let .object(fields) = value else { return }
        func string(_ key: String) -> String? {
            if case let .string(s)? = fields[key] { return s }
            return nil
        }
        func percent(_ key: String) -> Double {
            switch fields[key] {
            case let .number(n)?: return n
            case let .integer(n)?: return Double(n)
            default: return 0
            }
        }
        if let alt = fields["alternate"] {
            self = LayoutInk(alt)
            alternate = mode
            mode = "Spot"
            ink = string("name") ?? ""
            tint = percent("tint")
        } else {
            profile = string("profile")
            if let color = string("color") { hex = color }
            else { mode = "CMYK"; c = percent("c"); m = percent("m"); y = percent("y"); k = percent("k") }
        }
    }

    var value: JSONValue {
        var components: [String: JSONValue] = ["model": .string(process.lowercased())]
        components["profile"] = profile.map(JSONValue.string)
        let base: JSONValue
        if process == "CMYK" {
            components["c"] = .number(c); components["m"] = .number(m)
            components["y"] = .number(y); components["k"] = .number(k)
            base = .object(components)
        } else {
            components["color"] = .string(hex)
            base = profile == nil ? .string(hex) : .object(components)
        }
        if mode == "Spot" {
            return .object(["model": .string("spot"), "name": .string(ink),
                            "tint": .number(tint), "alternate": base])
        }
        return base
    }

    var label: String {
        let processLabel = process == "RGB" ? hex : [c,m,y,k].map { $0.formatted(.number.precision(.fractionLength(0...2))) }.joined(separator: " / ")
        return mode == "Spot" ? "\(ink) \(tint.formatted())% · \(processLabel)" : processLabel
    }

    /// Approximate chip, never used for proofing or writing back a value.
    var chip: Color {
        let rgb: [Double]
        var alpha = 1.0
        if process == "CMYK" {
            rgb = [c,m,y].map { (1 - $0 / 100) * (1 - k / 100) }
        } else {
            let digits = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
            guard [6,8].contains(digits.count), let bits = UInt32(digits, radix: 16) else { return .clear }
            let packed = digits.count == 8 ? bits >> 8 : bits
            if digits.count == 8 { alpha = Double(bits & 255) / 255 }
            rgb = [16,8,0].map { Double((packed >> $0) & 255) / 255 }
        }
        let t = mode == "Spot" ? tint / 100 : 1
        let v = rgb.map { 1 - t * (1 - $0) }
        return Color(.sRGB, red: v[0], green: v[1], blue: v[2], opacity: alpha)
    }
}

@MainActor @Observable
final class LayoutColorModel {
    struct Swatch: Decodable, Identifiable {
        var id, name: String
        var global: Bool
        var value: JSONValue
    }
    struct Profile: Decodable {
        var profile, state: String
        var color_space, description: String?
    }
    struct Profiles: Decodable {
        var working_rgb: Profile
        var working_cmyk: Profile?
        var icc_assets: [Profile]
    }
    struct Review: Decodable {
        struct Change: Decodable { var what, name: String; var before, after: JSONValue }
        struct Skip: Decodable { var name, reason: String }
        var values: [Change]
        var skipped: [Skip]
    }
    let layout: LayoutWorkspaceModel
    private let history: DocumentLifecycleControl
    private var revision: UInt64
    private(set) var swatches = [Swatch]()
    private(set) var uses: [String: [String]] = [:]
    private(set) var profiles: Profiles?
    private(set) var slots = [ArtworkAppearanceRecord.Slot]()
    private(set) var artID: String?
    private(set) var targetName: String?
    private(set) var styleLinked = false
    var slotInk: LayoutInk? { slot?.paint.color.map(LayoutInk.init) }
    var replacesSlotSpot: Bool {
        guard let slotInk, slotInk.mode == "Spot", let current else { return false }
        let next = LayoutInk(current.value)
        return next.mode != "Spot" || next.ink != slotInk.ink
    }
    func removalReplacesSpot(with id: String?) -> Bool {
        guard let current, !linked.isEmpty, let id, let replacement = swatches.first(where: { $0.id == id }) else { return false }
        let old = LayoutInk(current.value), next = LayoutInk(replacement.value)
        return old.mode == "Spot" && (next.mode != "Spot" || old.ink != next.ink)
    }
    var replacesSpot: Bool {
        guard let current else { return false }
        return LayoutInk(current.value).mode == "Spot" && ink.mode != "Spot"
    }
    private(set) var review: Review?
    var selected = ""
    var slotID = ""
    var stop = 0
    var name = ""
    var global = true
    var ink = LayoutInk()
    var error: String?
    var target = "none" { didSet { review = nil } }
    var operation = "assign" { didSet { review = nil } }

    init(layout: LayoutWorkspaceModel) {
        self.layout = layout
        let engine = layout.document.engine
        history = engine.documentLifecycleControl()
        revision = engine.revision()
        reload()
    }
    var slot: ArtworkAppearanceRecord.Slot? { slots.first { $0.id == slotID } }
    var stops: [ArtworkAppearanceRecord.Slot.Paint.Stop] { slot?.paint.stops ?? [] }
    var current: Swatch? { swatches.first { $0.id == selected } }
    var linked: [String] { uses[selected] ?? [] }
    var changed: Bool {
        guard let current else { return !name.isEmpty }
        return current.name != name || current.global != global || LayoutInk(current.value) != ink
    }

    private func check() throws {
        let document = layout.document
        let engine = document.engine
        guard !history.isClosed(), history.incarnationId() == engine.documentLifecycleControl().incarnationId(),
              revision == engine.revision() else {
            throw EngineError.Failed(message: "The document changed. Reopen Swatches to review it.")
        }
        guard !document.isLocked else { throw EngineError.Failed(message: "Unlock the document before editing colors.") }
    }
    private func fail(_ failure: Error) {
        if case let EngineError.Failed(message) = failure { error = message }
        else { error = failure.localizedDescription }
    }
    private func reload(selectNew: Bool = false) {
        let document = layout.document
        let engine = document.engine
        revision = engine.revision()
        let decoder = JSONDecoder()
        review = nil
        do {
            swatches = try decoder.decode([Swatch].self, from: Data(engine.swatchList().utf8))
            uses = try decoder.decode([String:[String]].self, from: Data(engine.swatchUsage(expectedRevision: revision).utf8))
            profiles = try decoder.decode(Profiles.self, from: Data(engine.colorProfileInspect().utf8))
            target = profiles?.working_cmyk?.profile ?? "none"
            let ids = document.state.selectedArtIDs
            artID = ids.count == 1 ? ids.first : nil
            let item = artID.flatMap { id in layout.pageItems.first { $0.id == id } }
            targetName = item.map(StudioArtworkScope.name)
            styleLinked = item?.graphicStyle != nil
            slots = []
            if let artID, let json = try? engine.artAppearanceGet(artId: artID) {
                slots = try decoder.decode(ArtworkAppearanceRecord.self, from: Data(json.utf8)).slots
            }
            if !slots.contains(where: { $0.id == slotID }) { slotID = slots.first?.id ?? ""; stop = 0 }
            select(selectNew ? swatches.last : current ?? swatches.first)
        } catch { fail(error) }
    }

    func select(_ swatch: Swatch?) {
        error = nil
        selected = swatch?.id ?? ""
        name = swatch?.name ?? ""
        global = swatch?.global ?? true
        ink = swatch.map { LayoutInk($0.value) } ?? LayoutInk()
    }
    func fromSelection() {
        let value = stops.indices.contains(stop) ? JSONValue.string(stops[stop].color) : slot?.paint.color
        guard let value else { return }
        select(nil)
        ink = LayoutInk(value)
    }

    private func encode(_ value: JSONValue) throws -> String {
        String(decoding: try JSONEncoder().encode(value), as: UTF8.self)
    }
    private func commit(_ action: String, _ label: String, _ value: JSONValue) {
        error = nil
        do {
            try check()
            let args = try encode(value)
            let result = layout.document.performScopedEngineEdit(label, expectedHistory: history, onError: { self.fail($0) }) { engine, admission in
                try engine.colorEditNative(admission: admission, expectedRevision: self.revision, action: action,
                                           swatchId: self.selected, arguments: args)
            }
            if result { reload(selectNew: action == "add") }
            else if error == nil { error = "The document already has these settings." }
        } catch { fail(error) }
    }
    func save(confirmProcess: Bool = false) {
        guard !replacesSpot || confirmProcess else {
            error = "Review replacing the spot plate with a process color."
            return
        }
        let add = current == nil
        var next = ink
        if next.mode == "Spot", next.ink.isEmpty { next.ink = name }
        commit(add ? "add" : "edit", add ? "Add Swatch" : "Edit Swatch",
               .object(["name": .string(name), "global": .bool(global || next.mode == "Spot"), "value": next.value]))
    }
    func remove(replaceWith id: String?, confirmSpot: Bool = false) {
        guard !changed, let current, id != current.id, linked.isEmpty || id != nil else { return }
        guard !removalReplacesSpot(with: id) || confirmSpot else {
            error = "Review the replacement ink for every linked slot first."
            return
        }
        commit("remove", "Remove Swatch", id.map(JSONValue.string) ?? .null)
    }

    func apply(confirmSpot: Bool = false) {
        guard let artID, let current, !changed, !styleLinked else { return }
        guard !replacesSlotSpot || confirmSpot else {
            error = "Review the replacement ink for this slot first."
            return
        }
        guard layout.document.state.selectedArtIDs == [artID] else {
            error = "The artwork selection changed. Reopen Swatches to choose the destination."
            return
        }
        do {
            try check()
            let ref = ["swatch": current.id]
            let edit: [String: Any]
            if let slot {
                var patch: [String: Any] = ["paint": ref]
                if !stops.isEmpty {
                    guard case let .string(hex) = current.value, stops.indices.contains(stop) else {
                        throw EngineError.Failed(message: "Gradient stops require an untagged sRGB swatch.")
                    }
                    var draft = ArtworkSlotDraft(slot: slot)
                    draft.stops[stop].color = hex
                    draft.stops[stop].swatch = current.global ? current.id : nil
                    patch = try draft.patch(stroke: slot.kind.type == "stroke")
                }
                edit = ["action":"set", "slot_id":slot.id, "patch":patch]
            } else {
                edit = ["action":"add", "spec":["kind":"fill", "paint":ref] as [String:Any]]
            }
            if layout.document.applyArtworkAppearanceEdit(edit, label: "Apply Swatch", artID: artID, revision: revision,
                                                         owner: history, onError: { self.fail($0) }) { reload() }
        } catch { fail(error) }
    }

    private var request: JSONValue { .object(["to": .string(target)]) }
    func preview() {
        review = nil
        error = nil
        do {
            try check()
            let engine = layout.document.engine
            let args = try encode(request)
            let json = operation == "assign"
                ? try engine.colorProfileAssign(requestJson: args, preview: true)
                : try engine.colorProfileConvert(requestJson: args, preview: true)
            review = try JSONDecoder().decode(Review.self, from: Data(json.utf8))
        } catch { fail(error) }
    }
    func applyProfile() {
        guard review != nil else { return }
        commit(operation, operation == "assign" ? "Assign CMYK Profile" : "Convert CMYK Profile", request)
    }
}
