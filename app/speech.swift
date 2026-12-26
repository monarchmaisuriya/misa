import AVFoundation
import Foundation
import Speech
import FoundationModels

private struct Failure: Error {
    let message: String
    init(_ message: String) { self.message = message }
}

private func emit<T: Encodable>(_ value: [String: T]) throws {
    var data = try JSONEncoder().encode(value)
    data.append(10)
    try FileHandle.standardOutput.write(contentsOf: data)
}

@main
struct SpeechCommand {
    static func main() async {
        do {
            guard #available(macOS 26, *) else {
                throw Failure("Apple speech requires macOS 26 or later. Select Whisper on this Mac.")
            }
            let args = CommandLine.arguments
            if args.count == 2, args[1] == "rewrite" {
                guard SystemLanguageModel.default.availability == .available else {
                    throw Failure("Enable Apple Intelligence and wait for the on-device model to download.")
                }
                struct Edit: Decodable { let prompt: String; let text: String }
                let input = try JSONDecoder().decode(Edit.self, from: FileHandle.standardInput.readDataToEndOfFile())
                let session = LanguageModelSession(instructions: input.prompt)
                let response = try await session.respond(to: input.text)
                try emit(["text": response.content])
                return
            }
            guard (4...5).contains(args.count), ["stream", "status", "install"].contains(args[3]),
                  !args[2].isEmpty, let rate = Int(args.count == 5 ? args[4] : "16000"),
                  (8000...384000).contains(rate) else {
                throw Failure("Specify a speech engine, locale, action and optional sample rate in Hz.")
            }
            let locale = Locale(identifier: args[2])
            let unsupported = Failure("Apple speech does not support this language on this Mac. Select another language or Whisper.")
            switch args[1] {
            case "speech":
                guard SpeechTranscriber.isAvailable,
                      let match = await SpeechTranscriber.supportedLocale(equivalentTo: locale) else { throw unsupported }
                try await run(SpeechTranscriber(locale: match, preset: .progressiveTranscription),
                              args[3], rate, text: { $0.text })
            case "dictation":
                guard let match = await DictationTranscriber.supportedLocale(equivalentTo: locale) else { throw unsupported }
                try await run(DictationTranscriber(locale: match, preset: .progressiveLongDictation),
                              args[3], rate, text: { $0.text })
            default:
                throw Failure("Select Apple Speech or Apple Dictation.")
            }
        } catch {
            let detail = (error as? Failure)?.message ??
                "Apple speech failed (code \((error as NSError).code)). Check the language download or select Whisper."
            FileHandle.standardError.write(Data((detail + "\n").utf8))
            exit(1)
        }
    }

    @available(macOS 26, *)
    static func run<M: SpeechModule>(_ module: M, _ action: String, _ rate: Int,
                                     text: @Sendable (M.Result) -> AttributedString) async throws {
        let modules: [any SpeechModule] = [module]
        var status = await AssetInventory.status(forModules: modules)
        guard status != .unsupported else {
            throw Failure("This language is unavailable on this Mac. Choose another language or Whisper.")
        }
        if action == "install", status != .installed {
            if let request = try await AssetInventory.assetInstallationRequest(supporting: modules) {
                try await request.downloadAndInstall()
            }
            status = await AssetInventory.status(forModules: modules)
        }
        guard action == "stream" else {
            try emit(["ready": status == .installed])
            return
        }
        guard status == .installed else {
            throw Failure("Download this language in Misa’s dictation settings before recording.")
        }
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: modules) else {
            throw Failure("Apple speech could not select an audio format. Choose another engine.")
        }
        let source = try AudioSource(rate: rate, format: format)
        // An analyzer started without a single buffer can wait indefinitely
        // for its first result, even after the input has ended.
        guard try source.prime() else {
            try emit(["final": ""])
            return
        }
        let input = AsyncThrowingStream<AnalyzerInput, Error>(unfolding: {
            try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    continuation.resume(with: Result { try source.next() })
                }
            }
        })
        let analyzer = SpeechAnalyzer(modules: modules)
        let results = module.results
        async let processing: Void = process(analyzer, input)
        var confirmed = ""
        for try await result in results {
            let current = confirmed + String(text(result).characters)
            if result.isFinal { confirmed = current }
            try emit(["partial": current])
        }
        try await processing
        try emit(["final": confirmed])
    }

    @available(macOS 26, *)
    static func process(_ analyzer: SpeechAnalyzer, _ input: AsyncThrowingStream<AnalyzerInput, Error>) async throws {
        do {
            _ = try await analyzer.analyzeSequence(input)
            try await analyzer.finalizeAndFinishThroughEndOfInput()
        } catch {
            await analyzer.cancelAndFinishNow()
            throw error
        }
    }
}

// A single async iterator pulls one buffer at a time. Keep the converter's
// resampling state across reads and let the pipe apply backpressure.
@available(macOS 26, *)
private final class AudioSource: @unchecked Sendable {
    private let converter: AVAudioConverter
    private let sourceFormat: AVAudioFormat
    private var readError: Error?
    private var first: AnalyzerInput?

    init(rate: Int, format: AVAudioFormat) throws {
        guard let source = AVAudioFormat(standardFormatWithSampleRate: Double(rate), channels: 1),
              let converter = AVAudioConverter(from: source, to: format) else {
            throw Failure("Apple speech cannot convert this sample rate. Choose another microphone.")
        }
        self.converter = converter
        // Re-entering the converter from its input callback to ask for
        // inputFormat terminates the process on macOS 27.
        self.sourceFormat = source
    }

    func prime() throws -> Bool {
        first = try next()
        return first != nil
    }

    func next() throws -> AnalyzerInput? {
        if let first {
            self.first = nil
            return first
        }
        let format = converter.outputFormat
        guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(format.sampleRate / 20)) else {
            throw Failure("Unable to allocate a speech buffer.")
        }
        var error: NSError?
        let status = converter.convert(to: out, error: &error) { count, state in
            do {
                if let buffer = try self.read(count) {
                    state.pointee = .haveData
                    return buffer
                }
            } catch {
                self.readError = error
            }
            state.pointee = .endOfStream
            return nil
        }
        if let readError { throw readError }
        if let error { throw error }
        if status == .endOfStream && out.frameLength == 0 { return nil }
        guard status != .error, out.frameLength > 0 else {
            throw Failure("Apple speech could not convert the audio stream.")
        }
        return AnalyzerInput(buffer: out)
    }

    private func read(_ count: AVAudioFrameCount) throws -> AVAudioPCMBuffer? {
        guard let buffer = AVAudioPCMBuffer(pcmFormat: sourceFormat, frameCapacity: count),
              let samples = buffer.floatChannelData?[0] else {
            throw Failure("Unable to allocate a microphone buffer.")
        }
        let bytes = UnsafeMutableRawBufferPointer(start: samples, count: Int(count) * 4)
        var used = 0
        while used < bytes.count {
            let n = Darwin.read(STDIN_FILENO, bytes.baseAddress?.advanced(by: used), bytes.count - used)
            if n == 0 { break }
            if n == -1 && errno == EINTR { continue }
            guard n > 0 else { throw Failure("Could not read microphone audio.") }
            used += n
        }
        if used == 0 { return nil }
        guard used % 4 == 0 else { throw Failure("The audio ended mid-sample. Record again.") }
        buffer.frameLength = AVAudioFrameCount(used / 4)
        return buffer
    }
}
