use crate::config::{self, Config, ProviderSection};
use crate::highlight;
use crate::provider::{create_provider, AiProvider};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct LineCacheEntry {
    pub score: Option<String>,
    pub line_reviews: BTreeMap<String, String>,
    #[serde(default)]
    pub full_review: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct FileCache {
    pub files: BTreeMap<String, LineCacheEntry>,
}

fn hash_line(line: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    line.trim().hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

fn is_trivial_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 4 {
        return true;
    }
    trimmed.chars().all(|c| c.is_ascii_punctuation() || c.is_whitespace())
}

fn parse_line_number(s: &str) -> Option<usize> {
    let s_lower = s.to_lowercase();
    if let Some(idx) = s_lower.find("line") {
        let after = &s[idx + 4..];
        let digits: String = after.chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return digits.parse::<usize>().ok();
        }
    }
    None
}

fn extract_line_comments(review: &str) -> Vec<(usize, String)> {
    let mut comments = Vec::new();
    let mut current_line_num: Option<usize> = None;
    let mut current_comment = String::new();

    for line in review.lines() {
        if let Some(line_num) = parse_line_number(line) {
            if let Some(num) = current_line_num {
                if !current_comment.trim().is_empty() {
                    comments.push((num, current_comment.trim().to_string()));
                }
            }
            current_line_num = Some(line_num);
            current_comment = line.to_string();
        } else if current_line_num.is_some() {
            if line.trim().starts_with('#') || line.trim().starts_with("Score:") || line.trim().starts_with("**Score:") {
                if let Some(num) = current_line_num {
                    if !current_comment.trim().is_empty() {
                        comments.push((num, current_comment.trim().to_string()));
                    }
                }
                current_line_num = None;
                current_comment.clear();
            } else {
                current_comment.push('\n');
                current_comment.push_str(line);
            }
        }
    }
    if let Some(num) = current_line_num {
        if !current_comment.trim().is_empty() {
            comments.push((num, current_comment.trim().to_string()));
        }
    }
    comments
}

fn rewrite_line_number(comment: &str, new_line: usize) -> String {
    let mut result = String::new();
    let mut replaced = false;
    let chars: Vec<char> = comment.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !replaced && chars[i..].iter().collect::<String>().to_lowercase().starts_with("line") {
            let mut j = i + 4;
            while j < chars.len() && !chars[j].is_ascii_digit() {
                j += 1;
            }
            if j < chars.len() && chars[j].is_ascii_digit() {
                let mut k = j;
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
                result.push_str("Line ");
                result.push_str(&new_line.to_string());
                i = k;
                replaced = true;
                continue;
            }
        }
        result.push(chars[i]);
        i += 1;
    }
    result
}

fn load_cache() -> FileCache {
    let base = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("."));
    let path = base.join("carbon-review").join("line_cache.json");
    if !path.exists() {
        return FileCache::default();
    }
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

fn save_cache(cache: &FileCache) {
    let base = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("."));
    let path = base.join("carbon-review").join("line_cache.json");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(content) = serde_json::to_string_pretty(cache) {
        let _ = std::fs::write(&path, content);
    }
}

const CXX_EXTENSIONS: &[&str] = &["c", "cpp", "cxx", "cc", "c++", "h", "hh", "hpp", "hxx", "h++"];

const SKIP_DIRS: &[&str] = &[
    ".git", ".svn", ".hg", "node_modules",
    "build", "cmake-build-debug", "cmake-build-release", "cmake-build-relwithdebinfo",
    "cmake-build-minsizerel", "out", "target",
    ".vscode", ".idea", ".vs", "xcuserdata", "DerivedData",
    "Debug", "Release", "RelWithDebInfo", "MinSizeRel",
    ".ccls-cache", ".clangd", ".sconsign", "__pycache__",
];

#[derive(Clone)]
pub struct FileEntry {
    pub path: PathBuf,
}

#[derive(Clone)]
pub struct DirEntry {
    pub path: PathBuf,
    pub name: String,
    pub children: Vec<Entry>,
    pub expanded: bool,
}

#[derive(Clone)]
pub enum Entry {
    File(FileEntry),
    Dir(Box<DirEntry>),
}

#[derive(Clone)]
pub struct FlatEntry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub expanded: bool,
}

