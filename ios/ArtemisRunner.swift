// Runs as a UI test on an iOS Simulator or a connected iPhone/iPad. The host
// connects over TCP (Simulator loopback or the CoreDevice tunnel), proves the
// per-session token on the first line, then exchanges one JSON line per request.
import Foundation
import ObjectiveC
import XCTest

final class ArtemisRunner: XCTestCase {
    private var issue: String?
    private var lastActionUptime: TimeInterval = 0

    @MainActor
    func testServe() throws {
        // Interaction failures are reported to the host instead of ending the session.
        continueAfterFailure = true
        let environment = ProcessInfo.processInfo.environment
        let session = try XCTUnwrap(environment["ARTEMIS_SESSION"].flatMap(UUID.init(uuidString:)))
        let port = try XCTUnwrap(environment["ARTEMIS_PORT"].flatMap(UInt16.init))
        let idle = environment["ARTEMIS_IDLE_SECS"].flatMap(Double.init) ?? 600
        if environment["ARTEMIS_QUIESCENCE"] != "wait" { Quiescence.skip() }
        let listener = try Socket.listen(port: port, loopbackOnly: environment["ARTEMIS_BIND"] != "any")
        defer { close(listener) }

        let started = ProcessInfo.processInfo.systemUptime
        while ProcessInfo.processInfo.systemUptime - started < idle {
            guard Socket.wait(listener, ms: 250) else { continue }
            let client = accept(listener, nil, nil)
            guard client >= 0 else { continue }
            var lines = LineReader(fd: client)
            guard lines.next(timeoutMs: 5_000) == session.uuidString.lowercased() else {
                close(client)
                continue
            }
            while let text = lines.next(timeoutMs: Int(idle * 1_000)) {
                guard var data = try? JSONSerialization.data(withJSONObject: respond(to: text)) else { break }
                data.append(0x0A)
                guard Socket.send(client, data) else { break }
            }
            close(client)
            return
        }
    }

    override func record(_ issue: XCTIssue) {
        self.issue = issue.compactDescription
    }

    @MainActor
    private func respond(to text: String) -> [String: Any] {
        guard let data = text.data(using: .utf8),
              let request = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let bundle = request["bundle"] as? String
        else { return ["error": "Malformed runner request"] }
        issue = nil
        Trace.begin(request["trace"] as? Bool == true)
        let app = XCUIApplication(bundleIdentifier: bundle)
        let op = request["op"] as? String ?? ""
        // Target the requested app even when it is in the background.
        if op != "press", app.state != .runningForeground {
            app.activate()
        }
        Trace.mark("activate")
        let recentlyActed = (ProcessInfo.processInfo.systemUptime - lastActionUptime) < 0.8
        var response = Operations(app: app, request: request, recentlyActed: recentlyActed).run()
        if ["tap", "type", "scroll", "press"].contains(op), response["error"] == nil {
            lastActionUptime = ProcessInfo.processInfo.systemUptime
        }
        if let issue, response["error"] == nil {
            response = ["error": issue]
        }
        Trace.mark("done")
        if Trace.enabled { response["trace"] = Trace.marks }
        return response
    }
}

/// One host request against one app.
@MainActor
private struct Operations {
    let app: XCUIApplication
    let request: [String: Any]
    let recentlyActed: Bool

    private var timeout: TimeInterval { Double(request["timeoutMs"] as? Int ?? 0) / 1_000 }

    func run() -> [String: Any] {
        switch request["op"] as? String {
        case "snapshot": return snapshot()
        case "query": return query()
        case "tap": return tap()
        case "type": return type()
        case "scroll": return scroll()
        case "press": return press()
        case "activate": return activate()
        default: return ["error": "Unknown runner operation"]
        }
    }

