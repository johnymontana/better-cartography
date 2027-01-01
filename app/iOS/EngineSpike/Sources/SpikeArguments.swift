// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The launch arguments of the spike, for automated checks:
///
///     --sample tetons|vector|empty    the bundled package to open (default tetons); `empty` opens
///                                     none and draws the engine's untitled document (diagnosis only)
///     --extent minx,miny,maxx,maxy    the first extent, in map CRS units (default: the document's view)
///     --probe                         run the engine checks and print one line each
///     --skip-runtime-init             do not call initializeBundledRuntime (diagnosis only)
///     --exit-after <seconds>          exit this long after the first-frame verdict
///
/// Anything else that starts with `--` is reported as a problem and stops the
/// launch; single-dash arguments are the system's (`-AppleLanguages`).
struct SpikeArguments: Sendable {
    var sample = SampleKind.tetons
    var extent: [Double]?
    var probe = false
    var skipRuntimeInit = false
    var exitAfterSeconds: Double?
    var problems: [String] = []

    static func parse(_ arguments: [String] = Array(CommandLine.arguments.dropFirst())) -> SpikeArguments {
        var parsed = SpikeArguments()
        var rest = arguments[...]
        func value(of flag: String) -> String? {
            guard let next = rest.first, !next.hasPrefix("--") else {
                parsed.problems.append("\(flag) needs a value")
                return nil
            }
            rest = rest.dropFirst()
            return next
        }
        while let argument = rest.first {
            rest = rest.dropFirst()
            switch argument {
            case "--sample":
                guard let text = value(of: argument) else { continue }
                if let kind = SampleKind(rawValue: text.lowercased()) {
                    parsed.sample = kind
                } else {
                    parsed.problems.append("--sample takes tetons, vector or empty, not \(text)")
                }
            case "--extent":
                guard let text = value(of: argument) else { continue }
                let numbers = text.split(separator: ",", omittingEmptySubsequences: false)
                    .map { Double($0.trimmingCharacters(in: .whitespaces)) }
                if numbers.count == 4, let box = numbers as? [Double], box.allSatisfy(\.isFinite),
                   box[0] < box[2], box[1] < box[3] {
                    parsed.extent = box
                } else {
                    parsed.problems.append("--extent takes minx,miny,maxx,maxy with minx < maxx and miny < maxy, not \(text)")
                }
            case "--probe":
                parsed.probe = true
            case "--skip-runtime-init":
                parsed.skipRuntimeInit = true
            case "--exit-after":
                guard let text = value(of: argument) else { continue }
                if let seconds = Double(text), seconds.isFinite, seconds >= 0 {
                    parsed.exitAfterSeconds = seconds
                } else {
                    parsed.problems.append("--exit-after takes seconds, not \(text)")
                }
            default:
                if argument.hasPrefix("--") { parsed.problems.append("unknown argument \(argument)") }
            }
        }
        return parsed
    }
}
