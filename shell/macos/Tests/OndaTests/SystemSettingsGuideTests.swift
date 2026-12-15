import AppKit
@testable import Onda
import OndaCore
import Testing

struct GuideLayoutTests {
    private static let window = NSSize(width: 720, height: 560)
    private static let visible = NSRect(x: 0, y: 0, width: 2000, height: 1100)

    @Test(arguments: [
        ("room on the right", NSRect(x: 100, y: 300, width: 715, height: 700), 831.0),
        ("room only on the left", NSRect(x: 1200, y: 300, width: 715, height: 700), 464.0),
        ("no room: against the right edge", NSRect(x: 600, y: 300, width: 715, height: 700), 1280.0)
    ])
    func `ONB-6: the window sits beside System Settings`(name: String, settings: NSRect, wantX: Double) {
        let frame = GuideLayout.frame(for: Self.window, beside: settings, in: Self.visible)
        #expect(frame.minX == CGFloat(wantX), "\(name)")
        #expect(frame.maxY == settings.maxY, "\(name): tops line up")
        #expect(frame.size == Self.window, "\(name)")
    }

    @Test
    func `ONB-6: a tall System Settings never pushes the window off screen`() {
        let settings = NSRect(x: 100, y: -200, width: 715, height: 1500)
        let frame = GuideLayout.frame(for: Self.window, beside: settings, in: Self.visible)
        #expect(frame.maxY == Self.visible.maxY)
        #expect(frame.minY >= Self.visible.minY)
    }

    @Test
    func `ONB-6: quartz bounds flip to cocoa frames`() {
        let quartz = CGRect(x: 40, y: 100, width: 715, height: 700)
        let cocoa = GuideLayout.cocoaRect(fromQuartz: quartz, mainDisplayHeight: 1117)
        #expect(cocoa == NSRect(x: 40, y: 317, width: 715, height: 700))
    }

    @Test(arguments: [
        ("prefers left when room fits", NSRect(x: 500, y: 200, width: 740, height: 715), 212.0),
        ("falls back to right when left is tight", NSRect(x: 100, y: 200, width: 740, height: 715), 856.0),
        ("pins to left edge when neither side fits", NSRect(x: 200, y: 200, width: 1650, height: 715), 16.0)
    ])
    func `ONB-6: compact step guide parks beside System Settings`(name: String, settings: NSRect, wantX: Double) {
        let panel = NSSize(width: 272, height: 390)
        let frame = GuideLayout.stepGuideFrame(for: panel, beside: settings, in: Self.visible)
        #expect(frame.minX == CGFloat(wantX), "\(name)")
        #expect(frame.midY == settings.midY, "\(name): vertically centered")
        #expect(frame.size == panel, "\(name)")
    }

    @Test
    func `ONB-6: compact step guide stays inside visible frame vertically`() {
        let panel = NSSize(width: 272, height: 390)
        let lowSettings = NSRect(x: 500, y: 0, width: 740, height: 220)
        let frame = GuideLayout.stepGuideFrame(for: panel, beside: lowSettings, in: Self.visible)
        #expect(frame.minY == Self.visible.minY)
        #expect(frame.maxY <= Self.visible.maxY)
    }
}

struct SettingsWindowTrackerTests {
    private static let settingsPID: pid_t = 420
    private static let settingsBounds = CGRect(x: 500, y: 180, width: 740, height: 715)
    private static let baseWindow = ObservedWindow(
        ownerPID: settingsPID,
        ownerName: "System Settings",
        layer: 0,
        bounds: settingsBounds
    )

    @Test
    func `detects step 1 on the base System Settings pane`() {
        let unrelated = ObservedWindow(
            ownerPID: 99,
            ownerName: "Finder",
            layer: 0,
            bounds: CGRect(x: 0, y: 0, width: 900, height: 700)
        )
        let step = SettingsWindowTracker.detectStep(
            windows: [Self.baseWindow, unrelated],
            settingsPID: Self.settingsPID,
            settingsBounds: Self.settingsBounds
        )
        #expect(step == 0)
    }

    @Test
    func `detects step 2 when the plus menu or popover opens`() {
        let menu = ObservedWindow(
            ownerPID: Self.settingsPID,
            ownerName: "System Settings",
            layer: 101,
            bounds: CGRect(x: 780, y: 740, width: 220, height: 140)
        )
        let step = SettingsWindowTracker.detectStep(
            windows: [menu, Self.baseWindow],
            settingsPID: Self.settingsPID,
            settingsBounds: Self.settingsBounds
        )
        #expect(step == 1)
    }

    @Test
    func `detects step 3 on the compact Choose Apps sheet`() {
        let chooseSheet = ObservedWindow(
            ownerPID: Self.settingsPID,
            ownerName: "System Settings",
            layer: 0,
            bounds: CGRect(x: 590, y: 360, width: 560, height: 310)
        )
        let step = SettingsWindowTracker.detectStep(
            windows: [chooseSheet, Self.baseWindow],
            settingsPID: Self.settingsPID,
            settingsBounds: Self.settingsBounds
        )
        #expect(step == 2)
    }

