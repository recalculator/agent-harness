//! Ollama client (https://docs.ollama.com/api). Local only; one shared server
//! and model for all projects. The `LlmProvider` trait lets tests substitute a
//! scripted fake model.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMsg {
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// Base64 images for vision-capable models (Ollama `images`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<String>>,
}

impl ChatMsg {
    pub fn new(role: &str, content: impl Into<String>) -> Self {
        ChatMsg { role: role.into(), content: content.into(), tool_calls: None, tool_name: None, images: None }
    }
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMsg>,
    pub tools: Vec<Value>,
    pub num_ctx: u32,
    pub num_predict: u32,
    pub think: bool,
    pub keep_alive: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Metrics {
    pub total_ms: Option<f64>,
    pub load_ms: Option<f64>,
    pub prompt_tokens: Option<i64>,
    pub prompt_ms: Option<f64>,
    pub output_tokens: Option<i64>,
    pub output_ms: Option<f64>,
    pub tokens_per_sec: Option<f64>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ChatResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub metrics: Metrics,
    pub done_reason: Option<String>,
}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait LlmProvider: Send + Sync {
    fn chat<'a>(
        &'a self,
        req: ChatRequest,
        on_delta: &'a mut (dyn FnMut(&str) + Send),
        cancel: CancellationToken,
    ) -> BoxFut<'a, Result<ChatResponse, String>>;
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub name: String,
    pub size_bytes: i64,
    pub parameter_size: Option<String>,
    pub family: Option<String>,
    pub quantization: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ModelDetails {
    pub capabilities: Vec<String>,
    pub context_length: Option<i64>,
}

#[derive(Clone)]
pub struct Ollama {
    pub base: String,
    http: reqwest::Client,
}

fn ns_to_ms(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64()).map(|n| n / 1_000_000.0)
}

pub fn parse_metrics(done: &Value) -> Metrics {
    let output_tokens = done.get("eval_count").and_then(|x| x.as_i64());
    let output_ms = ns_to_ms(done, "eval_duration");
    Metrics {
        total_ms: ns_to_ms(done, "total_duration"),
        load_ms: ns_to_ms(done, "load_duration"),
        prompt_tokens: done.get("prompt_eval_count").and_then(|x| x.as_i64()),
        prompt_ms: ns_to_ms(done, "prompt_eval_duration"),
        output_tokens,
        output_ms,
        tokens_per_sec: match (output_tokens, output_ms) {
            (Some(t), Some(ms)) if ms > 0.0 => Some(t as f64 / (ms / 1000.0)),
            _ => None,
        },
        model: done.get("model").and_then(|m| m.as_str()).map(String::from),
    }
}

pub const INTERRUPTED: &str = "the connection to Ollama closed before the reply finished";
pub const NO_TOOLS: &str = "does not support tools";

/// Turn an Ollama HTTP error body into a message a person can act on.
pub fn http_error(status: u16, body: &str, model: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
        .unwrap_or_else(|| crate::claude::stream::truncate(body.trim(), 300));
    let lower = detail.to_lowercase();
    if status == 404 || (lower.contains("model") && lower.contains("not found")) {
        return format!("the model \"{model}\" is not installed in Ollama. Choose an installed model in Settings, or install it with `ollama pull {model}`.");
    }
    if lower.contains(NO_TOOLS) {
        return format!("the model \"{model}\" {NO_TOOLS}");
    }
    format!("Ollama returned HTTP {status}: {detail}")
}

