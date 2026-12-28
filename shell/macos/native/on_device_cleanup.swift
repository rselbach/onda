import Foundation
import FoundationModels

/// Error codes returned across the C ABI to Rust.
private enum OnDeviceStatusCode: Int32 {
    case available = 0
    case deviceNotEligible = 1
    case notEnabled = 2
    case notReady = 3
}

private final class OnDeviceBox<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value

    init(_ value: Value) {
        self.value = value
    }

    func set(_ newValue: Value) {
        lock.withLock { value = newValue }
    }

    func get() -> Value {
        lock.withLock { value }
    }
}

@_cdecl("onda_swift_free_string")
public func ondaSwiftFreeString(_ ptr: UnsafeMutablePointer<CChar>?) {
    if let ptr {
        free(ptr)
    }
}

@_cdecl("onda_on_device_availability")
public func ondaOnDeviceAvailability() -> Int32 {
    switch SystemLanguageModel.default.availability {
    case .available:
        OnDeviceStatusCode.available.rawValue
    case .unavailable(.appleIntelligenceNotEnabled):
        OnDeviceStatusCode.notEnabled.rawValue
    case .unavailable(.modelNotReady):
        OnDeviceStatusCode.notReady.rawValue
    case .unavailable(.deviceNotEligible):
        OnDeviceStatusCode.deviceNotEligible.rawValue
    case .unavailable:
        OnDeviceStatusCode.deviceNotEligible.rawValue
    }
}

private enum OnDeviceError: Error {
    case message(String)
}

/// Runs `LanguageModelSession` off the main thread with a 20 s timeout.
/// Returns a heap-allocated UTF-8 C string (free with `onda_swift_free_string`),
/// or `nil` with `outErr` populated.
@_cdecl("onda_on_device_respond")
public func ondaOnDeviceRespond(
    _ instructionsPtr: UnsafePointer<CChar>,
    _ promptPtr: UnsafePointer<CChar>,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutablePointer<CChar>? {
    if Thread.isMainThread {
        outErr?.pointee = strdup("the on-device model was called on the main thread")
        return nil
    }
    let instructions = String(cString: instructionsPtr)
    let prompt = String(cString: promptPtr)
    let outcome = OnDeviceBox<Result<String, OnDeviceError>?>(nil)
    let done = DispatchSemaphore(value: 0)
    let task = Task.detached {
        do {
            let session = LanguageModelSession(instructions: instructions)
            let response = try await session.respond(
                to: prompt,
                options: GenerationOptions(temperature: 0)
            )
            outcome.set(.success(response.content))
        } catch {
            outcome.set(.failure(.message(error.localizedDescription)))
        }
        done.signal()
    }
    if done.wait(timeout: .now() + .seconds(20)) == .timedOut {
        task.cancel()
        outErr?.pointee = strdup("The on-device model timed out.")
        return nil
    }
    switch outcome.get() {
    case let .success(text):
        return strdup(text)
    case let .failure(.message(message)):
        outErr?.pointee = strdup(message)
        return nil
    case nil:
        outErr?.pointee = strdup("the on-device model finished without a result")
        return nil
    }
}
