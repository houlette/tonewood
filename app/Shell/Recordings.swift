import Foundation

/// The outline of a recording, as far as it has been read.
struct Waveform {
    static let framesPerPeak = 256

    var take: Song.Take
    /// The lowest and highest sample in each `framesPerPeak` frames.
    var peaks: [SIMD2<Float>] = []
    /// Why there is nothing to draw, nor to hear.
    var problem: SongFile.Problem?

    var peakCount: Int { Int((take.frames + Int64(Self.framesPerPeak) - 1) / Int64(Self.framesPerPeak)) }
    var isRead: Bool { problem != nil || peaks.count >= peakCount }

    /// The lowest and highest between two frames of the recording; nil where it
    /// has not been read, or outside it.
    func range(from: Double, to: Double) -> SIMD2<Float>? {
        let size = Double(Self.framesPerPeak)
        let first = Int(max(0, from) / size)
        let last = min(peaks.count, max(first + 1, Int((to / size).rounded(.up))))
        guard to > 0, first < last else { return nil }
        return peaks[first..<last].reduce(SIMD2(0, 0)) { SIMD2(min($0.x, $1.x), max($0.y, $1.y)) }
    }
}

/// When the bars that show on the timeline go by. Bars count from 0, in parts
/// of a bar.
struct TimelinePage: Equatable {
    static let pointsPerBar = 8

    var firstBar: Int
    /// `pointsPerBar` moments in each bar, evenly spaced, and the page's end.
    var frames: [Int64]

    var start: Double { Double(frames.first ?? 0) }
    var end: Double { Double(frames.last ?? 0) }

    private var lastBar: Double { Double(firstBar) + Double(frames.count - 1) / Double(Self.pointsPerBar) }

    /// Before the page is its first bar, and after it the end of its last.
    func bar(ofFrame frame: Double) -> Double {
        guard frame > start else { return Double(firstBar) }
        guard frame < end else { return lastBar }
        // The last point at or before it.
        var (low, high) = (0, frames.count - 1)
        while high - low > 1 {
            let middle = (low + high) / 2
            if Double(frames[middle]) <= frame { low = middle } else { high = middle }
        }
        let (from, to) = (Double(frames[low]), Double(frames[high]))
        return Double(firstBar) + (Double(low) + (frame - from) / max(1, to - from)) / Double(Self.pointsPerBar)
    }

    func frame(atBar bar: Double) -> Double {
        let point = min(max((bar - Double(firstBar)) * Double(Self.pointsPerBar), 0), Double(frames.count - 1))
        let low = min(Int(point), frames.count - 2)
        let (from, to) = (Double(frames[low]), Double(frames[low + 1]))
        return from + (to - from) * (point - Double(low))
    }
}

/// Recordings of one part that sound together, such as two mics or a stack of
/// harmonies, drawn as one.
public struct RecordingBlock: Equatable, Identifiable {
    struct Clip: Equatable {
        var id: UInt64
        var take: UInt64
        /// In frames at `SongFile.layoutRate`.
        var start: Double
        var end: Double
        /// Frame of the recording at `start`, and how many go by for each of
        /// the layout's.
        var source: Double
        var speed: Double
        var centiDb = 0
        /// All of the recording, in its own frames.
        var frames: Double = .infinity
        /// How long it fades, in the layout's.
        var fadeIn = 0.0
        var fadeOut = 0.0
        var lane: UInt64?

        var gain: Float { Float(pow(10, Double(centiDb) / 2000)) }

        /// How far it is faded in at a frame, as it plays.
        func faded(at frame: Double) -> Float {
            let ease = { (x: Double) -> Float in
                let x = min(max(x, 0), 1)
                return Float((x * x * (3 - 2 * x)).squareRoot())
            }
            return (fadeIn > 0 ? ease((frame - start) / fadeIn) : 1)
                * (fadeOut > 0 ? ease((end - frame) / fadeOut) : 1)
        }
    }

