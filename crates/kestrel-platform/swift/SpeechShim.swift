// Kestrel speech shim (ADR-0021, ADR-0032): Apple on-device speech-to-text behind a C ABI.
//
// SpeechAnalyzer/SpeechTranscriber (macOS 26+) are Swift-only, so this file is compiled by
// kestrel-platform's build.rs into a static library (`swiftc -emit-library -static`).
// On macOS < 26 the legacy SFSpeechRecognizer (on-device only) is used instead.
//
// C ABI (all audio is 16 kHz mono f32):
//   int32_t kestrel_speech_engine(void)                      2 = SpeechTranscriber, 1 = SFSpeechRecognizer, 0 = none
//   void*   kestrel_speech_begin(const char *locale)         NULL locale = current; starts model setup in the background
//   void    kestrel_speech_feed(void *h, const float *p, intptr_t n)
//   char*   kestrel_speech_finish(void *h, int32_t timeout_ms, int32_t *status)   consumes h; 0 ok, 1 error, 2 timeout
//   void    kestrel_speech_cancel(void *h)                   consumes h
//   void    kestrel_speech_free(char *s)

import AVFoundation
import Foundation
import Speech

private let sampleRate = 16_000.0

private func pcmFormat() -> AVAudioFormat {
    AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate, channels: 1, interleaved: false)!
}

private func makeBuffer(_ ptr: UnsafePointer<Float>, _ n: Int) -> AVAudioPCMBuffer? {
    guard n > 0, let buf = AVAudioPCMBuffer(pcmFormat: pcmFormat(), frameCapacity: AVAudioFrameCount(n)) else {
        return nil
    }
    buf.frameLength = AVAudioFrameCount(n)
    buf.floatChannelData![0].update(from: ptr, count: n)
    return buf
}

private func convert(_ buf: AVAudioPCMBuffer, _ conv: AVAudioConverter?, _ dst: AVAudioFormat) -> AVAudioPCMBuffer? {
    guard let conv else { return buf }
    let ratio = dst.sampleRate / buf.format.sampleRate
    let cap = AVAudioFrameCount(Double(buf.frameLength) * ratio + 1024)
    guard let out = AVAudioPCMBuffer(pcmFormat: dst, frameCapacity: cap) else { return nil }
    var given = false
    var err: NSError?
    conv.convert(to: out, error: &err) { _, status in
        if given {
            status.pointee = .noDataNow
            return nil
        }
        given = true
        status.pointee = .haveData
        return buf
    }
    return err == nil ? out : nil
}

private struct ShimError: Error, CustomStringConvertible {
    let description: String
}

/// One dictation. Audio arrives through `feed` on any thread; the transcript is produced
/// by a detached task and collected by `finish`.
private protocol SpeechSession: AnyObject {
    func feed(_ buf: AVAudioPCMBuffer)
    func finish(timeout: DispatchTime) -> (Int32, String)
    func cancel()
}

/// Bridges an async result to a blocking wait with a deadline.
private final class ResultBox: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Result<String, Error>?
    private let sem = DispatchSemaphore(value: 0)

    func set(_ r: Result<String, Error>) {
        lock.lock()
        let first = value == nil
        if first { value = r }
        lock.unlock()
        if first { sem.signal() }
    }

    func wait(_ deadline: DispatchTime) -> (Int32, String) {
        if sem.wait(timeout: deadline) == .timedOut {
            return (2, "speech recognition timed out")
        }
        lock.lock()
        defer { lock.unlock() }
        switch value! {
        case .success(let text): return (0, text)
        case .failure(let err): return (1, "\(err)")
        }
    }
}

@available(macOS 26.0, *)
private final class ModernSession: SpeechSession, @unchecked Sendable {
    private let input: AsyncStream<AVAudioPCMBuffer>.Continuation
    private let box = ResultBox()
    private var task: Task<Void, Never>?

    init(locale: Locale) {
        let (stream, cont) = AsyncStream.makeStream(of: AVAudioPCMBuffer.self)
        input = cont
        let box = self.box
        task = Task.detached(priority: .userInitiated) {
            do {
                box.set(.success(try await ModernSession.run(locale: locale, raw: stream)))
            } catch {
                box.set(.failure(error))
            }
        }
    }

    private static func run(locale: Locale, raw: AsyncStream<AVAudioPCMBuffer>) async throws -> String {
        guard let loc = await SpeechTranscriber.supportedLocale(equivalentTo: locale) else {
            throw ShimError(description: "language \(locale.identifier) is not supported by on-device speech")
        }
        let transcriber = SpeechTranscriber(locale: loc, preset: .transcription)
        if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
            try await request.downloadAndInstall()
        }
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        let src = pcmFormat()
        let dst = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) ?? src
        try await analyzer.prepareToAnalyze(in: dst)
        let conv = dst == src ? nil : AVAudioConverter(from: src, to: dst)
        let collector = Task {
            var text = ""
            for try await result in transcriber.results where result.isFinal {
                text += String(result.text.characters)
            }
            return text
        }
        let (inputs, feed) = AsyncStream.makeStream(of: AnalyzerInput.self)
        try await analyzer.start(inputSequence: inputs)
        for await buf in raw {
            if Task.isCancelled { break }
            if let out = convert(buf, conv, dst) {
                feed.yield(AnalyzerInput(buffer: out))
            }
        }
        feed.finish()
        if Task.isCancelled {
            await analyzer.cancelAndFinishNow()
            collector.cancel()
            throw CancellationError()
        }
        try await analyzer.finalizeAndFinishThroughEndOfInput()
        return try await collector.value.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func feed(_ buf: AVAudioPCMBuffer) { input.yield(buf) }

    func finish(timeout: DispatchTime) -> (Int32, String) {
        input.finish()
        let r = box.wait(timeout)
        if r.0 == 2 { task?.cancel() }
        return r
    }

    func cancel() {
        task?.cancel()
        input.finish()
    }
}

