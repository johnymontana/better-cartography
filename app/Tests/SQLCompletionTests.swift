// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

/// `SQLCompletion`, compiled into this hostless bundle on its own (see
/// `project.yml`), so the tests never launch the app.
struct SQLCompletionTests {
    private let columns = [
        SQLCompletion.Candidate(column: "NAME", type: "VARCHAR"),
        SQLCompletion.Candidate(column: "POP_EST", type: "BIGINT"),
        SQLCompletion.Candidate(column: "POP_RANK", type: "INTEGER"),
        SQLCompletion.Candidate(column: "pop est", type: "DOUBLE"),
        SQLCompletion.Candidate(column: "1 Seen", type: "VARCHAR"),
        SQLCompletion.Candidate(column: "geom", type: "GEOMETRY"),
    ]
    private let helpers = ["color_ramp", "interpolate_linear", "step", "size_by_scale",
                           "scale_denominator", "view_bbox"].map { SQLCompletion.Candidate(helper: $0) }

    private func complete(_ text: String, caret: Int? = nil) -> (SQLCompletion.Token, [String])? {
        let caret = caret ?? (text as NSString).length
        guard let token = SQLCompletion.token(in: text, caret: caret) else { return nil }
        return (token, SQLCompletion.candidates(for: token, columns: columns, helpers: helpers).map(\.name))
    }

    @Test func columnsByPrefixIgnoringCaseThenHelpers() throws {
        let (token, names) = try #require(complete("color_ramp('viridis', POP_E"))
        #expect(token.prefix == "POP_E")
        #expect(token.range == NSRange(location: 22, length: 5))
        #expect(names == ["POP_EST"])
        #expect(try #require(complete("pop")).1 == ["POP_EST", "POP_RANK", "pop est"])
        #expect(try #require(complete("color_r")).1 == ["color_ramp"])
        #expect(try #require(complete("s")).1 == ["step", "size_by_scale", "scale_denominator"])
    }

