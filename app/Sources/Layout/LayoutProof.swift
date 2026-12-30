// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import CryptoKit
import SwiftUI

/// The viewer's proof choice travels with this document's identity on this Mac.
/// No profile path, ICC data or display transform is written to the project.
struct LayoutProofSettings: Codable, Equatable {
    var enabled = false
    var profile = ""
    var intent = "relative_colorimetric"
    var paper = false
    var black = true
}

@MainActor @Observable
final class LayoutProof {
    struct Profile: Identifiable {
        let id: String
        let name: String
        let bytes: Data
    }

    let plates = LayoutSeparations()
    private let engine: Engine
    private let defaults: UserDefaults
    private var key: String { "LayoutProof.v1." + engine.documentId() }
    private(set) var settings = LayoutProofSettings()
    private(set) var profiles: [Profile] = []
    private(set) var cube: Data?
    private(set) var problem: String?
    private(set) var name: String?
    @ObservationIgnored weak var window: NSWindow?

    init(engine: Engine, defaults: UserDefaults = .standard) {
        self.engine = engine
        self.defaults = defaults
        restore()
    }

    func restore() {
        settings = defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(LayoutProofSettings.self, from: $0) }
            ?? LayoutProofSettings()
        profiles = []
        refresh()
    }

    /// Keep the original document's choice when Save As forks its identity.
    func remember() {
        guard settings != LayoutProofSettings() else { defaults.removeObject(forKey: key); return }
        if let data = try? JSONEncoder().encode(settings) { defaults.set(data, forKey: key) }
    }

    func loadProfiles() {
        guard profiles.isEmpty else { return }
        var seen = Set<String>()
        var choices = [Profile]()
        func add(_ bytes: Data, _ name: String) {
            guard bytes.count <= 16 * 1024 * 1024, bytes.count >= 128,
                  bytes[12..<20].elementsEqual("prtrCMYK".utf8) else { return }
            let id = Data(SHA256.hash(data: bytes)).base64EncodedString()
            if seen.insert(id).inserted { choices.append(Profile(id: id, name: name, bytes: bytes)) }
        }
        for asset in engine.listAssets() where asset.bytes <= 16 * 1024 * 1024 {
            guard ["icc", "icm"].contains((asset.name as NSString).pathExtension.lowercased()),
                  let data = try? engine.assetData(name: asset.name) else { continue }
            add(data, NSColorSpace(iccProfileData: data)?.localizedName ?? asset.name)
        }
        let spaces = [NSColorSpace.genericCMYK] + NSColorSpace.availableColorSpaces(with: .cmyk)
        for space in spaces {
            if let data = space.iccProfileData { add(data, space.localizedName ?? "CMYK") }
        }
        profiles = choices
        if settings.profile.isEmpty { settings.profile = choices.first?.id ?? "" }
    }

    func change<T>(_ path: WritableKeyPath<LayoutProofSettings, T>, to value: T) {
        settings[keyPath: path] = value
        refresh()
        remember()
    }

    private func refresh() {
        cube = nil
        name = nil
        problem = nil
        defer { window?.subtitle = name.map { "Proofing " + $0 } ?? "" }
        guard settings.enabled else { return }
        loadProfiles()
        guard let choice = profiles.first(where: { $0.id == settings.profile }) else {
            problem = "Proof unavailable. Choose a CMYK print profile or install it in ColorSync and reopen this document."
            return
        }
        do {
            cube = try engine.pageProofCube(profile: choice.bytes, intent: settings.intent,
                                            paper: settings.paper, black: settings.black)
            name = choice.name
        } catch {
            problem = "Proof unavailable. Choose a different CMYK print profile. " + String(describing: error)
        }
    }

    func show(in window: NSWindow?) {
        self.window = window
        window?.subtitle = name.map { "Proofing " + $0 } ?? ""
    }

    func hide() {
        window?.subtitle = ""
        window = nil
    }
}

@MainActor
struct LayoutProofBadge: View {
    let proof: LayoutProof

    var body: some View {
        if proof.plates.enabled {
            let status = proof.plates.failure != nil ? "Plate preview unavailable"
                : proof.plates.loading ? "Preparing plates…" : "Plate preview · \(proof.plates.hidden.count) hidden"
            Label(status, systemImage: "square.3.layers.3d")
                .font(.callout.weight(.medium)).padding(6).background(.regularMaterial, in: Capsule())
        }
        if let name = proof.name {
            Label("Proofing \(name) — color values unchanged", systemImage: "eye")
                .font(.callout.weight(.medium)).padding(.horizontal, 12).padding(.vertical, 6)
                .background(.regularMaterial, in: Capsule())
        } else if let problem = proof.problem {
            Label(problem, systemImage: "exclamationmark.triangle")
                .font(.callout).padding(8).frame(maxWidth: 300)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
        }
    }
}

@MainActor
struct LayoutProofInspector: View {
    let proof: LayoutProof
    var review: StudioProofSession? = nil

    private func binding<T>(_ path: WritableKeyPath<LayoutProofSettings, T>) -> Binding<T> {
        Binding(get: { proof.settings[keyPath: path] }, set: { proof.change(path, to: $0) })
    }

    var body: some View {
        Form {
            Section("Soft Proof") {
                Toggle("Proof Colors", isOn: binding(\.enabled))
                    .accessibilityIdentifier("ProofColors")
                Picker("Simulate", selection: binding(\.profile)) {
                    if !proof.profiles.contains(where: { $0.id == proof.settings.profile }) {
                        Text("Unavailable").tag(proof.settings.profile)
                    }
                    ForEach(proof.profiles) { profile in Text(profile.name).tag(profile.id) }
                }
                Picker("Rendering intent", selection: binding(\.intent)) {
                    Text("Relative colorimetric").tag("relative_colorimetric")
                    Text("Perceptual").tag("perceptual")
                    Text("Saturation").tag("saturation")
                    Text("Absolute colorimetric").tag("absolute_colorimetric")
                }
                Toggle("Simulate paper color", isOn: binding(\.paper))
                Toggle("Simulate black ink", isOn: Binding(
                    get: { proof.settings.paper || proof.settings.black },
                    set: { proof.change(\.black, to: $0) }))
                    .disabled(proof.settings.paper)
                    .help("Paper simulation includes the press’s black ink.")
            }
            if let problem = proof.problem { Text(problem).foregroundStyle(.red) }
            if let review {
                Section("Screen check") {
                    Picker("Preview", selection: Binding(get: { review.vision }, set: { review.vision = $0 })) {
                        ForEach(StudioVision.allCases, id: \.self) { check in
                            Text(check.rawValue).tag(check)
                        }
                    }
                    Text(review.vision.explanation).font(.caption).foregroundStyle(.secondary)
                }
            }
            LayoutSeparationsInspector(plates: review?.plates ?? proof.plates)
            Text("Profiles come from this document and ColorSync. Only the soft proof settings are saved on this Mac for this document. Artwork and exports keep their original colors.")
                .font(.callout).foregroundStyle(.secondary)
        }
        .formStyle(.grouped)
        .onAppear { proof.loadProfiles() }
    }
}
