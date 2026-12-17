import XCTest
@testable import AftersweepCore

final class AgentTrashCommandTests: XCTestCase {
    let mac = FakeMac()
    lazy var policy = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)
    lazy var history = CleanupHistory(folder: mac.layout.historyFolder)

    func command() -> AgentTrashCommand {
        var c = AgentTrashCommand(layout: mac.layout, policy: policy,
                                  currentDirectory: mac.layout.agentFolder.path)
        c.remover = mac.remover(policy)
        return c
    }

    func testTrashesAllowedPathAndLogs() {
        let foo = mac.dir(mac.layout.user("Caches/Foo Cache"))
        let (status, out) = command().run([foo.path, "--reason", "Cache of an app removed last year", "--owner", "Foo"])
        XCTAssertEqual(status, 0, out)
        XCTAssertFalse(FileManager.default.fileExists(atPath: foo.path))
        XCTAssertTrue(out.contains("Moved to Trash"))
        let entries = history.load()
        XCTAssertEqual(entries.count, 1)
        XCTAssertEqual(entries[0].removedBy, "agent")
        XCTAssertEqual(entries[0].reason, "Cache of an app removed last year")
        XCTAssertEqual(entries[0].owner, "Foo")
        XCTAssertEqual(entries[0].status, .inTrash)
        XCTAssertNotNil(entries[0].trashPath)
    }

    func testRefusesProtectedPathAndLogsNothing() {
        let key = mac.file(mac.layout.user("Keychains/login.keychain-db"))
        mac.dir(mac.layout.user("Caches/Foo"))
        let sneaky = mac.layout.user("Caches/Foo").path + "/../../Keychains/login.keychain-db"
        let (status, out) = command().run([key.path, sneaky, "--reason", "x"])
        XCTAssertEqual(status, 1)
        XCTAssertTrue(out.contains("Refused"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: key.path))
        XCTAssertTrue(history.load().isEmpty)
    }

    func testRecordLogsWithoutTouchingFiles() {
        let (status, _) = command().run(["--record", "docker system prune -a", "--reason", "Reclaim Docker space",
                                         "--owner", "Docker", "--size", "1000"])
        XCTAssertEqual(status, 0)
        let e = history.load()
        XCTAssertEqual(e.map(\.status), [.record])
        XCTAssertEqual(e.first?.path, "docker system prune -a")
        XCTAssertEqual(e.first?.size, 1000)
    }

    func testMissingReasonIsUsageError() {
        let foo = mac.dir(mac.layout.user("Caches/Foo"))
        XCTAssertEqual(command().run([foo.path]).status, 2)
        XCTAssertTrue(FileManager.default.fileExists(atPath: foo.path))
        XCTAssertEqual(command().run(["--help"]).status, 0)
    }
}
