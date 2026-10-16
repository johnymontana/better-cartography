// Prints the window number of the concept's main window (for screencapture -l).
import CoreGraphics
let list = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as! [[String: Any]]
for w in list where (w["kCGWindowOwnerName"] as? String) == "CartographyConcept" && (w["kCGWindowLayer"] as? Int) == 0 {
    let b = w["kCGWindowBounds"] as! [String: Any]
    if (b["Height"] as! Double) > 500 { print(w["kCGWindowNumber"]!); break }
}
