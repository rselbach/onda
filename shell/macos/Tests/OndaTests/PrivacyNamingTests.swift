import Foundation
@testable import Onda
import OndaCore
import Testing

@MainActor
struct PrivacyNamingTests {
    @Test(arguments: [
        ("macOS 26.0", OperatingSystemVersion(majorVersion: 26, minorVersion: 0, patchVersion: 0), PrivacyNaming.accessibility),
        ("macOS 26.5", OperatingSystemVersion(majorVersion: 26, minorVersion: 5, patchVersion: 0), PrivacyNaming.accessibility),
        ("macOS 27.0", OperatingSystemVersion(majorVersion: 27, minorVersion: 0, patchVersion: 0), PrivacyNaming.deviceControlAndDataAccess),
        ("macOS 27.2", OperatingSystemVersion(majorVersion: 27, minorVersion: 2, patchVersion: 1), PrivacyNaming.deviceControlAndDataAccess),
        ("macOS 27.3", OperatingSystemVersion(majorVersion: 27, minorVersion: 3, patchVersion: 0), PrivacyNaming.systemAndAppProtectionOverride),
        ("macOS 27.4", OperatingSystemVersion(majorVersion: 27, minorVersion: 4, patchVersion: 0), PrivacyNaming.systemAndAppProtectionOverride),
        ("macOS 28.0", OperatingSystemVersion(majorVersion: 28, minorVersion: 0, patchVersion: 0), PrivacyNaming.systemAndAppProtectionOverride)
    ])
    func `privacy naming follows the macOS version`(
        name: String,
        version: OperatingSystemVersion,
        want: PrivacyNaming
    ) {
        #expect(AppDelegate.privacyNaming(for: version) == want, "\(name)")
    }
}
