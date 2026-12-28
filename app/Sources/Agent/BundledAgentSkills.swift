// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation

/// The native product's single resource source; no repository or CWD fallback.
enum BundledAgentSkills {
    nonisolated static func load(manifest: CapabilityManifest) throws -> BundledSkillLibrary {
        guard let root = Bundle(for: MapDocument.self).url(forResource: "skills", withExtension: nil) else {
            throw CocoaError(.fileNoSuchFile, userInfo: [NSLocalizedDescriptionKey:
                "Bundled skills are missing. Restore the application's skills resources before asking the assistant."])
        }
        return try BundledSkillLibrary.packaged(directory: root, manifest: manifest)
    }
}
