//! Mouse selection on the terminal grid, following PuTTY: a double click takes
//! the run of characters of one class around the pointer, a triple click the line.

/// Inclusive (row, column) corners, in the order they were made.
pub type Span = ((u16, u16), (u16, u16));

/// PuTTY's default character classes: 0 blank, 1 punctuation, 2 part of a word.
/// As there, `"`, `-`, `.`, `/` and `_` count as word characters, so a path or a
/// host name is taken as a whole.
fn class(text: &str) -> u8 {
    match text.chars().next() {
        None => 0,
        Some(c) if c.is_whitespace() => 0,
        Some(c) if c.is_alphanumeric() || matches!(c, '"' | '-' | '.' | '/' | '_') => 2,
        Some(_) => 1,
    }
}

fn class_at(screen: &vt100::Screen, row: u16, column: u16) -> u8 {
    let Some(cell) = screen.cell(row, column) else {
        return 0;
    };
    // The second half of a wide character belongs to its first half.
    if cell.is_wide_continuation() && column > 0 {
        return class_at(screen, row, column - 1);
    }
    class(cell.contents())
}

/// The run of same-class cells around `(row, column)`, within `columns`.
pub fn word(screen: &vt100::Screen, (row, column): (u16, u16), columns: u16) -> Span {
    let kind = class_at(screen, row, column);
    let (mut first, mut last) = (column, column);
    while first > 0 && class_at(screen, row, first - 1) == kind {
        first -= 1;
    }
    while last + 1 < columns && class_at(screen, row, last + 1) == kind {
        last += 1;
    }
    ((row, first), (row, last))
}

pub fn line(row: u16, columns: u16) -> Span {
    ((row, 0), (row, columns.saturating_sub(1)))
}

pub fn text(screen: &vt100::Screen, (a, b): Span) -> String {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    screen.contents_between(a.0, a.1, b.0, b.1.saturating_add(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_assistant_rust::terminal::Terminal;

    fn picked(content: &str, column: u16) -> String {
        let mut terminal = Terminal::default();
        terminal.process(content.as_bytes()).unwrap();
        let screen = terminal.screen();
        text(screen, word(screen, (0, column), 80))
    }
    #[test]
    fn terminal_select_word_follows_putty_classes() {
        let content = "ls -l /var/log/sys_log.1 user@host-1.example.com:22 (中文字) x";
        assert_eq!(picked(content, 0), "ls");
        assert_eq!(picked(content, 3), "-l");
        assert_eq!(picked(content, 10), "/var/log/sys_log.1");
        assert_eq!(picked(content, 26), "user");
        assert_eq!(picked(content, 29), "@");
        assert_eq!(picked(content, 35), "host-1.example.com");
        assert_eq!(picked(content, 48), ":");
        assert_eq!(picked(content, 50), "22");
        assert_eq!(picked(content, 52), "(");
        // Either half of a wide character selects the whole run of them.
        assert_eq!(picked(content, 53), "中文字");
        assert_eq!(picked(content, 56), "中文字");
        assert_eq!(picked(content, 59), ")");
        assert_eq!(picked(content, 61), "x");
        // A click on blank space takes the blank run, which holds no text.
        assert_eq!(picked(content, 70).trim(), "");
    }
    #[test]
    fn terminal_select_line_and_reversed_span() {
        let mut terminal = Terminal::default();
        terminal.process(b"first line\r\nsecond").unwrap();
        let screen = terminal.screen();
        assert_eq!(text(screen, line(0, 80)), "first line");
        assert_eq!(text(screen, line(1, 80)), "second");
        assert_eq!(text(screen, ((0, 9), (0, 6))), "line");
    }
}
