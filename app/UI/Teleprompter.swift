import SwiftUI
import TonewoodShell

/// Puts things in rows, as words are.
struct Flow: Layout {
    var spacing: CGFloat
    var lineSpacing: CGFloat?

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = rows(of: subviews, in: proposal.width ?? .infinity)
        let gaps = CGFloat(max(0, rows.count - 1)) * (lineSpacing ?? spacing)
        return CGSize(
            width: rows.map(\.width).max() ?? 0, height: rows.map(\.height).reduce(0, +) + gaps)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in rows(of: subviews, in: bounds.width) {
            var x = bounds.minX
            for index in row.items {
                let size = size(of: subviews[index], in: bounds.width)
                // On one baseline, as chords stand over only some of them.
                subviews[index].place(
                    at: CGPoint(x: x, y: y + row.height - size.height), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + (lineSpacing ?? spacing)
        }
    }

    private struct Row {
        var items: [Int] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func size(of view: LayoutSubview, in width: CGFloat) -> CGSize {
        let size = view.sizeThatFits(.unspecified)
        guard size.width > width else { return size }
        return CGSize(width: width, height: size.height)
    }

    private func rows(of subviews: Subviews, in width: CGFloat) -> [Row] {
        var rows = [Row()]
        for index in subviews.indices {
            let size = size(of: subviews[index], in: width)
            // What was measured to just fit still has to when it is placed.
            if !rows[rows.count - 1].items.isEmpty, rows[rows.count - 1].width + spacing + size.width > width + 0.5 {
                rows.append(Row())
            }
            var row = rows[rows.count - 1]
            row.width += size.width + (row.items.isEmpty ? 0 : spacing)
            row.height = max(row.height, size.height)
            row.items.append(index)
            rows[rows.count - 1] = row
        }
        return rows
    }
}

/// A phrase, each chord over the word it changes on.
struct CellLine: View {
    var cells: [Cell]
    var size: CGFloat
    /// The one being played stands out.
    var current: Int?

    private static let chord = Color(hex: 0xF4DCA6)

    var body: some View {
        Flow(spacing: size * 0.28, lineSpacing: size * 0.2) {
            ForEach(Array(words.enumerated()), id: \.offset) { _, word in
                VStack(alignment: .leading, spacing: 0) {
                    if let chord = word.chord {
                        Text(chord)
                            .foregroundStyle(word.isCurrent ? Color(hex: 0x0F0B09) : Self.chord)
                            .padding(.horizontal, size * 0.06)
                            .background(
                                word.isCurrent ? Self.chord : .clear,
                                in: RoundedRectangle(cornerRadius: size * 0.08))
                    }
                    Text(word.text.isEmpty ? " " : word.text)
                }
                .lineLimit(1)
                .minimumScaleFactor(0.3)
            }
        }
        .font(.system(size: size, weight: size > 40 ? .bold : .medium))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
            cells.map { [$0.chord, $0.words].compactMap { $0 }.joined(separator: " ") }.joined(separator: " "))
    }

    /// Word by word, so that a long line breaks between any two.
    private var words: [(chord: String?, text: String, isCurrent: Bool)] {
        cells.enumerated().flatMap { index, cell in
            let words = cell.words.split(separator: " ").map(String.init)
            return (words.isEmpty ? [""] : words).enumerated().map {
                ($0.offset == 0 ? cell.chord : nil, $0.element, index == current)
            }
        }
    }
}

/// The phrase being played as large as fits, and what comes after it.
struct Teleprompter: View {
    var prompt: Prompt
    var capo: Int

    /// Capitals of the smallest are 20 arcminutes high from eight feet on a
    /// 13-inch MacBook Air's screen.
    private static let sizes: [CGFloat] = [170, 150, 130, 115, 102]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ViewThatFits(in: .vertical) {
                ForEach(Self.sizes, id: \.self) { size in
                    CellLine(cells: prompt.now, size: size, current: prompt.current)
                }
                // Only for a long line without any chords to break it at.
                CellLine(cells: prompt.now, size: 80, current: prompt.current)
                CellLine(cells: prompt.now, size: 56, current: prompt.current)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            HStack(spacing: 48) {
                Text(prompt.next.isEmpty ? "" : "Next: \(next)").truncationMode(.tail)
                Spacer(minLength: 0)
                if capo > 0 {
                    Text("Capo \(capo)").layoutPriority(1)
                }
            }
            .font(.system(size: 56, weight: .semibold))
            .foregroundStyle(Theme.secondary)
        }
    }

    private var next: String {
        let words = prompt.next.map(\.words).filter { !$0.isEmpty }
        return (words.isEmpty ? prompt.next.compactMap(\.chord) : words).joined(separator: " ")
    }
}