pub fn parse_tool_calls(msg: &Value) -> Vec<ToolCall> {
    msg.get("tool_calls")
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|c| {
                    let f = c.get("function")?;
                    let name = f.get("name")?.as_str()?.to_string();
                    let mut arguments = f.get("arguments").cloned().unwrap_or(Value::Null);
                    // Some models return arguments as a JSON string.
                    if let Value::String(s) = &arguments {
                        arguments = serde_json::from_str(s).unwrap_or(Value::String(s.clone()));
                    }
                    Some(ToolCall { name, arguments })
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Ollama {
    pub fn new(base: &str) -> Self {
        Ollama {
            base: base.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(3)).build().unwrap(),
        }
    }

    fn unreachable(&self, e: impl std::fmt::Display) -> String {
        format!("Ollama is not reachable at {} ({e}). Open the Ollama app or run `ollama serve`.", self.base)
    }

    pub async fn version(&self) -> Result<String, String> {
        let v: Value = self
            .http
            .get(format!("{}/api/version", self.base))
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .map_err(|e| self.unreachable(e))?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        Ok(v.get("version").and_then(|x| x.as_str()).unwrap_or("?").to_string())
    }

    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, String> {
        let v: Value = self
            .http
            .get(format!("{}/api/tags", self.base))
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .map_err(|e| self.unreachable(e))?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        Ok(v.get("models")
            .and_then(|m| m.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|m| ModelInfo {
                        name: m.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        size_bytes: m.get("size").and_then(|x| x.as_i64()).unwrap_or(0),
                        parameter_size: m.pointer("/details/parameter_size").and_then(|x| x.as_str()).map(String::from),
                        family: m.pointer("/details/family").and_then(|x| x.as_str()).map(String::from),
                        quantization: m.pointer("/details/quantization_level").and_then(|x| x.as_str()).map(String::from),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn show(&self, model: &str) -> Result<ModelDetails, String> {
        let v: Value = self
            .http
            .post(format!("{}/api/show", self.base))
            .json(&json!({ "model": model }))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| self.unreachable(e))?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let caps = v
            .get("capabilities")
            .and_then(|c| c.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let ctx = v.get("model_info").and_then(|mi| mi.as_object()).and_then(|o| {
            o.iter().find(|(k, _)| k.ends_with(".context_length")).and_then(|(_, v)| v.as_i64())
        });
        Ok(ModelDetails { capabilities: caps, context_length: ctx })
    }

    /// Models currently loaded in memory (`/api/ps`).
    pub async fn loaded(&self) -> Result<Vec<Value>, String> {
        let v: Value = self
            .http
            .get(format!("{}/api/ps", self.base))
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .map_err(|e| self.unreachable(e))?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        Ok(v.get("models").and_then(|m| m.as_array()).cloned().unwrap_or_default())
    }
}

impl LlmProvider for Ollama {
    fn chat<'a>(
        &'a self,
        req: ChatRequest,
        on_delta: &'a mut (dyn FnMut(&str) + Send),
        cancel: CancellationToken,
    ) -> BoxFut<'a, Result<ChatResponse, String>> {
        Box::pin(async move {
            let mut body = json!({
                "model": req.model,
                "messages": req.messages,
                "stream": true,
                "think": req.think,
                "keep_alive": req.keep_alive,
                "options": { "num_ctx": req.num_ctx, "num_predict": req.num_predict, "temperature": 0.4 },
            });
            if !req.tools.is_empty() {
                body["tools"] = Value::Array(req.tools.clone());
            }
            let send = self.http.post(format!("{}/api/chat", self.base)).json(&body).send();
            let resp = tokio::select! {
                _ = cancel.cancelled() => return Err("cancelled".into()),
                r = send => r.map_err(|e| self.unreachable(e))?,
            };
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let text = resp.text().await.unwrap_or_default();
                return Err(http_error(status, &text, &req.model));
            }
            let mut stream = resp.bytes_stream();
            let mut buf = crate::claude::stream::LineBuffer::default();
            let mut out = ChatResponse::default();
            let mut handle = |line: &str, out: &mut ChatResponse| -> Result<bool, String> {
                let v: Value = serde_json::from_str(line).map_err(|_| format!("Ollama sent a response Bench could not read (bad Ollama chunk: {})", crate::claude::stream::truncate(line, 120)))?;
                if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                    return Err(format!("Ollama error: {err}"));
                }
                if let Some(msg) = v.get("message") {
                    if let Some(c) = msg.get("content").and_then(|c| c.as_str()) {
                        if !c.is_empty() {
                            out.content.push_str(c);
                            on_delta(c);
                        }
                    }
                    out.tool_calls.extend(parse_tool_calls(msg));
                }
                if v.get("done").and_then(|d| d.as_bool()) == Some(true) {
                    out.metrics = parse_metrics(&v);
                    out.done_reason = v.get("done_reason").and_then(|d| d.as_str()).map(String::from);
                    return Ok(true);
                }
                Ok(false)
            };
            loop {
                let next = tokio::select! {
                    _ = cancel.cancelled() => return Err("cancelled".into()),
                    n = tokio::time::timeout(Duration::from_secs(300), stream.next()) => n,
                };
                match next {
                    Err(_) => return Err("Ollama stopped responding for 5 minutes".into()),
                    Ok(None) => {
                        if let Some(l) = buf.finish() {
                            if handle(&l, &mut out)? {
                                return Ok(out);
                            }
                        }
                        // The body ended without Ollama's final "done" record:
                        // the reply was cut off, so never treat it as complete.
                        return Err(INTERRUPTED.into());
                    }
                    Ok(Some(Err(e))) => return Err(format!("Ollama stream error: {e}")),
                    Ok(Some(Ok(bytes))) => {
                        for l in buf.push(&bytes) {
                            if handle(&l, &mut out)? {
                                return Ok(out);
                            }
                        }
                    }
                }
            }
        })
    }
}

/// Scripted provider for tests: returns queued responses in order and
/// records every request it receives.
#[cfg(test)]
pub struct FakeLlm {
    pub responses: std::sync::Mutex<std::collections::VecDeque<Result<ChatResponse, String>>>,
    pub requests: std::sync::Mutex<Vec<ChatRequest>>,
}

#[cfg(test)]
impl FakeLlm {
    pub fn new(responses: Vec<Result<ChatResponse, String>>) -> Self {
        FakeLlm { responses: std::sync::Mutex::new(responses.into()), requests: Default::default() }
    }
    pub fn text(s: &str) -> Result<ChatResponse, String> {
        Ok(ChatResponse { content: s.into(), ..Default::default() })
    }
    pub fn tool(name: &str, args: Value) -> Result<ChatResponse, String> {
        Ok(ChatResponse { tool_calls: vec![ToolCall { name: name.into(), arguments: args }], ..Default::default() })
    }
}

#[cfg(test)]
impl LlmProvider for FakeLlm {
    fn chat<'a>(
        &'a self,
        req: ChatRequest,
        on_delta: &'a mut (dyn FnMut(&str) + Send),
        _cancel: CancellationToken,
    ) -> BoxFut<'a, Result<ChatResponse, String>> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(req);
            let r = self.responses.lock().unwrap().pop_front().unwrap_or_else(|| FakeLlm::text("(no more scripted responses)"));
            if matches!(&r, Ok(resp) if resp.content == "__PANIC__") {
                panic!("scripted provider panic");
            }
            if let Ok(resp) = &r {
                if !resp.content.is_empty() {
                    on_delta(&resp.content);
                }
            }
            r
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_done_metrics() {
        let v = json!({"done":true,"total_duration":7_601_879_375i64,"load_duration":5_294_659_375i64,"prompt_eval_count":170,"prompt_eval_duration":404_780_000,"eval_count":31,"eval_duration":1_872_661_000i64,"model":"qwen3:8b"});
        let m = parse_metrics(&v);
        assert_eq!(m.prompt_tokens, Some(170));
        assert_eq!(m.output_tokens, Some(31));
        assert!((m.tokens_per_sec.unwrap() - 16.55).abs() < 0.1);
    }

    #[test]
    fn parses_tool_calls_with_string_arguments() {
        let msg = json!({"tool_calls":[{"function":{"name":"update_prd","arguments":"{\"markdown\":\"# x\"}"}},{"function":{"name":"record_decision","arguments":{"text":"t"}}}]});
        let calls = parse_tool_calls(&msg);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].arguments["markdown"], "# x");
        assert_eq!(calls[1].arguments["text"], "t");
    }
}