    private func snapshot() -> [String: Any] {
        guard let (root, all) = recentlyActed
            ? Elements.settledSnapshot(app)
            : Elements.singleSnapshot(app)
        else {
            return ["error": "Could not snapshot the app"]
        }
        Trace.mark("tree")
        let window = root.frame
        let full = request["full"] as? Bool ?? false
        let shown = all.filter { node in
            node.frame.width > 0 && node.frame.height > 0 && node.frame.intersects(window)
                && (full || Elements.interactive.contains(node.elementType))
        }
        // An unnamed container (often a table cell) adds nothing when a listed control sits inside it.
        // Never drop text input controls even when empty and unnamed.
        var seenNodes = Set<String>()
        let unique = shown.filter { seenNodes.insert("\($0.elementType.rawValue)|\($0.label)|\($0.identifier)|\($0.frame)").inserted }
        let visible = full ? unique : unique.filter { node in
            let named = !node.label.isEmpty || !node.identifier.isEmpty || !((node.value as? String) ?? "").isEmpty
            return named || Elements.textInputs.contains(node.elementType) || !unique.contains { other in
                other !== node && node.frame.contains(other.frame)
                    && (!other.label.isEmpty || !other.identifier.isEmpty)
            }
        }
        // Index each node among all nodes its fallback locator would query, in snapshot order.
        func key(_ node: XCUIElementSnapshot) -> String {
            node.label.isEmpty ? Elements.name(node.elementType) : "\(Elements.name(node.elementType))|\(node.label)"
        }
        var counts: [String: Int] = [:]
        var indexes: [ObjectIdentifier: Int] = [:]
        for node in all {
            let k = key(node)
            indexes[ObjectIdentifier(node as AnyObject)] = counts[k, default: 0]
            counts[k, default: 0] += 1
        }
        let identifiers = Dictionary(grouping: all.map(\.identifier).filter { !$0.isEmpty }, by: { $0 })
        let elements: [[String: Any]] = visible.map { node in
            let type = Elements.name(node.elementType)
            var locator: [String: Any] = ["type": type]
            if !node.identifier.isEmpty, identifiers[node.identifier]?.count == 1 {
                locator = ["id": node.identifier]
            } else {
                if !node.label.isEmpty { locator["text"] = node.label }
                if counts[key(node), default: 0] > 1 {
                    locator["index"] = indexes[ObjectIdentifier(node as AnyObject)] ?? 0
                }
            }
            var element: [String: Any] = [
                "type": type, "frame": Elements.frame(node.frame), "enabled": node.isEnabled,
                "locator": locator,
            ]
            if !node.identifier.isEmpty { element["id"] = node.identifier }
            if !node.label.isEmpty { element["label"] = node.label }
            if let value = node.value as? String, !value.isEmpty { element["value"] = value }
            if node.hasFocus { element["focused"] = true }
            if node.isSelected { element["selected"] = true }
            return element
        }
        return ["elements": elements, "screen": Elements.frame(window)]
    }

