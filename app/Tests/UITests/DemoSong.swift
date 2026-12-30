import Foundation

/// Fills a song file nobody has open with sections and recordings, one of them
/// missing: the app can't make those yet.
func addDemoRecordings(to song: URL) throws {
    let rate = 48_000
    let pool = song.appendingPathComponent("Audio")
    try FileManager.default.createDirectory(at: pool, withIntermediateDirectories: true)
    let strummed = strums(seconds: 24, rate: rate)

    var (takes, clips): ([[String: Any]], [[String: Any]]) = ([], [])
    func record(_ name: String, part: Int, from start: Double, seconds: Double, present: Bool = true) throws {
        let (id, frames) = (3000 + 2 * takes.count, Int(seconds * Double(rate)))
        let file = "Audio/\(name).wav"
        if present { try strummed.write(to: song.appendingPathComponent(file)) }
        takes.append([
            "id": id, "file": file, "name": name, "frames": frames, "sample_rate": rate, "channels": 1,
        ])
        clips.append([
            "id": id + 1, "part": part, "take": id, "at": ["tick": Int(start * 1920)],
            "source_offset_frames": 0, "length_frames": frames, "fade_in_frames": 0, "fade_out_frames": 0,
            "gain_centi_db": 0,
        ])
    }
    try record("Lead vocal", part: 1, from: 8, seconds: 15)
    try record("Neck mic", part: 2, from: 0, seconds: 24)
    try record("Body mic", part: 2, from: 0, seconds: 24)
    try record("Crunch rhythm", part: 3, from: 8, seconds: 12, present: false)
    try record("Bass DI", part: 5, from: 0, seconds: 10)
    try record("Bass DI, second half", part: 5, from: 9.5, seconds: 14.5)
    try record("Kit", part: 6, from: 8, seconds: 16)

    let project = song.appendingPathComponent("project.json")
    var file = try JSONSerialization.jsonObject(with: Data(contentsOf: project)) as? [String: Any] ?? [:]
    var contents = file["song"] as? [String: Any] ?? [:]
    let sections = [("Intro", 4), ("Verse 1", 16), ("Chorus", 8), ("Bridge", 4), ("Last chorus", 12)]
    contents["sections"] = sections.enumerated().map { index, section in
        ["id": 2000 + index, "name": section.0, "length_ticks": section.1 * 3840] as [String: Any]
    }
    contents["arrangements"] = [["id": 7, "name": "A", "order": sections.indices.map { 2000 + $0 }] as [String: Any]]
    contents["takes"] = takes
    contents["clips"] = clips
    file["song"] = contents
    file["next_id"] = 4000
    try JSONSerialization.data(withJSONObject: file).write(to: project)
    try? FileManager.default.removeItem(at: song.appendingPathComponent("journal"))
}

/// A 24-bit mono WAV file with something like a strum on every beat at 120.
private func strums(seconds: Int, rate: Int) -> Data {
    let frames = seconds * rate
    var data = Data()
    func put(_ value: Int, bytes: Int) {
        for byte in 0..<bytes { data.append(UInt8(value >> (8 * byte) & 0xFF)) }
    }
    data.append(contentsOf: "RIFF".utf8)
    put(36 + 3 * frames, bytes: 4)
    data.append(contentsOf: "WAVEfmt ".utf8)
    for (value, bytes) in [(16, 4), (1, 2), (1, 2), (rate, 4), (3 * rate, 4), (3, 2), (24, 2)] {
        put(value, bytes: bytes)
    }
    data.append(contentsOf: "data".utf8)
    put(3 * frames, bytes: 4)
    let beat = rate / 2
    var samples = [UInt8](repeating: 0, count: 3 * frames)
    for frame in 0..<frames {
        let accent = [0.9, 0.45, 0.65, 0.5][frame / beat % 4]
        let level = accent * exp(-5 * Double(frame % beat) / Double(beat))
        let value = Int(level * sin(Double(frame) * 0.05) * 8_388_000)
        for byte in 0..<3 { samples[3 * frame + byte] = UInt8(truncatingIfNeeded: value >> (8 * byte)) }
    }
    data.append(contentsOf: samples)
    return data
}
