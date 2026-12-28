//! macOS menu-bar tray icon rendering (`NSImage` SF Symbols + template progress ring).

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_app_kit::{NSBezierPath, NSColor, NSImage, NSImageSymbolConfiguration, NSLineCapStyle};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onda_domain::tray::TrayIcon;

pub fn make_tray_image(icon: TrayIcon, label: &str) -> Option<Retained<NSImage>> {
    match icon {
        TrayIcon::Ready => symbol("waveform", label),
        TrayIcon::Recording => symbol("waveform.circle.fill", label),
        TrayIcon::Transcribing => symbol("ellipsis.circle", label),
        TrayIcon::Preparing => symbol("arrow.down.circle", label),
        TrayIcon::ProgressRing { progress } => Some(progress_ring(progress, label)),
        TrayIcon::Warning => symbol("exclamationmark.triangle", label),
    }
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    let name = NSString::from_str(name);
    let label = NSString::from_str(label);
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, Some(&label))?;
    image.setTemplate(true);
    Some(image)
}

fn progress_ring(progress: f64, label: &str) -> Retained<NSImage> {
    let fraction = progress.clamp(0.0, 1.0);
    let size = NSSize::new(18.0, 18.0);
    let block = RcBlock::new(move |rect: NSRect| -> Bool {
        let center = NSPoint::new(
            rect.origin.x + rect.size.width / 2.0,
            rect.origin.y + rect.size.height / 2.0,
        );
        let radius = (rect.size.width.min(rect.size.height) - 2.0) / 2.0;

        let track = NSBezierPath::bezierPath();
        track.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle(
            center, radius, 0.0, 360.0,
        );
        track.setLineWidth(1.5);
        NSColor::blackColor()
            .colorWithAlphaComponent(0.25)
            .setStroke();
        track.stroke();

        if fraction > 0.0 {
            let arc = NSBezierPath::bezierPath();
            arc.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                center,
                radius,
                90.0,
                90.0 - 360.0 * fraction,
                true,
            );
            arc.setLineWidth(2.0);
            arc.setLineCapStyle(NSLineCapStyle::Round);
            NSColor::blackColor().setStroke();
            arc.stroke();
        }

        let arrow_name = NSString::from_str("arrow.down");
        if let Some(base) =
            NSImage::imageWithSystemSymbolName_accessibilityDescription(&arrow_name, None)
        {
            let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(8.0, 0.4);
            let arrow = base.imageWithSymbolConfiguration(&config).unwrap_or(base);
            let arrow_size = arrow.size();
            let dst = NSRect::new(
                NSPoint::new(
                    center.x - arrow_size.width / 2.0,
                    center.y - arrow_size.height / 2.0,
                ),
                arrow_size,
            );
            arrow.drawInRect(dst);
        }
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, false, &block);
    image.setTemplate(true);
    let label = NSString::from_str(label);
    image.setAccessibilityDescription(Some(&label));
    image
}