    private func query() -> [String: Any] {
        guard let locator = request["locator"] as? [String: Any] else { return ["error": "Missing locator"] }
        let state = request["state"] as? String ?? "present"
        let deadline = Date(timeIntervalSinceNow: timeout)
        while true {
            let found = Elements.resolve(app, locator)
            Trace.mark("resolve")
            let element = try? found.get()
            let done = state == "absent" ? element == nil : element != nil
            if done || Date() >= deadline {
                guard let element else {
                    if case .failure(.ambiguous(let count)) = found {
                        return ["error": "Locator matches \(count) elements; add index or use a ref"]
                    }
                    return ["found": false]
                }
                let described = Elements.describe(element, hittable: request["hittable"] as? Bool ?? true)
                Trace.mark("describe")
                return ["found": true, "element": described]
            }
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.1))
        }
    }

    /// `dx` is the normalized horizontal offset inside a located element (0.5 = center).
    /// `located` reuses a lookup the caller already made.
    private func target(dx: CGFloat = 0.5, located: Result<XCUIElement, LocateError>? = nil)
        -> Result<Point, LocateError> {
        if let x = request["x"] as? Double, let y = request["y"] as? Double {
            return .success(Point(screen: CGPoint(x: x, y: y), element: nil, dx: dx))
        }
        guard let locator = request["locator"] as? [String: Any] else { return .failure(.invalid("Missing target")) }
        let deadline = Date(timeIntervalSinceNow: timeout)
        let resolved = located ?? Elements.resolve(app, locator, wait: timeout)
        Trace.mark("resolve")
        switch resolved {
        case .success(let element):
            // Each isHittable/frame read is one accessibility query, so the last
            // result is kept instead of being read again after the loop.
            var frame = element.frame
            var hittable = false
            repeat {
                hittable = element.isHittable
                if hittable {
                    if !recentlyActed { break }
                    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.06))
                    let next = element.frame
                    if next == frame && !next.isEmpty { break }
                    frame = next
                } else {
                    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.05))
                    frame = element.frame
                }
            } while Date() < deadline
            guard hittable else { return .failure(.invalid("The matched element is not hittable")) }
            Trace.mark("hittable")
            let screen = CGPoint(x: frame.minX + frame.width * dx, y: frame.midY)
            return .success(Point(screen: screen, element: element, dx: dx))
        case .failure(let error):
            return .failure(error)
        }
    }

    private func tap() -> [String: Any] {
        switch target() {
        case .success(let point):
            guard point.tap(app) else { return ["error": "The synthesized tap failed"] }
            Trace.mark("tap")
            return ["tapped": true]
        case .failure(let error):
            return ["error": error.message]
        }
    }

    private func type() -> [String: Any] {
        guard let text = request["text"] as? String else { return ["error": "Missing text"] }
        let clear = request["clear"] as? Bool == true
        let submit = request["submit"] as? Bool == true
        let hasTarget = request["locator"] != nil || request["x"] != nil
        let delete = XCUIKeyboardKey.delete.rawValue
        var deletes = 0
        var located: Result<XCUIElement, LocateError>?
        var ready: XCUIElement?
        if clear, let locator = request["locator"] as? [String: Any] {
            let found = Elements.resolve(app, locator, wait: timeout)
            located = found
            if case .success(let element) = found, let node = try? element.snapshot(),
               Elements.isPlainTextInput(node.elementType), Elements.hasKeyboardFocus(node) {
                // Already focused (for example tapped just before): skip the tap and empty the
                // field with the keyboard's Clear key, which works wherever the caret is, as
                // WebDriverAgent does. If it fails, the check after typing clears and retypes.
                if Elements.text(node) != nil { _ = Synth.clearField() }
                ready = element
                Trace.mark("clear")
            }
        }
        let focused: XCUIElement
        if let ready {
            focused = ready
        } else {
            var input: XCUIElement?
            if hasTarget {
                // Tap near the trailing edge so the caret lands after existing text, ready for deletes.
                switch target(dx: 0.92, located: located) {
                case .success(let point):
                    point.tap(app)
                    if let element = point.element, Elements.isTextInput(element) { input = element }
                case .failure(let error): return ["error": error.message]
                }
                Trace.mark("tap")
            }
            // A located text input reports its own focus in one query; otherwise search the tree.
            if let input, Elements.waitForFocus(input, timeout: 0.6) {
                focused = input
            } else if !hasTarget, let found = Elements.focusedInput(app), Elements.waitForFocus(found, timeout: 0) {
                focused = found
            } else {
                let any = app.descendants(matching: .any).matching(NSPredicate(format: "hasKeyboardFocus == true")).firstMatch
                if !any.waitForExistence(timeout: hasTarget ? 0.6 : 2.0) {
                    if hasTarget, case .success(let point) = target(dx: 0.5) {
                        point.tap(app)
                    }
                    guard any.waitForExistence(timeout: 1.5) else {
                        return ["error": "No element has keyboard focus"]
                    }
                }
                focused = any
            }
            if clear, let current = Elements.text(focused) {
                deletes = current.count
                if !hasTarget {
                    // The caret may be anywhere in an already focused field.
                    let frame = focused.frame
                    Point(screen: CGPoint(x: frame.minX + frame.width * 0.92, y: frame.midY), element: focused, dx: 0.92)
                        .tap(app)
                }
            }
        }
        Trace.mark("focus")
        let payload = text + (submit ? "\n" : "")
        // Deletes and text go out as one keystroke stream; a clear is then checked.
        let keys = String(repeating: delete, count: deletes) + payload
        if !keys.isEmpty {
            switch Synth.type(keys) {
            case .done: break
            case .failed: return ["error": "The synthesized typing failed"]
            case .unavailable: focused.typeText(keys)
            }
        }
        Trace.mark("typeText")
        // An empty field reports its placeholder, which counts as "".
        var value = Elements.text(focused) ?? ""
        if clear, !submit, value != text, Elements.isPlainTextInput(focused.elementType) {
            // The caret was not at the end (or keys were dropped): clear from the trailing edge and retype.
            let deadline = Date(timeIntervalSinceNow: 0.3)
            while value != text, Date() < deadline {
                RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.05))
                value = Elements.text(focused) ?? ""
            }
            if value != text {
                for _ in 0..<3 {
                    guard let current = Elements.text(focused) else { break }
                    focused.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
                    focused.typeText(String(repeating: delete, count: current.count))
                    Trace.mark("clear-pass")
                }
                if !payload.isEmpty { focused.typeText(payload) }
                Trace.mark("retyped")
                value = Elements.text(focused) ?? ""
            }
        }
        return ["typed": true, "value": value]
    }

    private func scroll() -> [String: Any] {
        if let from = request["from"] as? [Double], let to = request["to"] as? [Double],
           from.count == 2, to.count == 2 {
            let (start, end) = (CGPoint(x: from[0], y: from[1]), CGPoint(x: to[0], y: to[1]))
            switch Synth.drag(app, from: start, to: end, duration: Self.dragSeconds) {
            case .done: break
            case .failed: return ["error": "The synthesized drag failed"]
            case .unavailable:
                Elements.point(app, start.x, start.y).press(forDuration: 0.05, thenDragTo: Elements.point(app, end.x, end.y))
            }
            return ["scrolled": true]
        }
        // `direction` is where the content moves into view: "down" drags the finger up.
        let (start, end): (CGVector, CGVector)
        switch request["direction"] as? String {
        case "down": (start, end) = (CGVector(dx: 0.5, dy: 0.7), CGVector(dx: 0.5, dy: 0.3))
        case "up": (start, end) = (CGVector(dx: 0.5, dy: 0.3), CGVector(dx: 0.5, dy: 0.7))
        case "right": (start, end) = (CGVector(dx: 0.8, dy: 0.5), CGVector(dx: 0.2, dy: 0.5))
        case "left": (start, end) = (CGVector(dx: 0.2, dy: 0.5), CGVector(dx: 0.8, dy: 0.5))
        default: return ["error": "direction must be up, down, left or right"]
        }
        var element: XCUIElement = app
        var area: CGRect?
        if let locator = request["locator"] as? [String: Any] {
            switch Elements.resolve(app, locator, wait: timeout) {
            case .success(let match): element = match
            case .failure(let error): return ["error": error.message]
            }
        } else if let (match, visible) = Elements.largestScrollable(app) {
            (element, area) = (match, visible)
        }
        let rect = area ?? element.frame
        Trace.mark("locate")
        func at(_ v: CGVector) -> CGPoint { CGPoint(x: rect.minX + rect.width * v.dx, y: rect.minY + rect.height * v.dy) }
        switch Synth.drag(app, from: at(start), to: at(end), duration: Self.dragSeconds) {
        case .done: break
        case .failed: return ["error": "The synthesized drag failed"]
        case .unavailable:
            element.coordinate(withNormalizedOffset: start)
                .press(forDuration: 0.05, thenDragTo: element.coordinate(withNormalizedOffset: end))
        }
        Trace.mark("drag")
        return ["scrolled": true]
    }

    /// Finger travel time of a synthesized drag, after a 0.05 s press.
    private static let dragSeconds: TimeInterval = 0.3

    /// Brings the app to the foreground, launching it if needed. `app.state` can still
    /// say foreground after the Home button, so activate is always called here.
    private func activate() -> [String: Any] {
        app.activate()
        return ["activated": true]
    }

    private func press() -> [String: Any] {
        switch request["key"] as? String {
        case "home": XCUIDevice.shared.press(.home)
        case "enter": app.typeText("\n")
        default: return ["error": "iOS supports the home and enter keys"]
        }
        return ["pressed": true]
    }
}

