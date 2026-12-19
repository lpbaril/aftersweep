import Foundation
import XCTest

/// The `aftersweep scan --json` document (schema 1, `cli/docs/json-schema-v1.md`) as the Mac app
/// will read it once it calls the CLI. Decoding the CLI's golden file here keeps the two from
/// drifting apart: the Rust tests check that `scan --json` still produces that file.
enum CLIScanV1 {
    struct Document: Decodable {
        let schema: Int
        let groups: [Group]
        let protected: Protected
        let problems: [Problem]
    }

    struct LosslessPath: Decodable {
        let utf8: String?
        let bytesB64: String?
        let utf16B64: String?

        enum CodingKeys: String, CodingKey {
            case utf8
            case bytesB64 = "bytes_b64"
            case utf16B64 = "utf16_b64"
        }
    }

    struct Path: Decodable {
        let display: String
        let path: LosslessPath
    }

    struct Problem: Decodable {
        let code: String
        let text: String
    }

    struct Group: Decodable {
        let project: Path?
        let itemCount: Int
        let knownBytes: UInt64
        let totalBytes: UInt64?
        let sizesUnknown: Int
        let totalExcludesNested: Bool
        let items: [Item]

        enum CodingKeys: String, CodingKey {
            case project, items
            case itemCount = "item_count"
            case knownBytes = "known_bytes"
            case totalBytes = "total_bytes"
            case sizesUnknown = "sizes_unknown"
            case totalExcludesNested = "total_excludes_nested"
        }
    }

    struct List: Decodable {
        let count: Int
        let truncated: Bool
        let paths: [Path]
    }

    struct InUse: Decodable {
        let state: String
        let why: String?
    }

    struct Author: Decodable {
        let agent: String
        let agentName: String
        let conversationID: String?
        let matched: Bool

        enum CodingKeys: String, CodingKey {
            case agent, matched
            case agentName = "agent_name"
            case conversationID = "conversation_id"
        }
    }

    struct Location: Decodable {
        let kind: String
        let provider: String?
        let reason: String?
    }

    struct Item: Decodable {
        let kind: String
        let path: Path
        let project: Path?
        let inside: Path?
        let sizeBytes: UInt64?
        let modified: String?
        let branch: String?
        let head: String?
        let detached: Bool
        let unpushed: Int?
        let dirty: List?
        let ignoredOther: List?
        let hasStash: Bool?
        let inUse: InUse
        let markers: [String]
        let author: Author?
        let location: Location
        let problems: [Problem]
        let removable: Bool
        let needsPerson: Bool

        enum CodingKeys: String, CodingKey {
            case kind, path, project, inside, modified, branch, head, detached, unpushed, dirty
            case markers, author, location, problems, removable
            case sizeBytes = "size_bytes"
            case ignoredOther = "ignored_other"
            case hasStash = "has_stash"
            case inUse = "in_use"
            case needsPerson = "needs_person"
        }
    }

    struct Refused: Decodable {
        let path: Path
        let reasons: [Problem]
        let namedIn: [Path]
        let named: [Path]
        let item: Item

        enum CodingKeys: String, CodingKey {
            case path, reasons, named, item
            case namedIn = "named_in"
        }
    }

    struct Named: Decodable {
        let path: Path
        let namedIn: [Path]

        enum CodingKeys: String, CodingKey {
            case path
            case namedIn = "named_in"
        }
    }

    struct Protected: Decodable {
        let refused: [Refused]
        let namedOnly: [Named]

        enum CodingKeys: String, CodingKey {
            case refused
            case namedOnly = "named_only"
        }
    }

    static let kinds: Set<String> = ["worktree", "orphan_worktree", "task_folder", "task_clone", "regenerable"]
    static let inUseStates: Set<String> = ["no", "yes", "unknown"]
    static let agents: Set<String> = ["codex", "claude", "bb"]
    static let locations: Set<String> = ["local", "cloud", "network", "wsl", "unknown"]
}

