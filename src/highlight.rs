use ratatui::style::{Color, Style};
use ratatui::text::Span;

const KEYWORDS: &[&str] = &[
    "alignas", "alignof", "auto", "bool", "break", "case", "catch", "char",
    "class", "const", "constexpr", "continue", "decltype", "default", "delete",
    "do", "double", "else", "enum", "explicit", "export", "extern", "false",
    "float", "for", "friend", "goto", "if", "inline", "int", "long",
    "mutable", "namespace", "new", "noexcept", "nullptr", "operator", "override",
    "private", "protected", "public", "register", "return", "short", "signed",
    "sizeof", "static", "struct", "switch", "template", "this", "throw",
    "true", "try", "typedef", "typeid", "typename", "union", "unsigned",
    "using", "virtual", "void", "volatile", "while", "include", "define",
    "ifdef", "ifndef", "endif", "pragma", "once",
];

const KEYWORD_STYLE: Style = Style::new().fg(Color::Cyan);
const STRING_STYLE: Style = Style::new().fg(Color::Green);
const COMMENT_STYLE: Style = Style::new().fg(Color::DarkGray);
const PREPROC_STYLE: Style = Style::new().fg(Color::Yellow);
const NUMBER_STYLE: Style = Style::new().fg(Color::Magenta);

pub fn highlight_line(line: &str, _line_number: usize) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut remaining = line;

    while !remaining.is_empty() {
        if let Some(pos) = find_next(&remaining, &['/', '"', '#', '\'', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']) {
            if pos > 0 {
                let word_part = &remaining[..pos];
                push_keyword_or_text(word_part, &mut spans);
                remaining = &remaining[pos..];
                continue;
            }
        }

        let ch = remaining.chars().next().unwrap();

        if ch == '/' && remaining.len() > 1 {
            let next = remaining.chars().nth(1).unwrap();
            if next == '/' {
                spans.push(Span::styled(remaining.to_string(), COMMENT_STYLE));
                break;
            }
            if next == '*' {
                let end = remaining.find("*/").map(|p| p + 2).unwrap_or(remaining.len());
                spans.push(Span::styled(remaining[..end].to_string(), COMMENT_STYLE));
                remaining = &remaining[end..];
                continue;
            }
        }

        if ch == '"' {
            let end = find_string_end(&remaining[1..]).map(|p| p + 2).unwrap_or(remaining.len());
            spans.push(Span::styled(remaining[..end].to_string(), STRING_STYLE));
            remaining = &remaining[end..];
            continue;
        }

        if ch == '\'' {
            let end = remaining[1..].find('\'').map(|p| p + 2).unwrap_or(remaining.len());
            spans.push(Span::styled(remaining[..end].to_string(), STRING_STYLE));
            remaining = &remaining[end..];
            continue;
        }

        if ch == '#' {
            let end = remaining.len();
            spans.push(Span::styled(remaining[..end].to_string(), PREPROC_STYLE));
            break;
        }

        if ch.is_ascii_digit() {
            let end = find_number_end(remaining);
            spans.push(Span::styled(remaining[..end].to_string(), NUMBER_STYLE));
            remaining = &remaining[end..];
            continue;
        }

        let word_end = find_word_end(remaining);
        push_keyword_or_text(&remaining[..word_end], &mut spans);
        remaining = &remaining[word_end..];
    }

    spans
}

fn push_keyword_or_text(word: &str, spans: &mut Vec<Span<'static>>) {
    if word.is_empty() {
        return;
    }
    if word.chars().all(|c| c.is_alphanumeric() || c == '_') && KEYWORDS.contains(&word) {
        spans.push(Span::styled(word.to_string(), KEYWORD_STYLE));
    } else {
        spans.push(Span::raw(word.to_string()));
    }
}

fn find_next(s: &str, chars: &[char]) -> Option<usize> {
    s.find(chars)
}

fn find_string_end(s: &str) -> Option<usize> {
    let mut chars = s.char_indices();
    let mut prev_was_backslash = false;
    while let Some((i, c)) = chars.next() {
        if prev_was_backslash {
            prev_was_backslash = false;
            continue;
        }
        if c == '\\' {
            prev_was_backslash = true;
            continue;
        }
        if c == '"' {
            return Some(i);
        }
        prev_was_backslash = false;
    }
    None
}

fn find_number_end(s: &str) -> usize {
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if c.is_alphanumeric() || c == '.' || c == 'x' || c == 'X' || c == 'f' || c == 'u' || c == 'U' || c == 'l' || c == 'L' {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn find_word_end(s: &str) -> usize {
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if c.is_alphanumeric() || c == '_' {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 && !s.is_empty() {
        end = s.chars().next().unwrap().len_utf8();
    }
    end
}
