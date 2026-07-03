use crate::provider::AiProvider;
use comrak::{markdown_to_html, options::Options};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

const CXX_EXTENSIONS: &[&str] = &["cpp", "cxx", "cc", "h", "hpp", "hxx"];
const SKIP_DIRS: &[&str] = &[
    ".git", ".svn", ".hg", "node_modules",
    "build", "cmake-build-debug", "cmake-build-release", "cmake-build-relwithdebinfo",
    "cmake-build-minsizerel", "out", "target",
    ".vscode", ".idea", ".vs", "xcuserdata", "DerivedData",
    "Debug", "Release", "RelWithDebInfo", "MinSizeRel",
    ".ccls-cache", ".clangd", ".sconsign", "__pycache__",
];
const MAX_FILE_CHARS: usize = 12000;
const MAX_RETRIES: u32 = 3;

fn is_cxx_file(path: &Path) -> bool {
    path.is_file()
        && path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| CXX_EXTENSIONS.contains(&ext))
}

fn should_skip_dir(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| SKIP_DIRS.contains(&name))
}

struct FileReview {
    path: PathBuf,
    code: String,
    review: Result<String, String>,
}

fn scan_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut builder = ignore::WalkBuilder::new(root);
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
    files.sort();
    files
}

fn truncate_code(code: &str) -> String {
    if code.len() > MAX_FILE_CHARS {
        let mut s = code[..MAX_FILE_CHARS].to_string();
        s.push_str("\n\n// --- [truncated: file too large] ---\n");
        s
    } else {
        code.to_string()
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn fmt_date() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs();
    let days = secs / 86400;
    let t = secs % 86400;
    let h = t / 3600;
    let m = (t % 3600) / 60;
    let s = t % 60;
    let year = 1970 + days / 365;
    let month = ((days % 365) / 30 + 1).max(1).min(12);
    let day = (days % 30 + 1).max(1).min(31);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC", year, month, day, h, m, s)
}

fn review_with_retry(provider: &dyn AiProvider, code: &str, filename: &str) -> Result<String, String> {
    let mut last_err = String::new();
    for attempt in 0..MAX_RETRIES {
        let result = provider.review_code(code, filename, None);
        match result {
            Ok(r) => return Ok(r),
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("RATE_LIMITED") && attempt < MAX_RETRIES - 1 {
                    let wait = 5u64 * 2u64.pow(attempt);
                    eprintln!("\n   (rate limited, retrying in {}s...)", wait);
                    sleep(Duration::from_secs(wait));
                } else {
                    last_err = msg;
                    break;
                }
            }
        }
    }
    Err(last_err)
}

// ── HTML output ────────────────────────────────────────────────────────