pub enum Message {
    TreeBuilt(Entry),
    ReviewStarted,
    ReviewProgress(String),
    ReviewResult(String),
    ModelsFetched(Vec<String>),
    ModelsFetchError(String),
    Error(String),
}

pub enum AppState {
    Scanning,
    Browsing,
    Reviewing,
    ReviewResult,
    Settings,
    Error(String),
}

#[derive(Clone, PartialEq)]
pub enum SettingsFocus {
    Setting,
    Value,
    KeyInput,
}

pub struct SettingsState {
    pub focus: SettingsFocus,
    pub selected_setting: usize,
    pub selected_value: usize,
    pub provider_name: String,
    pub model_name: String,
    pub provider_list: Vec<String>,
    pub model_list: Vec<String>,
    pub loading_models: bool,
    pub key_buffer: String,
    pub key_cursor: usize,
}

pub struct App {
    pub root: PathBuf,
    pub provider: Arc<dyn AiProvider>,
    pub config: Config,
    pub settings: SettingsState,
    pub tree: Option<Entry>,
    pub flat: Vec<FlatEntry>,
    pub selected: usize,
    pub state: AppState,
    pub current_code: String,
    pub current_filename: String,
    pub highlighted_code: Vec<Vec<ratatui::text::Span<'static>>>,
    pub review: String,
    pub review_score: Option<String>,
    pub review_scroll: u16,
    pub code_scroll: u16,
    pub review_start_time: Option<std::time::Instant>,
    pub review_duration_secs: Option<f64>,
    pub rx: Receiver<Message>,
    tx: Sender<Message>,
}

fn is_cxx_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| CXX_EXTENSIONS.contains(&ext))
}

fn should_skip_dir(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| SKIP_DIRS.contains(&name))
}

fn build_file_tree(root: &Path, files: &[PathBuf]) -> Entry {
    let name = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let mut subdirs: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let mut root_files: Vec<PathBuf> = Vec::new();

    for f in files {
        if let Ok(rel) = f.strip_prefix(root) {
            let comps: Vec<_> = rel.components().collect();
            if comps.len() <= 1 {
                root_files.push(f.clone());
            } else {
                let dir_name = comps[0].as_os_str().to_string_lossy().to_string();
                subdirs.entry(dir_name).or_default().push(f.clone());
            }
        }
    }

    root_files.sort();
    let mut children: Vec<Entry> = Vec::new();

    for (dir_name, dir_files) in subdirs {
        let dir_path = root.join(&dir_name);
        children.push(build_file_tree(&dir_path, &dir_files));
    }
    for f in root_files {
        children.push(Entry::File(FileEntry { path: f }));
    }

    Entry::Dir(Box::new(DirEntry {
        path: root.to_path_buf(),
        name,
        children,
        expanded: true,
    }))
}

fn flatten_tree(entry: &Entry, depth: usize, result: &mut Vec<FlatEntry>) {
    match entry {
        Entry::Dir(d) => {
            result.push(FlatEntry {
                path: d.path.clone(),
                name: d.name.clone(),
                depth,
                is_dir: true,
                expanded: d.expanded,
            });
            if d.expanded {
                for child in &d.children {
                    flatten_tree(child, depth + 1, result);
                }
            }
        }
        Entry::File(f) => {
            let name = f
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            result.push(FlatEntry {
                path: f.path.clone(),
                name,
                depth,
                is_dir: false,
                expanded: false,
            });
        }
    }
}

fn toggle_expand(entry: &mut Entry, target_path: &Path) {
    if let Entry::Dir(d) = entry {
        if d.path == target_path {
            d.expanded = !d.expanded;
        } else {
            for child in &mut d.children {
                toggle_expand(child, target_path);
            }
        }
    }
}

fn rebuild_flat(entry: &Entry) -> Vec<FlatEntry> {
    let mut flat = Vec::new();
    flatten_tree(entry, 0, &mut flat);
    flat
}

fn detect_providers() -> Vec<String> {
    vec!["groq".into(), "openai".into(), "ollama".into()]
}

fn provider_needs_key(name: &str) -> bool {
    matches!(name, "groq" | "openai")
}

fn provider_has_env_key(name: &str) -> bool {
    match name {
        "groq" => std::env::var("GROQ_API_KEY").is_ok(),
        "openai" => std::env::var("OPENAI_API_KEY").is_ok(),
        _ => false,
    }
}

