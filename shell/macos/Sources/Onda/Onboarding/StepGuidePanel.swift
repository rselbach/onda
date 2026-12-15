import AppKit
import Observation
import OndaCore
import SwiftUI

/// Live state for the compact floating step-by-step System Settings guide
/// shown on macOS 27.3+ (ONB-6).
@MainActor
@Observable
final class StepGuideModel {
    let guide: SettingsStepGuideView
    var activeStep = 0

    init(guide: SettingsStepGuideView) {
        self.guide = guide
    }

    var isWarningStep: Bool {
        activeStep == 3
    }
}

/// Non-activating translucent floating panel displaying `StepGuidePanelView`
/// beside System Settings.
@MainActor
final class StepGuidePanel {
    static let width: CGFloat = 272

    let model: StepGuideModel
    private let panel: NonActivatingPanel
    private let hosting: FirstMouseHostingView<StepGuidePanelView>

    init(
        guide: SettingsStepGuideView,
        onSelectStep: @escaping @MainActor (Int) -> Void,
        onBack: @escaping @MainActor () -> Void
    ) {
        let model = StepGuideModel(guide: guide)
        self.model = model
        let view = StepGuidePanelView(
            model: model,
            onSelectStep: onSelectStep,
            onBack: onBack
        )
        let hosting = FirstMouseHostingView(rootView: view)
        hosting.sizingOptions = [.intrinsicContentSize]
        self.hosting = hosting

        let initialSize = Self.measuredSize(for: hosting)
        let panel = NonActivatingPanel(
            contentRect: NSRect(origin: .zero, size: initialSize),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.isMovableByWindowBackground = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient]
        panel.isReleasedWhenClosed = false
        panel.identifier = NSUserInterfaceItemIdentifier("com.rselbach.onda.stepGuide")
        hosting.frame = NSRect(origin: .zero, size: initialSize)
        panel.contentView = hosting
        self.panel = panel
    }

    var currentFrame: NSRect {
        panel.frame
    }

    var isVisible: Bool {
        panel.isVisible
    }

    func preferredSize() -> NSSize {
        Self.measuredSize(for: hosting)
    }

    func show(at frame: NSRect) {
        panel.setFrame(frame, display: true)
        panel.alphaValue = 0
        panel.orderFrontRegardless()
        NSAnimationContext.runAnimationGroup { context in
            context.duration = 0.18
            panel.animator().alphaValue = 1
        }
    }

    func reposition(to frame: NSRect, animate: Bool) {
        panel.setFrame(frame, display: true, animate: animate)
    }

    /// Resizes the panel in place, pinning its top edge so expanding a step
    /// note never makes the header jump.
    func updateHeightKeepingTop() {
        var frame = panel.frame
        let size = preferredSize()
        let delta = size.height - frame.height
        guard abs(delta) > 0.5 else { return }
        frame.origin.y -= delta
        frame.size = size
        panel.setFrame(frame, display: true, animate: false)
        hosting.frame = NSRect(origin: .zero, size: size)
    }

    func close() {
        panel.orderOut(nil)
    }

    private static func measuredSize(for hosting: NSHostingView<StepGuidePanelView>) -> NSSize {
        hosting.frame.size.width = width
        hosting.layoutSubtreeIfNeeded()
        let fitted = hosting.fittingSize
        return NSSize(width: width, height: max(fitted.height, 260))
    }
}

/// Compact floating step-by-step guide beside System Settings (macOS 27.3+).
struct StepGuidePanelView: View {
    let model: StepGuideModel
    let onSelectStep: @MainActor (Int) -> Void
    let onBack: @MainActor () -> Void

