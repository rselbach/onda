import AppKit
import OndaCore
import SwiftUI

/// Walks the user through a grant in System Settings (ONB-6).
///
/// Pre-macOS 27.3 panes float the onboarding window beside System Settings and
/// animate a phantom copy of Onda's icon into lists that accept drag-and-drop.
/// macOS 27.3's multi-sheet System & App Protection Override flow swaps in a
/// compact floating step-by-step panel beside System Settings, tracks sheets
/// via `CGWindowListCopyWindowInfo`, and returns to Onda on back or grant.
@MainActor
final class SystemSettingsGuide {
    private nonisolated static let settingsBundleID = "com.apple.systempreferences"

    private weak var window: NSWindow?
    private weak var hiddenParent: NSWindow?
    private var phantom: NSPanel?
    private var stepPanel: StepGuidePanel?
    private var stepProgress = StepGuideProgress()
    private var onStepFinish: (@MainActor (Bool) -> Void)?
    private var terminationObserver: NSObjectProtocol?
    private var lastSettingsFrame: NSRect?
    private var lastParkedFrame: NSRect?
    /// bumped by `end()`, so a grant that lands mid-walk stops it
    private var session = 0

    /// Whether the compact floating step guide is currently active and hiding
    /// a parent window.
    var isShowingStepGuide: Bool {
        stepPanel != nil
    }

    func begin(beside window: NSWindow, dropsApp: Bool) async {
        end()
        session += 1
        let current = session
        self.window = window
        // floating keeps the card in view while System Settings is active
        window.level = .floating

        guard let settingsFrame = await settledSettingsWindowFrame(session: current),
              !Task.isCancelled,
              current == session
        else { return }
        let screen = NSScreen.screens.first { $0.frame.intersects(settingsFrame) } ?? NSScreen.main
        if let visible = screen?.visibleFrame {
            let frame = GuideLayout.frame(for: window.frame.size, beside: settingsFrame, in: visible)
            window.setFrame(frame, display: true, animate: true)
        }
        guard !Task.isCancelled, current == session,
              dropsApp,
              let icon = window.contentView?.firstSubview(of: AppIconDragSourceView.self),
              let iconFrame = icon.window?.convertToScreen(icon.convert(icon.bounds, to: nil))
        else { return }
        await showPhantom(from: iconFrame, to: GuideLayout.dropTarget(in: settingsFrame), session: current)
    }

    /// Shows the compact floating step-by-step panel beside System Settings
    /// (macOS 27.3+), temporarily hiding `parentWindow` until the user returns
    /// or `isGranted` becomes true.
    func beginStepGuide(
        _ guide: SettingsStepGuideView,
        returningTo parentWindow: NSWindow?,
        isGranted: @escaping @MainActor () -> Bool,
        onFinish: @escaping @MainActor (Bool) -> Void
    ) async {
        end()
        session += 1
        let current = session
        hiddenParent = parentWindow
        onStepFinish = onFinish
        stepProgress = StepGuideProgress()

        let panel = StepGuidePanel(
            guide: guide,
            onSelectStep: { [weak self] index in
                self?.selectStepManually(index)
            },
            onBack: { [weak self] in
                self?.finishStepGuide(granted: false)
            }
        )
        stepPanel = panel
        installTerminationObserver(session: current)

        let settingsFrame = await settledSettingsWindowFrame(session: current)
        guard !Task.isCancelled, current == session, stepPanel === panel else { return }

        if let settingsFrame {
            let screen = NSScreen.screens.first { $0.frame.intersects(settingsFrame) } ?? NSScreen.main
            if let visible = screen?.visibleFrame {
                let frame = GuideLayout.stepGuideFrame(
                    for: panel.preferredSize(),
                    beside: settingsFrame,
                    in: visible
                )
                lastSettingsFrame = settingsFrame
                lastParkedFrame = frame
                panel.show(at: frame)
            }
        } else if let visible = (parentWindow?.screen ?? NSScreen.main)?.visibleFrame {
            let size = panel.preferredSize()
            let frame = NSRect(
                x: visible.minX + GuideLayout.gap,
                y: visible.midY - size.height / 2,
                width: size.width,
                height: size.height
            )
            lastParkedFrame = frame
            panel.show(at: frame)
        }

        // Hide the larger parent window once the guide panel is on screen so
        // only System Settings and the compact guide occupy the desktop.
        parentWindow?.orderOut(nil)

        await trackStepGuide(session: current, isGranted: isGranted)
    }