/// Per-request phase timestamps (ms since the request was parsed), returned when `trace` is set.
@MainActor
private enum Trace {
    static var enabled = false
    static var marks: [[Any]] = []
    private static var start: TimeInterval = 0

    static func begin(_ on: Bool) {
        enabled = on
        marks = []
        start = ProcessInfo.processInfo.systemUptime
    }

    static func mark(_ name: String) {
        guard enabled else { return }
        marks.append([name, ((ProcessInfo.processInfo.systemUptime - start) * 10_000).rounded() / 10])
    }
}

/// A resolved tap location: a screen point, plus the element for the public-API fallback.
@MainActor
private struct Point {
    let screen: CGPoint
    let element: XCUIElement?
    let dx: CGFloat

    /// False only when the synthesized tap was sent and failed; it is never replayed.
    @discardableResult
    func tap(_ app: XCUIApplication) -> Bool {
        switch Synth.tap(app, screen) {
        case .done: return true
        case .failed: return false
        case .unavailable: break
        }
        if let element {
            element.coordinate(withNormalizedOffset: CGVector(dx: dx, dy: 0.5)).tap()
        } else {
            Elements.point(app, screen.x, screen.y).tap()
        }
        return true
    }
}

/// Gestures and keystrokes sent as one synthesized event through the XCTest
/// daemon, as WebDriverAgent and devicekit-ios do. The public XCUICoordinate
/// API re-resolves its element and costs 0.4-0.8 s per tap; this path costs one
/// daemon round trip (~0.28 s measured on both a Simulator and an iPhone).
/// These are private XCTest selectors, so every call checks them and returns
/// `.unavailable` (and the caller uses the public API) when one is missing or the
/// app is not in portrait, where element frames and event points share one space.
/// A sent event that fails is `.failed` and is not replayed through the public API,
/// so a tap or keystroke is never delivered twice.
@MainActor
private enum Synth {
    enum Sent { case done, failed, unavailable }

    /// Characters per second; WebDriverAgent defaults to 60, devicekit-ios to 30.
    static let typingSpeed: UInt64 = 240

    static func tap(_ app: XCUIApplication, _ point: CGPoint) -> Sent {
        guard portrait(app), let path = touch(at: point),
              let (lift, sel) = method(path, "liftUpAtOffset:", Lift.self) else { return .unavailable }
        lift(path, sel, 0.05)
        return send(path)
    }

