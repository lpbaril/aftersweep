import XCTest
@testable import AftersweepCore

/// Data and settings from when the app was called MacSweep.
final class LegacyDataTests: XCTestCase {
    let mac = FakeMac()
    let fm = FileManager.default

    private func makeOldFolder() throws -> URL {
        let history = mac.layout.legacySupportFolder.appendingPathComponent("History")
        try fm.createDirectory(at: history, withIntermediateDirectories: true)
        try Data("{\"old\":1}\n".utf8).write(to: history.appendingPathComponent("history.jsonl"))
        return history
    }

    func testMovesTheOldFolderAndLeavesALink() throws {
        _ = try makeOldFolder()
        XCTAssertTrue(LegacyData.migrateFolder(mac.layout))

        let moved = mac.layout.historyFolder.appendingPathComponent("history.jsonl")
        XCTAssertEqual(try String(contentsOf: moved, encoding: .utf8), "{\"old\":1}\n")
        let old = mac.layout.legacySupportFolder.path
        XCTAssertEqual(try fm.attributesOfItem(atPath: old)[.type] as? FileAttributeType, .typeSymbolicLink)
        XCTAssertEqual(try fm.destinationOfSymbolicLink(atPath: old), "Aftersweep")
        // Recovery commands recorded with the old path still reach the file.
        XCTAssertEqual(try String(contentsOfFile: old + "/History/history.jsonl", encoding: .utf8), "{\"old\":1}\n")
        // A second launch finds the link and leaves everything alone.
        XCTAssertFalse(LegacyData.migrateFolder(mac.layout))
    }

    func testLeavesBothAloneWhenTheNewFolderExists() throws {
        let oldHistory = try makeOldFolder()
        try fm.createDirectory(at: mac.layout.historyFolder, withIntermediateDirectories: true)
        XCTAssertFalse(LegacyData.migrateFolder(mac.layout))
        XCTAssertTrue(fm.fileExists(atPath: oldHistory.appendingPathComponent("history.jsonl").path))
        XCTAssertEqual(try fm.attributesOfItem(atPath: mac.layout.legacySupportFolder.path)[.type] as? FileAttributeType,
                       .typeDirectory)
    }

    func testNothingToMove() {
        XCTAssertFalse(LegacyData.migrateFolder(mac.layout))
        XCTAssertFalse(fm.fileExists(atPath: mac.layout.supportFolder.path))
    }

    func testCopiesOnlyUnsetSettings() throws {
        let suite = { (n: String) in "aftersweep-tests-\(n)-\(UUID().uuidString)" }
        let oldName = suite("old"), newName = suite("new")
        let old = try XCTUnwrap(UserDefaults(suiteName: oldName)), new = try XCTUnwrap(UserDefaults(suiteName: newName))
        defer { old.removePersistentDomain(forName: oldName); new.removePersistentDomain(forName: newName) }
        old.set("codex", forKey: "agentKind"); old.set("x", forKey: "other")
        LegacyData.migrateSettings(keys: ["agentKind"], to: new, from: old)
        XCTAssertEqual(new.string(forKey: "agentKind"), "codex")
        XCTAssertNil(new.object(forKey: "other"))

        old.set("claude", forKey: "agentKind")
        LegacyData.migrateSettings(keys: ["agentKind"], to: new, from: old)
        XCTAssertEqual(new.string(forKey: "agentKind"), "codex", "a value the new app already has is kept")
    }

    func testOwnDataIsNeverRemovable() throws {
        _ = try makeOldFolder()
        LegacyData.migrateFolder(mac.layout)
        let policy = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)
        for url in [mac.layout.supportFolder, mac.layout.historyFolder, mac.layout.agentFolder,
                    mac.layout.historyFolder.appendingPathComponent("history.jsonl"),
                    mac.layout.legacySupportFolder, mac.layout.legacySupportFolder.appendingPathComponent("History")] {
            XCTAssertFalse(policy.isRemovable(url), url.path)
        }
        for rel in ["Application Support/aftersweep", "Application Support/AFTERSWEEP/History",
                    "Application Support/macsweep", "Application Support/MACSWEEP/History/history.md"] {
            XCTAssertFalse(policy.isRemovable(mac.layout.user(rel)), rel)
        }
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Application Support/Citro Labs")))
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Application Support/Aftersweep Old")))
    }
}