/// macOS < 26: SFSpeechRecognizer restricted to on-device recognition. Needs the Speech
/// Recognition permission; the first call asks for it and fails until it is granted.
private final class LegacySession: SpeechSession, @unchecked Sendable {
    private let request = SFSpeechAudioBufferRecognitionRequest()
    private let box = ResultBox()
    private var task: SFSpeechRecognitionTask?
    private let recognizer: SFSpeechRecognizer?

    init(locale: Locale) {
        recognizer = SFSpeechRecognizer(locale: locale) ?? SFSpeechRecognizer()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = false
        if #available(macOS 13.0, *) { request.addsPunctuation = true }
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized:
            break
        case .notDetermined:
            SFSpeechRecognizer.requestAuthorization { _ in }
            box.set(.failure(ShimError(description: "allow Speech Recognition for Kestrel, then try again")))
            return
        default:
            box.set(.failure(ShimError(description: "Speech Recognition permission is denied")))
            return
        }
        guard let recognizer, recognizer.isAvailable, recognizer.supportsOnDeviceRecognition else {
            box.set(.failure(ShimError(description: "on-device speech recognition is unavailable")))
            return
        }
        recognizer.queue = OperationQueue()
        let box = self.box
        task = recognizer.recognitionTask(with: request) { result, error in
            if let result, result.isFinal {
                box.set(.success(result.bestTranscription.formattedString))
            } else if let error {
                box.set(.failure(error))
            }
        }
    }

    func feed(_ buf: AVAudioPCMBuffer) { request.append(buf) }

    func finish(timeout: DispatchTime) -> (Int32, String) {
        request.endAudio()
        let r = box.wait(timeout)
        // Like ModernSession: do not leave the recognizer running after we gave up.
        if r.0 == 2 { task?.cancel() }
        return r
    }

    func cancel() {
        task?.cancel()
        request.endAudio()
    }
}

private final class Handle {
    let session: SpeechSession
    init(_ s: SpeechSession) { session = s }
}

@_cdecl("kestrel_speech_engine")
public func kestrel_speech_engine() -> Int32 {
    if #available(macOS 26.0, *), SpeechTranscriber.isAvailable { return 2 }
    if let r = SFSpeechRecognizer(), r.supportsOnDeviceRecognition { return 1 }
    return 0
}

@_cdecl("kestrel_speech_begin")
public func kestrel_speech_begin(_ locale: UnsafePointer<CChar>?) -> UnsafeMutableRawPointer? {
    let loc = locale.map { Locale(identifier: String(cString: $0)) } ?? Locale.current
    let session: SpeechSession
    if #available(macOS 26.0, *), SpeechTranscriber.isAvailable {
        session = ModernSession(locale: loc)
    } else {
        session = LegacySession(locale: loc)
    }
    return Unmanaged.passRetained(Handle(session)).toOpaque()
}

@_cdecl("kestrel_speech_feed")
public func kestrel_speech_feed(_ h: UnsafeMutableRawPointer?, _ pcm: UnsafePointer<Float>?, _ n: Int) {
    guard let h, let pcm, let buf = makeBuffer(pcm, n) else { return }
    Unmanaged<Handle>.fromOpaque(h).takeUnretainedValue().session.feed(buf)
}

@_cdecl("kestrel_speech_finish")
public func kestrel_speech_finish(
    _ h: UnsafeMutableRawPointer?, _ timeoutMs: Int32, _ status: UnsafeMutablePointer<Int32>?
) -> UnsafeMutablePointer<CChar>? {
    guard let h else {
        status?.pointee = 1
        return strdup("no session")
    }
    let handle = Unmanaged<Handle>.fromOpaque(h).takeRetainedValue()
    let (code, text) = handle.session.finish(timeout: .now() + .milliseconds(Int(timeoutMs)))
    status?.pointee = code
    return strdup(text)
}

@_cdecl("kestrel_speech_cancel")
public func kestrel_speech_cancel(_ h: UnsafeMutableRawPointer?) {
    guard let h else { return }
    Unmanaged<Handle>.fromOpaque(h).takeRetainedValue().session.cancel()
}

@_cdecl("kestrel_speech_free")
public func kestrel_speech_free(_ s: UnsafeMutablePointer<CChar>?) {
    free(s)
}