    static func drag(_ app: XCUIApplication, from: CGPoint, to: CGPoint, duration: TimeInterval) -> Sent {
        guard portrait(app), let path = touch(at: from),
              let (move, moveSel) = method(path, "moveToPoint:atOffset:", Move.self),
              let (lift, liftSel) = method(path, "liftUpAtOffset:", Lift.self) else { return .unavailable }
        let steps = 12
        for step in 1...steps {
            let t = CGFloat(step) / CGFloat(steps)
            let point = CGPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t)
            move(path, moveSel, point, 0.05 + duration * Double(t))
        }
        lift(path, liftSel, 0.05 + duration)
        return send(path)
    }

    /// Presses the keyboard's Clear key (HID page 0x07, usage 0x9C), which empties the
    /// focused field wherever the caret is.
    static func clearField() -> Bool {
        let factory = NSSelectorFromString("deviceEventWithPage:usage:duration:")
        let perform = NSSelectorFromString("performDeviceEvent:error:")
        let device = XCUIDevice.shared as NSObject
        guard let cls = NSClassFromString("XCDeviceEvent"), (cls as AnyObject).responds(to: factory),
              device.responds(to: perform) else { return false }
        typealias Make = @convention(c) (AnyObject, Selector, UInt32, UInt32, Double) -> NSObject?
        typealias Perform = @convention(c) (NSObject, Selector, NSObject, UnsafeMutablePointer<NSError?>?) -> Bool
        let make = unsafeBitCast((cls as AnyObject).method(for: factory), to: Make.self)
        guard let event = make(cls, factory, 0x07, 0x9C, 0.01) else { return false }
        var error: NSError?
        return unsafeBitCast(device.method(for: perform), to: Perform.self)(device, perform, event, &error)
    }

    /// Types into whatever has keyboard focus. Delete keys (`\u{8}`) are keystrokes too.
    static func type(_ text: String) -> Sent {
        guard let path = make("initForTextInput", Init.self, { $0($1, $2) }),
              let (typeText, sel) = method(path, "typeText:atOffset:typingSpeed:shouldRedact:", TypeText.self)
        else { return .unavailable }
        typeText(path, sel, text as NSString, 0, typingSpeed, false)
        return send(path)
    }

    private typealias Init = @convention(c) (NSObject, Selector) -> NSObject
    private typealias TouchInit = @convention(c) (NSObject, Selector, CGPoint, TimeInterval) -> NSObject
    private typealias RecordInit = @convention(c) (NSObject, Selector, NSString, Int) -> NSObject
    private typealias Lift = @convention(c) (NSObject, Selector, TimeInterval) -> Void
    private typealias Move = @convention(c) (NSObject, Selector, CGPoint, TimeInterval) -> Void
    private typealias Add = @convention(c) (NSObject, Selector, NSObject) -> Void
    private typealias TypeText = @convention(c) (NSObject, Selector, NSString, TimeInterval, UInt64, Bool) -> Void
    private typealias Synthesize = @convention(c) (NSObject, Selector, NSObject, @escaping (Error?) -> Void) -> Void

    private static func portrait(_ app: XCUIApplication) -> Bool {
        let key = NSSelectorFromString("interfaceOrientation")
        return app.responds(to: key) && app.value(forKey: "interfaceOrientation") as? Int == 1
    }

    private static func method<T>(_ target: NSObject, _ name: String, _: T.Type) -> (T, Selector)? {
        let selector = NSSelectorFromString(name)
        guard target.responds(to: selector) else { return nil }
        return (unsafeBitCast(target.method(for: selector), to: T.self), selector)
    }

    /// `alloc` plus one `init…` selector on the private class `className`.
    private static func make<T>(_ initName: String, _: T.Type, _ call: (T, NSObject, Selector) -> NSObject,
                                className: String = "XCPointerEventPath") -> NSObject? {
        guard let cls = NSClassFromString(className) as? NSObject.Type,
              let raw = cls.perform(NSSelectorFromString("alloc"))?.takeUnretainedValue() as? NSObject,
              let (initializer, sel) = method(raw, initName, T.self) else { return nil }
        return call(initializer, raw, sel)
    }

    private static func touch(at point: CGPoint) -> NSObject? {
        make("initForTouchAtPoint:offset:", TouchInit.self, { $0($1, $2, point, 0) })
    }

    /// Sends one path and waits for the daemon to finish playing it back.
    private static func send(_ path: NSObject) -> Sent {
        guard let record = make("initWithName:interfaceOrientation:", RecordInit.self,
                                { $0($1, $2, "artemis" as NSString, 1) }, className: "XCSynthesizedEventRecord"),
              let (add, addSel) = method(record, "addPointerEventPath:", Add.self),
              let session = (NSClassFromString("XCTRunnerDaemonSession") as? NSObject.Type)?
                .perform(NSSelectorFromString("sharedSession"))?.takeUnretainedValue() as? NSObject,
              session.responds(to: NSSelectorFromString("daemonProxy")),
              let proxy = session.perform(NSSelectorFromString("daemonProxy"))?.takeUnretainedValue() as? NSObject,
              let (synthesize, sel) = method(proxy, "_XCT_synthesizeEvent:completion:", Synthesize.self)
        else { return .unavailable }
        add(record, addSel, path)
        var finished = false
        var failed = false
        synthesize(proxy, sel, record) { error in
            DispatchQueue.main.async {
                failed = error != nil
                finished = true
            }
        }
        let deadline = Date(timeIntervalSinceNow: 30)
        while !finished && Date() < deadline {
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.002))
        }
        return finished && !failed ? .done : .failed
    }
}

