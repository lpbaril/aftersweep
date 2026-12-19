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
        // Placeholders only: no real path of any machine.
        let text = String(decoding: data, as: UTF8.self)
        XCTAssertFalse(text.contains("/Users/"))
        XCTAssertFalse(text.contains("/home/"))
        XCTAssertFalse(text.contains("/private/"))
    }
}
