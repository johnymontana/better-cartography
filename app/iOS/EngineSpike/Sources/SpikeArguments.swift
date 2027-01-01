// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// The launch arguments of the spike, for automated checks:
///
///     --sample tetons|vector|empty    the bundled package to open (default tetons); `empty` opens
///                                     none and draws the engine's untitled document (diagnosis only)
///     --extent minx,miny,maxx,maxy    the first extent, in map CRS units (default: the document's view)
///     --probe                         run the engine checks and print one line each
///     --skip-runtime-init             do not call initializeBundledRuntime (diagnosis only)
///     --exit-after <seconds>          exit this long after the first-frame verdict (after the scripted
///                                     steps, when `--tour` or `--save-roundtrip` is given)
///     --overlay full|compact|off      the status label: everything at the top (default), a few lines at
///                                     the bottom so a screenshot shows the whole map, or none
///     --tour                          after the first frame, zoom in, pan and zoom back out the way the
///                                     gestures do (live frames, then one settled frame per stop)
///     --tour-hold <seconds>           how long each stop of the tour stays on screen (default 2.5)
///     --save-roundtrip                after the first frame (and the tour): change the document, write it
///                                     to a new package with the engine's package writer, reopen that
///                                     package in a new engine, compare, and draw the reopened document
///
/// Anything else that starts with `--` is reported as a problem and stops the
/// launch; single-dash arguments are the system's (`-AppleLanguages`).
enum OverlayStyle: String, Sendable {
    case full
    case compact
    case off
}

struct SpikeArguments: Sendable {
    var sample = SampleKind.tetons
    var extent: [Double]?
    var probe = false
    var skipRuntimeInit = false
    var exitAfterSeconds: Double?
    var overlay = OverlayStyle.full
    var tour = false
    var tourHoldSeconds = 2.5
    var saveRoundTrip = false
    var problems: [String] = []

    /// Steps run after the first frame; `SPIKE script done ok|FAIL` ends them.
    var hasScript: Bool { tour || saveRoundTrip }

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
            case "--overlay":
                guard let text = value(of: argument) else { continue }
                if let style = OverlayStyle(rawValue: text.lowercased()) {
                    parsed.overlay = style
                } else {
                    parsed.problems.append("--overlay takes full, compact or off, not \(text)")
                }
            case "--tour":
                parsed.tour = true
            case "--tour-hold":
                guard let text = value(of: argument) else { continue }
                if let seconds = Double(text), seconds.isFinite, seconds >= 0 {
                    parsed.tourHoldSeconds = seconds
                } else {
                    parsed.problems.append("--tour-hold takes seconds, not \(text)")
                }
            case "--save-roundtrip":
                parsed.saveRoundTrip = true
            default:
                if argument.hasPrefix("--") { parsed.problems.append("unknown argument \(argument)") }
            }
        }
        return parsed
    }
}