    public var id: UInt64
    public var part: UInt64
    /// The bars it covers of those that show, from 0 and in parts of a bar.
    public var from: Double
    public var to: Double
    public var title: String
    /// Why some of it cannot be played.
    public var problem: String?
    var clips: [Clip]
    /// The row of a lane it is drawn in; nil for its part's.
    var inLane: TimelineRow.ID?

    var row: TimelineRow.ID { inLane ?? .part(part) }
    public var isInLane: Bool { inLane != nil }

    var start: Double { clips.map(\.start).min() ?? 0 }
    var end: Double { clips.map(\.end).max() ?? 0 }

    /// Clips that share most of their time belong together. A crossfade from
    /// one to the next does not make them one.
    private func belongs(_ clip: Clip) -> Bool {
        let shared = min(end, clip.end) - max(start, clip.start)
        return shared > min(end - start, clip.end - clip.start) / 2
    }

    /// All of a recording where it was played, as a block of a lane of its own.
    static func whole(
        _ take: Song.Take, at place: SongFile.Layout.Take, page: TimelinePage, waveforms: [UInt64: Waveform]
    ) -> RecordingBlock {
        var block = RecordingBlock(
            id: take.id, part: take.id, from: page.bar(ofFrame: Double(place.start)),
            to: page.bar(ofFrame: place.end), title: "",
            clips: [
                Clip(
                    id: take.id, take: take.id, start: Double(place.start), end: place.end,
                    source: Double(place.sourceOffsetFrames),
                    speed: Double(take.sampleRate) / SongFile.layoutRate)
            ])
        block.name(takes: [take.id: take], waveforms: waveforms)
        // It stands beside the lane.
        block.title = ""
        return block
    }

    /// Those of the song that are on `page`, part by part and from the left.
    /// What is in an `open` part shows again in each of its lanes, after those.
    static func all(
        song: Song, layout: SongFile.Layout, page: TimelinePage, waveforms: [UInt64: Waveform],
        open: Set<UInt64> = []
    ) -> [RecordingBlock] {
        let takes = Dictionary(song.takes.map { ($0.id, $0) }) { first, _ in first }
        let places = Dictionary(layout.clips.map { ($0.id, $0) }) { first, _ in first }
        var clips: [UInt64: [Clip]] = [:]
        for clip in song.clips {
            guard let take = takes[clip.take], let place = places[clip.id] else { continue }
            clips[clip.part, default: []].append(
                Clip(
                    id: clip.id, take: take.id, start: Double(place.start), end: place.end,
                    source: Double(clip.sourceOffsetFrames),
                    speed: Double(take.sampleRate) / SongFile.layoutRate,
                    centiDb: Int(clip.gainCentiDb), frames: Double(take.frames),
                    fadeIn: Double(clip.fadeInFrames) * SongFile.layoutRate / Double(take.sampleRate),
                    fadeOut: Double(clip.fadeOutFrames) * SongFile.layoutRate / Double(take.sampleRate),
                    lane: clip.lane))
        }
        let laid = { (clips: [Clip], part: UInt64, row: TimelineRow.ID?) -> [RecordingBlock] in
            var blocks: [RecordingBlock] = []
            for clip in clips.sorted(by: { ($0.start, $0.id) < ($1.start, $1.id) }) {
                if let last = blocks.last, last.belongs(clip) {
                    blocks[blocks.count - 1].clips.append(clip)
                } else {
                    blocks.append(
                        RecordingBlock(
                            id: clip.id, part: part, from: 0, to: 0, title: "", clips: [clip], inLane: row))
                }
            }
            return blocks.compactMap { block in
                guard block.end > page.start, block.start < page.end else { return nil }
                var block = block
                block.from = page.bar(ofFrame: block.start)
                block.to = page.bar(ofFrame: block.end)
                block.name(takes: takes, waveforms: waveforms)
                return block
            }
        }
        var blocks: [RecordingBlock] = []
        for part in song.parts { blocks += laid(clips[part.id] ?? [], part.id, nil) }
        for part in song.parts where open.contains(part.id) {
            let inLanes = Dictionary(grouping: clips[part.id] ?? []) { $0.lane ?? 0 }
            for (lane, clips) in inLanes.sorted(by: { $0.key < $1.key }) {
                blocks += laid(clips, part.id, lane == 0 ? .loose(part.id) : .lane(lane))
            }
        }
        return blocks
    }

