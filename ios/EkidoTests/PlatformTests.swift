import XCTest
@testable import Ekido

final class PlatformTests: XCTestCase {
    private func job(_ json: String) throws -> Job { try Platform.decoder.decode(Job.self, from: Data(json.utf8)) }

    func testATrainingJobSaysHowFarItIs() throws {
        let job = try job(#"{"job_id":"j1","stage":"training","steps_done":30,"total_steps":120,"model_ready":false}"#)
        XCTAssertEqual(job.part, 0.25)
        XCTAssertTrue(job.running)
        XCTAssertFalse(job.ready)
    }

    func testCheckingUsesTheCheckProgress() throws {
        let job = try job(#"{"job_id":"j1","stage":"checking","timing":{"check_progress":{"done":5,"total":10}}}"#)
        XCTAssertEqual(job.part, 0.5)
    }

    func testAModelThatMissedItsBarIsNotReady() throws {
        let job = try job(#"{"model_id":"m1","stage":"passed","model_ready":true,"quality":{"floor":0.8,"score":0.7,"passed":false}}"#)
        XCTAssertEqual(job.id, "m1")
        XCTAssertFalse(job.ready)
    }

    func testDevicesAreReadWithTheirMoney() throws {
        let json = #"{"devices":[{"id":"d1","name":"Pixel","platform":"android","state":"online","today_milli_paise":4000,"total_milli_paise":null}],"today_milli_paise":4000,"total_milli_paise":1250000,"complete":false}"#
        let found = try Platform.decoder.decode(Devices.self, from: Data(json.utf8))
        XCTAssertEqual(found.devices.first?.todayMilliPaise, 4000)
        XCTAssertNil(found.devices.first?.totalMilliPaise)
        XCTAssertEqual(rupees(milliPaise: found.totalMilliPaise), "₹12.50")
    }

    func testAPlainSentenceTakesTheTasksShape() {
        XCTAssertEqual(modelPrompt(task: "review-sentiment", value: " good "), "Is this review positive, negative or neutral? Answer with one word.\nReview: good\nSentiment:")
        XCTAssertEqual(modelPrompt(task: nil, value: " hello "), "hello")
    }

    func testBothShapesOfARefusalAreRead() {
        let flat = Trouble.from(status: 429, body: Data(#"{"error":"RATE_LIMITED","detail":"Wait ten minutes."}"#.utf8))
        XCTAssertEqual(flat.code, "RATE_LIMITED")
        XCTAssertEqual(flat.message, "Wait ten minutes.")
        let nested = Trouble.from(status: 401, body: Data(#"{"error":{"code":"INVALID_KEY","message":"No."}}"#.utf8))
        XCTAssertEqual(nested.code, "INVALID_KEY")
    }
}
