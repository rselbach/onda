@preconcurrency import AVFAudio
import Foundation
import os
import Speech

private let speechLog = Logger(subsystem: "com.rselbach.onda", category: "Models")

private enum BridgeError: Error {
    case unsupportedLocale(String)
    case cancelled
    case failed(String)

    var code: Int32 {
        switch self {
        case .unsupportedLocale: 1
        case .cancelled: 2
        case .failed: 3
        }
    }

    var message: String {
        switch self {
        case let .unsupportedLocale(name): name
        case .cancelled: "cancelled"
        case let .failed(detail): detail
        }
    }
}

private final class SpeechBox<Value: Sendable>: @unchecked Sendable {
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

private enum Transcriber: Sendable {
    case speech(Locale)
    case dictation(Locale)

    func makeModule() -> any SpeechModule {
        switch self {
        case let .speech(locale):
            SpeechTranscriber(
                locale: locale,
                transcriptionOptions: [],
                reportingOptions: [],
                attributeOptions: []
            )
        case let .dictation(locale):
            DictationTranscriber(
                locale: locale,
                contentHints: [],
                transcriptionOptions: [.punctuation],
                reportingOptions: [],
                attributeOptions: []
            )
        }
    }
}

private struct Prepared: @unchecked Sendable {
    let transcriber: Transcriber
    let format: AVAudioFormat?
}

private final class SpeechCache: Sendable {
    static let shared = SpeechCache()
    private let cache = SpeechBox<[String: Prepared]>([:])

    func get(_ identifier: String) -> Prepared? {
        cache.get()[identifier]
    }

    func set(_ identifier: String, _ entry: Prepared) {
        var entries = cache.get()
        entries[identifier] = entry
        cache.set(entries)
    }
}

private let inputFormat = AVAudioFormat(
    commonFormat: .pcmFormatFloat32,
    sampleRate: 16000,
    channels: 1,
    interleaved: false
)

private protocol TranscribedText: SpeechModuleResult {
    var text: AttributedString { get }
}

extension SpeechTranscriber.Result: TranscribedText {}
extension DictationTranscriber.Result: TranscribedText {}

public typealias ProgressCallback = @convention(c) (UnsafeMutableRawPointer?, Double) -> Void

private func transcriberFor(_ locale: Locale) async throws -> Transcriber {
    if let supported = await SpeechTranscriber.supportedLocale(equivalentTo: locale) {
        return .speech(supported)
    }
    if let supported = await DictationTranscriber.supportedLocale(equivalentTo: locale) {
        return .dictation(supported)
    }
    let name = Locale.current.localizedString(forIdentifier: locale.identifier) ?? locale.identifier
    throw BridgeError.unsupportedLocale(name)
}

private func prepareLocale(
    _ identifier: String,
    report: (@Sendable (Double) -> Void)?
) async throws -> Prepared {
    let clock = ContinuousClock()
    let started = clock.now
    let locale = Locale(identifier: identifier)
    let transcriber = try await transcriberFor(locale)
    let module = transcriber.makeModule()
    if let request = try await AssetInventory.assetInstallationRequest(supporting: [module]) {
        speechLog.info("Downloading speech assets for \(identifier, privacy: .public)")
        let downloaded = request.progress
        let monitor = Task {
            while !Task.isCancelled, !downloaded.isFinished, !downloaded.isCancelled {
                report?(downloaded.fractionCompleted)
                do {
                    try await Task.sleep(for: .milliseconds(100))
                } catch {
                    break
                }
            }
        }
        defer { monitor.cancel() }
        try await withTaskCancellationHandler {
            try await request.downloadAndInstall()
        } onCancel: {
            downloaded.cancel()
        }
        monitor.cancel()
        _ = await monitor.result
        report?(1)
    }
    let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module])
    let entry = Prepared(transcriber: transcriber, format: format)
    SpeechCache.shared.set(identifier, entry)
    speechLog.info(
        "Prepared \(identifier, privacy: .public) as \(String(describing: transcriber), privacy: .public) in \(String(describing: clock.now - started), privacy: .public)"
    )
    return entry
}

private func finalTexts<Results: AsyncSequence & Sendable>(
    _ results: Results
) -> Task<[String], any Error> where Results.Element: TranscribedText {
    Task {
        var texts: [String] = []
        for try await result in results where result.isFinal {
            texts.append(String(result.text.characters))
        }
        return texts
    }
}

private func convert(_ input: AVAudioPCMBuffer, to format: AVAudioFormat) throws -> AVAudioPCMBuffer {
    guard let converter = AVAudioConverter(from: input.format, to: format) else {
        throw BridgeError.failed("no converter to \(format)")
    }
    let ratio = format.sampleRate / input.format.sampleRate
    let capacity = AVAudioFrameCount((Double(input.frameLength) * ratio).rounded(.up)) + 4096
    guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else {
        throw BridgeError.failed("could not allocate the converted buffer")
    }
    let consumed = SpeechBox(false)
    var conversionError: NSError?
    let status = converter.convert(to: output, error: &conversionError) { _, status in
        if consumed.get() {
            status.pointee = .endOfStream
            return nil
        }
        consumed.set(true)
        status.pointee = .haveData
        return input
    }
    if status == .error {
        throw BridgeError.failed(
            "audio conversion failed: \(conversionError?.localizedDescription ?? "unknown")"
        )
    }
    return output
}

