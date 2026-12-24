import AppKit
import SwiftUI

/// Never key or main, so it never takes focus from the target app (OVL-3).
final class NonActivatingPanel: NSPanel {
    override var canBecomeKey: Bool {
        false
    }

    override var canBecomeMain: Bool {
        false
    }
}

/// The panel is never key, so every click is a first click; accepting it
/// lets buttons work on the first press (OVL-3).
final class FirstMouseHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for _: NSEvent?) -> Bool {
        true
    }
}
