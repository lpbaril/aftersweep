import XCTest
@testable import AftersweepCore

final class HistoryTests: XCTestCase {
    let mac = FakeMac()
    lazy var policy = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)
    lazy var history = CleanupHistory(folder: mac.layout.historyFolder)

    func entry(_ path: String, date: Date = Date(), trash: String? = nil, status: HistoryEntry.Status = .inTrash) -> HistoryEntry {
        HistoryEntry(date: date, path: path, size: 2_000_000, owner: "Dia 1.4", reason: "Leftover: no app installed",
                     removedBy: "Aftersweep", recovery: HistoryDescriber.putBack, trashPath: trash, status: status)
    }

    func testAppendWritesJSONLAndMarkdownNewestFirst() throws {
        try history.append([entry("/old/thing", date: Date(timeIntervalSinceNow: -86_400 * 3))])
        try history.append([entry("/new/thing")])
        XCTAssertEqual(history.load().map(\.path), ["/old/thing", "/new/thing"])
        let md = try String(contentsOf: history.markdownURL, encoding: .utf8)
        let newer = try XCTUnwrap(md.range(of: "/new/thing")), older = try XCTUnwrap(md.range(of: "/old/thing"))
        XCTAssertLessThan(newer.lowerBound, older.lowerBound)
        XCTAssertTrue(md.contains("Belonged to: Dia 1.4"))
        XCTAssertTrue(md.contains("Why: Leftover: no app installed"))
        XCTAssertTrue(md.contains("Put Back"))
    }

    func testLoadSkipsCorruptLine() throws {
        try FileManager.default.createDirectory(at: history.folder, withIntermediateDirectories: true)
        try Data("{\"bad".utf8).write(to: history.jsonlURL)
        try history.append([entry("/a")])
        XCTAssertEqual(history.load().map(\.path), ["/a"])
    }

    func testReconcileMarksDeletedAndRestored() throws {
        let L = mac.layout
        let gone = mac.file(L.trash.appendingPathComponent("gone"))
        let back = mac.file(L.trash.appendingPathComponent("back"))
        let still = mac.file(L.trash.appendingPathComponent("still"))
        let restoredOriginal = mac.file(L.user("Caches/back"))
        try history.append([
            entry(L.user("Caches/gone").path, trash: gone.path),
            entry(restoredOriginal.path, trash: back.path),
            entry(L.user("Caches/still").path, trash: still.path),
        ])
        try FileManager.default.removeItem(at: gone)
        try FileManager.default.removeItem(at: back)

        XCTAssertEqual(try history.reconcile(), 2)
        XCTAssertEqual(history.load().map(\.status), [.deleted, .restored, .inTrash])
        XCTAssertEqual(try history.reconcile(), 0)
        let md = try String(contentsOf: history.markdownURL, encoding: .utf8)
        XCTAssertTrue(md.contains("permanently deleted"))
        XCTAssertTrue(md.contains("put back"))
    }

    func testRemoverRecordsRenamedTrashLocation() throws {
        let L = mac.layout
        let a = mac.file(L.user("Caches/com.one.app/x.txt"))
        let b = mac.file(L.user("Caches/com.two.app/x.txt"))
        let result = mac.remover(policy).moveToTrash([
            FoundItem(url: a, kind: "Cache", preselected: true), FoundItem(url: b, kind: "Cache", preselected: true),
        ])
        let la = try XCTUnwrap(result.trashLocations[a.path]), lb = try XCTUnwrap(result.trashLocations[b.path])
        XCTAssertNotEqual(la, lb)
        XCTAssertTrue(FileManager.default.fileExists(atPath: la.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: lb.path))

        let entries = HistoryDescriber.entries(for: result, owner: { _ in "x" }, reason: { _ in "y" },
                                               recovery: { _ in "z" }, removedBy: "Aftersweep")
        XCTAssertEqual(Set(entries.compactMap(\.trashPath)), [la.path, lb.path])
        XCTAssertTrue(entries.allSatisfy { $0.status == .inTrash })
    }
}
