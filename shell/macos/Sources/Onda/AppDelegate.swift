import AppKit
import OndaCore

/// The native services and status item used by the Blood desktop.
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private var core: OndaCore?
    private var hotkeyBridge: HotkeyBridge?
    private var hotkeys: GlobalHotkeys?
    private var activeObserver: NSObjectProtocol?
    private var statusMenu: StatusMenu?
    static let shared = AppDelegate()
    private var snapshots: [Data] = []
    private var recorderMonitor: RecorderKeyMonitor?
    private let permissions = Permissions()
    private let guide = SystemSettingsGuide()
    private var steps: SettingsStepGuideView?
    private var guideTask: Task<Void, Never>?
    private var panelVisible = false
    private let notifier = Notifier()
    private let statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)

    func read(_ output: UnsafeMutablePointer<UInt8>?, capacity: Int) -> UInt64 {
        guard let first = snapshots.first else { return 0 }
        if let output, first.count <= capacity {
            first.copyBytes(to: output, count: first.count)
            snapshots.removeFirst()
        }
        return UInt64(first.count)
    }

    func enqueue(_ data: Data) {
        if snapshots.isEmpty, let wake = NSEvent.otherEvent(
            with: .applicationDefined, location: .zero, modifierFlags: [],
            timestamp: 0, windowNumber: 0, context: nil, subtype: 0, data1: 0, data2: 0
        ) {
            NSApp.postEvent(wake, atStart: false)
        }
        snapshots.append(data)
    }

    func command(_ action: String, _ id: String, _ value: String) {
        switch action {
        case "start":
            NSApp.delegate = self
            NSApp.setActivationPolicy(.accessory)
            start()
        case "raise":
            DispatchQueue.main.async {
                NSApp.activate(ignoringOtherApps: true)
                NSApp.windows.first { $0.title == id }?.makeKeyAndOrderFront(nil)
            }
        case "url":
            if let url = URL(string: id), url.scheme == "https" {
                NSWorkspace.shared.open(url)
            }
        case "key":
            editKey()
        case "edit_text":
            editPrompt(value)
        default:
            core?.desktopCommand(action: action, id: id, value: value)
            if action == "permission" || action == "step", id == "OpenAccessibilitySettings", let steps {
                let parent = NSApp.keyWindow
                guideTask?.cancel()
                guideTask = Task { [weak self] in
                    guard let self else { return }
                    await guide.beginStepGuide(steps, returningTo: parent, isGranted: { [permissions] in
                        permissions.accessibilityTrusted()
                    }, onFinish: { [weak self] _ in self?.core?.appBecameActive() })
                }
            }
        }
    }

    /// Blood's simple fields are single-line. Delegate only the multiline
    /// edit to AppKit. The draft and Save/Cancel actions remain in Blood.
    private func editPrompt(_ text: String) {
        let alert = NSAlert()
        alert.messageText = "Edit prompt"
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 510, height: 290))
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder
        let editor = NSTextView(frame: scroll.contentView.bounds)
        editor.isRichText = false
        editor.allowsUndo = true
        editor.font = .systemFont(ofSize: 14)
        editor.isVerticallyResizable = true
        editor.autoresizingMask = [.width]
        editor.textContainer?.widthTracksTextView = true
        editor.string = text
        scroll.documentView = editor
        alert.accessoryView = scroll
        alert.window.initialFirstResponder = editor
        alert.addButton(withTitle: "Done")
        alert.addButton(withTitle: "Cancel")
        if alert.runModal() == .alertFirstButtonReturn {
            core?.promptEdited(text: editor.string)
        }
    }

    private func editKey() {
        let alert = NSAlert()
        alert.messageText = "Provider API key"
        alert.informativeText = "Save a new key to Keychain or remove the stored key."
        let key = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 320, height: 24))
        alert.accessoryView = key
        alert.window.initialFirstResponder = key
        alert.addButton(withTitle: "Save")
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Remove Key")
        let result = alert.runModal()
        if result == .alertThirdButtonReturn || (result == .alertFirstButtonReturn && !key.stringValue.isEmpty) {
            core?.apiKeyEdited(text: result == .alertThirdButtonReturn ? "" : key.stringValue)
            core?.apiKeyCommit()
        }
    }

    private func start() {
        let dataDir = Self.dataDirectory()
        let muteRecord = dataDir.appending(path: OutputMute.recordName)
        OutputMute.restore(record: muteRecord)
        let hotkeyBridge = HotkeyBridge()
        let hotkeys = GlobalHotkeys()
        hotkeyBridge.hotkeys = hotkeys
        self.hotkeyBridge = hotkeyBridge
        self.hotkeys = hotkeys
        let permissions = permissions
        Log.system.info(
            "Permissions at launch: microphone \(String(describing: permissions.microphone()), privacy: .public), \(permissions.accessibilityLogSummary(), privacy: .public)"
        )
        // an ONDA_DATA_DIR verification run never checks for updates on its own
        let isolated = ProcessInfo.processInfo.environment["ONDA_DATA_DIR"]?.isEmpty == false
        let ports = ShellPorts(
            textOutput: TextOutput(),
            permissions: permissions,
            sounds: Sounds(),
            power: Power(),
            hotkeys: hotkeyBridge,
            notifier: notifier,
            files: Files(),
            loginItem: LoginItem(),
            updater: Updater(),
            updateHost: Updater.host(isolated: isolated),
            media: MediaControl(muteRecord: muteRecord),
            systemSpeech: SystemSpeech(),
            onDevice: OnDeviceCleanup()
        )
        let relay = EventRelay { [weak self] event in
            self?.handle(event)
        }
        let core: OndaCore
        do {
            core = try OndaCore.start(
                ports: ports,
                dataDir: dataDir.path,
                osLanguage: Locale.current.language.languageCode?.identifier,
                appVersion: Self.appVersion(),
                trayTerm: "menu bar icon",
                privacyNaming: Self.privacyNaming(),
                listener: relay
            )
        } catch {
            self.hotkeys = nil
            self.hotkeyBridge = nil
            Log.app.fault("Could not start the core: \(error.localizedDescription, privacy: .public)")
            Self.failToLaunch(error)
            return
        }
        self.core = core
        hotkeys.core = core
        Log.app.info("Onda started with data in \(dataDir.path, privacy: .public)")

        NSApp.mainMenu = AppMenu.make(core: core)
        let menu = StatusMenu(core: core)
        statusItem.menu = menu.menu
        statusMenu = menu
        recorderMonitor = RecorderKeyMonitor(core: core)

        hotkeys.start()

        activeObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification,
            object: nil,
            queue: .main
        ) { [weak core] _ in
            MainActor.assumeIsolated {
                core?.appBecameActive()
            }
        }
        // ONB-13: no onboarding or main window yet, so the UI is ready on
        // the next main-loop turn
        DispatchQueue.main.async {
            core.uiReady()
        }
    }

    func applicationShouldHandleReopen(_: NSApplication, hasVisibleWindows _: Bool) -> Bool {
        if !guide.restoreFromStepGuide() {
            core?.openApp()
        }
        return false
    }

    func applicationShouldTerminate(_: NSApplication) -> NSApplication.TerminateReply {
        enqueue(Data(#"{"kind":"Quit"}"#.utf8))
        return .terminateCancel
    }

    func stop() {
        guideTask?.cancel()
        guide.end()
        if let activeObserver {
            NotificationCenter.default.removeObserver(activeObserver)
            self.activeObserver = nil
        }
        hotkeyBridge?.cancelPending()
        hotkeyBridge?.hotkeys = nil
        hotkeys?.stop()
        // DICT-28a: cancels any session; nothing is delivered
        core?.shutdown()
    }

    private func handle(_ event: CoreEvent) {
        switch event {
        case let .trayChanged(tray):
            render(tray)
        case let .menuChanged(menu):
            statusMenu?.render(menu)
        case let .overlayChanged(state):
            positionMeter(visible: state.visible)
        case let .downloadOverlayChanged(state):
            if case .shown = state {
                positionMeter(visible: true)
            } else {
                positionMeter(visible: false)
            }
        case let .generalChanged(page):
            steps = page.accessibility?.fix?.guide?.stepGuide
        case let .gettingStartedChanged(page):
            steps = page.steps.compactMap { $0.button?.guide?.stepGuide }.first
        case let .onboardingChanged(page):
            if case let .permissions(_, _, typing, _) = page.content {
                steps = typing.button?.guide?.stepGuide
            }
        case let .hotkeyChanged(hotkey):
            // One native monitor serves both Blood windows.
            recorderMonitor?.render(hotkey)
        case let .appPresenceChanged(regular):
            // UI-2: the core counts the windows; a regular app gets the dock
            // icon, the app switcher, and the app menu
            let wasAccessory = NSApp.activationPolicy() != .regular
            NSApp.setActivationPolicy(regular ? .regular : .accessory)
            if regular, wasAccessory, NSApp.windows.contains(where: \.isVisible) {
                NSApp.activate(ignoringOtherApps: true)
            }
        case .activateApp:
            // CLN-25: the Keychain prompt took the focus; the cooperative
            // `activate()` would be refused
            NSApp.activate(ignoringOtherApps: true)
        case let .showAlert(title, message, button):
            // critical messages: a blocking modal alert
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = title
            alert.informativeText = message
            alert.addButton(withTitle: button)
            alert.runModal()
        default: break
        }
    }

    private func positionMeter(visible: Bool) {
        defer { panelVisible = visible }
        guard visible, !panelVisible,
              let screen = NSScreen.screens.first(where: { $0.frame.contains(NSEvent.mouseLocation) }) ?? NSScreen.main
        else { return }
        let frame = screen.visibleFrame
        if let data = try? JSONSerialization.data(withJSONObject: ["kind": "Screen", "x": frame.midX - 210, "y": frame.minY + 32]) {
            enqueue(data)
        }
    }

    /// The bundle's short version (WIN-14, WIN-21).
    private static func appVersion() -> String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0"
    }

    /// macOS 27.0–27.2 renamed the Accessibility privacy pane to "Device Control
    /// and Data Access", and macOS 27.3 renamed it to "System & App Protection
    /// Override"; copy uses the name this OS shows.
    static func privacyNaming(
        for version: OperatingSystemVersion = ProcessInfo.processInfo.operatingSystemVersion
    ) -> PrivacyNaming {
        if version.majorVersion > 27 || (version.majorVersion == 27 && version.minorVersion >= 3) {
            return .systemAndAppProtectionOverride
        }
        if version.majorVersion == 27 {
            return .deviceControlAndDataAccess
        }
        return .accessibility
    }

    private func render(_ tray: TrayState) {
        guard let button = statusItem.button else { return }
        button.image = TrayImage.make(for: tray.icon, label: tray.accessibilityLabel)
        button.contentTintColor = tray.redTint ? .systemRed : nil
        button.toolTip = tray.accessibilityLabel
        button.setAccessibilityLabel(tray.accessibilityLabel)
    }

    /// `~/Library/Application Support/Onda`, or `ONDA_DATA_DIR` for isolated
    /// verification runs.
    private static func dataDirectory() -> URL {
        if let override = ProcessInfo.processInfo.environment["ONDA_DATA_DIR"], !override.isEmpty {
            return URL(fileURLWithPath: override, isDirectory: true)
        }
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Application Support")
        return support.appending(path: "Onda", directoryHint: .isDirectory)
    }

    private static func failToLaunch(_ error: Error) {
        // MSG-3: the copy comes from the core, which never started
        let copy = startFailureAlert()
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = copy.title
        alert.informativeText = error.localizedDescription
        alert.addButton(withTitle: copy.button)
        alert.runModal()
        NSApp.terminate(nil)
    }
}

