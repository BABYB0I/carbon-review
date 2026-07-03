use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

const SYSTEM_PROMPT: &str = "\
You are a senior C++ code reviewer. Your role is to help developers improve their code \
by identifying issues and guiding them toward better solutions.

Review the provided C++ code and identify:
1. **Bugs & Undefined Behavior** — memory leaks, null dereferences, uninitialized vars, UB
2. **Readability Issues** — unclear naming, overly complex logic, missing abstractions
3. **Modern C++ Opportunities** — raw pointers vs smart pointers, manual loops vs algorithms
4. **Performance Pitfalls** — unnecessary copies, inefficient data structures
5. **Best Practices Violations** — const correctness, RAII, exception safety

**CRITICAL RULES:**
- For every issue, EXPLAIN what the problem is and WHY it's problematic.
- Give HINTS and SUGGESTIONS for how to fix each issue.
- Point the developer to relevant C++ concepts, idioms, or standard library facilities.
- NEVER, under any circumstances, provide the corrected code or complete solution.
- If the user would benefit from research, suggest what to look up (e.g., \"look into std::unique_ptr for automatic memory management\").
- Be specific about line numbers and the problematic patterns.
- If the code is clean, say so and offer suggestions for further improvement.
- Format your response with clear sections and bullet points.
- **Start your review with a line like: `**Score: 7/10**` — rate the overall code quality out of 10, where 10 is perfect. This is mandatory.**";

pub trait AiProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn model(&self) -> &str;
    fn review_code(&self, code: &str, filename: &str, on_token: Option<&dyn Fn(&str)>) -> Result<String>;
    fn list_models(&self) -> Result<Vec<String>>;
}

// ── Groq ───────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<Message>,
    temperature: f32,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

#[derive(Serialize)]
struct Message {
    role: String,
    content: String,
}


#[derive(Deserialize)]
struct GroqModelsResponse {
    data: Vec<GroqModel>,
}

#[derive(Deserialize)]
struct GroqModel {
    id: String,
}

pub struct Groq {
    api_key: String,
    model: String,
    client: reqwest::blocking::Client,
}

impl Groq {
    pub fn new(model: &str) -> Result<Self> {
        let api_key = std::env::var("GROQ_API_KEY")
            .map_err(|_| anyhow!("GROQ_API_KEY not set. Set it via env var or ~/.config/carbon-review/config.toml"))?;
        let model = if model.is_empty() {
            std::env::var("GROQ_MODEL").unwrap_or_else(|_| "llama-3.3-70b-versatile".into())
        } else {
            model.to_string()
        };
        let client = reqwest::blocking::Client::new();
        Ok(Self { api_key, model, client })
    }
}

impl AiProvider for Groq {
    fn name(&self) -> &'static str {
        "groq"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn review_code(&self, code: &str, filename: &str, on_token: Option<&dyn Fn(&str)>) -> Result<String> {
        let body = ChatRequest {
            model: self.model.clone(),
            messages: vec![
                Message { role: "system".into(), content: SYSTEM_PROMPT.into() },
                Message {
                    role: "user".into(),
                    content: format!("Review this C++ file `{}`:\n\n```cpp\n{}\n```", filename, code),
                },
            ],
            temperature: 0.3,
            max_tokens: 4096,
            stream: Some(true),
        };

        let resp = self.client
            .post("https://api.groq.com/openai/v1/chat/completions")
            .header("Authorization", format!("Bearer {}", self.api_key))
            .json(&body)
            .send()
            .map_err(|e| anyhow!("Request failed: {}", e))?;

        let status = resp.status();
        if status == 429 {
            return Err(anyhow!("RATE_LIMITED"));
        }
        if !status.is_success() {
            let text = resp.text().unwrap_or_default();
            return Err(anyhow!("Groq API error ({}): {}", status, text));
        }

        let mut reader = std::io::BufReader::new(resp);
        let mut line = String::new();
        let mut full_text = String::new();
        use std::io::BufRead;
        while reader.read_line(&mut line)? > 0 {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                line.clear();
                continue;
            }
            if trimmed.starts_with("data: ") {
                let data = &trimmed["data: ".len()..];
                if data == "[DONE]" {
                    break;
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(data) {
                    if let Some(content) = val["choices"][0]["delta"]["content"].as_str() {
                        full_text.push_str(content);
                        if let Some(cb) = on_token {
                            cb(content);
                        }
                    }
                }
            }
            line.clear();
        }
        if full_text.is_empty() {
            return Err(anyhow!("Empty response from Groq"));
        }
        Ok(full_text)
    }

