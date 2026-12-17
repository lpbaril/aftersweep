import XCTest
@testable import AftersweepCore

final class SafetyPolicyTests: XCTestCase {
    let mac = FakeMac()
    lazy var policy = SafetyPolicy(layout: mac.layout, selfBundlePath: nil)

    func testAllowsAppDataInsideLibraryFolders() {
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Application Support/Citro Labs")))
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Caches/com.foo.bar")))
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Preferences/com.foo.bar.plist")))
        XCTAssertTrue(policy.isRemovable(mac.layout.system("LaunchDaemons/com.foo.helper.plist")))
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Developer/Xcode/DerivedData")))
    }

    func testRefusesTheFoldersThemselvesAndUnknownPlaces() {
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Caches")))
        XCTAssertFalse(policy.isRemovable(mac.layout.userLibrary))
        XCTAssertFalse(policy.isRemovable(mac.layout.home))
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Keychains/login.keychain-db")))
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Developer/Xcode")))
        XCTAssertFalse(policy.isRemovable(mac.layout.dot("Documents/report.pdf")))
        XCTAssertFalse(policy.isRemovable(mac.layout.dot("Downloads")))
        XCTAssertFalse(policy.isRemovable(mac.layout.dot(".cache")))
        XCTAssertFalse(policy.isRemovable(URL(fileURLWithPath: "/System/Library/Caches/x")))
        XCTAssertFalse(policy.isRemovable(URL(fileURLWithPath: "/usr/local/bin/x")))
    }

    func testRefusesAppleDataAndPathTricks() {
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Containers/com.apple.Safari")))
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Group Containers/group.com.apple.notes")))
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Application Support/MobileSync")))
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Application Support/MobileSync/Backup/00008-ABC")))
        let sneaky = URL(fileURLWithPath: mac.layout.user("Caches").path + "/../Keychains")
        XCTAssertFalse(policy.isRemovable(sneaky))
    }

    func testAppsOnlyAppBundlesAndNotBuiltInAppleApps() {
        let foo = mac.app("Foo", bundleID: "com.foo.app")
        let safari = mac.app("Safari", bundleID: "com.apple.Safari")
        let garageBand = mac.app("GarageBand", bundleID: "com.apple.garageband10", appStore: true)
        XCTAssertTrue(policy.isRemovable(foo))
        XCTAssertFalse(policy.isRemovable(safari))
        XCTAssertTrue(policy.isRemovable(garageBand))
        XCTAssertFalse(policy.isRemovable(mac.layout.appRoots[0].appendingPathComponent("Utilities")))
        XCTAssertFalse(policy.isRemovable(foo.appendingPathComponent("Contents/MacOS/Foo")))
    }

    func testRefusesItself() {
        let me = mac.app("Aftersweep", bundleID: "com.local.aftersweep")
        let p = SafetyPolicy(layout: mac.layout, selfBundlePath: me.path)
        XCTAssertFalse(p.isRemovable(me))
    }

    func testHomeToolCachesAndDownloads() {
        XCTAssertTrue(policy.isRemovable(mac.layout.dot(".cache/uv")))
        XCTAssertTrue(policy.isRemovable(mac.layout.dot(".npm/_cacache")))
        XCTAssertTrue(policy.isRemovable(mac.layout.dot("Downloads/Installer.dmg")))
        XCTAssertFalse(policy.isRemovable(mac.layout.dot(".ssh/id_ed25519")))
    }

    // S1: a symlinked parent folder must not let an allowed-looking path reach a protected one.
    func testSymlinkedParentIntoDeniedFolderIsRefused() throws {
        let fm = FileManager.default
        mac.file(mac.layout.user("Keychains/login.keychain-db"))
        mac.file(mac.layout.dot("Documents/report.pdf"))
        mac.dir(mac.layout.dot("Downloads"))
        let toKeychains = mac.layout.dot("Downloads/link")
        try fm.createSymbolicLink(atPath: toKeychains.path, withDestinationPath: mac.layout.user("Keychains").path)
        let toDocuments = mac.layout.dot("Downloads/docs")
        try fm.createSymbolicLink(atPath: toDocuments.path, withDestinationPath: mac.layout.dot("Documents").path)

        XCTAssertFalse(policy.isRemovable(toKeychains.appendingPathComponent("login.keychain-db")))
        XCTAssertFalse(policy.isRemovable(toDocuments.appendingPathComponent("report.pdf")))
        // Missing leaf or missing folders below the link: resolved from the deepest folder that exists.
        XCTAssertFalse(policy.isRemovable(toKeychains.appendingPathComponent("not-yet-there")))
        XCTAssertFalse(policy.isRemovable(toKeychains.appendingPathComponent("sub/missing")))
        // The link itself is an item in Downloads: removing it is fine, its last component is not followed.
        XCTAssertTrue(policy.isRemovable(toKeychains))
        XCTAssertTrue(policy.isRemovable(mac.dir(mac.layout.dot("Downloads/real")).appendingPathComponent("data.bin")))
        // A symlinked parent into an allowed place is still allowed (both forms pass).
        let toCaches = mac.layout.dot("Downloads/caches")
        mac.dir(mac.layout.user("Caches/Foo"))
        try fm.createSymbolicLink(atPath: toCaches.path, withDestinationPath: mac.layout.user("Caches").path)
        XCTAssertTrue(policy.isRemovable(toCaches.appendingPathComponent("Foo")))
    }

    // S2: APFS is case-insensitive, so the deny list is too.
    func testDeniedNamesIgnoreCase() {
        XCTAssertFalse(policy.isRemovable(mac.layout.user("keychains/x")))
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Caches/keychains/x")))
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Application Support/MOBILESYNC")))
        XCTAssertFalse(policy.isRemovable(mac.layout.dot("Downloads/mobile documents/x")))
        XCTAssertFalse(policy.isRemovable(mac.layout.user("Caches/COM.APPLE.Safari")))
        XCTAssertTrue(policy.isRemovable(mac.layout.user("Application Support/MobileSync/Backup/00008-ABC")))
    }

    func testAdditionallyAllowedIsConsultedOnlyAfterTheDenyChecks() {
        let me = mac.app("Aftersweep", bundleID: "com.local.aftersweep")
        var p = SafetyPolicy(layout: mac.layout, selfBundlePath: me.path)
        let project = mac.layout.dot("GitHub/p/node_modules")
        XCTAssertFalse(p.isRemovable(project))
        p.additionallyAllowed = { _ in true }
        XCTAssertTrue(p.isRemovable(project))
        XCTAssertFalse(p.isAllowListed(project), "the base allow-list does not include it")
        XCTAssertFalse(p.isRemovable(mac.layout.dot("GitHub/Keychains/x")))
        XCTAssertFalse(p.isRemovable(mac.layout.dot("GitHub/com.apple.x")))
        XCTAssertFalse(p.isRemovable(URL(fileURLWithPath: mac.layout.dot("GitHub/p").path + "/../q")))
        XCTAssertFalse(p.isRemovable(me))
        p.additionallyAllowed = { _ in false }
        XCTAssertFalse(p.isRemovable(project))
        XCTAssertTrue(p.isRemovable(mac.layout.user("Caches/Foo")))
    }
}
