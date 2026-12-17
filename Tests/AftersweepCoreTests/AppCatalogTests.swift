import XCTest
@testable import AftersweepCore

final class AppCatalogTests: XCTestCase {
    let mac = FakeMac()

    /// Reading the fake Mac's apps must not register them with macOS: registered fake apps linger in
    /// "Open With" menus and macOS's app list long after the temp folder is gone.
    func testReadingFakeAppsDoesNotRegisterThemWithMacOS() throws {
        let app = mac.app("Fake Tool", bundleID: "test.aftersweep.fake-tool")

        let apps = AppCatalog.installedApps(layout: mac.layout)

        XCTAssertEqual(apps.map(\.name), ["Fake Tool"])
        XCTAssertFalse(try registeredAppPaths().contains(app.path), "the fake app was registered with macOS")
    }

    /// Every path in macOS's app registration list. NSWorkspace's lookups leave out bare fake bundles even
    /// when they are registered, so the full list is the only reliable place to look.
    private func registeredAppPaths() throws -> String {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/System/Library/Frameworks/CoreServices.framework/Frameworks/"
            + "LaunchServices.framework/Support/lsregister")
        p.arguments = ["-dump"]
        let pipe = Pipe()
        p.standardOutput = pipe
        p.standardError = FileHandle.nullDevice
        try p.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        return String(decoding: data, as: UTF8.self)
    }
}