private enum LocateError: Error {
    case missing, ambiguous(Int), invalid(String)

    var message: String {
        switch self {
        case .missing: return "No element matches the target"
        case .ambiguous(let count): return "Target matches \(count) elements; add index or use a ref"
        case .invalid(let reason): return reason
        }
    }
}

@MainActor
private enum Elements {
    static let textInputs: Set<XCUIElement.ElementType> = [
        .textField, .secureTextField, .searchField, .textView,
    ]

    static let interactive: Set<XCUIElement.ElementType> = [
        .button, .link, .textField, .secureTextField, .searchField, .textView, .switch, .toggle,
        .slider, .stepper, .segmentedControl, .picker, .pickerWheel, .tab, .menuItem, .checkBox,
        .radioButton, .cell, .incrementArrow, .decrementArrow, .popUpButton, .menuButton,
    ]

    private static let names: [XCUIElement.ElementType: String] = [
        .button: "button", .link: "link", .textField: "textfield", .secureTextField: "securefield",
        .searchField: "searchfield", .textView: "textview", .switch: "switch", .toggle: "toggle",
        .slider: "slider", .stepper: "stepper", .segmentedControl: "segmented", .picker: "picker",
        .pickerWheel: "pickerwheel", .tab: "tab", .menuItem: "menuitem", .checkBox: "checkbox",
        .radioButton: "radio", .cell: "cell", .key: "key", .staticText: "text", .image: "image",
        .navigationBar: "navbar", .tabBar: "tabbar", .scrollView: "scrollview", .table: "table",
        .collectionView: "collection", .window: "window", .alert: "alert", .sheet: "sheet",
        .toolbar: "toolbar", .other: "other", .application: "app", .webView: "webview",
        .popUpButton: "popup", .menuButton: "menubutton", .incrementArrow: "increment",
        .decrementArrow: "decrement", .icon: "icon",
    ]

    static func name(_ type: XCUIElement.ElementType) -> String { names[type] ?? "other" }

    static func isTextInput(_ element: XCUIElement) -> Bool { textInputs.contains(element.elementType) }

    /// A field whose value is its text (a secure field reports dots).
    static func isPlainTextInput(_ type: XCUIElement.ElementType) -> Bool {
        textInputs.contains(type) && type != .secureTextField
    }

    /// The field's text, or nil when it is empty or showing its placeholder.
    static func text(_ element: XCUIElement) -> String? {
        (try? element.snapshot()).flatMap(text)
    }

    static func text(_ snapshot: XCUIElementSnapshot) -> String? {
        guard let value = snapshot.value as? String, !value.isEmpty,
              value != snapshot.placeholderValue else { return nil }
        return value
    }

    static func hasKeyboardFocus(_ snapshot: XCUIElementSnapshot) -> Bool {
        guard let object = snapshot as? NSObject, object.responds(to: NSSelectorFromString("hasKeyboardFocus"))
        else { return false }
        return object.value(forKey: "hasKeyboardFocus") as? Bool == true
    }

    /// The element with keyboard focus, found in one app snapshot (~0.1-0.2 s) instead of
    /// a hasKeyboardFocus predicate query over every descendant (~1-2 s on an iPhone).
    static func focusedInput(_ app: XCUIApplication) -> XCUIElement? {
        guard let root = try? app.snapshot() else { return nil }
        var counts: [XCUIElement.ElementType: Int] = [:]
        var match: (type: XCUIElement.ElementType, index: Int)?
        func walk(_ node: XCUIElementSnapshot) {
            guard match == nil else { return }
            let index = counts[node.elementType, default: 0]
            counts[node.elementType] = index + 1
            if textInputs.contains(node.elementType), hasKeyboardFocus(node) {
                match = (node.elementType, index)
                return
            }
            node.children.forEach(walk)
        }
        walk(root)
        guard let match else { return nil }
        return app.descendants(matching: match.type).element(boundBy: match.index)
    }