final class CLIGoldenTests: XCTestCase {
    /// `cli/tests/golden/scan-v1.json`, found from this file's place in the repository.
    private var goldenFile: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AftersweepCoreTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // repository
            .appendingPathComponent("cli/tests/golden/scan-v1.json")
    }

    /// Synthesized `Decodable` reads optional fields with `decodeIfPresent`, so a renamed or dropped
    /// nullable field would still decode. Every object's keys are compared with the schema's here.
    func testCLIGoldenScanHasEveryFieldOfSchema1() throws {
        let data = try Data(contentsOf: goldenFile)
        let doc = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        func object(_ value: Any?, _ what: String) -> [String: Any] {
            guard let o = value as? [String: Any] else {
                XCTFail("\(what) is not an object")
                return [:]
            }
            return o
        }
        func array(_ value: Any?, _ what: String) -> [Any] {
            guard let a = value as? [Any] else {
                XCTFail("\(what) is not an array")
                return []
            }
            return a
        }
        func keys(_ o: [String: Any], _ expected: Set<String>, _ what: String) {
            XCTAssertEqual(Set(o.keys), expected, what)
        }
        func path(_ value: Any?, _ what: String) {
            let p = object(value, what)
            keys(p, ["display", "path"], what)
            let native = object(p["path"], what + ".path")
            XCTAssertEqual(native.count, 1, what)
            XCTAssertTrue(Set(native.keys).isSubset(of: ["utf8", "bytes_b64", "utf16_b64"]), what)
        }
        func optionalPath(_ value: Any?, _ what: String) {
            if !(value is NSNull) { path(value, what) }
        }
        func problems(_ value: Any?, _ what: String) {
            for p in array(value, what) { keys(object(p, what), ["code", "text"], what) }
        }
        func list(_ value: Any?, _ what: String) {
            if value is NSNull { return }
            let l = object(value, what)
            keys(l, ["count", "truncated", "paths"], what)
            for p in array(l["paths"], what) { path(p, what) }
        }
        func item(_ value: Any?, _ what: String) {
            let i = object(value, what)
            keys(i, ["kind", "path", "project", "inside", "size_bytes", "modified", "branch", "head",
                     "detached", "unpushed", "dirty", "ignored_other", "has_stash", "in_use", "markers",
                     "author", "location", "problems", "removable", "needs_person"], what)
            path(i["path"], what + ".path")
            optionalPath(i["project"], what + ".project")
            optionalPath(i["inside"], what + ".inside")
            list(i["dirty"], what + ".dirty")
            list(i["ignored_other"], what + ".ignored_other")
            let inUse = object(i["in_use"], what + ".in_use")
            keys(inUse, inUse["state"] as? String == "no" ? ["state"] : ["state", "why"], what + ".in_use")
            let location = object(i["location"], what + ".location")
            let extra: [String: Set<String>] = ["cloud": ["kind", "provider"], "unknown": ["kind", "reason"]]
            keys(location, extra[location["kind"] as? String ?? ""] ?? ["kind"], what + ".location")
            if !(i["author"] is NSNull) {
                keys(object(i["author"], what + ".author"),
                     ["agent", "agent_name", "conversation_id", "matched"], what + ".author")
            }
            problems(i["problems"], what + ".problems")
        }

        keys(doc, ["schema", "groups", "protected", "problems"], "document")
        problems(doc["problems"], "problems")
        for g in array(doc["groups"], "groups") {
            let group = object(g, "group")
            keys(group, ["project", "item_count", "known_bytes", "total_bytes", "sizes_unknown",
                         "total_excludes_nested", "items"], "group")
            optionalPath(group["project"], "group.project")
            for i in array(group["items"], "group.items") { item(i, "item") }
        }
        let protected = object(doc["protected"], "protected")
        keys(protected, ["refused", "named_only"], "protected")
        for r in array(protected["refused"], "refused") {
            let refused = object(r, "refused")
            keys(refused, ["path", "reasons", "named_in", "named", "item"], "refused")
            path(refused["path"], "refused.path")
            problems(refused["reasons"], "refused.reasons")
            for p in array(refused["named_in"], "refused.named_in") { path(p, "refused.named_in") }
            for p in array(refused["named"], "refused.named") { path(p, "refused.named") }
            item(refused["item"], "refused.item")
        }
        for n in array(protected["named_only"], "named_only") {
            let named = object(n, "named_only")
            keys(named, ["path", "named_in"], "named_only")
            path(named["path"], "named_only.path")
            for p in array(named["named_in"], "named_only.named_in") { path(p, "named_only.named_in") }
        }
    }

    func testCLIGoldenScanDecodes() throws {
        let data = try Data(contentsOf: goldenFile)
        let doc = try JSONDecoder().decode(CLIScanV1.Document.self, from: data)
        XCTAssertEqual(doc.schema, 1)
        XCTAssertFalse(doc.groups.isEmpty)
        let items = doc.groups.flatMap(\.items) + doc.protected.refused.map(\.item)
        XCTAssertEqual(Set(items.map(\.kind)), ["worktree", "task_folder"])
        for item in items {
            XCTAssertTrue(CLIScanV1.kinds.contains(item.kind), item.kind)
            XCTAssertTrue(CLIScanV1.inUseStates.contains(item.inUse.state), item.inUse.state)
            XCTAssertTrue(CLIScanV1.locations.contains(item.location.kind), item.location.kind)
            XCTAssertTrue(item.markers.allSatisfy(CLIScanV1.agents.contains))
            if let author = item.author { XCTAssertTrue(CLIScanV1.agents.contains(author.agent)) }
            XCTAssertFalse(item.removable, "stage 1 never offers removal")
            XCTAssertNotNil(item.path.path.utf8)
        }
        for group in doc.groups {
            XCTAssertEqual(group.itemCount, group.items.count)
            XCTAssertTrue(group.totalExcludesNested)
        }
        XCTAssertEqual(doc.protected.refused.count, 1)
        XCTAssertEqual(doc.protected.refused.first?.reasons.map(\.code), ["protected_data"])
        XCTAssertEqual(doc.protected.namedOnly.count, 1)
        // Concrete values of the golden scan (sizes, times and commit ids are placeholders).
        let worktree = try XCTUnwrap(items.first { $0.kind == "worktree" })
        XCTAssertEqual(worktree.branch, "task-1")
        XCTAssertEqual(worktree.unpushed, 1)
        XCTAssertNotNil(worktree.sizeBytes)
        XCTAssertNotNil(worktree.modified)
        XCTAssertEqual(worktree.dirty?.count, 0)
        XCTAssertNotNil(worktree.project)
        let task = try XCTUnwrap(doc.groups.flatMap(\.items).first { $0.kind == "task_folder" })
        XCTAssertEqual(task.author?.agent, "bb")
        XCTAssertEqual(task.author?.matched, false)
        XCTAssertNil(task.author?.conversationID)
        XCTAssertEqual(task.markers, ["bb"])
        let refused = try XCTUnwrap(doc.protected.refused.first)
        XCTAssertEqual(refused.item.inUse.state, "unknown")
        XCTAssertNotNil(refused.item.inUse.why)
        XCTAssertEqual(refused.namedIn.count, 1)
        // Placeholders only: no real path of any machine.
        let text = String(decoding: data, as: UTF8.self)
        XCTAssertFalse(text.contains("/Users/"))
        XCTAssertFalse(text.contains("/home/"))
        XCTAssertFalse(text.contains("/private/"))
    }
}
