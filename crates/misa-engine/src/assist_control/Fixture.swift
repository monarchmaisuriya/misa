import AppKit

// Isolated test process. Only fixed controls are accepted, no user-selected app.
final class Fixture: NSObject, NSApplicationDelegate, NSWindowDelegate {
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 500, height: 400),
                          styleMask: [.titled, .closable], backing: .buffered, defer: false)
    let text = NSTextField(frame: NSRect(x: 50, y: 310, width: 400, height: 28))
    let scroll = NSScrollView(frame: NSRect(x: 50, y: 60, width: 400, height: 220))
    var count = 0
    var cursor = NSPoint.zero
    var announced = false

    private var peak = 0.0
    private var firstChange: UInt64 = 0
    private var beats = 0
    private var lastBeat = 0.0
    private var maxGap = 0.0
    private var timer: DispatchSourceTimer?
    private var baseline: [CGFloat] = []

    private func geometry() -> [CGFloat] {
        let clip = scroll.contentView
        guard let bar = scroll.verticalScroller, bar.isEnabled, !bar.isHidden,
              clip.isFlipped, clip.documentView?.isFlipped == true else { exit(5) }
        let rect = window.convertToScreen(bar.convert(bar.bounds, to: nil))
        let height = NSScreen.screens[0].frame.maxY
        let local = bar.accessibilityFrame()
        let converted = NSAccessibility.screenRect(fromView: bar, rect: bar.bounds)
        func components(_ r: NSRect) -> [CGFloat] {
            [r.origin.x, r.origin.y, r.width, r.height]
        }
        let result = [rect.minX, height - rect.maxY, rect.width, rect.height,
                      clip.documentRect.height, clip.bounds.height, height]
        return result + components(rect) + components(local) + components(converted)
    }

    private func checkFocus() {
        guard window.isKeyWindow, NSApp.isActive, cursor == NSEvent.mouseLocation,
              let editor = text.currentEditor(), editor === window.firstResponder else { exit(6) }
    }

    @objc private func changed(_ note: Notification) {
        checkFocus()
        let y = scroll.contentView.bounds.origin.y
        guard y.isFinite, y >= 0 else { exit(7) }
        if y != 0 && firstChange == 0 { firstChange = mach_absolute_time() }
        peak = max(peak, Double(y))
    }

    private func arm() {
        checkFocus()
        let clip = scroll.contentView
        clip.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(changed(_:)),
            name: NSView.boundsDidChangeNotification, object: clip)
        baseline = geometry()
        let room = clip.constrainBoundsRect(clip.bounds.offsetBy(dx: 0, dy: clip.bounds.height)).origin.y
        guard clip.bounds.origin.y == 0, room > 0 else { exit(8) }
        let armedAt = mach_absolute_time()
        print(baseline.map { String(Double($0)) }.joined(separator: " "), room, clip.bounds.origin.y, armedAt)
        fflush(stdout)
    }

    private func measure() {
        checkFocus()
        let begin = ProcessInfo.processInfo.systemUptime
        lastBeat = begin
        print(scroll.contentView.bounds.origin.y, mach_absolute_time())
        fflush(stdout)
        let timer = DispatchSource.makeTimerSource(queue: .main)
        self.timer = timer
        timer.schedule(deadline: .now() + .milliseconds(50), repeating: .milliseconds(50))
        timer.setEventHandler {
            self.checkFocus()
            let now = ProcessInfo.processInfo.systemUptime
            self.maxGap = max(self.maxGap, now - self.lastBeat)
            self.lastBeat = now
            self.beats += 1
        }
        timer.resume()
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(750)) {
            self.checkFocus()
            self.timer?.cancel()
            self.timer = nil
            NotificationCenter.default.removeObserver(self, name: NSView.boundsDidChangeNotification,
                object: self.scroll.contentView)
            let now = ProcessInfo.processInfo.systemUptime
            let gap = max(self.maxGap, now - self.lastBeat)
            let valid = self.geometry() == self.baseline && gap < 0.2 && now - begin < 1.0
            print(self.scroll.contentView.bounds.origin.y, self.peak,
                  self.beats, gap, now - begin, valid, self.firstChange, mach_absolute_time())
            fflush(stdout)
        }
    }

    @objc func press() { count += 1 }

    func applicationDidFinishLaunching(_ note: Notification) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 30) { NSApp.terminate(nil) }
        window.animationBehavior = .none
        window.title = "Assist isolated fixture"
        let button = NSButton(title: "Count", target: self, action: #selector(press))
        button.frame = NSRect(x: 190, y: 350, width: 120, height: 32)
        text.setAccessibilityLabel("Test draft")
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = false
        scroll.scrollerStyle = .legacy
        let view = NSTextView(frame: NSRect(x: 0, y: 0, width: 360, height: 2000))
        view.isEditable = false
        view.string = String(repeating: "Line\n", count: 150)
        scroll.documentView = view
        scroll.contentView.scroll(to: .zero)
        for item in [button as NSView, text, scroll] { window.contentView!.addSubview(item) }
        window.delegate = self
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        window.makeFirstResponder(text)
        announceWhenActive()
    }

    func applicationDidBecomeActive(_ notification: Notification) { announceWhenActive() }
    func windowDidBecomeKey(_ notification: Notification) { announceWhenActive() }

    func windowDidResignKey(_ notification: Notification) {
        if announced { exit(2) }
    }

    private func announceWhenActive() {
        guard !announced, NSApp.isActive, window.isKeyWindow,
              let editor = text.currentEditor(), editor === window.firstResponder else { return }
        announced = true
        window.contentView?.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        let suffix = "\(ProcessInfo.processInfo.processIdentifier)-\(window.windowNumber)"
        scroll.setAccessibilityIdentifier("assist-area-" + suffix)
        scroll.verticalScroller?.setAccessibilityIdentifier("assist-bar-" + suffix)
        cursor = NSEvent.mouseLocation
        let button = window.contentView!.subviews.compactMap { $0 as? NSButton }.first!
        let pos = window.convertPoint(toScreen: NSPoint(x: button.frame.midX, y: button.frame.midY))
        print(window.windowNumber, (pos.x - window.frame.minX) / window.frame.width,
              (window.frame.maxY - pos.y) / window.frame.height,
              Int(window.frame.minX.rounded()), Int((NSScreen.screens[0].frame.maxY - window.frame.maxY).rounded()),
              Int(window.frame.width.rounded()), Int(window.frame.height.rounded()))
        fflush(stdout)
        DispatchQueue.global().async {
            while let op = readLine() {
                DispatchQueue.main.async {
                    if op == "arm" { self.arm(); return }
                    if op == "measure" { self.measure(); return }
                    if op == "next" {
                        self.checkFocus()
                        guard self.timer == nil else { exit(9) }
                        self.peak = 0
                        self.firstChange = 0
                        self.beats = 0
                        self.lastBeat = 0
                        self.maxGap = 0
                        self.baseline = []
                        self.text.currentEditor()?.string = ""
                        self.scroll.contentView.scroll(to: .zero)
                        self.scroll.reflectScrolledClipView(self.scroll.contentView)
                    }
                    guard let value = self.text.currentEditor()?.string, value.isEmpty || value == "Fixture" else { exit(3) }
                    print(self.count, value == "Fixture", self.scroll.contentView.bounds.origin.y,
                          self.cursor == NSEvent.mouseLocation, self.window.isKeyWindow, self.text.currentEditor() === self.window.firstResponder)
                    fflush(stdout)
                }
            }
            DispatchQueue.main.async { self.announced = false; NSApp.terminate(nil) }
        }
    }
}

print(ProcessInfo.processInfo.processIdentifier)
fflush(stdout)
guard readLine() == "show" else { exit(1) }

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let fixture = Fixture()
app.delegate = fixture
app.run()