    @Test
    func `detects step 4 on the tall data protection warning sheet`() {
        let warningSheet = ObservedWindow(
            ownerPID: Self.settingsPID,
            ownerName: "System Settings",
            layer: 0,
            bounds: CGRect(x: 590, y: 210, width: 560, height: 740)
        )
        let step = SettingsWindowTracker.detectStep(
            windows: [warningSheet, Self.baseWindow],
            settingsPID: Self.settingsPID,
            settingsBounds: Self.settingsBounds
        )
        #expect(step == 3)
    }

    @Test(arguments: ["coreautha", "SecurityAgent", "CoreServicesUIAgent"])
    func `detects step 5 on Touch ID or password authentication`(owner: String) {
        let auth = ObservedWindow(
            ownerPID: 777,
            ownerName: owner,
            layer: 10,
            bounds: CGRect(x: 700, y: 400, width: 360, height: 220)
        )
        let warningSheet = ObservedWindow(
            ownerPID: Self.settingsPID,
            ownerName: "System Settings",
            layer: 0,
            bounds: CGRect(x: 590, y: 210, width: 560, height: 740)
        )
        let step = SettingsWindowTracker.detectStep(
            windows: [auth, warningSheet, Self.baseWindow],
            settingsPID: Self.settingsPID,
            settingsBounds: Self.settingsBounds
        )
        #expect(step == 4)
    }

    @Test
    func `manual step selection sticks until macOS transitions to another step`() {
        var progress = StepGuideProgress()
        #expect(progress.observe(detected: 0) == nil)
        progress.selectManually(2)
        #expect(progress.activeStep == 2)
        // Same detected window state must not clobber the user's manual click
        #expect(progress.observe(detected: 0) == nil)
        #expect(progress.activeStep == 2)
        // A real sheet transition advances the guide
        #expect(progress.observe(detected: 3) == 3)
        #expect(progress.activeStep == 3)
    }

    @Test
    func `holds step 5 briefly after Touch ID closes before resetting to step 1`() {
        var progress = StepGuideProgress()
        #expect(progress.observe(detected: 4) == 4)
        for _ in 1 ..< StepGuideProgress.postAuthResetGracePolls {
            #expect(progress.observe(detected: 0) == nil)
            #expect(progress.activeStep == 4)
        }
        // If Touch ID was cancelled and no grant arrived, it eventually resets to step 1
        #expect(progress.observe(detected: 0) == 0)
        #expect(progress.activeStep == 0)
    }

    @Test
    func `cancelling Touch ID back to the warning sheet returns to step 4 immediately`() {
        var progress = StepGuideProgress()
        #expect(progress.observe(detected: 4) == 4)
        #expect(progress.observe(detected: 3) == 3)
        #expect(progress.activeStep == 3)
    }

    @Test
    func `macOS 27.3+ resolves Apple's all-applications accessibility option dynamically`() {
        let version = ProcessInfo.processInfo.operatingSystemVersion
        let is273OrLater = version.majorVersion > 27 || (version.majorVersion == 27 && version.minorVersion >= 3)
        if is273OrLater {
            #expect(Permissions.allApplicationsOption != nil)
        }
    }
}

@MainActor
struct StepGuidePanelTests {
    private static let sampleGuide = SettingsStepGuideView(
        title: "Typing Access",
        subtitle: "System & App Protection Override",
        steps: [
            SettingsGuideStepView(text: "Click **+** below the app list", note: nil),
            SettingsGuideStepView(text: "Choose **Onda** under **Recently Requested**", note: nil),
            SettingsGuideStepView(
                text: "Click **Override System Protections**",
                note: "Skip “Choose Apps” — full access is needed to type into any app."
            ),
            SettingsGuideStepView(
                text: "Read and click **OK** for each warning, then click **Allow System & App Protection Override**",
                note: nil
            ),
            SettingsGuideStepView(
                text: "Use **Touch ID**, or click **Use Password…**, enter your password, and click **Modify Settings**",
                note: nil
            )
        ],
        privacyNote: "Onda never reads your data. macOS requires this permission to type into apps and watch hotkeys."
    )

    @Test
    func `step guide panel measures cleanly and keeps top pinned when note expands`() {
        _ = NSApplication.shared
        let panel = StepGuidePanel(
            guide: Self.sampleGuide,
            onSelectStep: { _ in },
            onBack: {}
        )
        defer { panel.close() }

        let baseSize = panel.preferredSize()
        #expect(baseSize.width == StepGuidePanel.width)
        #expect(baseSize.height > 260)
        #expect(baseSize.height < 600)

        let origin = NSPoint(x: 120, y: 240)
        panel.reposition(to: NSRect(origin: origin, size: baseSize), animate: false)
        let topBefore = panel.currentFrame.maxY

        // Step 3 (index 2) has a clarifying note; height should grow downward while top stays fixed.
        panel.model.activeStep = 2
        panel.updateHeightKeepingTop()
        #expect(panel.currentFrame.height > baseSize.height)
        #expect(abs(panel.currentFrame.maxY - topBefore) < 1.0)
    }
}