    /// Restores the temporarily hidden parent window and closes the floating
    /// step guide (for Dock reopen or clicking `<`). Returns true if a step
    /// guide was active and restored.
    @discardableResult
    func restoreFromStepGuide() -> Bool {
        guard stepPanel != nil else { return false }
        finishStepGuide(granted: false)
        return true
    }

    func end() {
        session += 1
        window?.level = .normal
        window = nil
        phantom?.orderOut(nil)
        phantom = nil
        clearStepGuideState()
    }

    private func selectStepManually(_ index: Int) {
        guard let panel = stepPanel else { return }
        stepProgress.selectManually(index)
        panel.model.activeStep = index
        panel.updateHeightKeepingTop()
        lastParkedFrame = panel.currentFrame
    }

    private func finishStepGuide(granted: Bool) {
        let parent = hiddenParent
        let callback = onStepFinish
        session += 1
        clearStepGuideState()
        if let parent {
            NSApp.activate(ignoringOtherApps: true)
            parent.makeKeyAndOrderFront(nil)
        }
        callback?(granted)
    }

    private func clearStepGuideState() {
        if let observer = terminationObserver {
            NSWorkspace.shared.notificationCenter.removeObserver(observer)
            terminationObserver = nil
        }
        stepPanel?.close()
        stepPanel = nil
        hiddenParent = nil
        onStepFinish = nil
        lastSettingsFrame = nil
        lastParkedFrame = nil
        stepProgress = StepGuideProgress()
    }

    private func installTerminationObserver(session current: Int) {
        terminationObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didTerminateApplicationNotification,
            object: nil,
            queue: .main
        ) { [weak self] notification in
            let bundleID = (notification.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?
                .bundleIdentifier
            guard bundleID == Self.settingsBundleID else { return }
            MainActor.assumeIsolated {
                guard let self, self.session == current, self.stepPanel != nil else { return }
                self.finishStepGuide(granted: false)
            }
        }
    }

    private func trackStepGuide(session current: Int, isGranted: @escaping @MainActor () -> Bool) async {
        while !Task.isCancelled, current == session, let panel = stepPanel {
            if isGranted() {
                finishStepGuide(granted: true)
                return
            }
            if let snapshot = observeSystemSettings() {
                let cocoaSettings = GuideLayout.cocoaRect(fromQuartz: snapshot.settingsBounds)
                if cocoaSettings != lastSettingsFrame {
                    let userMovedPanel = lastParkedFrame.map { !panel.currentFrame.approximatelyEqual(to: $0) } ?? false
                    lastSettingsFrame = cocoaSettings
                    if !userMovedPanel {
                        let screen = NSScreen.screens.first { $0.frame.intersects(cocoaSettings) } ?? NSScreen.main
                        if let visible = screen?.visibleFrame {
                            let target = GuideLayout.stepGuideFrame(
                                for: panel.preferredSize(),
                                beside: cocoaSettings,
                                in: visible
                            )
                            lastParkedFrame = target
                            panel.reposition(to: target, animate: false)
                        }
                    }
                }
                if let detected = SettingsWindowTracker.detectStep(
                    windows: snapshot.windows,
                    settingsPID: snapshot.settingsPID,
                    settingsBounds: snapshot.settingsBounds
                ), let updated = stepProgress.observe(detected: detected) {
                    panel.model.activeStep = updated
                    panel.updateHeightKeepingTop()
                    if lastParkedFrame != nil {
                        lastParkedFrame = panel.currentFrame
                    }
                }
            }
            do {
                try await Task.sleep(for: .milliseconds(250))
            } catch {
                return
            }
        }
    }

    /// System Settings takes a moment to open and switch panes, so this waits
    /// until its window holds still. Window bounds need no screen recording
    /// permission; only window titles do.
    private func settledSettingsWindowFrame(session current: Int) async -> NSRect? {
        var previous: NSRect?
        for _ in 0 ..< 50 {
            do {
                try await Task.sleep(for: .milliseconds(100))
            } catch {
                return nil
            }
            guard !Task.isCancelled, current == session else { return nil }
            guard let frame = settingsWindowFrame() else { continue }
            if frame == previous {
                return frame
            }
            previous = frame
        }
        return (!Task.isCancelled && current == session) ? previous : nil
    }