fn extract_score(review: &str) -> Option<String> {
    let marker = "Score:";
    for line in review.lines() {
        if let Some(pos) = line.find(marker) {
            let after = &line[pos + marker.len()..];
            let digits: String = after.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<u8>() {
                let clamped = n.clamp(1, 10);
                return Some(format!("{}/10", clamped));
            }
        }
    }
    None
}

fn get_provider_key(name: &str, config: &Config) -> Option<String> {
    if provider_has_env_key(name) {
        return None; // from env, dont show in settings
    }
    match name {
        "groq" => config.groq.as_ref().and_then(|s| s.api_key.clone()),
        "openai" => config.openai.as_ref().and_then(|s| s.api_key.clone()),
        _ => None,
    }
}

impl App {
    pub fn new(root: PathBuf, provider: Arc<dyn AiProvider>, config: Config) -> Self {
        let (tx, rx) = mpsc::channel();
        let provider_name = provider.name().to_string();
        let model_name = provider.model().to_string();
        let provider_list = detect_providers();
        let mut app = Self {
            root,
            provider,
            config,
            settings: SettingsState {
                focus: SettingsFocus::Setting,
                selected_setting: 0,
                selected_value: 0,
                provider_name,
                model_name,
                provider_list,
                model_list: Vec::new(),
                loading_models: false,
                key_buffer: String::new(),
                key_cursor: 0,
            },
            tree: None,
            flat: Vec::new(),
            selected: 0,
            state: AppState::Scanning,
            current_code: String::new(),
            current_filename: String::new(),
            highlighted_code: Vec::new(),
            review: String::new(),
            review_score: None,
            review_scroll: 0,
            code_scroll: 0,
            review_start_time: None,
            review_duration_secs: None,
            rx,
            tx,
        };
        // auto-detect if no provider key is set
        if !app.settings.provider_list.contains(&app.settings.provider_name) {
            if let Some(first) = app.settings.provider_list.first() {
                app.settings.provider_name = first.clone();
            }
        }
        app.scan();
        app
    }