    @State private var hoveringBack = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            Divider().opacity(0.6)
            stepsList
            Divider().opacity(0.6)
            footer
        }
        .frame(width: StepGuidePanel.width)
        .background(
            RoundedRectangle(cornerRadius: 15, style: .continuous)
                .fill(.ultraThinMaterial)
        )
        .clipShape(RoundedRectangle(cornerRadius: 15, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 15, style: .continuous)
                .strokeBorder(.primary.opacity(0.14), lineWidth: 1)
        )
        .animation(.easeInOut(duration: 0.18), value: model.activeStep)
    }

    private var header: some View {
        HStack(spacing: 8) {
            Button(action: onBack) {
                Image(systemName: "chevron.left")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.primary.opacity(hoveringBack ? 1 : 0.72))
                    .frame(width: 24, height: 24)
                    .background(
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .fill(hoveringBack ? Color.primary.opacity(0.1) : Color.clear)
                    )
            }
            .buttonStyle(.plain)
            .onHover { hoveringBack = $0 }
            .help("Back to Onda")
            .accessibilityLabel("Back to Onda")

            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .interpolation(.high)
                .frame(width: 22, height: 22)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 1) {
                Text(model.guide.title)
                    .font(.system(size: 13, weight: .semibold))
                    .lineLimit(1)
                Text(model.guide.subtitle)
                    .font(.system(size: 10.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 11)
        .padding(.vertical, 10)
    }

    private var stepsList: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(model.guide.steps.enumerated()), id: \.offset) { index, step in
                StepGuideRow(
                    number: index + 1,
                    total: model.guide.steps.count,
                    step: step,
                    state: stepState(for: index)
                ) {
                    onSelectStep(index)
                }
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 8)
    }

    private var footer: some View {
        HStack(alignment: .top, spacing: 7) {
            Image(systemName: "checkmark.shield.fill")
                .font(.system(size: 12))
                .foregroundStyle(.green)
                .padding(.top, 1)
                .accessibilityHidden(true)
            Text(model.guide.privacyNote)
                .font(.system(size: 10.5))
                .foregroundStyle(model.isWarningStep ? .primary : .secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 11)
        .padding(.vertical, 9)
        .background(model.isWarningStep ? Color.green.opacity(0.1) : Color.clear)
    }

    private func stepState(for index: Int) -> StepGuideRowState {
        if index < model.activeStep {
            return .completed
        }
        if index == model.activeStep {
            return .active
        }
        return .upcoming
    }
}

private enum StepGuideRowState {
    case completed
    case active
    case upcoming
}

private struct StepGuideRow: View {
    let number: Int
    let total: Int
    let step: SettingsGuideStepView
    let state: StepGuideRowState
    let select: @MainActor () -> Void

    @State private var hovering = false

    var body: some View {
        Button(action: select) {
            HStack(alignment: .top, spacing: 9) {
                badge
                VStack(alignment: .leading, spacing: 3) {
                    Text(Self.attributed(step.text))
                        .font(.system(size: 12))
                        .fixedSize(horizontal: false, vertical: true)
                        .multilineTextAlignment(.leading)
                    if state == .active, let note = step.note {
                        Text(note)
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .multilineTextAlignment(.leading)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 9)
            .padding(.vertical, 7)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .fill(backgroundColor)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 9, style: .continuous)
                    .strokeBorder(borderColor, lineWidth: 1)
            )
            .contentShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        }
        .buttonStyle(.plain)
        .opacity(rowOpacity)
        .onHover { hovering = $0 }
        .accessibilityLabel("Step \(number) of \(total): \(Self.plainText(step.text))")
        .accessibilityAddTraits(state == .active ? .isSelected : [])
    }

    private var badge: some View {
        ZStack {
            Circle()
                .fill(badgeBackground)
                .frame(width: 20, height: 20)
            switch state {
            case .completed:
                Image(systemName: "checkmark")
                    .font(.system(size: 10, weight: .bold))
                    .foregroundStyle(.green)
            case .active:
                Text("\(number)")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(.white)
            case .upcoming:
                Text("\(number)")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.top, 0.5)
        .accessibilityHidden(true)
    }

    private var badgeBackground: Color {
        switch state {
        case .completed: .green.opacity(0.2)
        case .active: Color.accentColor
        case .upcoming: .primary.opacity(0.11)
        }
    }

    private var backgroundColor: Color {
        if state == .active {
            return Color.accentColor.opacity(0.16)
        }
        return hovering ? .primary.opacity(0.06) : .clear
    }

    private var borderColor: Color {
        state == .active ? Color.accentColor.opacity(0.32) : .clear
    }

    private var rowOpacity: Double {
        switch state {
        case .active: 1.0
        case .completed: 0.66
        case .upcoming: 0.78
        }
    }

    private static func attributed(_ markdown: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace
        )
        return (try? AttributedString(markdown: markdown, options: options)) ?? AttributedString(markdown)
    }

    private static func plainText(_ markdown: String) -> String {
        String(attributed(markdown).characters)
    }
}