    /// Polls the element's keyboard focus (one query each) until it is set.
    static func waitForFocus(_ element: XCUIElement, timeout: TimeInterval) -> Bool {
        let key = NSSelectorFromString("hasKeyboardFocus")
        guard element.responds(to: key) else { return false }
        let deadline = Date(timeIntervalSinceNow: timeout)
        while true {
            if element.value(forKey: "hasKeyboardFocus") as? Bool == true { return true }
            if Date() >= deadline { return false }
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.03))
        }
    }

    static func flatten(_ root: XCUIElementSnapshot) -> [XCUIElementSnapshot] {
        var all: [XCUIElementSnapshot] = []
        func walk(_ node: XCUIElementSnapshot) {
            all.append(node)
            node.children.forEach(walk)
        }
        walk(root)
        return all
    }

    /// A single snapshot when the screen is already idle.
    static func singleSnapshot(_ app: XCUIApplication) -> (XCUIElementSnapshot, [XCUIElementSnapshot])? {
        guard let root = try? app.snapshot() else { return nil }
        return (root, flatten(root))
    }

    /// A snapshot taken once two consecutive ones agree (at most ~0.8 s), so
    /// a transition still animating right after an action is not reported half-drawn.
    static func settledSnapshot(_ app: XCUIApplication) -> (XCUIElementSnapshot, [XCUIElementSnapshot])? {
        func signature(_ nodes: [XCUIElementSnapshot]) -> [String] {
            nodes.map { "\($0.elementType.rawValue)|\($0.label)|\($0.frame)" }
        }
        let deadline = Date(timeIntervalSinceNow: 0.8)
        guard var root = try? app.snapshot() else { return nil }
        var nodes = flatten(root)
        while Date() < deadline {
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.12))
            guard let next = try? app.snapshot() else { break }
            let nextNodes = flatten(next)
            let stable = signature(nextNodes) == signature(nodes)
            (root, nodes) = (next, nextNodes)
            if stable { break }
        }
        return (root, nodes)
    }

    /// The largest on-screen scroll container and its on-screen part, so a drag
    /// does not start on a card or button or off screen.
    static func largestScrollable(_ app: XCUIApplication) -> (XCUIElement, CGRect)? {
        guard let root = try? app.snapshot() else { return nil }
        var best: (area: CGFloat, type: XCUIElement.ElementType, index: Int, visible: CGRect)?
        var counts: [XCUIElement.ElementType: Int] = [:]
        func walk(_ node: XCUIElementSnapshot) {
            if [.scrollView, .table, .collectionView, .webView].contains(node.elementType) {
                let idx = counts[node.elementType, default: 0]
                counts[node.elementType] = idx + 1
                let visible = node.frame.intersection(root.frame)
                let area = visible.isNull ? 0 : visible.width * visible.height
                if area > (best?.area ?? 0) { best = (area, node.elementType, idx, visible) }
            }
            node.children.forEach(walk)
        }
        walk(root)
        guard let best else { return nil }
        return (app.descendants(matching: best.type).element(boundBy: best.index), best.visible)
    }

    static func type(named name: String) -> XCUIElement.ElementType? {
        names.first { $0.value == name }?.key
    }

    static func frame(_ rect: CGRect) -> [Int] {
        [Int(rect.minX.rounded()), Int(rect.minY.rounded()), Int(rect.width.rounded()), Int(rect.height.rounded())]
    }

    static func point(_ app: XCUIApplication, _ x: Double, _ y: Double) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    /// One element snapshot for its attributes plus one hittability query; reading
    /// each XCUIElement property instead costs one accessibility query apiece.
    /// `hittable: false` skips that query when the caller does not use it (assert).
    static func describe(_ element: XCUIElement, hittable: Bool = true) -> [String: Any] {
        var out: [String: Any]
        if let node = try? element.snapshot() {
            out = ["type": name(node.elementType), "frame": frame(node.frame), "enabled": node.isEnabled]
            if !node.identifier.isEmpty { out["id"] = node.identifier }
            if !node.label.isEmpty { out["label"] = node.label }
            if let value = node.value as? String, !value.isEmpty { out["value"] = value }
        } else {
            out = ["type": name(element.elementType), "frame": frame(element.frame), "enabled": element.isEnabled]
        }
        if hittable { out["hittable"] = element.isHittable }
        return out
    }

    /// Resolve a locator `{id?, text?, predicate?, type?, index?}` to exactly one element.
    static func resolve(_ app: XCUIApplication, _ locator: [String: Any], wait: TimeInterval = 0)
        -> Result<XCUIElement, LocateError> {
        var base = app.descendants(matching: .any)
        if let typeName = locator["type"] as? String {
            guard let type = type(named: typeName) else { return .failure(.invalid("Unknown element type \(typeName)")) }
            base = app.descendants(matching: type)
        }
        var query = base
        if let id = locator["id"] as? String {
            query = query.matching(NSPredicate(format: "identifier == %@", id))
        }
        if let text = locator["text"] as? String {
            query = query.matching(NSPredicate(format: "label == %@ OR value == %@", text, text))
        }
        if let format = locator["predicate"] as? String {
            guard Predicates.isSafe(format) else { return .failure(.invalid("Unsupported predicate")) }
            query = query.matching(NSPredicate(format: format))
        }
        if let index = locator["index"] as? Int {
            let element = query.element(boundBy: index)
            return element.waitForExistence(timeout: wait) ? .success(element) : .failure(.missing)
        }
        var count = query.count
        if count == 0 && wait > 0 {
            if query.firstMatch.waitForExistence(timeout: wait) {
                count = query.count
            }
        }
        if count > 1 && wait > 0 {
            let settleDeadline = Date(timeIntervalSinceNow: min(wait, 0.4))
            while count > 1 && Date() < settleDeadline {
                RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.05))
                count = query.count
            }
        }
        switch count {
        case 0: return .failure(.missing)
        case 1: return .success(query.firstMatch)
        case let count: return .failure(.ambiguous(count))
        }
    }
}