    pub fn scan(&mut self) {
        self.state = AppState::Scanning;
        self.tree = None;
        self.flat.clear();
        self.selected = 0;
        let root = self.root.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            let mut builder = ignore::WalkBuilder::new(&root);
            builder.standard_filters(false);
            builder.add_custom_ignore_filename(".carbonignore");
            builder.filter_entry(|e| {
                let is_dir = e.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
                !is_dir || !should_skip_dir(e.path())
            });
            for entry in builder.build().filter_map(|e| e.ok()) {
                if is_cxx_file(entry.path()) {
                    files.push(entry.path().to_path_buf());
                }
            }
            if files.is_empty() {
                let name = root.file_name().unwrap().to_string_lossy().to_string();
                let _ = tx.send(Message::TreeBuilt(Entry::Dir(Box::new(DirEntry {
                    path: root,
                    name,
                    children: vec![],
                    expanded: true,
                }))));
                return;
            }
            let tree = build_file_tree(&root, &files);
            let _ = tx.send(Message::TreeBuilt(tree));
        });
    }

    pub fn toggle_selected(&mut self) {
        if self.selected >= self.flat.len() {
            return;
        }
        let entry = &self.flat[self.selected];
        if !entry.is_dir {
            self.review_selected();
            return;
        }
        if let Some(ref mut tree) = self.tree {
            toggle_expand(tree, &entry.path);
            self.flat = rebuild_flat(tree);
            self.selected = self
                .selected
                .min(self.flat.len().saturating_sub(1));
        }
        self.load_preview();
    }

    pub fn collapse_selected(&mut self) {
        if self.selected >= self.flat.len() {
            return;
        }
        let entry = &self.flat[self.selected];
        if !entry.is_dir {
            return;
        }
        if let Some(ref mut tree) = self.tree {
            toggle_expand(tree, &entry.path);
            self.flat = rebuild_flat(tree);
            self.selected = self
                .selected
                .min(self.flat.len().saturating_sub(1));
        }
        self.load_preview();
    }

    pub fn load_preview(&mut self) {
        if !matches!(self.state, AppState::Browsing) {
            return;
        }
        if self.selected >= self.flat.len() {
            return;
        }
        let entry = &self.flat[self.selected];
        if entry.is_dir {
            return;
        }
        let code = match std::fs::read_to_string(&entry.path) {
            Ok(c) => c,
            Err(_) => return,
        };
        self.current_code = code;
        self.current_filename = entry.path.to_string_lossy().to_string();
        self.highlighted_code = self
            .current_code
            .lines()
            .enumerate()
            .map(|(i, l)| highlight::highlight_line(l, i))
            .collect();
        self.code_scroll = 0;
    }

    fn review_code_inner(&mut self, partial_blocks: Option<Vec<(usize, Vec<(usize, String)>)>>) {
        self.review = String::new();
        self.review_score = None;
        self.code_scroll = 0;
        self.review_scroll = 0;
        self.state = AppState::Reviewing;
        self.review_start_time = Some(std::time::Instant::now());
        self.review_duration_secs = None;

        let filename = self.current_filename.clone();
        let provider = self.provider.clone();
        let tx = self.tx.clone();
        
        let code_to_review = if let Some(blocks) = partial_blocks {
            let mut prompt_code = String::new();
            prompt_code.push_str("Please review ONLY the following changed parts of the file. Ignore unchanged lines. Refer to the current line numbers provided:\n\n");
            for (start, lines) in blocks {
                prompt_code.push_str(&format!("// Lines {}-{}:\n", start, start + lines.len() - 1));
                for (num, line) in lines {
                    prompt_code.push_str(&format!("{:>4} | {}\n", num, line));
                }
                prompt_code.push_str("\n");
            }
            prompt_code
        } else {
            self.current_code.clone()
        };

        std::thread::spawn(move || {
            let _ = tx.send(Message::ReviewStarted);
            let tx_clone = tx.clone();
            let on_token = move |token: &str| {
                let _ = tx_clone.send(Message::ReviewProgress(token.to_string()));
            };
            match provider.review_code(&code_to_review, &filename, Some(&on_token)) {
                Ok(result) => {
                    let _ = tx.send(Message::ReviewResult(result));
                }
                Err(e) => {
                    let _ = tx.send(Message::Error(format!("Review failed: {}", e)));
                }
            }
        });
    }

    pub fn review_selected(&mut self) {
        if self.selected >= self.flat.len() {
            return;
        }
        let entry = &self.flat[self.selected];
        if entry.is_dir {
            return;
        }
        let code = match std::fs::read_to_string(&entry.path) {
            Ok(c) => c,
            Err(e) => {
                self.state = AppState::Error(format!("Failed to read file: {}", e));
                return;
            }
        };
        self.current_code = code;
        self.current_filename = entry.path.to_string_lossy().to_string();
        self.highlighted_code = self
            .current_code
            .lines()
            .enumerate()
            .map(|(i, l)| highlight::highlight_line(l, i))
            .collect();

        // Check if there is cache for this file
        let relative_path = entry.path.strip_prefix(&self.root).unwrap_or(&entry.path).to_string_lossy().to_string();
        let cache = load_cache();
        if let Some(cached_entry) = cache.files.get(&relative_path) {
            // If full_review exists, use it directly (no API call needed)
            if let Some(full_review) = &cached_entry.full_review {
                self.review = full_review.clone();
                self.review_score = cached_entry.score.clone();
                self.review_duration_secs = Some(0.0);
                self.code_scroll = 0;
                self.review_scroll = 0;
                self.state = AppState::ReviewResult;
                return;
            }

            // Otherwise, check for changed lines and do a partial re-review
            let mut active_comments = Vec::new();
            let mut changed_blocks: Vec<(usize, Vec<(usize, String)>)> = Vec::new();
            let mut current_block: Vec<(usize, String)> = Vec::new();
            let mut block_start = 0;

            // Collect into owned Strings first so we dont hold a borrow on self.current_code
            // when we later call self.review_code_inner (which needs &mut self).
            let code_lines: Vec<String> = self.current_code.lines().map(|l| l.to_owned()).collect();

            for (i, line_content) in code_lines.iter().enumerate() {
                if is_trivial_line(line_content) {
                    continue;
                }
                let hash = hash_line(line_content);
                if let Some(comment) = cached_entry.line_reviews.get(&hash) {
                    let rewritten = rewrite_line_number(comment, i + 1);
                    active_comments.push((i + 1, rewritten));
                    if !current_block.is_empty() {
                        changed_blocks.push((block_start, current_block.clone()));
                        current_block.clear();
                    }
                } else {
                    if current_block.is_empty() {
                        block_start = i + 1;
                    }
                    current_block.push((i + 1, line_content.clone()));
                }
            }
            if !current_block.is_empty() {
                changed_blocks.push((block_start, current_block));
            }

            if changed_blocks.is_empty() {
                let mut reconstructed = String::new();
                if let Some(score) = &cached_entry.score {
                    reconstructed.push_str(&format!("**Score: {}** (cached)\n\n", score));
                } else {
                    reconstructed.push_str("**Score: Cached**\n\n");
                }
                for (_, comment) in &active_comments {
                    reconstructed.push_str(comment);
                    reconstructed.push_str("\n\n");
                }
                self.review = reconstructed;
                self.review_score = cached_entry.score.clone();
                self.review_duration_secs = Some(0.0);
                self.code_scroll = 0;
                self.review_scroll = 0;
                self.state = AppState::ReviewResult;
                return;
            } else {
                self.review_code_inner(Some(changed_blocks));
                return;
            }
        }

        self.review_code_inner(None);
    }

    pub fn review_selected_force(&mut self) {
        if self.selected >= self.flat.len() {
            return;
        }
        let entry = &self.flat[self.selected];
        if entry.is_dir {
            return;
        }
        let code = match std::fs::read_to_string(&entry.path) {
            Ok(c) => c,
            Err(e) => {
                self.state = AppState::Error(format!("Failed to read file: {}", e));
                return;
            }
        };
        self.current_code = code;
        self.current_filename = entry.path.to_string_lossy().to_string();
        self.highlighted_code = self
            .current_code
            .lines()
            .enumerate()
            .map(|(i, l)| highlight::highlight_line(l, i))
            .collect();

        self.review_code_inner(None);
    }

    fn cache_review(&self, review: &str) {
        let relative_path = match self.flat.get(self.selected) {
            Some(entry) => entry.path.strip_prefix(&self.root).unwrap_or(&entry.path).to_string_lossy().to_string(),
            None => return,
        };
        let code = &self.current_code;
        let score = extract_score(review);
        let comments = extract_line_comments(review);

        let mut cache = load_cache();
        let entry = cache.files.entry(relative_path).or_default();
        if score.is_some() {
            entry.score = score;
        }
        entry.full_review = Some(review.to_string());
        let code_lines: Vec<&str> = code.lines().collect();

        for (line_num, comment) in comments {
            if line_num > 0 && line_num <= code_lines.len() {
                let line_content = code_lines[line_num - 1];
                if !is_trivial_line(line_content) {
                    let hash = hash_line(line_content);
                    entry.line_reviews.insert(hash, comment);
                }
            }
        }
        save_cache(&cache);
    }

    pub fn handle_message(&mut self) {
        if let Ok(msg) = self.rx.try_recv() {
            match msg {
                Message::TreeBuilt(tree) => {
                    self.tree = Some(tree);
                    self.flat = rebuild_flat(self.tree.as_ref().unwrap());
                    self.state = AppState::Browsing;
                    self.load_preview();
                }
                Message::ReviewStarted => {
                    self.review.clear();
                    self.review_score = None;
                }
                Message::ReviewProgress(token) => {
                    self.review.push_str(&token);
                    self.review_score = extract_score(&self.review);
                    if let Some(start) = self.review_start_time {
                        self.review_duration_secs = Some(start.elapsed().as_secs_f64());
                    }
                }
                Message::ReviewResult(result) => {
                    self.cache_review(&result);
                    self.review = result;
                    self.review_score = extract_score(&self.review);
                    if let Some(start) = self.review_start_time {
                        self.review_duration_secs = Some(start.elapsed().as_secs_f64());
                    }
                    self.state = AppState::ReviewResult;
                }
                Message::ModelsFetched(models) => {
                    self.settings.loading_models = false;
                    self.settings.model_list = models;
                    self.settings.selected_value = self.settings.model_list.len().saturating_sub(1);
                }
                Message::ModelsFetchError(err) => {
                    self.settings.loading_models = false;
                    self.settings.model_list = vec![format!("error: {}", err)];
                }
                Message::Error(err) => {
                    self.review = err.clone();
                    self.state = AppState::Error(err);
                }
            }
        }
    }

    pub fn navigate(&mut self, delta: i32) {
        if self.flat.is_empty() {
            return;
        }
        let len = self.flat.len() as i32;
        self.selected = ((self.selected as i32 + delta).rem_euclid(len)) as usize;
        self.load_preview();
        self.load_cached_review();
    }

    fn load_cached_review(&mut self) {
        let entry = match self.flat.get(self.selected) {
            Some(e) if !e.is_dir => e,
            _ => {
                self.review.clear();
                self.review_score = None;
                self.state = AppState::Browsing;
                return;
            }
        };
        let relative_path = entry.path.strip_prefix(&self.root).unwrap_or(&entry.path).to_string_lossy().to_string();
        let cache = load_cache();
        if let Some(cached_entry) = cache.files.get(&relative_path) {
            if let Some(full_review) = &cached_entry.full_review {
                self.review = full_review.clone();
            } else {
                let code_lines: Vec<String> = self.current_code.lines().map(|l| l.to_owned()).collect();
                let mut active_comments = Vec::new();
                for (i, line_content) in code_lines.iter().enumerate() {
                    if is_trivial_line(line_content) {
                        continue;
                    }
                    let hash = hash_line(line_content);
                    if let Some(comment) = cached_entry.line_reviews.get(&hash) {
                        let rewritten = rewrite_line_number(comment, i + 1);
                        active_comments.push((i + 1, rewritten));
                    }
                }
                let mut reconstructed = String::new();
                if let Some(score) = &cached_entry.score {
                    reconstructed.push_str(&format!("**Score: {}** (cached)\n\n", score));
                } else {
                    reconstructed.push_str("**Score: Cached**\n\n");
                }
                for (_, comment) in &active_comments {
                    reconstructed.push_str(comment);
                    reconstructed.push_str("\n\n");
                }
                self.review = reconstructed;
            }
            self.review_score = cached_entry.score.clone();
            self.review_duration_secs = Some(0.0);
            self.review_scroll = 0;
            self.state = AppState::ReviewResult;
        } else {
            self.review.clear();
            self.review_score = None;
            self.state = AppState::Browsing;
        }
    }

    pub fn scroll_code(&mut self, delta: i16) {
        let lines = self.current_code.lines().count().max(1) as u16;
        let max = lines.saturating_sub(1);
        self.code_scroll = self
            .code_scroll
            .saturating_add_signed(delta)
            .clamp(0, max);
    }

    pub fn scroll_review(&mut self, delta: i16) {
        let lines = self.review.lines().count().max(1) as u16;
        let max = lines.saturating_sub(1);
        self.review_scroll = self
            .review_scroll
            .saturating_add_signed(delta)
            .clamp(0, max);
    }

    // ── Settings ────────────────────────────────────────────────────────

    pub fn settings_items(&self) -> Vec<(&str, String)> {
        let mut items = vec![
            ("Provider", self.settings.provider_name.clone()),
            ("Model", {
                if self.settings.model_name.is_empty() {
                    "select provider first".into()
                } else {
                    self.settings.model_name.clone()
                }
            }),
        ];
        if provider_needs_key(&self.settings.provider_name) {
            let key = get_provider_key(&self.settings.provider_name, &self.config);
            let display = match key {
                Some(k) if !k.is_empty() => {
                    if k.len() > 12 {
                        format!("{}...{}", &k[..4], &k[k.len()-4..])
                    } else {
                        "********".into()
                    }
                }
                _ if provider_has_env_key(&self.settings.provider_name) => "from env".into(),
                _ => "not set".into(),
            };
            items.push(("API Key", display));
        }
        items
    }

    pub fn open_settings(&mut self) {
        self.settings.focus = SettingsFocus::Setting;
        self.settings.selected_setting = 0;
        self.settings.selected_value = 0;
        self.settings.provider_name = self.provider.name().to_string();
        self.settings.model_name = self.provider.model().to_string();
        self.settings.model_list.clear();
        self.settings.loading_models = false;
        self.state = AppState::Settings;
    }

    pub fn settings_select(&mut self) {
        if self.settings.focus == SettingsFocus::KeyInput {
            self.settings_apply_key();
            return;
        }

        let items = self.settings_items();
        if self.settings.focus == SettingsFocus::Setting {
            if self.settings.selected_setting >= items.len() {
                return;
            }
            let (name, _) = &items[self.settings.selected_setting];
            match *name {
                "Provider" => {
                    self.settings.focus = SettingsFocus::Value;
                    self.settings.selected_value = self
                        .settings
                        .provider_list
                        .iter()
                        .position(|p| p == &self.settings.provider_name)
                        .unwrap_or(0);
                }
                "Model" => {
                    self.settings.focus = SettingsFocus::Value;
                    self.settings.selected_value = self
                        .settings
                        .model_list
                        .iter()
                        .position(|m| m == &self.settings.model_name)
                        .unwrap_or(0);
                    if self.settings.model_list.is_empty() && !self.settings.loading_models {
                        self.fetch_models();
                    }
                }
                "API Key" => {
                    if provider_has_env_key(&self.settings.provider_name) {
                        return;
                    }
                    self.settings.focus = SettingsFocus::KeyInput;
                    let existing = get_provider_key(&self.settings.provider_name, &self.config);
                    self.settings.key_buffer = existing.unwrap_or_default();
                    self.settings.key_cursor = self.settings.key_buffer.len();
                }
                _ => {}
            }
        } else {
            self.settings_apply_selection();
        }
    }

    fn settings_apply_selection(&mut self) {
        if self.settings.focus != SettingsFocus::Value {
            return;
        }
        let items = self.settings_items();
        if self.settings.selected_setting >= items.len() {
            return;
        }
        let (name, _) = &items[self.settings.selected_setting];

        match *name {
            "Provider" => {
                let new_provider = self.settings.provider_list[self.settings.selected_value].clone();
                if new_provider != self.settings.provider_name {
                    let needs_key = provider_needs_key(&new_provider) && get_provider_key(&new_provider, &self.config).is_none() && !provider_has_env_key(&new_provider);
                    self.settings.provider_name = new_provider;
                    self.settings.model_name = String::new();
                    self.settings.model_list.clear();
                    // If the selected provider needs a key that isnt set, redirect to API Key input
                    if needs_key {
                        self.settings.focus = SettingsFocus::KeyInput;
                        let existing = get_provider_key(&self.settings.provider_name, &self.config);
                        self.settings.key_buffer = existing.unwrap_or_default();
                        self.settings.key_cursor = self.settings.key_buffer.len();
                    } else {
                        self.apply_provider_settings();
                        self.settings.focus = SettingsFocus::Setting;
                        self.fetch_models();
                    }
                } else {
                    self.settings.focus = SettingsFocus::Setting;
                }
            }
            "Model" => {
                if !self.settings.model_list.is_empty()
                    && self.settings.selected_value < self.settings.model_list.len()
                {
                    self.settings.model_name =
                        self.settings.model_list[self.settings.selected_value].clone();
                }
                self.apply_provider_settings();
                self.save_settings();
                self.state = AppState::Browsing;
            }
            _ => {}
        }
    }

    fn apply_provider_settings(&mut self) {
        let provider_name = &self.settings.provider_name;
        let model_name = &self.settings.model_name;
        let api_key_override = get_provider_key(provider_name, &self.config);

        match create_provider(provider_name, model_name) {
            Ok(p) => {
                self.provider = Arc::from(p);
            }
            Err(e) => {
                // Fallback: try with api key from config
                if let Some(key) = api_key_override {
                    // TODO: Audit that the environment access only happens in single-threaded code.
                    unsafe { std::env::set_var(
                        &format!("{}_API_KEY", provider_name.to_uppercase()),
                        &key,
                    ) };
                    match create_provider(provider_name, model_name) {
                        Ok(p) => {
                            self.provider = Arc::from(p);
                        }
                        Err(e2) => {
                            self.state = AppState::Error(format!("Failed to create provider: {}", e2));
                        }
                    }
                } else {
                    self.state = AppState::Error(format!("Failed to create provider: {}", e));
                }
            }
        }
    }

    pub fn settings_apply_key(&mut self) {
        let provider_name = &self.settings.provider_name.clone();
        let key = self.settings.key_buffer.trim().to_string();

        // Save to config
        match provider_name.as_str() {
            "groq" => {
                let section = self.config.groq.get_or_insert(ProviderSection {
                    api_key: None,
                    model: None,
                });
                section.api_key = Some(key.clone());
            }
            "openai" => {
                let section = self.config.openai.get_or_insert(ProviderSection {
                    api_key: None,
                    model: None,
                });
                section.api_key = Some(key.clone());
            }
            _ => {}
        }

        // Set env var so the provider can find it
        // TODO: Audit that the environment access only happens in single-threaded code.
        unsafe { std::env::set_var(
            &format!("{}_API_KEY", provider_name.to_uppercase()),
            &key,
        ) };

        self.save_settings();
        self.apply_provider_settings();
        self.settings.model_list.clear();
        self.fetch_models();
        self.settings.focus = SettingsFocus::Setting;
    }

    pub fn fetch_models(&self) {
        let tx = self.tx.clone();
        let provider_name = self.settings.provider_name.clone();
        let model_name = self.settings.model_name.clone();
        std::thread::spawn(move || {
            match create_provider(&provider_name, &model_name) {
                Ok(provider) => match provider.list_models() {
                    Ok(models) => {
                        let _ = tx.send(Message::ModelsFetched(models));
                    }
                    Err(e) => {
                        let _ = tx.send(Message::ModelsFetchError(e.to_string()));
                    }
                },
                Err(e) => {
                    let _ = tx.send(Message::ModelsFetchError(e.to_string()));
                }
            }
        });
    }

    pub fn settings_navigate(&mut self, delta: i32) {
        if self.settings.focus == SettingsFocus::KeyInput {
            return;
        }
        if self.settings.focus == SettingsFocus::Setting {
            let len = self.settings_items().len();
            self.settings.selected_setting =
                ((self.settings.selected_setting as i32 + delta).rem_euclid(len as i32)) as usize;
        } else {
            let list = if self.settings.selected_setting == 0 {
                &self.settings.provider_list
            } else {
                &self.settings.model_list
            };
            if list.is_empty() {
                return;
            }
            let len = list.len() as i32;
            self.settings.selected_value =
                ((self.settings.selected_value as i32 + delta).rem_euclid(len)) as usize;
        }
    }

    pub fn settings_key_input(&mut self, c: char) {
        self.settings.key_buffer.insert(self.settings.key_cursor, c);
        self.settings.key_cursor += 1;
    }

    pub fn settings_key_backspace(&mut self) {
        if self.settings.key_cursor > 0 {
            self.settings.key_cursor -= 1;
            self.settings.key_buffer.remove(self.settings.key_cursor);
        }
    }

    pub fn settings_key_delete(&mut self) {
        if self.settings.key_cursor < self.settings.key_buffer.len() {
            self.settings.key_buffer.remove(self.settings.key_cursor);
        }
    }

    pub fn settings_key_move(&mut self, delta: i32) {
        let len = self.settings.key_buffer.len() as i32;
        self.settings.key_cursor =
            ((self.settings.key_cursor as i32 + delta).clamp(0, len)) as usize;
    }

    pub fn save_settings(&self) {
        // Persist model selections
        if self.config.default.is_none() {
            // will be set below
        }
        let mut config = self.config.clone();
        config.default.get_or_insert(config::DefaultSection {
            provider: None,
            model: None,
        });
        config.default.as_mut().unwrap().provider = Some(self.settings.provider_name.clone());
        config.default.as_mut().unwrap().model = Some(self.settings.model_name.clone());
        config::save(&config);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_trivial_line() {
        assert!(is_trivial_line("}"));
        assert!(is_trivial_line(" { "));
        assert!(is_trivial_line("   "));
        assert!(is_trivial_line("};"));
        assert!(!is_trivial_line("int x = 0;"));
        assert!(!is_trivial_line("void test()"));
    }

    #[test]
    fn test_parse_line_number() {
        assert_eq!(parse_line_number("- **Line 12**: Avoid raw pointers"), Some(12));
        assert_eq!(parse_line_number("* Line 45: raw pointer"), Some(45));
        assert_eq!(parse_line_number("Line 123"), Some(123));
        assert_eq!(parse_line_number("no line number here"), None);
    }

    #[test]
    fn test_extract_line_comments() {
        let review = "\
**Score: 8/10**

- **Line 10**: Avoid raw pointers.
  Use std::unique_ptr instead.
- **Line 20**: Memory leak here.
";
        let comments = extract_line_comments(review);
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].0, 10);
        assert!(comments[0].1.contains("Avoid raw pointers"));
        assert!(comments[0].1.contains("std::unique_ptr"));
        assert_eq!(comments[1].0, 20);
        assert!(comments[1].1.contains("Memory leak"));
    }

    #[test]
    fn test_rewrite_line_number() {
        assert_eq!(
            rewrite_line_number("- **Line 12**: Avoid raw pointers", 15),
            "- **Line 15**: Avoid raw pointers"
        );
        assert_eq!(
            rewrite_line_number("* Line 45: raw pointer", 46),
            "* Line 46: raw pointer"
        );
    }
}
