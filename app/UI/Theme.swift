import SwiftUI
import TonewoodShell

/// Colours of daw_prototype.html. Red means recording and nothing else. Orange
/// means selected, amber is a warning.
enum Theme {
    static let deep = Color(hex: 0x14110F)
    static let base = Color(hex: 0x1C1917)
    static let surface = Color(hex: 0x24201E)
    static let elevated = Color(hex: 0x302A27)
    static let border = Color(hex: 0x453F3A)
    static let text = Color(hex: 0xF1EEE9)
    static let secondary = Color(hex: 0xCAC2B9)
    static let faint = Color(hex: 0xB3A89E)
    static let selected = Color(hex: 0xE79F41)
    static let selectedText = Color(hex: 0xF7D08D)
    static let amber = Color(hex: 0xF7BD27)
    static let recording = Color(hex: 0xC4170C)
    static let lit = Color(hex: 0xE4DACD)
}

extension Color {
    init(hex: UInt32) {
        let part = { (shift: UInt32) in Double(hex >> shift & 0xFF) / 255 }
        self.init(.sRGB, red: part(16), green: part(8), blue: part(0))
    }
}

extension BandPart {
    var tint: Color { Color(hex: color) }
}

/// The one button look of the app.
struct ShellButtonStyle: ButtonStyle {
    var selected = false
    /// Only for what stops a take.
    var recording = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13, weight: recording ? .bold : .regular))
            .padding(.horizontal, 12)
            .frame(minHeight: 30)
            .foregroundStyle(recording ? Color.white : selected ? Theme.selectedText : Theme.text)
            .background(
                recording ? Theme.recording : selected ? Theme.selected.opacity(0.15) : Theme.elevated, in: shape
            )
            .overlay(shape.strokeBorder(recording ? Color.white : selected ? Theme.selected : Theme.border))
            .contentShape(shape)
            .opacity(!isEnabled ? 0.45 : configuration.isPressed ? 0.7 : 1)
    }

    private var shape: RoundedRectangle { RoundedRectangle(cornerRadius: 6) }
}

/// A titled box.
struct Panel<Trailing: View, Content: View>: View {
    var title: String
    @ViewBuilder var trailing: Trailing
    @ViewBuilder var content: Content

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(title).font(.system(size: 13, weight: .semibold))
                Spacer()
                trailing
            }
            .padding(.horizontal, 12)
            .frame(height: 44)
            Divider().overlay(Theme.border)
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Theme.border))
    }
}

/// Says plainly what a place is for and that it is not there yet.
struct NotBuiltYet: View {
    var text: String

    var body: some View {
        Text(text)
            .font(.system(size: 14))
            .foregroundStyle(Theme.faint)
            .multilineTextAlignment(.center)
            .frame(maxWidth: 440)
            .padding()
    }
}

struct Chip: View {
    var text: String
    var warns = false

    var body: some View {
        Text(text)
            .font(.system(size: 12))
            .padding(.horizontal, 9)
            .padding(.vertical, 3)
            .foregroundStyle(warns ? Theme.amber : Theme.secondary)
            .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(warns ? Theme.amber : Theme.border))
    }
}
