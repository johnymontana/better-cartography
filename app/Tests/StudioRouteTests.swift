// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor @Suite(.serialized)
struct StudioRouteTests {
    /// Inspect the actual Cocoa menu. An omitted route, an extra responder
    /// or a stale shortcut in the inventory is a regression in either direction.
    @Test func inventoryMatchesTheRunningMenu() throws {
        _ = NSApplication.shared
        let previousWindow = NSApp.windowsMenu, previousHelp = NSApp.helpMenu
        defer { NSApp.windowsMenu = previousWindow; NSApp.helpMenu = previousHelp }
        let menu = MainMenu.build()
        let root = URL(filePath: #filePath).deletingLastPathComponent()
        let file = root.appending(path: "../../docs/design/studio-routes.md").standardized
        let source = try String(contentsOf: file, encoding: .utf8)
        var expected: [String] = []
        for row in source.components(separatedBy: "## Beyond the menu bar")[0].components(separatedBy: .newlines)
            where row.hasPrefix("| ") && row.contains(" → ") {
            let cells = row.split(separator: "|").map { $0.trimmingCharacters(in: .whitespaces) }
            try #require(cells.count == 5)
            #expect(!cells[3].isEmpty && cells[4].contains("/issues/"))
            let key = cells[1].contains("on canvas") ? "—" : cells[1]
            let action = cells[2].trimmingCharacters(in: CharacterSet(charactersIn: "`"))
            let paths = cells[0] == "Map → Projection presets (4)" ?
                ["Web Mercator (EPSG:3857)", "Equal Earth (EPSG:8857)", "WGS 84 (EPSG:4326)", "Robinson (ESRI:54030)"]
                    .map { "Map → \($0)" } : [cells[0]]
            expected += paths.map { "\($0) | \(key) | \(action)" }
        }
        var actual: [String] = []
        var shortcuts: [String: [String]] = [:]
        for group in menu.items {
            let name = group.title == "Better Cartography" ? "App" : group.title
            for item in actions(in: try #require(group.submenu)) {
                let key = shortcut(item)
                let action = NSStringFromSelector(try #require(item.action)).trimmingCharacters(in: CharacterSet(charactersIn: ":"))
                actual.append("\(name) → \(item.title) | \(key) | \(action)")
                if key != "—" { shortcuts[key, default: []].append(action) }
            }
        }
        #expect(actual.count == Set(actual).count)
        let missing = Set(expected).subtracting(actual).sorted()
        let unlisted = Set(actual).subtracting(expected).sorted()
        #expect(missing == [])
        #expect(unlisted == [])
        #expect(actual.count == expected.count)
        #expect(shortcuts.filter { $0.value.count > 1 } ==
            ["⇧⌘P": ["placeImage", "chooseProjection"], "⇧⌘G": ["goToPlace", "ungroupLayoutItems"]])
    }

    private func shortcut(_ item: NSMenuItem) -> String {
        let key = item.keyEquivalent
        guard !key.isEmpty else { return "—" }
        var prefix = ""
        let flags = item.keyEquivalentModifierMask
        if flags.contains(.control) { prefix += "⌃" }
        if flags.contains(.option) { prefix += "⌥" }
        if flags.contains(.shift) || key.lowercased() != key { prefix += "⇧" }
        if flags.contains(.command) { prefix += "⌘" }
        return prefix + (key == "\r" ? "Return" : key.uppercased())
    }

    private func actions(in menu: NSMenu) -> [NSMenuItem] {
        menu.items.flatMap { item -> [NSMenuItem] in
            if let submenu = item.submenu { return actions(in: submenu) }
            return item.isSeparatorItem || item.isAlternate ? [] : [item]
        }
    }

    @Test func mapAndPageShortcutsStayExclusiveAcrossDocuments() throws {
        _ = NSApplication.shared
        let previousWindow = NSApp.windowsMenu, previousHelp = NSApp.helpMenu
        defer { NSApp.windowsMenu = previousWindow; NSApp.helpMenu = previousHelp }
        let items = actions(in: MainMenu.build())
        let blank = MapDocument(), book = MapDocument()
        defer { blank.close(); book.close() }
        blank.makeWindowControllers()
        book.makeWindowControllers()
        let first = try #require(blank.windowControllers.first as? MapWindowController)
        let second = try #require(book.windowControllers.first as? MapWindowController)
        func find(_ action: String) throws -> NSMenuItem {
            try #require(items.first { $0.action == NSSelectorFromString(action + ":") })
        }
        func verify(_ doc: MapDocument, _ host: MapWindowController, map: Bool) throws {
            let projection = try find("chooseProjection"), image = try find("placeImage")
            let go = try find("goToPlace"), ungroup = try find("ungroupLayoutItems")
            #expect(doc.validateMenuItem(projection) == map)
            #expect(!map || !host.validateMenuItem(image))
            #expect(host.validateMenuItem(go) == map)
            #expect(!host.validateMenuItem(ungroup))
            for action in ["applyAssistantProposal", "stopAssistant", "toggleAssistantComparison", "zoomToSelection"] {
                let entry = try find(action)
                #expect(!host.validateMenuItem(entry), "Unexpectedly enabled \(action)")
            }
        }
        try verify(blank, first, map: true)
        second.showLayout()
        let model = try #require(second.layoutWorkspace?.model)
        let add = try find("addMapFrame")
        #expect(!second.validateMenuItem(add))
        let history = try #require(book.undoManager)
        history.beginUndoGrouping()
        let page = model.addPage(.a4, landscape: false)
        history.endUndoGrouping()
        let sheet = try #require(page)
        #expect(second.validateMenuItem(add))
        let image = try find("placeImage")
        #expect(second.validateMenuItem(image))
        try verify(book, second, map: false)
        history.beginUndoGrouping()
        let inserted = model.addRectangle() && model.addRectangle()
        history.endUndoGrouping()
        try #require(inserted)
        let marks = LayoutArtItem.decodeList(try book.engine.artList(pageId: sheet.id))
        try #require(marks.count == 2)
        model.selectItems(marks.map(\.id))
        history.beginUndoGrouping()
        let grouped = model.groupSelection()
        history.endUndoGrouping()
        try #require(grouped)
        let ungroup = try find("ungroupLayoutItems")
        #expect(second.validateMenuItem(ungroup))
        let place = try find("goToPlace")
        #expect(!second.validateMenuItem(place))
        #expect(!first.validateMenuItem(ungroup))
        try verify(blank, first, map: true)
        #expect(!first.validateMenuItem(add))
        let choices = items.filter { $0.action == #selector(MapWindowController.chooseStudioMode(_:)) }
        #expect(choices.count == StudioMode.allCases.count)
        for mode in [StudioMode.drawing, .proof, .workbench] {
            let choice = try #require(choices.first { $0.tag == mode.rawValue })
            #expect(second.validateMenuItem(choice))
            second.chooseStudioMode(choice)
            #expect(second.studio.mode == mode)
            #expect(first.studio.mode == .workbench)
            if mode == .proof {
                #expect(!second.validateMenuItem(add))
                #expect(!second.validateMenuItem(image))
            }
        }
    }
}