/// The real HTTP client against a local fake server that writes the response
/// in deliberately awkward fragments.
#[cfg(test)]
mod http_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serve one request: reply with `status`/`body_parts` (each part written
    /// and flushed separately), then close the connection.
    async fn serve_once(status: &'static str, parts: Vec<Vec<u8>>) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 8192];
            // Read headers and the full JSON body so the client is not reset.
            loop {
                let n = s.read(&mut buf).await.unwrap();
                req.extend_from_slice(&buf[..n]);
                if let Some(h) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&req[..h]).to_lowercase();
                    let len = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                    if req.len() >= h + 4 + len { break; }
                }
                if n == 0 { break; }
            }
            s.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            for p in parts {
                s.write_all(&p).await.unwrap();
                s.flush().await.unwrap();
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        });
        format!("http://{addr}")
    }

    fn req() -> ChatRequest {
        ChatRequest { model: "qwen3:8b".into(), messages: vec![ChatMsg::new("user", "Hi")], tools: vec![], num_ctx: 8192, num_predict: 64, think: false, keep_alive: "5m".into() }
    }

    async fn chat(base: &str) -> (Result<ChatResponse, String>, String) {
        let mut seen = String::new();
        let r = {
            let mut on = |d: &str| seen.push_str(d);
            Ollama::new(base).chat(req(), &mut on, CancellationToken::new()).await
        };
        (r, seen)
    }

    #[tokio::test]
    async fn chunks_split_across_reads_including_inside_utf8() {
        let full = "{\"message\":{\"role\":\"assistant\",\"content\":\"Caf\u{e9} \"},\"done\":false}\n{\"message\":{\"role\":\"assistant\",\"content\":\"ready\"},\"done\":false}\n{\"done\":true,\"done_reason\":\"stop\",\"eval_count\":3,\"eval_duration\":1000000}\n".as_bytes().to_vec();
        let e_acute = full.iter().position(|b| *b == 0xC3).unwrap();
        // Split mid-JSON, between the two bytes of "é", and mid-line again.
        let cuts = [7, e_acute + 1, e_acute + 9, full.len() - 20];
        let mut parts = vec![];
        let mut last = 0;
        for c in cuts { parts.push(full[last..c].to_vec()); last = c; }
        parts.push(full[last..].to_vec());
        let base = serve_once("200 OK", parts).await;
        let (r, seen) = chat(&base).await;
        let r = r.unwrap();
        assert_eq!(r.content, "Café ready");
        assert_eq!(seen, "Café ready");
        assert_eq!(r.done_reason.as_deref(), Some("stop"));
        assert_eq!(r.metrics.output_tokens, Some(3));
    }

    #[tokio::test]
    async fn stream_closed_before_done_is_an_error_not_a_reply() {
        let base = serve_once("200 OK", vec![b"{\"message\":{\"content\":\"Half a sen\"},\"done\":false}\n".to_vec()]).await;
        let (r, seen) = chat(&base).await;
        assert_eq!(r.unwrap_err(), INTERRUPTED);
        assert_eq!(seen, "Half a sen", "partial text was still shown while streaming");
    }

    #[tokio::test]
    async fn missing_model_is_explained() {
        let base = serve_once("404 Not Found", vec![br#"{"error":"model 'qwen3.5:9b' not found"}"#.to_vec()]).await;
        let err = chat(&base).await.0.unwrap_err();
        assert!(err.contains("not installed in Ollama") && err.contains("Settings"), "{err}");
    }

    #[tokio::test]
    async fn tools_unsupported_is_detected() {
        let base = serve_once("400 Bad Request", vec![br#"{"error":"registry.ollama.ai/library/gemma2:9b does not support tools"}"#.to_vec()]).await;
        assert!(chat(&base).await.0.unwrap_err().contains(NO_TOOLS));
    }

    #[tokio::test]
    async fn invalid_response_is_an_error() {
        let base = serve_once("200 OK", vec![b"<html>proxy error</html>\n".to_vec()]).await;
        assert!(chat(&base).await.0.unwrap_err().contains("bad Ollama chunk"));
    }

    #[tokio::test]
    async fn error_record_mid_stream_is_reported() {
        let base = serve_once("200 OK", vec![b"{\"message\":{\"content\":\"Hel\"},\"done\":false}\n{\"error\":\"model runner has unexpectedly stopped\"}\n".to_vec()]).await;
        assert!(chat(&base).await.0.unwrap_err().contains("unexpectedly stopped"));
    }

    #[tokio::test]
    async fn ollama_not_running_is_explained() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l); // nothing listens here now
        let err = chat(&format!("http://127.0.0.1:{port}")).await.0.unwrap_err();
        assert!(err.contains("not reachable") && err.contains("ollama serve"), "{err}");
    }
}
