/// A recording of a part in a lane of its own, whether it is heard or not.
public struct TakeLane: Equatable, Identifiable {
    public var id: UInt64
    public var name: String
    /// Where it was played, of the bars that show; in several pieces if its
    /// sections were moved apart.
    public var blocks: [RecordingBlock]
    /// Where it is heard: from 0 and in parts of a bar, in the bars that show.
    public var heard: [ClosedRange<Double>]
    /// Whether it is heard anywhere in the song.
    public var isUsed: Bool

    /// The latest first, as those are what is being decided about.
    static func all(
        of part: BandPart.ID, song: Song, layout: SongFile.Layout, page: TimelinePage,
        waveforms: [UInt64: Waveform]
    ) -> [TakeLane] {
        let clips = Dictionary(layout.clips.map { ($0.id, $0) }) { first, _ in first }
        let places = Dictionary(grouping: layout.takes.filter { $0.part == part }, by: \.id)
        return song.takes.reversed().compactMap { take in
            guard let places = places[take.id] else { return nil }
            let used = song.clips.filter { $0.take == take.id && $0.part == part }.compactMap { clips[$0.id] }
            let shown = places.filter { Double($0.start) < page.end && $0.end > page.start }
            return TakeLane(
                id: take.id, name: take.name,
                blocks: shown.enumerated().map { index, place in
                    var block = RecordingBlock.whole(take, at: place, page: page, waveforms: waveforms)
                    block.id = UInt64(index)
                    return block
                },
                heard: used.filter { Double($0.start) < page.end && $0.end > page.start }
                    .map { page.bar(ofFrame: Double($0.start))...page.bar(ofFrame: $0.end) }
                    .sorted { $0.lowerBound < $1.lowerBound },
                isUsed: !used.isEmpty)
        }
    }
}
