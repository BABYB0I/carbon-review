use crate::app::{App, AppState, SettingsFocus};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Paragraph, Widget, Wrap},
    Frame,
};

fn header(area: Rect, buf: &mut ratatui::prelude::Buffer) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(" carbon-review ")
        .title_alignment(ratatui::layout::Alignment::Center)
        .style(Style::default().fg(Color::Cyan).bold());
    let inner = block.inner(area);
    block.render(area, buf);

    let text = Line::from(vec![
        Span::styled(" C++ Code Reviewer ", Style::default().fg(Color::Green)),
        Span::styled(
            " | j/k navigate  Enter open  s settings  q quit  r rescan ",
            Style::default().fg(Color::DarkGray),
        ),
    ])
    .alignment(ratatui::layout::Alignment::Center);
    Paragraph::new(text).render(inner, buf);
}

fn footer(area: Rect, buf: &mut ratatui::prelude::Buffer, app: &App) {
    let (status, hint) = match app.state {
        AppState::Scanning => (" Scanning for C/C++ files... ", ""),
        AppState::Browsing if app.flat.is_empty() => (" No C/C++ files found ", ""),
        AppState::Browsing => (" Select a file ", " j/k navigate  Enter expand/file  s settings  q quit "),
        AppState::Reviewing => (" Reviewing... ", ""),
        AppState::ReviewResult => (" Review complete ", " j/k scroll review  Ctrl+j/k scroll code  s settings  q quit "),
        AppState::Settings => (" Settings ", " j/k navigate  Enter select  Esc back  q quit "),
        AppState::Error(_) => (" Error ", ""),
    };
    let style = match app.state {
        AppState::Error(_) => Style::default().fg(Color::Red),
        AppState::Reviewing => Style::default().fg(Color::Yellow),
        AppState::Settings => Style::default().fg(Color::Cyan),
        _ => Style::default().fg(Color::DarkGray),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(area);
    block.render(area, buf);
    Paragraph::new(Line::from(vec![
        Span::styled(status, style),
        Span::styled(hint, Style::default().fg(Color::DarkGray)),
    ]))
    .render(inner, buf);
}

fn file_tree(area: Rect, buf: &mut ratatui::prelude::Buffer, app: &App) {
    let file_count = app.flat.iter().filter(|e| !e.is_dir).count();
    let title = if file_count > 0 {
        format!(" Files ({}) ", file_count)
    } else {
        " Files ".into()
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    block.render(area, buf);

    if app.flat.is_empty() {
        Paragraph::new(Line::from(Span::styled(
            if matches!(app.state, AppState::Scanning) {
                "scanning..."
            } else {
                "no C/C++ files found"
            },
            Style::default().fg(Color::DarkGray),
        )))
        .render(inner, buf);
        return;
    }

    let lines: Vec<Line> = app
        .flat
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let indent = "  ".repeat(entry.depth);
            let icon = if entry.is_dir {
                if entry.expanded { "v " } else { "> " }
            } else {
                "  "
            };
            let selected = i == app.selected;
            let prefix = if selected { "> " } else { "  " };

            let mut spans = Vec::new();

            spans.push(Span::styled(
                format!("{}{}", prefix, indent),
                Style::default().fg(Color::DarkGray),
            ));

            let name_style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else if entry.is_dir {
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };

            let icon_style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
            } else if entry.is_dir {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default().fg(Color::DarkGray)
            };

            spans.push(Span::styled(icon, icon_style));
            spans.push(Span::styled(&entry.name, name_style));

            Line::from(spans)
        })
        .collect();

    let paragraph = Paragraph::new(Text::from(lines));
    paragraph.render(inner, buf);
}

fn scroll_pct(current: u16, total: u16) -> String {
    if total <= 1 { return " top ".into(); }
    let pct = (current as f64 / (total - 1) as f64 * 100.0) as u16;
    if pct == 0 { " top ".into() }
    else if pct >= 100 { " end ".into() }
    else { format!(" {}% ", pct) }
}

