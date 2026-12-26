import AppKit

func emit(_ message: String) {
    print(message)
    fflush(stdout)
}

func checkInactive() {
    let app = NSApplication.shared
    guard app.activationPolicy() == .prohibited else { emit("policy"); exit(2) }
    guard !app.isActive else { emit("active"); exit(3) }
    guard !app.windows.contains(where: { $0.isVisible }) else { emit("visible"); exit(5) }
    guard app.windows.isEmpty else { emit("hidden"); exit(6) }
}

final class Probe: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        checkInactive()
        emit("ready")
        Timer.scheduledTimer(withTimeInterval: 0.001, repeats: true) { _ in
            checkInactive()
            emit(String(mach_absolute_time()))
        }
    }
}

DispatchQueue.global().asyncAfter(deadline: .now() + 15) { exit(4) }
emit(String(ProcessInfo.processInfo.processIdentifier))
guard readLine() == "inspect" else { exit(1) }
let app = NSApplication.shared
if app.activationPolicy() != .prohibited && !app.setActivationPolicy(.prohibited) {
    emit("policy")
    exit(2)
}
checkInactive()
let probe = Probe()
app.delegate = probe
DispatchQueue.global().async { _ = readLine(); exit(0) }
app.run()
