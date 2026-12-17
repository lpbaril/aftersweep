import XCTest
@testable import AftersweepCore

/// The script that runs as root after the password prompt. Run here as the normal user on a fake Mac: the same
/// checks decide whether each `mv` happens.
final class AdminScriptTests: XCTestCase {
    let mac = FakeMac()
    lazy var policy = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)
    lazy var remover = Remover(layout: mac.layout, policy: policy)

    private func item(_ url: URL) -> FoundItem { FoundItem(url: url, kind: "Application Support", preselected: false) }

    private func run(_ script: String) {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", script]
        try? p.run(); p.waitUntilExit()
    }

    private func vendorFolder() -> (folder: URL, file: URL) {
        let folder = mac.dir(mac.layout.system("Application Support/OldVendor"))
        return (folder, mac.file(folder.appendingPathComponent("data.bin")))
    }

    func testMovesTheItemIntoTheTrash() throws {
        try FileManager.default.createDirectory(at: mac.layout.trash, withIntermediateDirectories: true)
        let (_, file) = vendorFolder()
        let (script, dest) = remover.adminTrashPlan([item(file)])
        XCTAssertFalse(script.contains("chown -R"))
        XCTAssertTrue(script.contains("chown -h"))
        run(script)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: try XCTUnwrap(dest[file.path]).path))
    }

    func testRefusesWhenAFolderInThePathBecameALink() throws {
        try FileManager.default.createDirectory(at: mac.layout.trash, withIntermediateDirectories: true)
        let (folder, file) = vendorFolder()
        let (script, _) = remover.adminTrashPlan([item(file)])
        // After the check, the folder is swapped for a link to a protected place holding a file of the same name.
        let protected = mac.dir(mac.layout.system("LaunchDaemons-real"))
        let precious = mac.file(protected.appendingPathComponent("data.bin"))
        try FileManager.default.removeItem(at: folder)
        try FileManager.default.createSymbolicLink(at: folder, withDestinationURL: protected)
        run(script)
        XCTAssertTrue(FileManager.default.fileExists(atPath: precious.path), "root must not follow the swapped link")
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: mac.layout.trash.path), [])
    }

    func testRefusesWhenTheTrashNameBecameALink() throws {
        try FileManager.default.createDirectory(at: mac.layout.trash, withIntermediateDirectories: true)
        let (_, file) = vendorFolder()
        let (script, dest) = remover.adminTrashPlan([item(file)])
        // A link at the destination name would make `mv` move the item into the folder it points to.
        let elsewhere = mac.layout.system("LaunchDaemons-real")
        try FileManager.default.createDirectory(at: elsewhere, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: try XCTUnwrap(dest[file.path]), withDestinationURL: elsewhere)
        run(script)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: elsewhere.path), [])
    }

    func testAgentHelperNeverAsksForThePassword() {
        let c = AgentTrashCommand(layout: mac.layout, policy: policy)
        XCTAssertFalse(c.remover.allowAdmin)
        var r = mac.remover(policy)
        r.trashMover = { _ in throw CocoaError(.fileWriteNoPermission) }
        let (_, file) = vendorFolder()
        let result = r.moveToTrash([item(file)])
        XCTAssertEqual(result.failed.first?.reason, "Needs an administrator password: remove it in the Aftersweep app")
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path))
    }
}