fn code_panel(area: Rect, buf: &mut ratatui::prelude::Buffer, app: &App) {
    let total_lines = app.current_code.lines().count().max(1) as u16;
    let scroll_info = if total_lines > 1 { scroll_pct(app.code_scroll, total_lines) } else { String::new() };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(format!(" {}{}", &app.current_filename, scroll_info))
        .style(Style::default().fg(Color::Yellow));
    let inner = block.inner(area);
    block.render(area, buf);

    if app.current_code.is_empty() {
        Paragraph::new(Line::from(Span::styled(
            "Select a file to review",
            Style::default().fg(Color::DarkGray),
        )))
        .render(inner, buf);
        return;
    }

    let lines: Vec<Line> = app
        .highlighted_code
        .iter()
        .enumerate()
        .map(|(i, spans)| {
            let mut full = vec![Span::styled(
                format!("{:>4} ", i + 1),
                Style::default().fg(Color::DarkGray),
            )];
            full.extend(spans.iter().cloned());
            Line::from(full)
        })
        .collect();

    let paragraph = Paragraph::new(Text::from(lines))
        .scroll((app.code_scroll, 0))
        .wrap(Wrap { trim: false });
    paragraph.render(inner, buf);
}

fn review_panel(area: Rect, buf: &mut ratatui::prelude::Buffer, app: &App) {
    let total_lines = app.review.lines().count().max(1) as u16;
    let scroll_info = if total_lines > 1 { scroll_pct(app.review_scroll, total_lines) } else { String::new() };
    let score_label = app
        .review_score
        .as_ref()
        .map(|s| format!(" - Score: {}", s))
        .unwrap_or_default();
    let elapsed_str = app.review_duration_secs
        .map(|d| format!(" ({:.1}s)", d))
        .unwrap_or_default();
    let title: String = match app.state {
        AppState::Reviewing => {
            if app.review.is_empty() {
                " Review (loading...) ".into()
            } else {
                format!(" Review (streaming...{}){} ", elapsed_str, scroll_info)
            }
        }
        AppState::Error(_) => " Error ".into(),
        AppState::ReviewResult => format!(" Review{}{} {}", score_label, elapsed_str, scroll_info),
        _ => " Review ".into(),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .style(Style::default().fg(Color::Green));
    let inner = block.inner(area);
    block.render(area, buf);

    let (text, _style) = match app.state {
        AppState::Scanning => (
            vec![Line::from(Span::styled(
                "scanning...",
                Style::default().fg(Color::DarkGray),
            ))],
            Style::default(),
        ),
        AppState::Browsing => {
            if app.current_code.is_empty() {
                (vec![Line::from(Span::styled(
                    "Select a file from the tree",
                    Style::default().fg(Color::DarkGray),
                ))], Style::default())
            } else {
                (vec![Line::from(Span::styled(
                    "Press Enter to review this file",
                    Style::default().fg(Color::Yellow),
                ))], Style::default())
            }
        }
        AppState::Reviewing => {
            if app.review.is_empty() {
                (vec![
                    Line::from(Span::styled(
                        " Sending to AI for review...",
                        Style::default().fg(Color::Yellow),
                    )),
                    Line::from(Span::styled(
                        " This may take a moment.",
                        Style::default().fg(Color::DarkGray),
                    )),
                ], Style::default())
            } else {
                let lines: Vec<Line> = app
                    .review
                    .lines()
                    .map(|l| Line::from(Span::raw(l)))
                    .collect();
                (lines, Style::default())
            }
        }
        AppState::ReviewResult => {
            let lines: Vec<Line> = app
                .review
                .lines()
                .map(|l| Line::from(Span::raw(l)))
                .collect();
            (lines, Style::default())
        }
        AppState::Error(ref msg) => (
            vec![Line::from(Span::styled(msg, Style::default().fg(Color::Red)))],
            Style::default(),
        ),
        AppState::Settings => (
            vec![],
            Style::default(),
        ),
    };

    let paragraph = Paragraph::new(Text::from(text))
        .scroll((app.review_scroll, 0))
        .wrap(Wrap { trim: false });
    paragraph.render(inner, buf);
}

fn settings_screen(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(0),
            Constraint::Length(3),
        ])
        .split(area);

    header(chunks[0], frame.buffer_mut());

    let main = chunks[1];

    if app.settings.focus == SettingsFocus::KeyInput {
        // Full-screen key input
        let input_area = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Min(0),
            ])
            .split(main);

        let label_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" API Key for {} ", app.settings.provider_name))
            .style(Style::default().fg(Color::Cyan));
        let inner = label_block.inner(input_area[0]);
        label_block.render(input_area[0], frame.buffer_mut());
        Paragraph::new(Line::from(Span::styled(
            " Paste or type your API key, then press Enter to confirm, Esc to cancel ",
            Style::default().fg(Color::DarkGray),
        )))
        .render(inner, frame.buffer_mut());

        let masked: String = app
            .settings
            .key_buffer
            .chars()
            .map(|_| '*')
            .collect();
        let cursor_pos = app.settings.key_cursor;
        let display = if masked.is_empty() {
            " (empty) ".to_string()
        } else {
            format!(" {} ", masked)
        };

        let input_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().fg(Color::Yellow));
        let inner = input_block.inner(input_area[1]);
        input_block.render(input_area[1], frame.buffer_mut());

        let mut spans = vec![Span::styled(display, Style::default().fg(Color::White))];
        // Simple cursor indicator
        if cursor_pos < masked.len() {
            let before = masked[..cursor_pos].to_string();
            let at = masked[cursor_pos..].chars().next().map(|c| c.to_string()).unwrap_or_default();
            let after = if cursor_pos + 1 < masked.len() { masked[cursor_pos+1..].to_string() } else { String::new() };
            spans = vec![
                Span::styled(before, Style::default().fg(Color::White)),
                Span::styled(at, Style::default().fg(Color::Black).bg(Color::White)),
                Span::styled(after, Style::default().fg(Color::White)),
            ];
        }
        Paragraph::new(Line::from(spans)).render(inner, frame.buffer_mut());

        footer(chunks[2], frame.buffer_mut(), app);
        return;
    }

    let main_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main);

    let items = app.settings_items();
    let active = app.settings.selected_setting;
    let focused = app.settings.focus == SettingsFocus::Setting;

    let left_lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(i, (name, value))| {
            let selected = i == active && focused;
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            let val_style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            Line::from(vec![
                Span::styled(format!(" {}", name), style),
                Span::styled(format!(": {}", value), val_style),
            ])
        })
        .collect();

    let left_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(" Settings ")
        .style(Style::default().fg(Color::Cyan));
    Paragraph::new(Text::from(left_lines))
        .block(left_block)
        .render(main_chunks[0], frame.buffer_mut());

    let (title, items) = if app.settings.selected_setting == 0 {
        (" Provider ", &app.settings.provider_list)
    } else if app.settings.selected_setting == 1 {
        if app.settings.loading_models {
            (" Models ", &vec!["Loading...".to_string()] as &Vec<String>)
        } else if app.settings.model_list.is_empty() {
            (" Models ", &vec!["Press Enter to load".to_string()] as &Vec<String>)
        } else {
            (" Models ", &app.settings.model_list)
        }
    } else {
        ("", &vec![] as &Vec<String>)
    };

    let value_focused = app.settings.focus == SettingsFocus::Value;
    let right_lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let selected = i == app.settings.selected_value && value_focused;
            let highlight = i == app.settings.selected_value;
            let style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else if highlight {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default().fg(Color::White)
            };
            Line::from(Span::styled(format!(" {}", item), style))
        })
        .collect();

    let right_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(title)
        .style(if value_focused {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().fg(Color::DarkGray)
        });
    Paragraph::new(Text::from(right_lines))
        .block(right_block)
        .render(main_chunks[1], frame.buffer_mut());

    footer(chunks[2], frame.buffer_mut(), app);
}

pub fn render(frame: &mut Frame, app: &App) {
    if matches!(app.state, AppState::Settings) {
        settings_screen(frame, app);
        return;
    }

    let area = frame.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(0),
            Constraint::Length(3),
        ])
        .split(area);

    header(chunks[0], frame.buffer_mut());

    let main = chunks[1];
    let main_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(36), Constraint::Min(0)])
        .split(main);

    file_tree(main_chunks[0], frame.buffer_mut(), app);

    let right_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(main_chunks[1]);

    code_panel(right_chunks[0], frame.buffer_mut(), app);
    review_panel(right_chunks[1], frame.buffer_mut(), app);

    footer(chunks[2], frame.buffer_mut(), app);
}
