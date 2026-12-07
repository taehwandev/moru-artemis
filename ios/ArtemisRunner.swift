// Runs as a UI test on an iOS Simulator or a connected iPhone/iPad. The host
// connects over TCP (Simulator loopback or the CoreDevice tunnel), proves the
// per-session token on the first line, then exchanges one JSON line per request.
import Foundation
import XCTest

final class ArtemisRunner: XCTestCase {
    private struct Request: Decodable {
        let operation: String
        let bundle: String
        let identifier: String
        let timeoutMs: Int
    }

    private static let idleLimit: TimeInterval = 90

    @MainActor
    func testServe() throws {
        continueAfterFailure = false
        let environment = ProcessInfo.processInfo.environment
        let session = try XCTUnwrap(environment["ARTEMIS_SESSION"].flatMap(UUID.init(uuidString:)))
        let port = try XCTUnwrap(environment["ARTEMIS_PORT"].flatMap(UInt16.init))
        let listener = try Self.listen(port: port, loopbackOnly: environment["ARTEMIS_BIND"] != "any")
        defer { close(listener) }

        let started = ProcessInfo.processInfo.systemUptime
        while ProcessInfo.processInfo.systemUptime - started < Self.idleLimit {
            guard Self.wait(listener, ms: 250) else { continue }
            let client = accept(listener, nil, nil)
            guard client >= 0 else { continue }
            var lines = LineReader(fd: client)
            guard lines.next(timeoutMs: 5_000) == session.uuidString.lowercased() else {
                close(client)
                continue
            }
            serve(client, &lines)
            close(client)
            // The authenticated host closed or idled out: end this session.
            return
        }
    }

    @MainActor
    private func serve(_ client: Int32, _ lines: inout LineReader) {
        while let text = lines.next(timeoutMs: Int(Self.idleLimit * 1_000)) {
            let response: [String: Any]
            if let request = try? JSONDecoder().decode(Request.self, from: Data(text.utf8)) {
                response = handle(request)
            } else {
                response = ["error": "Malformed runner request"]
            }
            guard var data = try? JSONSerialization.data(withJSONObject: response) else { return }
            data.append(0x0A)
            guard Self.send(client, data) else { return }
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

    private static func listen(port: UInt16, loopbackOnly: Bool) throws -> Int32 {
        let fd = socket(AF_INET6, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.EIO) }
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &on, socklen_t(MemoryLayout<Int32>.size))
        var address = sockaddr_in6()
        address.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
        address.sin6_family = sa_family_t(AF_INET6)
        address.sin6_port = port.bigEndian
        address.sin6_addr = loopbackOnly ? in6addr_loopback : in6addr_any
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in6>.size))
            }
        }
        guard bound == 0, Darwin.listen(fd, 1) == 0 else {
            let code = POSIXErrorCode(rawValue: errno) ?? .EIO
            close(fd)
            throw POSIXError(code)
        }
        return fd
    }

    fileprivate static func wait(_ fd: Int32, ms: Int) -> Bool {
        var entry = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        return poll(&entry, 1, Int32(ms)) > 0
    }

    private static func send(_ fd: Int32, _ data: Data) -> Bool {
        data.withUnsafeBytes { raw in
            guard let base = raw.baseAddress else { return true }
            var offset = 0
            while offset < raw.count {
                let written = write(fd, base + offset, raw.count - offset)
                if written <= 0 { return false }
                offset += written
            }
            return true
        }
    }
}

/// Reads newline-terminated UTF-8 lines; nil on EOF, error, oversize, or timeout.
private struct LineReader {
    let fd: Int32
    private var buffer = Data()

    init(fd: Int32) { self.fd = fd }

    mutating func next(timeoutMs: Int) -> String? {
        let deadline = ProcessInfo.processInfo.systemUptime + Double(timeoutMs) / 1_000
        var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            if let end = buffer.firstIndex(of: 0x0A) {
                let line = String(decoding: buffer[buffer.startIndex..<end], as: UTF8.self)
                buffer.removeSubrange(buffer.startIndex...end)
                return line
            }
            if buffer.count > 64 * 1024 { return nil }
            let remaining = Int((deadline - ProcessInfo.processInfo.systemUptime) * 1_000)
            guard remaining > 0, ArtemisRunner.wait(fd, ms: remaining) else { return nil }
            let count = read(fd, &chunk, chunk.count)
            guard count > 0 else { return nil }
            buffer.append(chunk, count: count)
        }
    }
}