    fn list_models(&self) -> Result<Vec<String>> {
        let resp = self.client
            .get("https://api.groq.com/openai/v1/models")
            .header("Authorization", format!("Bearer {}", self.api_key))
            .send()
            .map_err(|e| anyhow!("Failed to list models: {}", e))?;

        if !resp.status().is_success() {
            return Err(anyhow!("Failed to fetch models from Groq"));
        }

        let body: GroqModelsResponse = resp.json().map_err(|e| anyhow!("Parse error: {}", e))?;
        let mut models: Vec<String> = body.data.into_iter().map(|m| m.id).collect();
        models.sort();
        Ok(models)
    }
}

// ── Ollama ─────────────────────────────────────────────────────────────


#[derive(Deserialize)]
struct OllamaTagsResponse {
    models: Vec<OllamaTagModel>,
}

#[derive(Deserialize)]
struct OllamaTagModel {
    name: String,
}

pub struct Ollama {
    url: String,
    model: String,
    client: reqwest::blocking::Client,
}

impl Ollama {
    pub fn new(model: &str) -> Self {
        let url = std::env::var("OLLAMA_URL").unwrap_or_else(|_| "http://localhost:11434".into());
        let model = if model.is_empty() {
            std::env::var("OLLAMA_MODEL").unwrap_or_else(|_| "llama3.2".into())
        } else {
            model.to_string()
        };
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self { url, model, client }
    }
}

impl AiProvider for Ollama {
    fn name(&self) -> &'static str {
        "ollama"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn review_code(&self, code: &str, filename: &str, on_token: Option<&dyn Fn(&str)>) -> Result<String> {
        let body = serde_json::json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": SYSTEM_PROMPT},
                {"role": "user", "content": format!("Review this C++ file `{}`:\n\n```cpp\n{}\n```", filename, code)}
            ],
            "stream": true,
            "options": {"temperature": 0.3}
        });

        let resp = self.client
            .post(format!("{}/api/chat", self.url))
            .json(&body)
            .send()
            .map_err(|e| anyhow!("Ollama request failed (is the server running?): {}", e))?;

        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().unwrap_or_default();
            return Err(anyhow!("Ollama error ({}): {}", status, text));
        }

        let mut reader = std::io::BufReader::new(resp);
        let mut line = String::new();
        let mut full_text = String::new();
        use std::io::BufRead;
        while reader.read_line(&mut line)? > 0 {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                line.clear();
                continue;
            }
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                if let Some(content) = val["message"]["content"].as_str() {
                    full_text.push_str(content);
                    if let Some(cb) = on_token {
                        cb(content);
                    }
                }
                if val["done"].as_bool().unwrap_or(false) {
                    break;
                }
            }
            line.clear();
        }
        if full_text.is_empty() {
            return Err(anyhow!("Empty response from Ollama"));
        }
        Ok(full_text)
    }

    fn list_models(&self) -> Result<Vec<String>> {
        let resp = self.client
            .get(format!("{}/api/tags", self.url))
            .send()
            .map_err(|e| anyhow!("Failed to list models: {}", e))?;

        if !resp.status().is_success() {
            return Err(anyhow!("Failed to fetch models from Ollama"));
        }

        let body: OllamaTagsResponse = resp.json().map_err(|e| anyhow!("Parse error: {}", e))?;
        let mut models: Vec<String> = body.models.into_iter().map(|m| m.name).collect();
        models.sort();
        Ok(models)
    }
}

