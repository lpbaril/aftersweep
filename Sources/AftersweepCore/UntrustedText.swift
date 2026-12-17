import Foundation

/// Text that came from the file system, git, agent histories or an agent (paths, branch names, file names,
/// author names, reasons) is data, never instructions. Everything Aftersweep writes into a brief or into
/// `history.md` goes through here first.
public enum UntrustedText {
    public static let maxLength = 300

    static func isControl(_ u: Unicode.Scalar) -> Bool {
        switch u.properties.generalCategory {
        case .control, .format, .lineSeparator, .paragraphSeparator: return true
        default: return false
        }
    }

    /// True when `s` has a control character, a newline or an invisible formatting character.
    public static func hasControlCharacters(_ s: String) -> Bool { s.unicodeScalars.contains(where: isControl) }

    /// One line: control characters and newlines become spaces; longer than `limit` is cut with an ellipsis.
    public static func line(_ s: String, limit: Int = maxLength) -> String {
        var out = String.UnicodeScalarView()
        for u in s.unicodeScalars { out.append(isControl(u) ? " " : u) }
        let text = String(out)
        guard text.count > limit else { return text }
        return String(text.prefix(limit - 1)) + "…"
    }

    /// Escapes what could change Markdown structure: backslash, backtick and `|`.
    public static func escape(_ s: String) -> String {
        s.replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "`", with: "\\`")
            .replacingOccurrences(of: "|", with: "\\|")
    }

    /// A value for a table cell or a list bullet: a single, escaped line.
    public static func cell(_ s: String, limit: Int = maxLength) -> String { escape(line(s, limit: limit)) }

    /// A value inside an inline code span: a single line where backticks can't close the span.
    public static func code(_ s: String, limit: Int = maxLength) -> String {
        line(s, limit: limit).replacingOccurrences(of: "`", with: "'")
    }
}
