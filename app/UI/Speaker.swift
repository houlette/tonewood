import AVFoundation

/// Has the Mac's own voice say words into memory, one after the other. Nothing
/// is played.
@MainActor
final class Speaker {
    typealias Heard = @MainActor ([Float], Double) -> Void

    private let voice = AVSpeechSynthesizer()
    private var waiting: [(text: String, heard: Heard)] = []
    private var saying = false

    func say(_ text: String, heard: @escaping Heard) {
        waiting.append((text, heard))
        sayNext()
    }

    private func sayNext() {
        guard !saying, !waiting.isEmpty else { return }
        saying = true
        let (text, heard) = waiting.removeFirst()
        let word = Word()
        // Called on a thread of the system's choosing, at the end with nothing.
        voice.write(AVSpeechUtterance(string: text)) { @Sendable [weak self] buffer in
            guard let whole = word.take(buffer) else { return }
            Task { @MainActor in
                heard(whole.samples, whole.rate)
                self?.saying = false
                self?.sayNext()
            }
        }
    }
}

/// A word as it comes in, piece by piece.
private final class Word: @unchecked Sendable {
    private let lock = NSLock()
    private var samples: [Float] = []
    private var rate = 0.0
    private var ended = false

    /// The whole word, once, when it is complete.
    func take(_ buffer: AVAudioBuffer) -> (samples: [Float], rate: Double)? {
        lock.lock()
        defer { lock.unlock() }
        guard !ended else { return nil }
        guard let piece = buffer as? AVAudioPCMBuffer, piece.frameLength > 0 else {
            ended = true
            return (samples, rate)
        }
        rate = piece.format.sampleRate
        // The first channel; its samples lie this far apart.
        let (count, step) = (Int(piece.frameLength), piece.stride)
        if let data = piece.floatChannelData?[0] {
            samples += (0..<count).map { data[$0 * step] }
        } else if let data = piece.int16ChannelData?[0] {
            samples += (0..<count).map { Float(data[$0 * step]) / 32_768 }
        } else if let data = piece.int32ChannelData?[0] {
            samples += (0..<count).map { Float(data[$0 * step]) / 2_147_483_648 }
        }
        return nil
    }
}
