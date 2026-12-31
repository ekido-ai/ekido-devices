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

    func testSmallMoneyKeepsItsDecimals() {
        let shown = [0: "₹0.00", 250: "₹0.0025", 1_250: "₹0.0125", 4_000: "₹0.04", 212_500: "₹2.125", 123_456_789: "₹1,234.56789"]
        for (amount, text) in shown { XCTAssertEqual(rupees(milliPaise: amount), text) }
    }

    func testAPlainSentenceTakesTheTasksShape() {
        XCTAssertEqual(modelPrompt(task: "review-sentiment", value: " good "), "Is this review positive, negative or neutral? Answer with one word.\nReview: good\nSentiment:")
        XCTAssertEqual(modelPrompt(task: nil, value: " hello "), "hello")
    }

    func testSixDigitsOrOurOwnLinkSignIn() {
        let token = "Ab-_0123456789Ab-_0123456789"
        XCTAssertEqual(SignInCode(" 123 456\n"), .digits("123456"))
        XCTAssertEqual(SignInCode("https://ekido.xyz/login/verify?token=\(token)"), .link(token: token))
        XCTAssertEqual(SignInCode("Sign in here: https://ekido.xyz/login/verify?token=\(token)\nIt works once."), .link(token: token))
        for other in ["", "12345", "1234567", "१२३४५६", "https://ekido.xyz/login/verify?token=short", "https://ekido.xyz.evil.com/login/verify?token=\(token)",
                      "http://ekido.xyz/login/verify?token=\(token)", "https://ekido.xyz/123456"] {
            XCTAssertNil(SignInCode(other), other)
        }
    }

    func testAPageInsteadOfAnAnswerIsATroubleThatMayPass() {
        let down = Trouble.from(status: 502, body: Data("<html>Bad gateway</html>".utf8))
        XCTAssertEqual(down.code, "HTTP_502")
        XCTAssertTrue(down.mayPass)
        XCTAssertFalse(Trouble.from(status: 404, body: Data()).mayPass)
    }

    func testTheServersOwnWordsAreInHindiToo() throws {
        let hindi = try XCTUnwrap(Bundle.main.path(forResource: "hi", ofType: "lproj").flatMap(Bundle.init(path:)))
        for key in ["Jobs", "Ask your model", "Delete my account", "error.CODE_INVALID", "error.JOB_RUNNING", "error.INVALID_KEY", "task.review-sentiment"] {
            XCTAssertNotEqual(hindi.localizedString(forKey: key, value: "-", table: nil), "-", key)
        }
    }

    func testBothShapesOfARefusalAreRead() {
        let flat = Trouble.from(status: 429, body: Data(#"{"error":"RATE_LIMITED","detail":"Wait ten minutes."}"#.utf8))
        XCTAssertEqual(flat.code, "RATE_LIMITED")
        XCTAssertEqual(flat.message, "Wait ten minutes.")
        let nested = Trouble.from(status: 401, body: Data(#"{"error":{"code":"INVALID_KEY","message":"No."}}"#.utf8))
        XCTAssertEqual(nested.code, "INVALID_KEY")
    }
}
