// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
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
            let file = try FileHandle(forReadingFrom: URL(fileURLWithPath: arguments[1]))
            defer { try? file.close() }
            let data = try file.read(upToCount: HeadlessRequest.maxLineBytes + 1) ?? Data()
            let configuration = try HeadlessConfiguration.decode(data)
            let coordinator = ResourceCoordinator(profile: configuration.resourceProfile,
                pressure: SystemMemoryPressureSource())
            try coordinator.installNativeResources()
            let runtime = HeadlessRuntime(configuration: configuration,
                output: HeadlessOutput(file: .standardOutput), catalog: try ModelCatalog.shipped(),
                coordinator: coordinator)
            let input = HeadlessInput.requests(from: .standardInput) { runtime.stop() }
            try await runtime.run(input: input)
        } catch {
            // Error types carry no prompt, model output, arguments, user path or
            // table values. Private artifacts retain reproducibility details.
            let text = "carto-agent-runner: unqualified failure (\(String(reflecting: type(of: error))))\n"
            try? FileHandle.standardError.write(contentsOf: Data(text.utf8))
            exit(1)
        }
    }
    private enum EntryError: Error { case configurationArgument }
}
