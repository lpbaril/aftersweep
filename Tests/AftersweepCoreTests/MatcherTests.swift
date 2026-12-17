import XCTest
@testable import AftersweepCore

final class MatcherTests: XCTestCase {
    func sig(_ name: String, _ bid: String?, bundleName: String? = nil, exe: String? = nil) -> AppSignature {
        AppSignature(AppInfo(url: URL(fileURLWithPath: "/Applications/\(name).app"), name: name,
                             bundleName: bundleName, bundleID: bid, executable: exe))
    }

    func testCanonicalID() {
        XCTAssertEqual(Matcher.canonicalID("com.foo.App.plist"), "com.foo.app")
        XCTAssertEqual(Matcher.canonicalID("com.foo.App.savedState"), "com.foo.app")
        XCTAssertEqual(Matcher.canonicalID("group.com.foo.shared"), "com.foo.shared")
        XCTAssertEqual(Matcher.canonicalID("UBF8T346G9.com.microsoft.office"), "com.microsoft.office")
        XCTAssertEqual(Matcher.canonicalID("4kdownload.com"), "com.4kdownload")
        XCTAssertNil(Matcher.canonicalID("Citro Labs"))
        XCTAssertNil(Matcher.canonicalID("Code"))
    }

    func testMatchForUninstall() {
        let docker = sig("Docker", "com.docker.docker")
        XCTAssertEqual(Matcher.match(entryName: "com.docker.docker", app: docker), .strong)
        XCTAssertEqual(Matcher.match(entryName: "com.docker.docker.plist", app: docker), .strong)
        XCTAssertEqual(Matcher.match(entryName: "com.docker.docker.helper", app: docker), .strong)
        XCTAssertEqual(Matcher.match(entryName: "Docker", app: docker), .strong)
        XCTAssertEqual(Matcher.match(entryName: "com.docker.vmnetd.plist", app: docker), .vendor)
        XCTAssertEqual(Matcher.match(entryName: "com.dockerx.thing", app: docker), .none)
        XCTAssertEqual(Matcher.match(entryName: "Dock", app: docker), .none)

        let vscode = sig("Visual Studio Code", "com.microsoft.VSCode", bundleName: "Code", exe: "Electron")
        XCTAssertEqual(Matcher.match(entryName: "Code", app: vscode), .strong)
        XCTAssertEqual(Matcher.match(entryName: "Electron", app: vscode), .none)

        let citro = sig("Citro", "com.citrolabs.citro")
        XCTAssertEqual(Matcher.match(entryName: "Citro Labs", app: citro), .vendor)
    }

    func testLeftoverRelation() {
        let installed = [
            sig("Google Chrome", "com.google.Chrome"),
            sig("DaVinci Resolve", "com.blackmagic-design.DaVinciResolve"),
            sig("Visual Studio Code", "com.microsoft.VSCode", bundleName: "Code"),
            sig("4K Video Downloader+", "com.4kdownload.4kvideodownloaderplus"),
        ]
        XCTAssertEqual(Matcher.relation(of: "Citro Labs", to: installed), .orphan)
        XCTAssertEqual(Matcher.relation(of: "Eddie AI", to: installed), .orphan)
        XCTAssertEqual(Matcher.relation(of: "Dia", to: installed), .orphan)
        XCTAssertEqual(Matcher.relation(of: "com.gling.desktop", to: installed), .orphan)
        XCTAssertEqual(Matcher.relation(of: "com.google.AIEdgeEloquent", to: installed), .sameDeveloperInstalled)
        XCTAssertEqual(Matcher.relation(of: "Google", to: installed), .inUse)
        XCTAssertEqual(Matcher.relation(of: "Blackmagic Design", to: installed), .inUse)
        XCTAssertEqual(Matcher.relation(of: "Code", to: installed), .inUse)
        XCTAssertEqual(Matcher.relation(of: "4kdownload.com", to: installed), .inUse)
        XCTAssertEqual(Matcher.relation(of: "com.google.Chrome.helper.plist", to: installed), .inUse)
        XCTAssertEqual(Matcher.relation(of: "com.google", to: installed), .inUse)
    }

    func testAppleFoldersAreNeverLeftovers() {
        for name in ["com.apple.Safari", "group.com.apple.notes", "AddressBook", "CloudDocs", "Knowledge",
                     "coreMLCache", "Apple", "CallHistoryDB", "FileProvider", "MobileSync", "Helper"] {
            XCTAssertEqual(Matcher.relation(of: name, to: []), .inUse, name)
        }
    }

    func testCommandLineToolsCountAsInstalled() {
        XCTAssertEqual(Matcher.relation(of: "ollama", to: [AppSignature(toolName: "ollama")]), .inUse)
    }

    func testGroupKeyMergesNameAndIdentifier() {
        XCTAssertEqual(Matcher.groupKey("Citro Labs"), "citro")
        XCTAssertEqual(Matcher.groupKey("com.google.AIEdgeEloquent"), "aiedgeeloquent")
        XCTAssertEqual(Matcher.groupKey("com.gling.desktop"), "gling")
    }
}