private func analyzerBuffer(_ samples: [Float], format: AVAudioFormat?) throws -> AVAudioPCMBuffer {
    guard let inputFormat,
          let input = AVAudioPCMBuffer(
              pcmFormat: inputFormat,
              frameCapacity: AVAudioFrameCount(samples.count)
          ),
          let channel = input.floatChannelData
    else {
        throw BridgeError.failed("could not allocate the audio buffer")
    }
    input.frameLength = AVAudioFrameCount(samples.count)
    samples.withUnsafeBufferPointer { source in
        if let base = source.baseAddress {
            channel[0].update(from: base, count: samples.count)
        }
    }
    guard let format, format != inputFormat else {
        return input
    }
    return try convert(input, to: format)
}

private func finalResults(of samples: [Float], with entry: Prepared) async throws -> [String] {
    let buffer = try analyzerBuffer(samples, format: entry.format)
    let module = entry.transcriber.makeModule()
    let results: Task<[String], any Error> = switch module {
    case let speech as SpeechTranscriber: finalTexts(speech.results)
    case let dictation as DictationTranscriber: finalTexts(dictation.results)
    default: Task { throw BridgeError.failed("unexpected speech module") }
    }
    let (input, continuation) = AsyncStream<AnalyzerInput>.makeStream()
    let analyzer = SpeechAnalyzer(modules: [module])
    return try await withTaskCancellationHandler {
        do {
            try await analyzer.start(inputSequence: input)
            continuation.yield(AnalyzerInput(buffer: buffer))
            continuation.finish()
            try await analyzer.finalizeAndFinishThroughEndOfInput()
            return try await results.value
        } catch {
            continuation.finish()
            results.cancel()
            await analyzer.cancelAndFinishNow()
            throw error
        }
    } onCancel: {
        continuation.finish()
        results.cancel()
        Task { await analyzer.cancelAndFinishNow() }
    }
}

private func bridgeError(_ error: any Error) -> BridgeError {
    switch error {
    case let error as BridgeError:
        return error
    case is CancellationError:
        return .cancelled
    default:
        speechLog.error("Speech framework failed: \(error.localizedDescription, privacy: .public)")
        return .failed(error.localizedDescription)
    }
}

private func blocking<Value: Sendable>(
    timeout: DispatchTimeInterval,
    _ work: @escaping @Sendable () async throws -> Value
) throws -> Value {
    if Thread.isMainThread {
        throw BridgeError.failed("system speech called on the main thread")
    }
    let outcome = SpeechBox<Result<Value, BridgeError>?>(nil)
    let done = DispatchSemaphore(value: 0)
    let task = Task.detached {
        do {
            let value = try await work()
            outcome.set(.success(value))
        } catch {
            outcome.set(.failure(bridgeError(error)))
        }
        done.signal()
    }
    if done.wait(timeout: .now() + timeout) == .timedOut {
        task.cancel()
        throw BridgeError.cancelled
    }
    guard let result = outcome.get() else {
        throw BridgeError.failed("system speech finished without a result")
    }
    return try result.get()
}

private func writeError(
    _ error: BridgeError,
    _ outKind: UnsafeMutablePointer<Int32>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    outKind?.pointee = error.code
    outErr?.pointee = strdup(error.message)
    return error.code
}

@_cdecl("onda_swift_free_string")
public func ondaSwiftFreeString(_ ptr: UnsafeMutablePointer<CChar>?) {
    if let ptr {
        free(ptr)
    }
}

@_cdecl("onda_system_speech_current_locale")
public func ondaSystemSpeechCurrentLocale() -> UnsafeMutablePointer<CChar>? {
    strdup(Locale.current.identifier)
}

@_cdecl("onda_system_speech_prepare")
public func ondaSystemSpeechPrepare(
    _ localePtr: UnsafePointer<CChar>,
    _ progressCtx: UnsafeMutableRawPointer?,
    _ progressCb: ProgressCallback?,
    _ outKind: UnsafeMutablePointer<Int32>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    let locale = String(cString: localePtr)
    nonisolated(unsafe) let ctx = progressCtx
    let report: (@Sendable (Double) -> Void)? = progressCb.map { cb in
        { @Sendable fraction in cb(ctx, fraction) }
    }
    do {
        try blocking(timeout: .seconds(600)) {
            _ = try await prepareLocale(locale, report: report)
        }
        return 0
    } catch {
        return writeError(bridgeError(error), outKind, outErr)
    }
}

@_cdecl("onda_system_speech_transcribe")
public func ondaSystemSpeechTranscribe(
    _ samplesPtr: UnsafePointer<Float>?,
    _ count: Int,
    _ localePtr: UnsafePointer<CChar>,
    _ outJson: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?,
    _ outKind: UnsafeMutablePointer<Int32>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Int32 {
    let locale = String(cString: localePtr)
    let samples: [Float] = if let samplesPtr, count > 0 {
        Array(UnsafeBufferPointer(start: samplesPtr, count: count))
    } else {
        []
    }
    do {
        let segments = try blocking(timeout: .seconds(120)) {
            let entry = if let cached = SpeechCache.shared.get(locale) {
                cached
            } else {
                try await prepareLocale(locale, report: nil)
            }
            return try await finalResults(of: samples, with: entry)
        }
        let data = try JSONEncoder().encode(segments)
        outJson?.pointee = strdup(String(decoding: data, as: UTF8.self))
        return 0
    } catch {
        return writeError(bridgeError(error), outKind, outErr)
    }
}
