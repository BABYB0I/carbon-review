mod app;
mod config;
mod highlight;
mod provider;
mod summary;
mod ui;

use app::App;
use clap::Parser;
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{
        disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
    },
};
use provider::create_provider;
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Parser)]
#[command(name = "carbon-review", about = "C++ code reviewer powered by AI")]
struct Cli {
    #[arg(default_value = ".")]
    dir: PathBuf,

    #[arg(long, help = "AI provider to use [groq, ollama, openai]")]
    provider: Option<String>,

    #[arg(long, help = "AI model to use (overrides env)")]
    model: Option<String>,

    #[arg(long, help = "Run in batch mode and generate a report")]
    summary: bool,

    #[arg(long, help = "Output format for summary [html, md, txt]", default_value = "html")]
    format: String,

    #[arg(long, help = "Output file path (default: summary.<format>)")]
    output: Option<String>,

    #[arg(long, help = "Delay in seconds between API calls", default_value = "2")]
    delay: u64,
}

fn main() -> io::Result<()> {
    let cli = Cli::parse();

    if !cli.dir.is_dir() {
        eprintln!("Error: '{}' is not a valid directory", cli.dir.display());
        std::process::exit(1);
    }

    // Ensure config directory exists
    if let Some(parent) = config::config_path().parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    // Load config from ~/.config/carbon-review/config.toml
    let mut cfg = config::load();

    // Set API keys from config into env so providers can find them
    if let Some(g) = &cfg.groq {
        if let Some(key) = &g.api_key {
            if std::env::var("GROQ_API_KEY").is_err() {
                // TODO: Audit that the environment access only happens in single-threaded code.
                unsafe { std::env::set_var("GROQ_API_KEY", key) };
            }
        }
    }
    if let Some(o) = &cfg.openai {
        if let Some(key) = &o.api_key {
            if std::env::var("OPENAI_API_KEY").is_err() {
                // TODO: Audit that the environment access only happens in single-threaded code.
                unsafe { std::env::set_var("OPENAI_API_KEY", key) };
            }
        }
    }
    if let Some(o) = &cfg.ollama {
        if let Some(url) = &o.url {
            if std::env::var("OLLAMA_URL").is_err() {
                // TODO: Audit that the environment access only happens in single-threaded code.
                unsafe { std::env::set_var("OLLAMA_URL", url) };
            }
        }
    }

    // Provider: CLI > config > interactive prompt
    let provider_name = if let Some(name) = cli.provider.as_deref().or_else(|| {
        cfg.default.as_ref().and_then(|d| d.provider.as_deref())
    }) {
        name.to_string()
    } else if std::env::var("GROQ_API_KEY").is_ok() {
        "groq".to_string()
    } else if std::env::var("OPENAI_API_KEY").is_ok() {
        "openai".to_string()
    } else {
        loop {
            print!("Which provider? (groq/openai/ollama): ");
            std::io::Write::flush(&mut std::io::stdout()).unwrap();
            let mut input = String::new();
            std::io::stdin().read_line(&mut input).unwrap();
            let input = input.trim().to_lowercase();
            if input == "groq" || input == "openai" || input == "ollama" {
                break input;
            }
        }
    };

    // Model: CLI > config > env fallback
    let model_name = cli.model.as_deref().or_else(|| {
        cfg.default.as_ref().and_then(|d| d.model.as_deref())
    }).unwrap_or("").to_string();

    // Prompt for API key if needed (loop until a non-empty key is entered)
    if provider_name == "groq" && std::env::var("GROQ_API_KEY").is_err() {
        loop {
            print!("Enter your Groq API key: ");
            std::io::Write::flush(&mut std::io::stdout()).unwrap();
            let mut key = String::new();
            std::io::stdin().read_line(&mut key).unwrap();
            let key = key.trim().to_string();
            if !key.is_empty() {
                unsafe { std::env::set_var("GROQ_API_KEY", &key) };
                let section = cfg.groq.get_or_insert_with(|| config::ProviderSection {
                    api_key: None,
                    model: None,
                });
                section.api_key = Some(key);
                config::save(&cfg);
                break;
            }
        }
    }
    if provider_name == "openai" && std::env::var("OPENAI_API_KEY").is_err() {
        loop {
            print!("Enter your OpenAI API key: ");
            std::io::Write::flush(&mut std::io::stdout()).unwrap();
            let mut key = String::new();
            std::io::stdin().read_line(&mut key).unwrap();
            let key = key.trim().to_string();
            if !key.is_empty() {
                unsafe { std::env::set_var("OPENAI_API_KEY", &key) };
                let section = cfg.openai.get_or_insert_with(|| config::ProviderSection {
                    api_key: None,
                    model: None,
                });
                section.api_key = Some(key);
                config::save(&cfg);
                break;
            }
        }
    }

    let provider = match create_provider(&provider_name, &model_name) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Error: {}", e);
            eprintln!("Available providers: groq, ollama, openai");
            std::process::exit(1);
        }
    };

    if cli.summary {
        let format = cli.format.to_lowercase();
        if !["html", "md", "txt"].contains(&format.as_str()) {
            eprintln!("Error: unsupported format '{}'. Use html, md, or txt.", format);
            std::process::exit(1);
        }
        let out_path = cli.output.unwrap_or_else(|| format!("summary.{}", format));
        match summary::run(&cli.dir, provider.as_ref(), &format, &out_path, cli.delay) {
            Ok(()) => {}
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(cli.dir, Arc::from(provider), cfg);
    let res = run(&mut terminal, &mut app);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    if let Err(e) = res {
        eprintln!("Error: {}", e);
    }

    Ok(())
}

fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
) -> io::Result<()> {
    loop {
        terminal.draw(|frame| ui::render(frame, app))?;

        app.handle_message();

        if !event::poll(Duration::from_millis(16))? {
            continue;
        }

        let ev = event::read()?;

        if let Event::Key(key) = ev {
            if key.kind == KeyEventKind::Press {
                if matches!(app.state, app::AppState::Settings) {
                    if app.settings.focus == app::SettingsFocus::KeyInput {
                        match key.code {
                            KeyCode::Enter => {
                                app.settings_apply_key();
                            }
                            KeyCode::Esc => {
                                app.settings.focus = app::SettingsFocus::Setting;
                            }
                            KeyCode::Char(c) => {
                                app.settings_key_input(c);
                            }
                            KeyCode::Backspace => {
                                app.settings_key_backspace();
                            }
                            KeyCode::Delete => {
                                app.settings_key_delete();
                            }
                            KeyCode::Left => {
                                app.settings_key_move(-1);
                            }
                            KeyCode::Right => {
                                app.settings_key_move(1);
                            }
                            KeyCode::Home => {
                                app.settings.key_cursor = 0;
                            }
                            KeyCode::End => {
                                app.settings.key_cursor = app.settings.key_buffer.len();
                            }
                            _ => {}
                        }
                    } else {
                        match key.code {
                            KeyCode::Char('q') | KeyCode::Esc => {
                                if app.settings.focus == app::SettingsFocus::Value {
                                    app.settings.focus = app::SettingsFocus::Setting;
                                } else {
                                    app.state = app::AppState::Browsing;
                                }
                            }
                            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                return Ok(());
                            }
                            KeyCode::Enter | KeyCode::Right => {
                                app.settings_select();
                            }
                            KeyCode::Up | KeyCode::Char('k') => {
                                app.settings_navigate(-1);
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                app.settings_navigate(1);
                            }
                            _ => {}
                        }
                    }
                } else {
                    match key.code {
                        KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            return Ok(());
                        }
                        KeyCode::Char('r') => app.scan(),
                        KeyCode::Char('s') => {
                            if matches!(
                                app.state,
                                app::AppState::Browsing | app::AppState::ReviewResult
                            ) {
                                app.open_settings();
                            }
                        }
                        KeyCode::Enter | KeyCode::Right => {
                            if matches!(app.state, app::AppState::Browsing) {
                                app.toggle_selected();
                            } else if matches!(app.state, app::AppState::ReviewResult) {
                                app.review_selected_force();
                            }
                        }
                        KeyCode::Left => {
                            if matches!(app.state, app::AppState::Browsing) {
                                app.collapse_selected();
                            }
                        }
                        KeyCode::Up => {
                            app.navigate(-1);
                        }
                        KeyCode::Down => {
                            app.navigate(1);
                        }
                        KeyCode::Char('k') => match app.state {
                            app::AppState::ReviewResult => {
                                if key.modifiers.contains(KeyModifiers::CONTROL) {
                                    app.scroll_code(-1);
                                } else {
                                    app.scroll_review(-1);
                                }
                            }
                            app::AppState::Browsing => app.navigate(-1),
                            _ => {}
                        },
                        KeyCode::Char('j') => match app.state {
                            app::AppState::ReviewResult => {
                                if key.modifiers.contains(KeyModifiers::CONTROL) {
                                    app.scroll_code(1);
                                } else {
                                    app.scroll_review(1);
                                }
                            }
                            app::AppState::Browsing => app.navigate(1),
                            _ => {}
                        },
                        _ => {}
                    }
                }
            }
        }
    }
}
