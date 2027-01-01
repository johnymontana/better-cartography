// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import os

/// One line per event, for automated checks. Every line starts with `SPIKE `
/// and goes to standard output, written unbuffered so `simctl launch
/// --stdout=` and `--console-pty` see it at once, and to the unified log
/// (subsystem `com.bettercartography.spike.ios-engine`, category `spike`).
enum SpikeLog {
    static let subsystem = "com.bettercartography.spike.ios-engine"
    private static let logger = Logger(subsystem: subsystem, category: "spike")

    static func line(_ text: String) {
        let flat = text.split(whereSeparator: \.isNewline).joined(separator: " | ")
        let message = "SPIKE \(flat)"
        FileHandle.standardOutput.write(Data((message + "\n").utf8))
        logger.notice("\(message, privacy: .public)")
    }
}

/// Milliseconds since the app type was initialised (`EngineSpikeApp.init`),
/// the earliest point this code runs; process launch and dyld are before it.
enum SpikeClock {
    static let start = ContinuousClock.now

    static func milliseconds() -> Int {
        Int((ContinuousClock.now - start) / .milliseconds(1))
    }
}