fn generate_html(reviews: &[FileReview], root: &Path) -> String {
    let root_str = html_escape(&root.to_string_lossy());
    let now = fmt_date();
    let total = reviews.len();
    let total_lines: usize = reviews.iter().map(|r| r.code.lines().count()).sum();
    let files_label = if total == 1 { "file" } else { "files" };

    let mut cards = String::new();
    for review in reviews {
        let display = review.path.strip_prefix(root).unwrap_or(&review.path);
        let display = html_escape(&display.to_string_lossy());
        let code_html = html_escape(&review.code);

        let (badge, review_html) = match &review.review {
            Ok(r) => (String::new(), markdown_to_html(r, &Options::default())),
            Err(e) => (
                r#"<span class="err-badge">ERROR</span>"#.to_string(),
                format!("<p class=\"err-text\">\u{26a0}\u{fe0f} Review failed: {}</p>", html_escape(e)),
            ),
        };

        let lines_count = review.code.lines().count();
        let label = if badge.is_empty() { display } else { format!("{} {}", display, badge) };

        cards.push_str(&format!(
            r#"<details class="card">
  <summary class="hdr">
    <span class="fp">{label}</span>
    <span class="fs">{lines_count} lines</span>
  </summary>
  <div class="body">
    <div class="code"><pre><code>{code_html}</code></pre></div>
    <div class="review">{review_html}</div>
  </div>
</details>
"#,
            label = label,
            lines_count = lines_count,
            code_html = code_html,
            review_html = review_html,
        ));
    }

    let css = "\
*{margin:0;padding:0;box-sizing:border-box}\
body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Helvetica,Arial,sans-serif;\
background:#0d1117;color:#c9d1d9;padding:32px 24px}\
.container{max-width:1100px;margin:0 auto}\
h1{font-size:1.8em;color:#58a6ff;margin-bottom:4px}\
h1 small{font-size:14px;color:#8b949e;font-weight:normal}\
.meta{color:#8b949e;margin-bottom:32px;font-size:14px;line-height:1.6}\
.meta code{background:#1c2128;padding:1px 6px;border-radius:4px;font-size:13px}\
.strip{background:#161b22;border:1px solid #30363d;border-radius:8px;padding:16px 20px;\
margin-bottom:24px;display:flex;gap:24px;flex-wrap:wrap}\
.sl{color:#8b949e;font-size:12px;text-transform:uppercase;letter-spacing:.5px}\
.sv{font-size:24px;font-weight:600;color:#e6edf3}\
.card{background:#161b22;border:1px solid #30363d;border-radius:8px;margin-bottom:12px;overflow:hidden}\
.card[open]{border-color:#58a6ff44}\
.hdr{padding:12px 16px;background:#1c2128;cursor:pointer;display:flex;\
justify-content:space-between;align-items:center;user-select:none;list-style:none}\
.hdr::-webkit-details-marker{display:none}\
.hdr::before{content:'\u{25b6}';color:#58a6ff;margin-right:10px;font-size:11px;transition:transform .15s}\
details[open] .hdr::before{transform:rotate(90deg)}\
.hdr:hover{background:#21262d}\
.fp{font-family:'SF Mono','Cascadia Code','Fira Code',monospace;font-size:13px;color:#58a6ff}\
.fs{color:#8b949e;font-size:12px}\
.body{border-top:1px solid #30363d}\
.code{background:#0d1117;padding:12px 16px;overflow-x:auto;border-bottom:1px solid #21262d;max-height:400px;overflow-y:auto}\
.code pre{font-family:'SF Mono','Cascadia Code','Fira Code',monospace;font-size:12.5px;line-height:1.6;color:#e6edf3}\
.code code{background:none;padding:0}\
.review{padding:20px 24px;line-height:1.7;font-size:14px}\
.review h1,.review h2,.review h3,.review h4{color:#58a6ff;margin:20px 0 10px}\
.review h3{font-size:1.1em}\
.review p{margin:10px 0}\
.review ul,.review ol{margin:8px 0;padding-left:24px}\
.review li{margin:4px 0}\
.review code{background:#1c2128;padding:2px 6px;border-radius:4px;\
font-family:'SF Mono','Cascadia Code',monospace;font-size:13px;color:#f0883e}\
.review pre{background:#0d1117;padding:12px 16px;border-radius:6px;overflow-x:auto;\
margin:12px 0;border:1px solid #30363d}\
.review pre code{background:none;padding:0;color:#c9d1d9;font-size:13px}\
.review strong{color:#f0e6d0}\
.review blockquote{border-left:3px solid #30363d;padding-left:12px;color:#8b949e;margin:10px 0}\
.err-badge{display:inline-block;background:#da3633;color:#fff;padding:1px 8px;\
border-radius:4px;font-size:11px;font-weight:600;vertical-align:middle;margin-left:6px}\
.err-text{color:#f85149}\
footer{text-align:center;color:#484f58;margin-top:48px;padding:24px;\
font-size:13px;border-top:1px solid #21262d}\
@media (max-width:640px){body{padding:16px}.review{padding:16px}}";

    format!(
        "<!DOCTYPE html>\n\
<html lang=\"en\">\n\
<head>\n\
<meta charset=\"UTF-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n\
<title>Carbon \u{2014} Code Review Summary</title>\n\
<style>{css}</style>\n\
</head>\n\
<body>\n\
<div class=\"container\">\n\
  <h1>\u{26a1} Carbon <small>Code Review Summary</small></h1>\n\
  <div class=\"meta\">\n\
    <p>{root_str}</p>\n\
    <p><strong>{total}</strong> {files_label} \u{b7} {now}</p>\n\
  </div>\n\
  <div class=\"strip\">\n\
    <div><div class=\"sl\">Files Reviewed</div><div class=\"sv\">{total}</div></div>\n\
    <div><div class=\"sl\">Lines of Code</div><div class=\"sv\">{total_lines}</div></div>\n\
  </div>\n\
  {cards}\n\
  <footer>Generated by <strong>Carbon</strong> \u{2014} C++ Code Reviewer \u{2014} Groq AI</footer>\n\
</div>\n\
</body>\n\
</html>",
        css = css, root_str = root_str, total = total,
        files_label = files_label, now = now,
        total_lines = total_lines, cards = cards,
    )
}

