import XCTest
@testable import AftersweepCore

/// lsof escapes the names it prints; the in-use check must read them back. Every lsof here is a fake script in the
/// test's temp folder that prints fixed text.
final class LsofNamesTests: XCTestCase {
    let mac = FakeMac()
    var home: URL { mac.layout.home }

    /// A fake lsof that prints `lines` (each its own line, bytes exactly as given) and succeeds.
    func fakeLsof(_ lines: [String]) throws -> URL {
        let text = mac.root.appendingPathComponent("lsof-\(UUID().uuidString).txt")
        try Data((lines.map { $0 + "\n" }.joined()).utf8).write(to: text)
        return try script("exec cat '\(text.path)'")
    }

    func script(_ body: String) throws -> URL {
        let u = mac.root.appendingPathComponent("fake-lsof-\(UUID().uuidString)")
        try "#!/bin/sh\n\(body)\n".write(to: u, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: u.path)
        return u
    }

    func dirs(_ lines: [String]) throws -> [String]? {
        AgentLeftoverDetector.processDirectories(lsof: try fakeLsof(["p1", "fcwd"] + lines), timeout: 10)
    }

    /// How lsof (LC_ALL=C) prints a name.
    func lsofText(_ path: String) -> String {
        Array(path.utf8).map { b -> String in
            switch b {
            case 0x5c: return "\\\\"
            case 0x0a: return "\\n"
            case 0x09: return "\\t"
            case 0x0d: return "\\r"
            case 0x08: return "\\b"
            case 0x0c: return "\\f"
            case 0x00..<0x20: return "^" + String(UnicodeScalar(b + 0x40))
            case 0xff: return "^?"
            case 0x7f...: return String(format: "\\x%02x", b)
            default: return String(UnicodeScalar(b))
            }
        }.joined()
    }

    func testRunsLsofInTheCLocale() throws {
        let lsof = try script("printf 'p1\\nn/%s\\n' \"$LC_ALL\"")
        XCTAssertEqual(AgentLeftoverDetector.processDirectories(lsof: lsof, timeout: 10), ["/C"])
    }

    func testAccentedNameIsReadBack() throws {
        XCTAssertEqual(try dirs(["n/Users/me/caf\\xc3\\xa9/src"]), ["/Users/me/café/src"])
        XCTAssertEqual(try dirs(["n/Users/me/\\xC3\\x89t\\xc3\\xa9"]), ["/Users/me/Été"])
        XCTAssertEqual(try dirs(["n/a/del\\x7f"]), ["/a/del\u{7f}"])
    }

    func testBackslashAndNamedEscapes() throws {
        XCTAssertEqual(try dirs(["n/a/back\\\\slash"]), ["/a/back\\slash"])
        XCTAssertEqual(try dirs(["n/a/new\\nline"]), ["/a/new\nline"])
        XCTAssertEqual(try dirs(["n/a/a\\tb"]), ["/a/a\tb"])
        XCTAssertEqual(try dirs(["n/a/\\r\\b\\f"]), ["/a/\r\u{08}\u{0c}"])
    }

    func testOtherControlCharactersAndTheirLiteralLookalikes() throws {
        // `^A` is control-A or the two characters `^A`: both readings count.
        XCTAssertEqual(Set(try XCTUnwrap(try dirs(["n/a/x^A"]))), ["/a/x\u{01}", "/a/x^A"])
        XCTAssertEqual(Set(try XCTUnwrap(try dirs(["n/a/esc^["]))), ["/a/esc\u{1b}", "/a/esc^["])
        // A `^` that can't start a control character is only itself.
        XCTAssertEqual(try dirs(["n/a/x^a^", "n/b/^"]), ["/a/x^a^", "/b/^"])
    }

