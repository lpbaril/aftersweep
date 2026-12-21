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

    @MainActor func testGateRelaunchesNowWhenIdle() {
        let gate = UpdateGate()
        var ran = 0
        XCTAssertFalse(gate.shouldPostponeRelaunch { ran += 1 })
        gate.setBusy(true)
        gate.setBusy(false)
        XCTAssertEqual(ran, 0)
    }

    @MainActor func testGatePostponesWhileBusyAndRunsOnce() {
        let gate = UpdateGate()
        var ran = 0
        gate.setBusy(true)
        XCTAssertTrue(gate.isBusy)
        XCTAssertTrue(gate.shouldPostponeRelaunch { ran += 1 })
        gate.setBusy(true)
        XCTAssertEqual(ran, 0)
        gate.setBusy(false)
        XCTAssertEqual(ran, 1)
        gate.setBusy(true)
        gate.setBusy(false)
        XCTAssertEqual(ran, 1)
    }

    @MainActor func testGateRunsEveryPendingRelaunchOnce() {
        let gate = UpdateGate()
        var first = 0, second = 0
        gate.setBusy(true)
        XCTAssertTrue(gate.shouldPostponeRelaunch { first += 1 })
        XCTAssertTrue(gate.shouldPostponeRelaunch { second += 1 })
        gate.setBusy(false)
        XCTAssertEqual(first, 1)
        XCTAssertEqual(second, 1)
    }
}
