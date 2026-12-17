import XCTest
@testable import AftersweepCore

final class ScannerTests: XCTestCase {
    let mac = FakeMac()
    lazy var policy = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)

    func testFootprintFindsAppFilesAndSkipsOtherApps() {
        let docker = mac.app("Docker", bundleID: "com.docker.docker")
        mac.app("Docker Helper Tool", bundleID: "com.other.thing")
        let L = mac.layout
        mac.dir(L.user("Application Support/Docker"))
        mac.dir(L.user("Containers/com.docker.docker"))
        mac.file(L.user("Preferences/com.docker.docker.plist"))
        mac.dir(L.user("Saved Application State/com.docker.docker.savedState"))
        mac.file(L.system("LaunchDaemons/com.docker.vmnetd.plist"))
        mac.file(L.user("Logs/DiagnosticReports/Docker-2026-12-01-101010.ips"))
        mac.dir(L.user("Application Support/Dock"))              // unrelated, similar name
        mac.dir(L.user("Containers/com.apple.Safari"))            // Apple

        let apps = AppCatalog.installedApps(layout: L)
        let app = apps.first { $0.bundleID == "com.docker.docker" }!
        let found = FootprintScanner(layout: L, policy: policy).scan(app: app, otherApps: apps)
        let names = Set(found.map(\.url.lastPathComponent))

        XCTAssertEqual(names, ["Docker.app", "Docker", "com.docker.docker", "com.docker.docker.plist",
                               "com.docker.docker.savedState", "com.docker.vmnetd.plist",
                               "Docker-2026-12-01-101010.ips"])
        XCTAssertTrue(found.first { $0.url.lastPathComponent == "com.docker.vmnetd.plist" }!.requiresAdmin)
        XCTAssertGreaterThan(found.first { $0.url.path == docker.path }!.size, 0)
    }

    func testVendorFolderOnlyWhenNoOtherVendorAppInstalled() {
        let L = mac.layout
        mac.app("Topaz Photo AI", bundleID: "com.topazlabs.photoai")
        mac.dir(L.user("Application Support/Topaz Labs LLC/Topaz Photo AI"))
        mac.dir(L.user("Application Support/Topaz Labs LLC/Topaz Video AI"))
        var apps = AppCatalog.installedApps(layout: L)
        var app = apps.first { $0.bundleID == "com.topazlabs.photoai" }!
        var found = FootprintScanner(layout: L, policy: policy).scan(app: app, otherApps: apps).map(\.url.path)
        XCTAssertTrue(found.contains(L.user("Application Support/Topaz Labs LLC").path))

        mac.app("Topaz Video AI", bundleID: "com.topazlabs.videoai")
        apps = AppCatalog.installedApps(layout: L)
        app = apps.first { $0.bundleID == "com.topazlabs.photoai" }!
        found = FootprintScanner(layout: L, policy: policy).scan(app: app, otherApps: apps).map(\.url.path)
        XCTAssertFalse(found.contains(L.user("Application Support/Topaz Labs LLC").path))
        XCTAssertTrue(found.contains(L.user("Application Support/Topaz Labs LLC/Topaz Photo AI").path))
        XCTAssertFalse(found.contains(L.user("Application Support/Topaz Labs LLC/Topaz Video AI").path))
    }

    func testLeftoversGroupOrphansAndIgnoreInstalledAndApple() {
        let L = mac.layout
        mac.app("Cursor", bundleID: "com.todesktop.230313mzl4w4u92")
        mac.dir(L.user("Application Support/Cursor"))
        mac.dir(L.user("Application Support/Citro Labs"))
        mac.dir(L.user("Caches/Citro Labs"))
        mac.file(L.user("Preferences/com.citrolabs.citro.plist"))
        mac.dir(L.user("Application Support/AddressBook"))
        mac.dir(L.user("Caches/pip"))          // tool cache: left to Cleanup
        mac.dir(L.user("Containers/com.apple.Notes"))

        let installed = AppCatalog.installedApps(layout: L)
        let groups = LeftoverScanner(layout: L, policy: policy).scan(installed: installed, tools: [])
        XCTAssertEqual(groups.map(\.id), ["citro"])
        XCTAssertEqual(groups[0].title, "Citro Labs")
        XCTAssertEqual(groups[0].items.count, 3)
        XCTAssertEqual(groups[0].relation, .orphan)
    }

    /// 4K apps have com.openmedia.* bundle IDs but keep data under "4kdownload.com" and
    /// "com.4kdownload.<App Name>.plist": that data is in use, not a leftover.
    func testVendorLearnedFromAppNamedFilesIsInUse() {
        let L = mac.layout
        mac.app("4K Tokkit", bundleID: "com.openmedia.4ktokkit")
        mac.dir(L.user("Application Support/4kdownload.com"))
        mac.dir(L.user("Caches/4kdownload.com"))
        mac.file(L.user("Preferences/com.4kdownload.4K Tokkit.plist"))
        mac.file(L.user("Preferences/com.4kdownload.4K Stogram.plist"))   // app no longer installed

        let installed = AppCatalog.installedApps(layout: L)
        let groups = LeftoverScanner(layout: L, policy: policy).scan(installed: installed, tools: [])
        let paths = groups.flatMap(\.items).map(\.url.lastPathComponent)
        XCTAssertEqual(paths, ["com.4kdownload.4K Stogram.plist"])
        XCTAssertEqual(groups.first?.relation, .sameDeveloperInstalled)
        XCTAssertEqual(groups.first?.items.first?.preselected, false)

        let tokkit = installed.first { $0.name == "4K Tokkit" }!
        let footprint = FootprintScanner(layout: L, policy: policy).scan(app: tokkit, otherApps: installed)
        XCTAssertTrue(footprint.map(\.url.lastPathComponent).contains("com.4kdownload.4K Tokkit.plist"))
    }

    func testRemoverTrashesAllowedItemsAndRefusesOthers() {
        let L = mac.layout
        let ok = mac.dir(L.user("Caches/com.example.temp-\(UUID().uuidString)"))
        let blocked = mac.dir(L.dot("Documents/keep-me"))
        let remover = mac.remover(policy)
        let result = remover.moveToTrash([
            FoundItem(url: ok, kind: "Cache", preselected: true),
            FoundItem(url: blocked, kind: "?", preselected: true),
        ])
        XCTAssertEqual(result.removed.map(\.url.path), [ok.path])
        XCTAssertEqual(result.failed.map(\.item.url.path), [blocked.path])
        XCTAssertFalse(FileManager.default.fileExists(atPath: ok.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: blocked.path))
    }

    func testShellQuoting() {
        XCTAssertEqual(shellQuote("/a/it's here"), "'/a/it'\\''s here'")
    }
}