    /// lsof prints byte 0xff as `^?` (0x7f and 0x80-0xfe as `\xNN`): `^?` is 0xff or the two characters `^?`.
    func testByteFFPrintsAsCaretQuestionMark() throws {
        let raw = Array("/a/x".utf8)
        XCTAssertEqual(lsofText("/a/x^?"), "/a/x^?")
        XCTAssertEqual(Set(try XCTUnwrap(AgentLeftoverDetector.lsofReadings(Array("/a/x^?y".utf8)))),
                       [raw + [0xff, UInt8(ascii: "y")], raw + Array("^?y".utf8)])
        XCTAssertEqual(AgentLeftoverDetector.lsofReadings(Array("/a/x\\xfe".utf8)), [raw + [0xfe]])
        // As a String the byte becomes U+FFFD (APFS can't hold a name that isn't UTF-8, so no candidate is that
        // folder); the folder before it still counts as in use, and the literal reading is kept.
        let dirs = try XCTUnwrap(try dirs(["n/a/x/\\xc3\\xa9^?"]))
        XCTAssertEqual(Set(dirs), ["/a/x/é\u{fffd}", "/a/x/é^?"])
        XCTAssertTrue(dirs.allSatisfy { $0.hasPrefix("/a/x/") })
    }

    /// `x^\ny` (a literal `^`, a backslash, then `n`) prints as `x^\\ny`: the literal reading must go on AT the
    /// backslash and read `\\` as one backslash; the control reading reads `^\` as 0x1c, then `\n`.
    func testCaretBeforeAnEscapedBackslash() throws {
        XCTAssertEqual(Set(try XCTUnwrap(try dirs(["n/a/x^\\\\ny"]))), ["/a/x^\\ny", "/a/x\u{1c}\ny"])
        XCTAssertEqual(lsofText("/a/x^\\ny"), "/a/x^\\\\ny")
        // `^\q`: only the control reading is something lsof writes.
        XCTAssertEqual(try dirs(["n/a/^\\q"]), ["/a/\u{1c}q"])
    }

    func testUnknownOrCutOffEscapeIsUnknown() throws {
        XCTAssertNil(try dirs(["n/a/fine", "n/a/odd\\qname"]))
        XCTAssertNil(try dirs(["n/a/fine", "n/a/ends\\"]))
        XCTAssertNil(try dirs(["n/a/fine", "n/a/half\\x4"]))
        XCTAssertNil(try dirs(["n/a/fine", "n/a/nothex\\xzz"]))
    }

    func testTooManyReadingsIsUnknown() throws {
        let six = "n/a/" + String(repeating: "^A", count: 6)
        XCTAssertEqual(try dirs([six])?.count, 64)
        XCTAssertNil(try dirs(["n/a/fine", six + "^A"]))
    }

    /// End to end: folders whose names lsof escapes are seen as in use, never idle.
    func testEscapedNamesMarkTheRealFoldersInUse() throws {
        let repo = mac.gitRepo(home.appendingPathComponent("proj"))
        let names = ["café", "back\\slash", "tab\there", "amb\u{01}", "amb^A", "x^\\ny", "idle"]
        var folders: [String: URL] = [:]
        for (i, name) in names.enumerated() {
            let wt = home.appendingPathComponent(name)
            mac.git(["worktree", "add", "-q", wt.path, "-b", "b\(i)"], in: repo)
            mac.age(wt, days: 2)
            folders[name] = AgentLeftoverDetector.canonical(wt)
        }
        let printed = ["café", "back\\slash", "tab\there", "amb^A", "x^\\ny"]
            .map { "n" + lsofText(folders[$0]!.path + "/sub") }
        // The file system may keep `é` composed or as `e` + U+0301; either way lsof escapes it.
        XCTAssertTrue(printed.contains { $0.hasSuffix("/caf\\xc3\\xa9/sub") || $0.hasSuffix("/cafe\\xcc\\x81/sub") },
                      "\(printed)")
        let lsof = try fakeLsof(["p1", "fcwd"] + printed)
        let d = AgentLeftoverDetector(layout: mac.layout, now: Date().addingTimeInterval(2 * 86_400),
                                      processDirectories: { AgentLeftoverDetector.processDirectories(lsof: lsof, timeout: 10) })
        for name in names {
            let item = try XCTUnwrap(d.classify(folders[name]!), name)
            // Only `amb^A` is printed, and it reads as control-A too, so it marks both `amb` folders.
            XCTAssertEqual(item.inUse, name != "idle", name)
        }
    }
}