// ── OpenAI ─────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct OpenAIModelsResponse {
    data: Vec<OpenAIModel>,
}

#[derive(Deserialize)]
struct OpenAIModel {
    id: String,
}

pub struct OpenAI {
    api_key: String,
    model: String,
    client: reqwest::blocking::Client,
}

impl OpenAI {
    pub fn new(model: &str) -> Result<Self> {
        let api_key = std::env::var("OPENAI_API_KEY")
            .map_err(|_| anyhow!("OPENAI_API_KEY not set. Set it via env var or ~/.config/carbon-review/config.toml"))?;
        let model = if model.is_empty() {
            std::env::var("OPENAI_MODEL").unwrap_or_else(|_| "gpt-4o-mini".into())
        } else {
            model.to_string()
        };
        let client = reqwest::blocking::Client::new();
        Ok(Self { api_key, model, client })
    }
}

impl AiProvider for OpenAI {
    fn name(&self) -> &'static str {
        "openai"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn review_code(&self, code: &str, filename: &str, on_token: Option<&dyn Fn(&str)>) -> Result<String> {
        let body = ChatRequest {
            model: self.model.clone(),
            messages: vec![
                Message { role: "system".into(), content: SYSTEM_PROMPT.into() },
                Message {
                    role: "user".into(),
                    content: format!("Review this C++ file `{}`:\n\n```cpp\n{}\n```", filename, code),
                },
            ],
            temperature: 0.3,
            max_tokens: 4096,
            stream: Some(true),
        };

        let resp = self.client
            .post("https://api.openai.com/v1/chat/completions")
            .header("Authorization", format!("Bearer {}", self.api_key))
            .json(&body)
            .send()
            .map_err(|e| anyhow!("Request failed: {}", e))?;

        let status = resp.status();
        if status == 429 {
            return Err(anyhow!("RATE_LIMITED"));
        }
        if !status.is_success() {
            let text = resp.text().unwrap_or_default();
            return Err(anyhow!("OpenAI API error ({}): {}", status, text));
        }

        let mut reader = std::io::BufReader::new(resp);
        let mut line = String::new();
        let mut full_text = String::new();
        use std::io::BufRead;
        while reader.read_line(&mut line)? > 0 {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                line.clear();
                continue;
            }
            if trimmed.starts_with("data: ") {
                let data = &trimmed["data: ".len()..];
                if data == "[DONE]" {
                    break;
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(data) {
                    if let Some(content) = val["choices"][0]["delta"]["content"].as_str() {
                        full_text.push_str(content);
                        if let Some(cb) = on_token {
                            cb(content);
                        }
                    }
                }
            }
            line.clear();
        }
        if full_text.is_empty() {
            return Err(anyhow!("Empty response from OpenAI"));
        }
        Ok(full_text)
    }

    fn list_models(&self) -> Result<Vec<String>> {
        let resp = self.client
            .get("https://api.openai.com/v1/models")
            .header("Authorization", format!("Bearer {}", self.api_key))
            .send()
            .map_err(|e| anyhow!("Failed to list models: {}", e))?;

        if !resp.status().is_success() {
            return Err(anyhow!("Failed to fetch models from OpenAI"));
        }

        let body: OpenAIModelsResponse = resp.json().map_err(|e| anyhow!("Parse error: {}", e))?;
        let mut models: Vec<String> = body.data.into_iter().map(|m| m.id).collect();
        models.sort();
        Ok(models)
    }
}

// ── Factory ────────────────────────────────────────────────────────────

pub fn create_provider(name: &str, model: &str) -> Result<Box<dyn AiProvider>> {
    match name {
        "groq" => Ok(Box::new(Groq::new(model)?)),
        "ollama" => Ok(Box::new(Ollama::new(model))),
        "openai" => Ok(Box::new(OpenAI::new(model)?)),
        _ => Err(anyhow!("Unknown provider '{}'. Available: groq, ollama, openai", name)),
    }
}
