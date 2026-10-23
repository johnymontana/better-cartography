// Prints the smallest main-layer window belonging to the exact concept process (the sheet).
import CoreGraphics
let pid = CommandLine.arguments.dropFirst().first.flatMap(Int32.init)
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
let owned = windows.filter {
    ($0[kCGWindowOwnerName as String] as? String) == "CartographyConcept"
        && ($0[kCGWindowLayer as String] as? Int) == 0
        && (pid == nil || ($0[kCGWindowOwnerPID as String] as? Int32) == pid)
}
func area(_ w: [String: Any]) -> Double {
    guard let b = w[kCGWindowBounds as String] as? [String: Double] else { return 0 }
    return (b["Width"] ?? 0) * (b["Height"] ?? 0)
}
if let window = owned.min(by: { area($0) < area($1) }), let number = window[kCGWindowNumber as String] as? Int {
    print(number)
}