    private func settingsWindowFrame() -> NSRect? {
        guard let snapshot = observeSystemSettings() else { return nil }
        return GuideLayout.cocoaRect(fromQuartz: snapshot.settingsBounds)
    }

    private struct SystemSettingsSnapshot {
        let settingsPID: pid_t
        let settingsBounds: CGRect
        let windows: [ObservedWindow]
    }

    private func observeSystemSettings() -> SystemSettingsSnapshot? {
        guard
            let pid = NSRunningApplication.runningApplications(withBundleIdentifier: Self.settingsBundleID).first?
                .processIdentifier,
            let infoList = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]]
        else { return nil }

        var observed: [ObservedWindow] = []
        observed.reserveCapacity(infoList.count)
        var mainBounds: CGRect?

        for info in infoList {
            guard let ownerPID = info[kCGWindowOwnerPID as String] as? pid_t,
                  let layer = info[kCGWindowLayer as String] as? Int,
                  let boundsDict = info[kCGWindowBounds as String] as? NSDictionary,
                  let bounds = CGRect(dictionaryRepresentation: boundsDict)
            else { continue }
            let ownerName = info[kCGWindowOwnerName as String] as? String ?? ""
            observed.append(ObservedWindow(ownerPID: ownerPID, ownerName: ownerName, layer: layer, bounds: bounds))

            if ownerPID == pid, layer == 0, bounds.width >= 200, bounds.height >= 200 {
                // Keep the widest layer-0 System Settings window as the main pane,
                // because tall modal sheets can exceed the pane's height while staying narrower.
                if let existing = mainBounds {
                    if bounds.width > existing.width
                        || (bounds.width == existing.width && bounds.height > existing.height) {
                        mainBounds = bounds
                    }
                } else {
                    mainBounds = bounds
                }
            }
        }
        guard let mainBounds else { return nil }
        return SystemSettingsSnapshot(settingsPID: pid, settingsBounds: mainBounds, windows: observed)
    }

    private func showPhantom(from start: NSRect, to target: NSPoint, session current: Int) async {
        guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else { return }

        let panel = NSPanel(
            contentRect: start,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.ignoresMouseEvents = true
        panel.level = .popUpMenu
        panel.collectionBehavior = [.canJoinAllSpaces, .transient, .ignoresCycle]
        let imageView = NSImageView(image: NSApp.applicationIconImage)
        imageView.imageScaling = .scaleProportionallyUpOrDown
        panel.contentView = imageView
        panel.alphaValue = 0
        panel.orderFrontRegardless()
        phantom = panel
        defer {
            panel.orderOut(nil)
            if phantom === panel {
                phantom = nil
            }
        }

        // lift the copy off the icon, carry it into the list, then let go
        let lifted = start.insetBy(dx: -6, dy: -6)
        let landedSize = NSSize(width: start.width * 0.75, height: start.height * 0.75)
        let landed = NSRect(
            x: target.x - landedSize.width / 2,
            y: target.y - landedSize.height / 2,
            width: landedSize.width,
            height: landedSize.height
        )
        await animate(duration: 0.2, timing: .easeOut) {
            panel.animator().alphaValue = 0.9
            panel.animator().setFrame(lifted, display: true)
        }
        do {
            try await Task.sleep(for: .milliseconds(150))
        } catch {
            return
        }
        guard !Task.isCancelled, current == session else { return }
        await animate(duration: 0.9, timing: .easeInEaseOut) {
            panel.animator().setFrame(landed, display: true)
        }
        do {
            try await Task.sleep(for: .milliseconds(450))
        } catch {
            return
        }
        guard !Task.isCancelled, current == session else { return }
        await animate(duration: 0.35, timing: .easeIn) {
            panel.animator().alphaValue = 0
        }
        guard !Task.isCancelled, current == session, phantom === panel else { return }
        panel.orderOut(nil)
        phantom = nil
    }

    private func animate(
        duration: TimeInterval,
        timing: CAMediaTimingFunctionName,
        changes: @escaping () -> Void
    ) async {
        await withCheckedContinuation { continuation in
            NSAnimationContext.runAnimationGroup { context in
                context.duration = duration
                context.timingFunction = CAMediaTimingFunction(name: timing)
                changes()
            } completionHandler: {
                continuation.resume()
            }
        }
    }
}

