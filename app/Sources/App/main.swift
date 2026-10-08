// Better Cartography — proprietary, see app/LICENSE.
//
// Explicit entry point. `@main` on an NSApplicationDelegate only calls
// NSApplicationMain, which instantiates the delegate from a main nib; this
// app has no nib, so the delegate must be created and installed here.
import AppKit

let application = NSApplication.shared
let appDelegate = AppDelegate()
application.delegate = appDelegate
exit(NSApplicationMain(CommandLine.argc, CommandLine.unsafeArgv))
