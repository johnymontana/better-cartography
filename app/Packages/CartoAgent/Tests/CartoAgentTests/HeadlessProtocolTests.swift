// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite struct HeadlessProtocolTests {
    @Test func fragmentedAndCRLFLinesHaveTheSameMeaning() throws {
        var framer = HeadlessJSONLFramer()
        let source = "{\"protocol\":1,\"type\":\"stop\"}\r\n{\"protocol\":1,\"type\":\"finish\"}\n"
        var decoded: [HeadlessRequest] = []
        for byte in source.utf8 {
            for line in try framer.append(Data([byte])) { decoded.append(try HeadlessRequest.decode(line)) }
        }
        try framer.finish()
        #expect(decoded == [.stop, .finish])
    }

    @Test func malformedVersionsAndInjectedConfigurationAreRejected() throws {
        let messages = [
            #"{"protocol":2,"type":"stop"}"#,
            #"{"protocol":1,"type":"stop","shell":"touch /tmp/pwn"}"#,
            #"{"protocol":1,"type":"turn","index":-1,"turn":{}}"#,
            #"{"protocol":1,"type":"start","task_id":"../escape","package":"/tmp/a","out_dir":"/tmp/b","limits":{}}"#,
            #"{"protocol":1,"type":"start","task_id":"task","package":"https://x/a","out_dir":"/tmp/b","limits":{}}"#,
            "{invalid", "[]",
        ]
        for message in messages {
            #expect(throws: (any Error).self) { try HeadlessRequest.decode(Data(message.utf8)) }
        }
    }

    @Test func unterminatedOversizedInputNeverBecomesSuccessAtEOF() throws {
        var framer = HeadlessJSONLFramer()
        let chunk = Data(repeating: 32, count: 64 * 1_024)
        for _ in 0..<16 { #expect(try framer.append(chunk).isEmpty) }
        #expect(throws: HeadlessProtocolError.lineTooLarge) { try framer.append(Data([32])) }
        #expect(throws: HeadlessProtocolError.truncatedLine) { try framer.finish() }
        #expect(throws: HeadlessProtocolError.chunkTooLarge) { try framer.append(Data(repeating: 32, count: chunk.count + 1)) }
    }

    @Test func independentFramersCannotMixDocumentRequests() throws {
        var a = HeadlessJSONLFramer()
        var b = HeadlessJSONLFramer()
        #expect(try a.append(Data(#"{"protocol":1,"type":"turn","index":0,"turn":{"turn":"prompt","text":"A"}}"#.utf8)).isEmpty)
        #expect(try b.append(Data(#"{"protocol":1,"type":"turn","index":0,"turn":{"turn":"prompt","text":"B"}}"#.utf8)).isEmpty)
        let first = try #require(try a.append(Data([10])).first)
        let second = try #require(try b.append(Data([10])).first)
        #expect(try HeadlessRequest.decode(first) != HeadlessRequest.decode(second))
    }
}