/// Where the guide puts things on screen, in Cocoa coordinates.
enum GuideLayout {
    static let gap: CGFloat = 16

    /// Beside System Settings: to its right when that fits, else to its left,
    /// else against the right edge of the screen, overlapping it.
    static func frame(for size: NSSize, beside settings: NSRect, in visible: NSRect) -> NSRect {
        let top = min(settings.maxY, visible.maxY)
        let y = max(visible.minY, top - size.height)
        return NSRect(
            x: x(for: size.width, beside: settings, in: visible), y: y, width: size.width, height: size.height
        )
    }

    /// Compact step-guide panel beside System Settings: prefers left (reading
    /// left-to-right into the pane), else right, else against the left edge;
    /// vertically centered on System Settings within `visible`.
    static func stepGuideFrame(for size: NSSize, beside settings: NSRect, in visible: NSRect) -> NSRect {
        let x: CGFloat = if settings.minX - gap - size.width >= visible.minX {
            settings.minX - gap - size.width
        } else if settings.maxX + gap + size.width <= visible.maxX {
            settings.maxX + gap
        } else {
            visible.minX + gap
        }
        let centeredY = settings.midY - size.height / 2
        let maxY = max(visible.minY, visible.maxY - size.height)
        let y = min(max(centeredY, visible.minY), maxY)
        return NSRect(x: x, y: y, width: size.width, height: size.height)
    }

    private static func x(for width: CGFloat, beside settings: NSRect, in visible: NSRect) -> CGFloat {
        if settings.maxX + gap + width <= visible.maxX {
            return settings.maxX + gap
        }
        if settings.minX - gap - width >= visible.minX {
            return settings.minX - gap - width
        }
        return visible.maxX - width
    }

    /// The middle of the app list in a Privacy & Security pane, right of the
    /// sidebar and a little above center.
    static func dropTarget(in settings: NSRect) -> NSPoint {
        NSPoint(x: settings.minX + settings.width * 0.62, y: settings.minY + settings.height * 0.55)
    }

    /// Quartz window bounds have their origin at the top left of the main
    /// display; Cocoa frames at its bottom left.
    static func cocoaRect(fromQuartz rect: CGRect, mainDisplayHeight: CGFloat? = nil) -> NSRect {
        let height = mainDisplayHeight ?? NSScreen.screens.first?.frame.height ?? 0
        return NSRect(x: rect.minX, y: height - rect.maxY, width: rect.width, height: rect.height)
    }
}

/// One on-screen window from `CGWindowListCopyWindowInfo` (no Screen Recording
/// permission required; window titles are intentionally unread).
struct ObservedWindow: Equatable {
    let ownerPID: pid_t
    let ownerName: String
    let layer: Int
    let bounds: CGRect
}

/// Heuristically tracks which step (0-based) of macOS 27.3's System & App
/// Protection Override flow is on screen from window owners and geometry.
enum SettingsWindowTracker {
    static let authOwners: Set<String> = [
        "coreautha",
        "SecurityAgent",
        "CoreServicesUIAgent",
        "LocalAuthenticationUIAgent"
    ]

    /// Returns the detected 0-based step (0...4) for the current on-screen
    /// windows around `settingsBounds`.
    static func detectStep(
        windows: [ObservedWindow],
        settingsPID: pid_t,
        settingsBounds: CGRect
    ) -> Int? {
        // Step 5: Touch ID / password authentication sheet
        if windows.contains(where: { win in
            authOwners.contains(win.ownerName)
                && win.bounds.width >= 200
                && win.bounds.height >= 120
        }) {
            return 4
        }

        let auxiliary = windows.filter { win in
            win.ownerPID == settingsPID
                && !win.bounds.approximatelyEqual(to: settingsBounds)
                && win.bounds.width >= 100
                && win.bounds.height >= 40
        }

        let overlappingSheets = auxiliary.filter { win in
            win.bounds.intersects(settingsBounds) && win.bounds.width >= 340
        }
        if let tallestSheet = overlappingSheets.max(by: { $0.bounds.height < $1.bounds.height }) {
            let warningThreshold = max(460, settingsBounds.height * 0.68)
            // Step 4: tall "Your Mac will not be able to protect your data" sheet
            if tallestSheet.bounds.height >= warningThreshold {
                return 3
            }
            // Step 3: compact "Choose Apps for Onda to Control" sheet
            if tallestSheet.bounds.height >= 180 {
                return 2
            }
        }

        // Step 2: "+" popup menu or "Recently Requested" popover
        if auxiliary.contains(where: { win in
            win.layer > 0 || (win.bounds.intersects(settingsBounds) && win.bounds.width < 340)
        }) {
            return 1
        }

        // Step 1: base System & App Protection Override pane
        return 0
    }
}