    @Test func tilePropertiesInsertJSONExtraction() throws {
        let token = try #require(SQLCompletion.token(in: "class", caret: 5))
        let property = SQLCompletion.Candidate(jsonProperty: "class")
        #expect(SQLCompletion.candidates(for: token, columns: [property], helpers: []) == [property])
        #expect(SQLCompletion.insertion(of: property, for: token) == "properties->>'class'")
        #expect(SQLCompletion.insertion(of: .init(jsonProperty: "owner's name"), for: token)
                == "properties->>'owner''s name'")
        #expect(property.spokenDescription == "class, JSON property")
    }

    @Test func columnsCarryTheirType() {
        let candidate = SQLCompletion.Candidate(column: "POP_EST", type: "BIGINT")
        #expect(candidate.detail == "BIGINT")
        #expect(candidate.spokenDescription == "POP_EST, BIGINT column")
        #expect(SQLCompletion.Candidate(helper: "step").detail == nil)
    }

    @Test func nothingInStringsNumbersOrBeforeTyping() {
        #expect(complete("CONTINENT = 'Af") == nil)
        #expect(complete("name = 'it''s p") == nil)
        #expect(complete("POP_EST / 1") == nil)
        #expect(complete("POP_EST / 1.4e") == nil)
        #expect(complete("POP_EST > ") == nil)
        #expect(complete("") == nil)
        // After a closed string, names complete again.
        #expect(complete("CONTINENT = 'Africa' AND NA")?.1 == ["NAME"])
    }

    @Test func explicitCompleteOffersEverythingWithNothingTyped() throws {
        let token = try #require(SQLCompletion.token(in: "POP_EST > ", caret: 10, allowEmpty: true))
        #expect(token.prefix == "")
        let all = SQLCompletion.candidates(for: token, columns: columns, helpers: helpers)
        #expect(all.count == columns.count + helpers.count)
        #expect(SQLCompletion.token(in: "'a", caret: 2, allowEmpty: true) == nil)
    }

    @Test func aNameTypedOutIsNotOfferedAgain() {
        #expect(complete("NAME") == nil || complete("NAME")?.1 == [])
        #expect(complete("POP_EST")?.1 == [])
        // Typed in another case, it is still offered (to fix the case).
        #expect(complete("name")?.1 == ["NAME"])
    }

    @Test func theWholeWordAroundTheCaretIsReplaced() throws {
        // Caret after "PO" in "POP_EX + 1".
        let (token, names) = try #require(complete("POP_EX + 1", caret: 2))
        #expect(token.prefix == "PO")
        #expect(token.range == NSRange(location: 0, length: 6))
        #expect(names == ["POP_EST", "POP_RANK", "pop est"])
    }

    @Test func columnsThatNeedQuotingAreInsertedQuoted() throws {
        let (token, _) = try #require(complete("po"))
        let popEst = SQLCompletion.Candidate(column: "pop est", type: "DOUBLE")
        #expect(SQLCompletion.insertion(of: popEst, for: token) == "\"pop est\"")
        let plain = SQLCompletion.Candidate(column: "POP_EST", type: "BIGINT")
        #expect(SQLCompletion.insertion(of: plain, for: token) == "POP_EST")
        #expect(SQLCompletion.insertion(of: .init(column: "1 Seen", type: "VARCHAR"), for: token) == "\"1 Seen\"")
        #expect(SQLCompletion.insertion(of: .init(column: "order", type: "INTEGER"), for: token) == "\"order\"")
        #expect(SQLCompletion.insertion(of: .init(column: "say \"hi\"", type: "VARCHAR"), for: token)
            == "\"say \"\"hi\"\"\"")
        #expect(SQLCompletion.insertion(of: .init(column: "größe", type: "DOUBLE"), for: token) == "\"größe\"")
        #expect(SQLCompletion.insertion(of: .init(helper: "color_ramp"), for: token) == "color_ramp")
    }

    @Test func afterAnOpeningDoubleQuoteTheQuotedNameIsCompleted() throws {
        let (token, names) = try #require(complete("\"pop e"))
        #expect(token.quoted)
        #expect(token.prefix == "pop e")
        #expect(token.range == NSRange(location: 0, length: 6))
        #expect(names == ["pop est"])
        let pick = SQLCompletion.Candidate(column: "pop est", type: "DOUBLE")
        #expect(SQLCompletion.insertion(of: pick, for: token) == "\"pop est\"")
        // A closing quote already there is replaced too.
        let closed = try #require(SQLCompletion.token(in: "\"pop e\" > 1", caret: 3))
        #expect(closed.range == NSRange(location: 0, length: 7))
        #expect(closed.prefix == "po")
        // A quoted name typed out exactly is still offered, to close it.
        #expect(complete("\"1 Seen")?.1 == ["1 Seen"])
    }

    @Test func plainIdentifiersNeedNoQuotes() {
        #expect(!SQLCompletion.needsQuoting("POP_EST"))
        #expect(!SQLCompletion.needsQuoting("_x1"))
        #expect(SQLCompletion.needsQuoting("1 Seen"))
        #expect(SQLCompletion.needsQuoting("pop est"))
        #expect(SQLCompletion.needsQuoting("a-b"))
        #expect(SQLCompletion.needsQuoting("SELECT"))
        #expect(SQLCompletion.needsQuoting(""))
    }

    @Test func offsetsAreUTF16() throws {
        // "é" is one UTF-16 unit, "🗺" two: the token starts after them.
        let text = "'é🗺' || NA"
        let (token, names) = try #require(complete(text))
        #expect(token.range == NSRange(location: 9, length: 2))
        #expect(names == ["NAME"])
    }
}


@MainActor
struct SQLFieldMeasurementTests {
    @Test func resizingDuringTextStorageReplacementLeavesLiveLayoutAlone() throws {
        let view = NSTextView(frame: NSRect(x: 0, y: 0, width: 160, height: 40))
        view.font = SQLTextView.font
        let storage = try #require(view.textStorage)
        let container = try #require(view.textContainer)
        let original = container.containerSize
        let one = SQLTextView.fieldSize(width: 160, view: view, singleLine: true)

        // Match an inspector changing width during an in-flight text edit.
        storage.beginEditing()
        defer { storage.endEditing() }
        storage.replaceCharacters(in: NSRange(location: 0, length: storage.length),
                                  with: String(repeating: "Montana boundary ", count: 40))
        #expect(SQLTextView.fieldSize(width: 160, view: view, singleLine: true) == one)
        let wrapped = SQLTextView.fieldSize(width: 120, view: view, singleLine: false)
        #expect(wrapped.height > one.height)
        #expect(wrapped.height <= (one.height - 2 * SQLTextView.inset.height) * 6 + 2 * SQLTextView.inset.height)
        #expect(container.containerSize == original)
    }
}
