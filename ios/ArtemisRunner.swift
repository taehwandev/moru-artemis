// Runs only as a Simulator UI test. The host discovers this test runner's
// app container through simctl. Each XCTest invocation uses its own mailbox.
import Foundation
import XCTest

final class ArtemisRunner: XCTestCase {
    private struct Request: Decodable {
        let operation: String
        let bundle: String
        let identifier: String
        let timeoutMs: Int
    }

    @MainActor
    func testServe() throws {
        continueAfterFailure = false
        let rawSession = try XCTUnwrap(ProcessInfo.processInfo.environment["ARTEMIS_SESSION"])
        let session = try XCTUnwrap(UUID(uuidString: rawSession))
        let documents = URL.documentsDirectory
        let mailbox = documents.appendingPathComponent(session.uuidString.lowercased(), isDirectory: true)
        let files = FileManager.default
        try files.createDirectory(at: mailbox, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: mailbox) }

        let input = mailbox.appendingPathComponent("request.json")
        let output = mailbox.appendingPathComponent("response.json")
        let stop = mailbox.appendingPathComponent("stop")
        try Data().write(to: mailbox.appendingPathComponent("ready"), options: .atomic)

        var lastRequest = ProcessInfo.processInfo.systemUptime
        while !files.fileExists(atPath: stop.path) {
            if files.fileExists(atPath: input.path) {
                let data = try Data(contentsOf: input)
                try files.removeItem(at: input)
                let request = try JSONDecoder().decode(Request.self, from: data)
                let response = handle(request)
                try JSONSerialization.data(withJSONObject: response).write(to: output, options: .atomic)
                lastRequest = ProcessInfo.processInfo.systemUptime
            } else if ProcessInfo.processInfo.systemUptime - lastRequest >= 90 {
                return
            } else {
                RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.03))
            }
        }
    }

    @MainActor
    private func handle(_ request: Request) -> [String: Any] {
        let app = XCUIApplication(bundleIdentifier: request.bundle)
        guard app.state == .runningForeground else {
            return ["error": "Launch the requested app and keep it in the foreground"]
        }
        let query = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier == %@", request.identifier)
        )
        if request.operation == "ios_wait_for_element", request.timeoutMs > 0,
           !query.firstMatch.waitForExistence(timeout: Double(request.timeoutMs) / 1_000) {
            return ["found": false, "accessibility_id": request.identifier]
        }

        switch query.count {
        case 0:
            if request.operation == "ios_tap_element" {
                return ["error": "Accessibility identifier was not found"]
            }
            return ["found": false, "accessibility_id": request.identifier]
        case 1:
            let element = query.element
            let hittable = element.isHittable
            if request.operation == "ios_tap_element" {
                guard hittable else { return ["error": "The matched element is not hittable"] }
                element.tap()
                return ["tapped": true, "accessibility_id": request.identifier]
            }
            return ["found": true, "accessibility_id": request.identifier, "hittable": hittable]
        default:
            return ["error": "Accessibility identifier matches multiple elements"]
        }
    }
}