/// Combines automatic window detection with manual clicks in the guide panel:
/// a manual selection sticks until macOS actually transitions to a different
/// detected state. Holds Step 5 briefly when the Touch ID sheet closes so TCC
/// can finish committing before `isGranted()` dismisses the panel.
struct StepGuideProgress {
    static let postAuthResetGracePolls = 4

    private(set) var activeStep = 0
    private var lastDetected: Int?
    private var postAuthBasePolls = 0

    mutating func selectManually(_ step: Int) {
        activeStep = step
        postAuthBasePolls = 0
    }

    /// Updates `activeStep` only when `detected` differs from the previous
    /// observation; returns the new active step if it changed.
    mutating func observe(detected: Int) -> Int? {
        if lastDetected == 4, detected == 0 {
            postAuthBasePolls += 1
            if postAuthBasePolls < Self.postAuthResetGracePolls {
                return nil
            }
        } else {
            postAuthBasePolls = 0
        }
        guard detected != lastDetected else { return nil }
        lastDetected = detected
        guard detected != activeStep else { return nil }
        activeStep = detected
        return activeStep
    }
}

private extension CGRect {
    func approximatelyEqual(to other: CGRect, tolerance: CGFloat = 2) -> Bool {
        abs(minX - other.minX) <= tolerance
            && abs(minY - other.minY) <= tolerance
            && abs(width - other.width) <= tolerance
            && abs(height - other.height) <= tolerance
    }
}

/// Onda's icon as a drag source for the app bundle, so it can be dropped
/// onto the Accessibility list in System Settings.
struct DraggableAppIcon: NSViewRepresentable {
    func makeNSView(context _: Context) -> AppIconDragSourceView {
        AppIconDragSourceView()
    }

    func updateNSView(_: AppIconDragSourceView, context _: Context) {}
}

final class AppIconDragSourceView: NSView, NSDraggingSource {
    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        toolTip = "Drag Onda into System Settings"
        setAccessibilityRole(.image)
        setAccessibilityLabel("Onda icon, drag into System Settings")
    }

    @available(*, unavailable)
    required init?(coder _: NSCoder) {
        fatalError("not used from a nib")
    }

    override var mouseDownCanMoveWindow: Bool {
        false
    }

    /// The window sits beside System Settings while that app is active, so
    /// the first drag must not be spent activating Onda.
    override func acceptsFirstMouse(for _: NSEvent?) -> Bool {
        true
    }

    override func draw(_: NSRect) {
        NSApp.applicationIconImage.draw(in: bounds)
    }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: .openHand)
    }

    override func mouseDown(with _: NSEvent) {}

    override func mouseDragged(with event: NSEvent) {
        let item = NSDraggingItem(pasteboardWriter: Bundle.main.bundleURL as NSURL)
        item.setDraggingFrame(bounds, contents: NSApp.applicationIconImage)
        beginDraggingSession(with: [item], event: event, source: self)
    }

    func draggingSession(
        _: NSDraggingSession,
        sourceOperationMaskFor context: NSDraggingContext
    ) -> NSDragOperation {
        // copy only: a move would let Finder carry the running app away
        context == .outsideApplication ? .copy : []
    }
}

private extension NSView {
    func firstSubview<View: NSView>(of type: View.Type) -> View? {
        for subview in subviews {
            if let match = subview as? View ?? subview.firstSubview(of: type) {
                return match
            }
        }
        return nil
    }
}
