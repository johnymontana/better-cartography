// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Darwin
import Foundation

/// Explicit host configuration only. This executable is an eval adapter; the
/// native application's name and bundle identifier remain unchanged.
@main struct CartoAgentRunner {
    static func main() async {
        do {
            let arguments = Array(CommandLine.arguments.dropFirst())
            guard arguments.count == 2, arguments[0] == "--configuration",
                  arguments[1].hasPrefix("/") else { throw EntryError.configurationArgument }
            let configurationURL = URL(fileURLWithPath: arguments[1]).resolvingSymlinksInPath().standardizedFileURL
            let file = try FileHandle(forReadingFrom: configurationURL)
            defer { try? file.close() }
            let data = try file.read(upToCount: HeadlessRequest.maxLineBytes + 1) ?? Data()
            let configuration = try HeadlessConfiguration.decode(data, configurationDirectory: configurationURL.deletingLastPathComponent())
            let coordinator = ResourceCoordinator(profile: configuration.resourceProfile,
                pressure: SystemMemoryPressureSource())
            try coordinator.installNativeResources()
            let library: BundledSkillLibrary?
            if configuration.mockSkillLibraryDirectory != nil { library = nil }
            else {
                guard let resources = Bundle.main.url(forResource: "skills", withExtension: nil) else { throw EntryError.missingBundledSkills }
                do { library = try BundledSkillLibrary.packaged(directory: resources,
                    manifest: CapabilityManifest(json: Engine().capabilitiesJson())) }
                catch { throw EntryError.invalidBundledSkills }
            }
            let runtime = HeadlessRuntime(configuration: configuration,
                output: HeadlessOutput(file: .standardOutput), catalog: try ModelCatalog.shipped(),
                coordinator: coordinator, skillLibrary: library)
            let input = HeadlessInput.requests(from: .standardInput) { runtime.stop() }
            try await runtime.run(input: input)
        } catch EntryError.missingBundledSkills, EntryError.invalidBundledSkills {
            try? FileHandle.standardError.write(contentsOf: Data("carto-agent-runner: bundled skills are missing or invalid; restore the product skills resources. No provider preparation started.\n".utf8))
            exit(1)
        } catch {
            // Error types carry no prompt, model output, arguments, user path or
            // table values. Private artifacts retain reproducibility details.
            let text = "carto-agent-runner: unqualified failure (\(String(reflecting: type(of: error))))\n"
            try? FileHandle.standardError.write(contentsOf: Data(text.utf8))
            exit(1)
        }
    }
    private enum EntryError: Error { case configurationArgument, missingBundledSkills, invalidBundledSkills }
}
