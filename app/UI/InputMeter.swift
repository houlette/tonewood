import SwiftUI
import TonewoodShell

/// A level from left to right. Something beside it says the same in words.
private struct MeterBar: View {
    var level: InputLevel
    var height = 6.0

    var body: some View {
        GeometryReader { space in
            Capsule().fill(Theme.elevated)
                .overlay(alignment: .leading) {
                    Capsule()
                        .fill(level.verdict == .tooLoud ? Theme.amber : Theme.lit)
                        .frame(width: space.size.width * Double(level.lit) / Double(InputLevel.segments))
                }
        }
        .frame(height: height)
        .accessibilityHidden(true)
    }
}

/// The input to record, in the box beside Record. Views of their own read the levels, so
/// that only they are drawn again as those change.
struct RecordingMeter: View {
    var model: AppModel

    var body: some View {
        let verdict = model.level.verdict
        VStack(spacing: 1) {
            MeterBar(level: model.level, height: 4)
            Text(verdict.title)
                .font(.system(size: 10, weight: .medium))
                // Before a take, quiet may only mean that nobody plays yet.
                .foregroundStyle(
                    verdict == .tooLoud || verdict == .tooQuiet && model.isLive ? Theme.amber : Theme.secondary)
        }
        .frame(width: 60)
        .help("How loud \(model.describe(inputs: model.recordInputs)) is, which Record uses. \(verdict.advice)")
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Input level")
        .accessibilityValue(verdict.title)
    }
}

/// The same with what to do about it.
struct LevelAdvice: View {
    var model: AppModel

    var body: some View {
        let verdict = model.level.verdict
        VStack(alignment: .leading, spacing: 6) {
            MeterBar(level: model.level)
            Text("\(verdict.title). \(verdict.advice)")
                .foregroundStyle(verdict == .tooLoud ? Theme.amber : Theme.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// One input, where it is said what is plugged into it.
struct ChannelMeter: View {
    var model: AppModel
    var channel: Int

    var body: some View {
        let levels = model.inputLevels
        let level = levels.indices.contains(channel) ? levels[channel] : InputLevel()
        MeterBar(level: level)
            .frame(width: 48)
            .help("\(model.channelName(channel, input: true)): \(level.verdict.title). \(level.verdict.advice)")
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Level of \(model.channelName(channel, input: true))")
            .accessibilityValue(level.verdict.title)
    }
}