/// NSPredicate(format:) raises an uncatchable Objective-C exception on bad input,
/// which would end the session, so only a conservative grammar is accepted.
private enum Predicates {
    private static let keys = ["identifier", "label", "value", "placeholderValue", "title", "elementType",
                               "isEnabled", "isSelected", "hasFocus"]

    static func isSafe(_ format: String) -> Bool {
        let pattern = #"^\s*(NOT\s+)?(\w+)\s+(==|!=|BEGINSWITH|ENDSWITH|CONTAINS|LIKE|MATCHES)(\[c?d?\])?\s+('[^'%\\]*'|"[^"%\\]*"|\d+|true|false)\s*((AND|OR|&&|\|\|)\s*(NOT\s+)?(\w+)\s+(==|!=|BEGINSWITH|ENDSWITH|CONTAINS|LIKE|MATCHES)(\[c?d?\])?\s+('[^'%\\]*'|"[^"%\\]*"|\d+|true|false)\s*)*$"#
        guard format.range(of: pattern, options: .regularExpression) != nil else { return false }
        let words = format.split(whereSeparator: { !$0.isLetter }).map(String.init)
        let operators: Set<String> = ["NOT", "AND", "OR", "BEGINSWITH", "ENDSWITH", "CONTAINS", "LIKE", "MATCHES",
                                      "true", "false", "c", "d"]
        let quoted = format.replacingOccurrences(of: #"'[^']*'|"[^"]*""#, with: "", options: .regularExpression)
        return quoted.split(whereSeparator: { !$0.isLetter }).map(String.init)
            .allSatisfy { keys.contains($0) || operators.contains($0) } && !words.isEmpty
    }
}

/// XCUITest waits for the app to go fully idle (often 1-3 s) around every
/// action. Callers poll with `wait` instead, so the wait is skipped as
/// WebDriverAgent does. ARTEMIS_QUIESCENCE=wait keeps Apple's behavior.
private enum Quiescence {
    static func skip() {
        guard let process = NSClassFromString("XCUIApplicationProcess") else { return }
        let one: @convention(block) (AnyObject, Bool) -> Void = { _, _ in }
        let two: @convention(block) (AnyObject, Bool, Bool) -> Void = { _, _, _ in }
        for (name, block) in [("waitForQuiescenceIncludingAnimationsIdle:", one as Any),
                              ("waitForQuiescenceIncludingAnimationsIdle:isPreEvent:", two as Any)] {
            if let method = class_getInstanceMethod(process, NSSelectorFromString(name)) {
                method_setImplementation(method, imp_implementationWithBlock(block))
            }
        }
    }
}

private enum Socket {
    static func listen(port: UInt16, loopbackOnly: Bool) throws -> Int32 {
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

    static func wait(_ fd: Int32, ms: Int) -> Bool {
        var entry = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        return poll(&entry, 1, Int32(ms)) > 0
    }

    static func send(_ fd: Int32, _ data: Data) -> Bool {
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
            guard remaining > 0, Socket.wait(fd, ms: remaining) else { return nil }
            let count = read(fd, &chunk, chunk.count)
            guard count > 0 else { return nil }
            buffer.append(chunk, count: count)
        }
    }
}