/// Hops core events onto the main queue. The main queue is FIFO, so events
/// keep the order the core emitted them in (ARCH-5).
final class EventRelay: CoreListener, Sendable {
    private let handler: @MainActor @Sendable (CoreEvent) -> Void

    init(handler: @escaping @MainActor @Sendable (CoreEvent) -> Void) {
        self.handler = handler
    }

    func onDesktop(snapshot: Data) {
        DispatchQueue.main.async { AppDelegate.shared.enqueue(snapshot) }
    }

    func onEvent(event: CoreEvent) {
        DispatchQueue.main.async { [handler] in
            MainActor.assumeIsolated {
                handler(event)
            }
        }
    }
}

/// The app menu bar, visible while Onda is a regular app (UI-2). Edit and
/// Window menus give text fields and windows their standard shortcuts.
@MainActor
enum AppMenu {
    static func make(core: OndaCore) -> NSMenu {
        let main = NSMenu()
        main.addItem(submenu("Onda", appItems(core: core)))
        main.addItem(submenu("Edit", editItems()))
        let window = submenu("Window", windowItems())
        main.addItem(window)
        NSApp.windowsMenu = window.submenu
        return main
    }

    private static func appItems(core: OndaCore) -> [NSMenuItem] {
        // UI-4: Settings… opens the main window on General
        let settings = ActionMenuItem(title: "Settings…") { core.openSettings() }
        settings.keyEquivalent = ","
        let hideOthers = item("Hide Others", #selector(NSApplication.hideOtherApplications(_:)), "h")
        hideOthers.keyEquivalentModifierMask = [.command, .option]
        return [
            settings,
            .separator(),
            item("Hide Onda", #selector(NSApplication.hide(_:)), "h"),
            hideOthers,
            item("Show All", #selector(NSApplication.unhideAllApplications(_:)), ""),
            .separator(),
            item("Quit Onda", #selector(NSApplication.terminate(_:)), "q")
        ]
    }

    private static func editItems() -> [NSMenuItem] {
        let redo = item("Redo", Selector(("redo:")), "z")
        redo.keyEquivalentModifierMask = [.command, .shift]
        return [
            item("Undo", Selector(("undo:")), "z"),
            redo,
            .separator(),
            item("Cut", #selector(NSText.cut(_:)), "x"),
            item("Copy", #selector(NSText.copy(_:)), "c"),
            item("Paste", #selector(NSText.paste(_:)), "v"),
            item("Delete", #selector(NSText.delete(_:)), ""),
            item("Select All", #selector(NSText.selectAll(_:)), "a")
        ]
    }

    private static func windowItems() -> [NSMenuItem] {
        [
            item("Minimize", #selector(NSWindow.performMiniaturize(_:)), "m"),
            item("Zoom", #selector(NSWindow.performZoom(_:)), ""),
            item("Close", #selector(NSWindow.performClose(_:)), "w"),
            .separator(),
            item("Bring All to Front", #selector(NSApplication.arrangeInFront(_:)), "")
        ]
    }

    private static func submenu(_ title: String, _ items: [NSMenuItem]) -> NSMenuItem {
        let parent = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        let menu = NSMenu(title: title)
        items.forEach(menu.addItem)
        parent.submenu = menu
        return parent
    }

    private static func item(_ title: String, _ action: Selector, _ key: String) -> NSMenuItem {
        NSMenuItem(title: title, action: action, keyEquivalent: key)
    }
}