// ── Markdown output ────────────────────────────────────────────────────

fn generate_markdown(reviews: &[FileReview], root: &Path) -> String {
    let now = fmt_date();
    let total = reviews.len();
    let mut md = format!(
        "# Carbon Code Review Summary\n\n**Project:** {}\n**Files:** {} | **Date:** {}\n\n---\n\n",
        root.display(), total, now
    );

    for review in reviews {
        let display = review.path.strip_prefix(root).unwrap_or(&review.path);
        md.push_str(&format!("## {}\n\n```cpp\n{}\n```\n\n", display.display(), review.code));

        match &review.review {
            Ok(r) => md.push_str(&format!("{}\n\n---\n\n", r)),
            Err(e) => md.push_str(&format!("> **ERROR:** {}\n\n---\n\n", e)),
        }
    }

    md.push_str("_Generated by Carbon — C++ Code Reviewer_\n");
    md
}

// ── Plain text output ──────────────────────────────────────────────────

fn generate_text(reviews: &[FileReview], root: &Path) -> String {
    let now = fmt_date();
    let total = reviews.len();
    let sep = "=".repeat(72);
    let mut text = format!("CARBON CODE REVIEW SUMMARY\n{sep}\nProject: {}\nFiles: {total} | Date: {now}\n{sep}\n\n", root.display());

    for review in reviews {
        let display = review.path.strip_prefix(root).unwrap_or(&review.path);
        text.push_str(&format!("FILE: {}\n{sep}\n", display.display()));

        let lines: Vec<&str> = review.code.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            text.push_str(&format!("{:>4} | {}\n", i + 1, line));
        }
        text.push('\n');

        match &review.review {
            Ok(r) => text.push_str(&format!("REVIEW:\n{}\n\n", r)),
            Err(e) => text.push_str(&format!("REVIEW ERROR: {}\n\n", e)),
        }

        text.push_str(&format!("{sep}\n\n"));
    }

    text.push_str(&format!("Generated by Carbon - C++ Code Reviewer\n"));
    text
}

// ── Public entry point ─────────────────────────────────────────────────

pub fn run(root: &Path, provider: &dyn AiProvider, format: &str, out_path: &str, delay_secs: u64) -> anyhow::Result<()> {
    let provider_name = provider.name();
    eprintln!("\u{1f50d} Scanning for C++ files in {}...", root.display());
    let files = scan_files(root);

    if files.is_empty() {
        anyhow::bail!("No C++ files found in {}", root.display());
    }

    eprintln!("   Found {} C++ file(s). Using provider: {}\n", files.len(), provider_name);

    let mut reviews = Vec::with_capacity(files.len());

    for (i, file_path) in files.iter().enumerate() {
        let code = match fs::read_to_string(file_path) {
            Ok(c) => truncate_code(&c),
            Err(e) => {
                eprintln!("   [{}/{}] \u{26a0}\u{fe0f}  Failed to read {}: {}", i + 1, files.len(), file_path.display(), e);
                reviews.push(FileReview {
                    path: file_path.clone(),
                    code: String::new(),
                    review: Err(format!("Failed to read file: {}", e)),
                });
                continue;
            }
        };

        eprint!("   [{}/{}] Reviewing {}... ", i + 1, files.len(), file_path.display());
        io::stderr().flush()?;

        match review_with_retry(provider, &code, &file_path.to_string_lossy()) {
            Ok(result) => {
                eprintln!("\u{2705}");
                reviews.push(FileReview { path: file_path.clone(), code, review: Ok(result) });
            }
            Err(e) => {
                eprintln!("\u{274c} {}", e);
                reviews.push(FileReview { path: file_path.clone(), code, review: Err(e) });
            }
        }

        if i + 1 < files.len() {
            sleep(Duration::from_secs(delay_secs));
        }
    }

    eprint!("\n\u{1f4dd} Generating {}... ", out_path);
    io::stderr().flush()?;

    let output = match format {
        "html" => generate_html(&reviews, root),
        "md" => generate_markdown(&reviews, root),
        "txt" => generate_text(&reviews, root),
        _ => unreachable!(),
    };

    fs::write(out_path, output)?;
    eprintln!("\u{2705}");
    eprintln!("\n\u{2705} Done! Open {} to view the report.", out_path);

    Ok(())
}
