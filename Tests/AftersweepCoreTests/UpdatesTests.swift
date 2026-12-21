import XCTest
@testable import AftersweepCore

final class UpdatesTests: XCTestCase {
    /// 32 zero bytes, the length of an ed25519 public key.
    let key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
    let feed = "https://github.com/lpbaril/aftersweep/releases/latest/download/appcast.xml"

    func testConfigurationNeedsBothKeys() {
        XCTAssertNil(UpdateConfiguration(infoDictionary: nil))
        XCTAssertNil(UpdateConfiguration(infoDictionary: [:]))
        XCTAssertNil(UpdateConfiguration(infoDictionary: ["SUFeedURL": feed]))
        XCTAssertNil(UpdateConfiguration(infoDictionary: ["SUPublicEDKey": key]))
        let config = UpdateConfiguration(infoDictionary: ["SUFeedURL": feed, "SUPublicEDKey": key])
        XCTAssertEqual(config?.feedURL.absoluteString, feed)
        XCTAssertEqual(config?.publicEDKey, key)
    }

    func testConfigurationRejectsBadFeedURLs() {
        let bad: [Any] = ["http://example.com/appcast.xml", "file:///tmp/appcast.xml", "https:///appcast.xml", "",
                          "not a url", 42]
        for value in bad {
            XCTAssertNil(UpdateConfiguration(infoDictionary: ["SUFeedURL": value, "SUPublicEDKey": key]), "\(value)")
        }
    }

    func testConfigurationRejectsBadKeys() {
        let bad: [Any] = ["", "   ", "not-base64!", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                          "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 42]
        for value in bad {
            XCTAssertNil(UpdateConfiguration(infoDictionary: ["SUFeedURL": feed, "SUPublicEDKey": value]), "\(value)")
        }
        let padded = UpdateConfiguration(infoDictionary: ["SUFeedURL": feed, "SUPublicEDKey": " \(key)\n"])
        XCTAssertEqual(padded?.publicEDKey, key)
    }

    /// Test builds use a feed served on this Mac.
    func testConfigurationAcceptsLoopbackHTTPForTests() {
        for value in ["http://127.0.0.1:8123/appcast.xml", "http://localhost:8123/appcast.xml"] {
            XCTAssertEqual(UpdateConfiguration(infoDictionary: ["SUFeedURL": value, "SUPublicEDKey": key])?
                .feedURL.absoluteString, value)
        }
    }

    func testConfigurationRejectsOtherHTTP() {
        for value in ["http://192.168.1.2/appcast.xml", "http://example.com/appcast.xml",
                      "http://127.0.0.1.example.com/appcast.xml"] {
            XCTAssertNil(UpdateConfiguration(infoDictionary: ["SUFeedURL": value, "SUPublicEDKey": key]), value)
        }
    }

    @MainActor func testGateRelaunchesNowWhenIdle() {
        let gate = UpdateGate()
        var ran = 0
        XCTAssertFalse(gate.shouldPostponeRelaunch { ran += 1 })
        gate.beginWork()
        gate.endWork()
        XCTAssertEqual(ran, 0)
    }

    @MainActor func testGatePostponesWhileBusyAndRunsOnce() {
        let gate = UpdateGate()
        var ran = 0
        gate.beginWork()
        XCTAssertTrue(gate.isBusy)
        XCTAssertTrue(gate.shouldPostponeRelaunch { ran += 1 })
        XCTAssertEqual(ran, 0)
        gate.endWork()
        XCTAssertEqual(ran, 1)
        gate.beginWork()
        gate.endWork()
        XCTAssertEqual(ran, 1)
    }

    /// Two jobs overlap (say, Empty Trash started while a removal waits on the administrator prompt): the relaunch
    /// waits until the last one ends.
    @MainActor func testGateWaitsForEveryOverlappingJob() {
        let gate = UpdateGate()
        var ran = 0
        gate.beginWork()
        gate.beginWork()
        XCTAssertTrue(gate.shouldPostponeRelaunch { ran += 1 })
        gate.endWork()
        XCTAssertTrue(gate.isBusy)
        XCTAssertEqual(ran, 0)
        gate.endWork()
        XCTAssertFalse(gate.isBusy)
        XCTAssertEqual(ran, 1)
    }

    @MainActor func testGateRunsEveryPendingRelaunchOnce() {
        let gate = UpdateGate()
        var first = 0, second = 0
        gate.beginWork()
        XCTAssertTrue(gate.shouldPostponeRelaunch { first += 1 })
        XCTAssertTrue(gate.shouldPostponeRelaunch { second += 1 })
        gate.endWork()
        XCTAssertEqual(first, 1)
        XCTAssertEqual(second, 1)
    }
}