    private mutating func name(takes: [UInt64: Song.Take], waveforms: [UInt64: Waveform]) {
        var used: [UInt64] = []
        for clip in clips where !used.contains(clip.take) { used.append(clip.take) }
        let name = { (take: UInt64) in takes[take]?.name ?? "" }
        title = name(used[0]) + (used.count > 1 ? " and \(used.count - 1) more" : "")
        let problems = used.compactMap { take in
            waveforms[take]?.problem.map { "“\(name(take))” can't be played: its file \($0.text)." }
        }
        problem = problems.isEmpty ? nil : problems.joined(separator: " ")
        if used.count == 1, let found = waveforms[used[0]]?.problem {
            title += found.isMissingAudio ? ": file is missing" : ": can't be played"
        } else if !problems.isEmpty {
            title += ": \(problems.count) can't be played"
        }
    }

    /// The lowest and highest that sounds between two frames of the layout.
    func range(from: Double, to: Double, waveforms: [UInt64: Waveform]) -> SIMD2<Float>? {
        var found: SIMD2<Float>?
        for clip in clips {
            let (first, last) = (max(from, clip.start), min(to, clip.end))
            guard first < last,
                let range = waveforms[clip.take]?.range(
                    from: clip.source + (first - clip.start) * clip.speed,
                    to: clip.source + (last - clip.start) * clip.speed)
            else { continue }
            let gain = clip.gain * clip.faded(at: (first + last) / 2)
            let (low, high) = (range.x * gain, range.y * gain)
            found = SIMD2(min(found?.x ?? 0, low), max(found?.y ?? 0, high))
        }
        return found.map { SIMD2(max($0.x, -1), min($0.y, 1)) }
    }
}

/// Notes played on a keyboard, as they lie on the timeline.
public struct NoteBlock: Equatable, Identifiable {
    struct Note: Equatable {
        /// In bars from 0, like the block's.
        var from: Double
        var to: Double
        /// 60 is middle C.
        var key: Int
    }

    public var id: UInt64
    public var part: UInt64
    public var from: Double
    public var to: Double
    /// Those that show.
    var notes: [Note]
    /// The lowest and highest key of all of them, so that they stay at their
    /// height while the timeline moves.
    var keys: ClosedRange<Int>
    /// The row of a lane it is drawn in; nil for its part's.
    var inLane: TimelineRow.ID?

    var row: TimelineRow.ID { inLane ?? .part(part) }
    public var isInLane: Bool { inLane != nil }

    /// Those that are on `page`. What is in an `open` part shows again in its
    /// lanes, after those.
    static func all(
        _ clips: [SongFile.Layout.NoteClip], page: TimelinePage, open: Set<UInt64> = []
    ) -> [NoteBlock] {
        let shows = { (from: Int64, to: Int64) in Double(to) > page.start && Double(from) < page.end }
        let laid = { (clip: SongFile.Layout.NoteClip, row: TimelineRow.ID?) -> NoteBlock in 
            let notes = clip.notes.filter { $0.count == 3 }
            let keys = notes.map { Int($0[2]) }
            return NoteBlock(
                id: clip.id, part: clip.part, from: page.bar(ofFrame: Double(clip.start)),
                to: page.bar(ofFrame: Double(clip.end)),
                notes: notes.filter { shows($0[0], $0[1]) }.map {
                    Note(from: page.bar(ofFrame: Double($0[0])), to: page.bar(ofFrame: Double($0[1])), key: Int($0[2]))
                },
                keys: (keys.min() ?? 60)...(keys.max() ?? 60), inLane: row)
        }
        let shown = clips.filter { shows($0.start, $0.end) }
        return shown.map { laid($0, nil) }
            + shown.filter { open.contains($0.part) }.map { clip in
                laid(clip, clip.lane.map { .lane($0) } ?? .loose(clip.part))
            }
    }
}
