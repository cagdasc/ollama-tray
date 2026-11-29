use serde::Deserialize;
use std::time::Duration;

const OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434";

#[derive(Debug, Clone, Deserialize)]
pub struct ModelTag {
    pub name: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Deserialize)]
struct TagsResponse {
    models: Vec<ModelTag>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RunningModel {
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub size_vram: u64,
    #[serde(default)]
    pub context_length: u32,
}

#[derive(Debug, Deserialize)]
struct PsResponse {
    models: Vec<RunningModel>,
}

#[derive(Debug, Deserialize)]
struct ShowResponse {
    #[serde(default)]
    capabilities: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub name: String,
    pub size_gb: f64,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct OllamaSnapshot {
    pub reachable: bool,
    pub running: Vec<RunningModel>,
    pub available: Vec<ModelInfo>,
}

pub struct OllamaClient {
    http: reqwest::blocking::Client,
}

impl OllamaClient {
    pub fn new() -> Self {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .expect("failed to build HTTP client");
        Self { http }
    }

    pub fn fetch_snapshot(&self) -> OllamaSnapshot {
        let tags_res = self
            .http
            .get(format!("{OLLAMA_BASE_URL}/api/tags"))
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json::<TagsResponse>());

        let ps_res = self
            .http
            .get(format!("{OLLAMA_BASE_URL}/api/ps"))
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json::<PsResponse>());

        let (reachable, tags) = match tags_res {
            Ok(t) => (true, t.models),
            Err(_) => (false, Vec::new()),
        };

        let running = ps_res.map(|p| p.models).unwrap_or_default();

        let available = tags
            .into_iter()
            .map(|tag| {
                let caps = self.fetch_capabilities(&tag.name);
                ModelInfo {
                    size_gb: tag.size as f64 / (1024.0 * 1024.0 * 1024.0),
                    name: tag.name,
                    capabilities: caps,
                }
            })
            .collect();

        OllamaSnapshot {
            reachable,
            running,
            available,
        }
    }

    fn fetch_capabilities(&self, model_name: &str) -> Vec<String> {
        self.http
            .post(format!("{OLLAMA_BASE_URL}/api/show"))
            .json(&serde_json::json!({ "model": model_name }))
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json::<ShowResponse>())
            .map(|res| res.capabilities)
            .unwrap_or_default()
    }

    pub fn unload_model(&self, model_name: &str) -> Result<(), String> {
        self.http
            .post(format!("{OLLAMA_BASE_URL}/api/generate"))
            .json(&serde_json::json!({
                "model": model_name,
                "keep_alive": 0
            }))
            .send()
            .and_then(|r| r.error_for_status())
            .map(|_| ())
            .map_err(|e| format!("failed to unload {model_name}: {e}"))
    }
}