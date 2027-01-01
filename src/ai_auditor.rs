//! Optional AI API Auditor (100% Pure Rust HTTPS via `ureq`)
//!
//! หลักการทำงานแบบ **Fallback-First (Offline-Safe)**:
//! - หากผู้ใช้ **ไม่ได้ใส่ API Key** หรือ **ปิดโหมด AI** ระบบจะไม่ส่งข้อมูลออกเน็ตแม้แต่ไบต์เดียว
//!   และทำงานด้วยเอนจิน Pure Rust 4 ชั้น (L1–L4) ปกติที่ความเร็ว ~2–6 ms
//! - หากผู้ใช้ **ใส่ API Key และเปิดใช้งาน** สามารถกด "ตรวจลึกด้วย AI" (หรือเปิดตรวจอัตโนมัติ)
//!   เพื่อวิเคราะห์ความสละสลวยของภาษาราชการ/ภาษาทั่วไป ความสมเหตุสมผลเชิงเนื้อหา คำผิดบริบท
//!   และความเชื่อมโยงข้ามเอกสาร (Layer 4) โดย **ไม่แย่งหน้าที่คำนวณคณิตศาสตร์จาก Rust Layer 3**
//!
//! รองรับ 4 ค่ายหลัก + โมเดลโลคอล:
//! 1. **Google Gemini** (Interactions API `POST /v1/interactions`, `store: false`, ค่าเริ่มต้น `gemini-helium`)
//! 2. **OpenAI** (`POST /v1/chat/completions`, ค่าเริ่มต้น `gpt-4.1-mini`)
//! 3. **Anthropic Claude** (`POST /v1/messages`, ค่าเริ่มต้น `claude-sonnet-4-20250514`)
//! 4. **Custom / OpenAI-Compatible** (Typhoon Thai LLM, Ollama Local, OpenRouter, DeepSeek ฯลฯ)

use crate::consistency::{
    ConsistencyIssue, IssueCategory, IssueOccurrence, MasterProfile, Severity,
};
use crate::docx_parser::{DocumentBlock, SectionType};
use crate::gov_rules::CrossDocInput;
use crate::spellcheck::{SpellErrorKind, SpellingIssue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const GEMINI_INTERACTIONS_URL: &str = "https://generativelanguage.googleapis.com/v1/interactions";
const OPENAI_CHAT_URL: &str = "https://api.openai.com/v1/chat/completions";
const CLAUDE_MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";
const DEFAULT_CUSTOM_URL: &str = "https://api.opentyphoon.ai/v1/chat/completions";

pub const DEFAULT_GEMINI_MODEL: &str = "gemini-helium";
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-4.1-mini";
pub const DEFAULT_CLAUDE_MODEL: &str = "claude-sonnet-4-20250514";
pub const DEFAULT_CUSTOM_MODEL: &str = "typhoon-v2.1-12b-instruct";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProvider {
    Gemini,
    OpenAi,
    Claude,
    CustomOpenAiCompatible,
}

impl Default for AiProvider {
    fn default() -> Self {
        AiProvider::Gemini
    }
}

impl AiProvider {
    pub fn display_name(self) -> &'static str {
        match self {
            AiProvider::Gemini => "Google Gemini",
            AiProvider::OpenAi => "OpenAI",
            AiProvider::Claude => "Anthropic Claude",
            AiProvider::CustomOpenAiCompatible => "Custom / Typhoon / Ollama",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            AiProvider::Gemini => "Gemini",
            AiProvider::OpenAi => "OpenAI",
            AiProvider::Claude => "Claude",
            AiProvider::CustomOpenAiCompatible => "Custom/Ollama",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            AiProvider::Gemini => DEFAULT_GEMINI_MODEL,
            AiProvider::OpenAi => DEFAULT_OPENAI_MODEL,
            AiProvider::Claude => DEFAULT_CLAUDE_MODEL,
            AiProvider::CustomOpenAiCompatible => DEFAULT_CUSTOM_MODEL,
        }
    }

    pub fn default_endpoint(self) -> &'static str {
        match self {
            AiProvider::Gemini => GEMINI_INTERACTIONS_URL,
            AiProvider::OpenAi => OPENAI_CHAT_URL,
            AiProvider::Claude => CLAUDE_MESSAGES_URL,
            AiProvider::CustomOpenAiCompatible => DEFAULT_CUSTOM_URL,
        }
    }
}

fn default_model_str() -> String {
    DEFAULT_GEMINI_MODEL.to_string()
}

/// ค่าตั้ง AI API ของผู้ใช้ (เก็บใน `ai_config.json` ด้วยสิทธิ์ 0600 เฉพาะเจ้าของเครื่อง)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_run_after_local: bool,
    #[serde(default)]
    pub provider: AiProvider,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_model_str")]
    pub model: String,
    #[serde(default)]
    pub custom_endpoint: String,
    #[serde(default)]
    pub extra_instructions: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_run_after_local: false,
            provider: AiProvider::Gemini,
            api_key: String::new(),
            model: DEFAULT_GEMINI_MODEL.to_string(),
            custom_endpoint: String::new(),
            extra_instructions: String::new(),
        }
    }
}

impl AiConfig {
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let pretty = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, pretty).map_err(|e| e.to_string())?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// ตรวจว่าผู้ใช้ตั้งค่า API พร้อมใช้งานหรือไม่ (หากไม่พร้อม แอปจะทำงานออฟไลน์ Pure Rust ปกติ)
    pub fn is_ready(&self) -> bool {
        if !self.enabled {
            return false;
        }
        if !self.api_key.trim().is_empty() {
            return true;
        }
        // อนุญาตโมเดลโลคอล เช่น Ollama (localhost / 127.0.0.1) โดยไม่ต้องมี API Key
        self.provider == AiProvider::CustomOpenAiCompatible
            && is_local_endpoint(self.effective_endpoint())
    }

    pub fn effective_model(&self) -> &str {
        let m = self.model.trim();
        if m.is_empty() {
            self.provider.default_model()
        } else if self.provider == AiProvider::Gemini && m.eq_ignore_ascii_case("gemini") {
            "gemini-3.5-flash-lite"
        } else {
            m
        }
    }

    pub fn effective_endpoint(&self) -> &str {
        let ep = self.custom_endpoint.trim();
        if ep.is_empty() {
            self.provider.default_endpoint()
        } else {
            ep
        }
    }
}

fn is_local_endpoint(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://localhost")
        || lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://[::1]")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAuditResult {
    pub provider_name: String,
    pub model_used: String,
    pub elapsed_ms: u64,
    pub summary: String,
    pub issues: Vec<ConsistencyIssue>,
    /// คำสะกดผิด/คำตกหล่นที่ AI ตรวจพบ — แยกส่งไปแสดงในแท็บ "คำผิด" โดยตรง
    #[serde(default)]
    pub spelling_issues: Vec<SpellingIssue>,
}

#[derive(Debug, Deserialize)]
struct RawAiPayload {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    issues: Vec<RawAiIssue>,
}

#[derive(Debug, Deserialize)]
struct RawAiIssue {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    original_text: String,
    #[serde(default)]
    suggestion: String,
    #[serde(default)]
    location_hint: String,
}

/// ทดสอบการเชื่อมต่อ AI API (ใช้ในหน้าตั้งค่า)
pub fn test_ai_connection(config: &AiConfig) -> Result<String, String> {
    if config.api_key.trim().is_empty()
        && !(config.provider == AiProvider::CustomOpenAiCompatible
            && is_local_endpoint(config.effective_endpoint()))
    {
        return Err("กรุณาใส่ API Key ก่อนทดสอบ (หรือใช้ Endpoint ของ Ollama บนเครื่อง)".to_string());
    }

    let started = Instant::now();
    let system_prompt = "You are a connectivity check. Reply concisely in Thai with OK.";
    let user_prompt = "ตอบสั้นๆ ว่าพร้อมช่วยตรวจเอกสารแล้ว";

    let raw_text = dispatch_llm_call(config, system_prompt, user_prompt, 20)?;
    let ms = started.elapsed().as_millis();
    let preview: String = raw_text.trim().chars().take(60).collect();
    Ok(format!(
        "เชื่อมต่อ {} ({}) สำเร็จใน {} ms — \"{}\"",
        config.provider.display_name(),
        config.effective_model(),
        ms,
        preview
    ))
}

/// ตรวจลึกเอกสาร 1 ฉบับด้วย AI API (เสริมจากผลตรวจ Pure Rust L1–L3)
pub fn run_ai_single_doc_audit(
    config: &AiConfig,
    file_name: &str,
    blocks: &[DocumentBlock],
    profile: &MasterProfile,
    existing_local_titles: &[String],
) -> Result<AiAuditResult, String> {
    if !config.is_ready() {
        return Err(
            "ยังไม่ได้เปิดใช้งานหรือใส่ AI API Key — ระบบกำลังใช้โหมดออฟไลน์ Pure Rust ปกติ"
                .to_string(),
        );
    }

    let started = Instant::now();
    let system_prompt = build_single_doc_system_prompt(profile, config);
    let user_prompt = build_single_doc_user_prompt(file_name, blocks, existing_local_titles);

    let raw_reply = dispatch_llm_call(config, &system_prompt, &user_prompt, 55)?;
    let parsed = parse_ai_json_response(&raw_reply)?;
    let summary = parsed.summary.clone();
    let (issues, spelling_issues) = convert_ai_payload_to_issues(parsed, blocks);

    Ok(AiAuditResult {
        provider_name: config.provider.display_name().to_string(),
        model_used: config.effective_model().to_string(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        summary,
        issues,
        spelling_issues,
    })
}

fn compact_ai_dedup_key(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn is_ai_spelling_item(item: &RawAiIssue) -> bool {
    let k = item.kind.trim().to_ascii_lowercase();
    if k == "spelling" || k == "typo" || k == "misspelling" {
        return true;
    }
    let t = item.title.trim();
    if t.contains("ชื่อหน่วยงาน")
        || t.contains("Master Profile")
        || t.contains("รหัส")
        || t.contains("ชื่อโครงการ")
        || t.contains("ชื่อบุคคล")
    {
        return false;
    }
    t.contains("คำสะกดผิด")
        || t.contains("คำผิด")
        || t.contains("สะกดผิด")
        || t.contains("พิมพ์ผิด")
        || t.contains("พิมพ์ตก")
        || t.contains("พิมพ์เกิน")
        || t.contains("ตัวสะกด")
}

/// แปลงผลลัพธ์จาก AI พร้อมคัดแยก "คำผิด" ไปแท็บคำผิด และกำจัดรายการซ้ำซ้อนทุกชนิด
fn convert_ai_payload_to_issues(
    parsed: RawAiPayload,
    blocks: &[DocumentBlock],
) -> (Vec<ConsistencyIssue>, Vec<SpellingIssue>) {
    let mut issues = Vec::new();
    let mut spelling_issues = Vec::new();
    let mut seen_cons_quote: HashSet<(usize, String, String)> = HashSet::new();
    let mut seen_cons_title: HashSet<(usize, String, String)> = HashSet::new();
    let mut seen_spelling: HashSet<(usize, String)> = HashSet::new();

    for item in parsed.issues {
        if item.title.trim().is_empty() && item.message.trim().is_empty() {
            continue;
        }
        let sev = parse_severity(&item.severity);
        let orig = item.original_text.trim().to_string();
        let sugg = item.suggestion.trim().to_string();

        // ตรวจสอบข้อเท็จจริงกับข้อความจริงในเอกสาร (กัน AI หลอน หรือฟ้องคำที่จริงๆ สะกดถูกอยู่แล้วเช่น "ลักปรัชญา" ใน "หลักปรัชญา"!)
        let Some((occ, can_replace)) =
            locate_ai_quote_in_blocks(blocks, &orig, &sugg, &item.location_hint)
        else {
            continue;
        };

        // แยก "คำสะกดผิด/คำตกหล่น" ไปแสดงในแท็บ "คำผิด" โดยตรง!
        if is_ai_spelling_item(&item) && can_replace && !occ.original_text.is_empty() {
            let word_key = compact_ai_dedup_key(&occ.original_text);
            if !seen_spelling.insert((occ.block_index, word_key)) {
                continue;
            }
            let fixed_sugg = if sugg.is_empty() {
                Vec::new()
            } else if occ.original_text != orig && occ.original_text.ends_with(&orig) {
                let prefix = &occ.original_text[..occ.original_text.len() - orig.len()];
                vec![format!("{prefix}{sugg}")]
            } else {
                vec![sugg.clone()]
            };
            let reason = if !item.message.trim().is_empty() {
                item.message.trim().to_string()
            } else if !sugg.is_empty() {
                format!("AI ตรวจพบคำสะกดผิด ควรแก้เป็น \"{sugg}\"")
            } else {
                item.title.trim().to_string()
            };
            spelling_issues.push(SpellingIssue {
                id: format!("AI-SPELL-{:03}", spelling_issues.len() + 1),
                kind: SpellErrorKind::AiSpelling,
                word: occ.original_text,
                context_snippet: occ.context_snippet,
                suggestions: fixed_sugg,
                reason,
                block_index: occ.block_index,
                section_type: occ.section_type,
                occurrence_index: occ.occurrence_index,
                source_part: occ.source_part,
            });
            continue;
        }

        // กำจัดรายการซ้ำซ้อนในแท็บ "สอดคล้อง" (เช่น AI ส่งประเด็นเดียวกันบนย่อหน้าเดิมซ้ำ 2–3 ครั้ง)
        let title_str = if item.title.trim().is_empty() {
            "ข้อเสนอแนะจาก AI".to_string()
        } else {
            item.title.trim().to_string()
        };
        let q_key = (
            occ.block_index,
            compact_ai_dedup_key(&occ.original_text),
            compact_ai_dedup_key(&sugg),
        );
        let t_key = (
            occ.block_index,
            compact_ai_dedup_key(&title_str),
            compact_ai_dedup_key(&sugg),
        );
        if (!q_key.1.is_empty() && !seen_cons_quote.insert(q_key))
            || !seen_cons_title.insert(t_key)
        {
            continue;
        }

        let replace_str = if can_replace && !orig.is_empty() {
            if occ.original_text == orig {
                Some(orig)
            } else {
                None
            }
        } else {
            None
        };
        issues.push(ConsistencyIssue {
            id: format!("AI-{:03}", issues.len() + 1),
            category: IssueCategory::AiReview,
            badge_label: IssueCategory::AiReview.badge_label().to_string(),
            severity: sev,
            title: title_str,
            message: item.message.trim().to_string(),
            expected: if sugg.is_empty() { None } else { Some(sugg) },
            replace_target: replace_str,
            similarity_score: None,
            occurrences: vec![occ],
        });
    }

    (issues, spelling_issues)
}

/// ตรวจลึกข้ามเอกสารหลายฉบับในชุดโครงการเดียวกัน (Layer 4 AI Cross-Audit)
pub fn run_ai_cross_doc_audit(
    config: &AiConfig,
    docs: &[CrossDocInput],
    profile: &MasterProfile,
    existing_l4_titles: &[String],
) -> Result<AiAuditResult, String> {
    if !config.is_ready() {
        return Err(
            "ยังไม่ได้เปิดใช้งานหรือใส่ AI API Key — ระบบกำลังใช้โหมดออฟไลน์ Pure Rust ปกติ"
                .to_string(),
        );
    }
    if docs.len() < 2 {
        return Err("ต้องมีเอกสารอย่างน้อย 2 ฉบับขึ้นไปในชุด L4 ก่อนตรวจข้ามเอกสารด้วย AI".to_string());
    }

    let started = Instant::now();
    let system_prompt = build_cross_doc_system_prompt(profile, config);
    let user_prompt = build_cross_doc_user_prompt(docs, existing_l4_titles);

    let raw_reply = dispatch_llm_call(config, &system_prompt, &user_prompt, 65)?;
    let parsed = parse_ai_json_response(&raw_reply)?;

    let mut issues = Vec::new();
    for (idx, item) in parsed.issues.into_iter().enumerate() {
        if item.title.trim().is_empty() && item.message.trim().is_empty() {
            continue;
        }
        let loc_hint = if item.location_hint.trim().is_empty() {
            "ชุดเอกสาร L4".to_string()
        } else {
            item.location_hint.trim().to_string()
        };
        let orig = item.original_text.trim().to_string();
        let sugg = item.suggestion.trim().to_string();
        issues.push(ConsistencyIssue {
            id: format!("AI-L4-{:03}", idx + 1),
            category: IssueCategory::AiReview,
            badge_label: "AI ข้ามเอกสาร".to_string(),
            severity: parse_severity(&item.severity),
            title: item.title.trim().to_string(),
            message: item.message.trim().to_string(),
            expected: if sugg.is_empty() { None } else { Some(sugg) },
            replace_target: None,
            similarity_score: None,
            occurrences: vec![IssueOccurrence {
                block_index: 0,
                section_type: SectionType::Body,
                matched_value: if orig.is_empty() {
                    loc_hint.clone()
                } else {
                    orig.clone()
                },
                original_text: orig,
                occurrence_index: 1,
                context_snippet: loc_hint.clone(),
                source_part: format!("file:{loc_hint}"),
            }],
        });
    }

    Ok(AiAuditResult {
        provider_name: config.provider.display_name().to_string(),
        model_used: config.effective_model().to_string(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        summary: parsed.summary,
        issues,
        spelling_issues: Vec::new(),
    })
}

// ============================================================================
// HTTP Dispatch (100% Pure Rust via ureq 3 — Zero Subprocesses)
// ============================================================================

fn dispatch_llm_call(
    config: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                // สำคัญมากสำหรับ Windows SChannel: ต้องใช้ PlatformVerifier (คลัง CA ของ Windows/macOS โดยตรง)
                // ห้ามใช้ค่าเริ่มต้น RootCerts::WebPki ซึ่งทำให้ Windows SChannel ฟ้อง
                // "unable to find any user-specified roots in the final cert chain"
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent();

    match config.provider {
        AiProvider::Gemini => call_gemini_interactions(&agent, config, system_prompt, user_prompt),
        AiProvider::OpenAi | AiProvider::CustomOpenAiCompatible => {
            call_openai_compatible(&agent, config, system_prompt, user_prompt)
        }
        AiProvider::Claude => call_anthropic_claude(&agent, config, system_prompt, user_prompt),
    }
}

/// สร้าง Request JSON สำหรับ Google Gemini Interactions API (`POST /v1/interactions`)
fn build_gemini_interactions_body(
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Value {
    json!({
        "model": model,
        "system_instruction": system_prompt,
        "input": user_prompt,
        "store": false
    })
}

fn call_gemini_interactions(
    agent: &ureq::Agent,
    config: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = config.effective_endpoint();
    let body = build_gemini_interactions_body(config.effective_model(), system_prompt, user_prompt);

    let mut resp = agent
        .post(url)
        .header("x-goog-api-key", config.api_key.trim())
        .header("Content-Type", "application/json")
        .header("Api-Revision", "2026-05-20")
        .send_json(&body)
        .map_err(|e| format!("เชื่อมต่อ Gemini API ไม่สำเร็จ: {e}"))?;

    let status = resp.status().as_u16();
    let raw_body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("อ่านผลลัพธ์จาก Gemini ไม่สำเร็จ: {e}"))?;

    if !(200..300).contains(&status) {
        return Err(format_http_error("Gemini", status, &raw_body));
    }

    let val: Value = serde_json::from_str(&raw_body)
        .map_err(|e| format!("ผลลัพธ์ JSON จาก Gemini ไม่ถูกต้อง: {e}"))?;
    extract_gemini_text(&val)
        .ok_or_else(|| "Gemini ตอบกลับสำเร็จแต่ไม่พบข้อความผลตรวจใน response".to_string())
}

fn extract_gemini_text(val: &Value) -> Option<String> {
    // 1. รูปแบบมาตรฐาน Interactions API: steps[].type == "model_output" -> content[].text
    if let Some(steps) = val.get("steps").and_then(|s| s.as_array()) {
        let mut parts = Vec::new();
        for step in steps {
            if step.get("type").and_then(|t| t.as_str()) == Some("model_output") {
                if let Some(contents) = step.get("content").and_then(|c| c.as_array()) {
                    for item in contents {
                        if let Some(txt) = item.get("text").and_then(|t| t.as_str()) {
                            if !txt.trim().is_empty() {
                                parts.push(txt.to_string());
                            }
                        }
                    }
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    // 2. Fallback: outputs[] (บาง revision ของ Interactions)
    if let Some(outputs) = val.get("outputs").and_then(|o| o.as_array()) {
        let mut parts = Vec::new();
        for out in outputs {
            if let Some(txt) = out.get("text").and_then(|t| t.as_str()) {
                if !txt.trim().is_empty() {
                    parts.push(txt.to_string());
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    // 3. Fallback: candidates[0].content.parts[].text (เผื่อผู้ใช้ชี้ไปยัง Proxy เดิม)
    if let Some(cands) = val.get("candidates").and_then(|c| c.as_array()) {
        let mut parts = Vec::new();
        if let Some(first) = cands.first() {
            if let Some(arr) = first
                .get("content")
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.as_array())
            {
                for p in arr {
                    if let Some(txt) = p.get("text").and_then(|t| t.as_str()) {
                        if !txt.trim().is_empty() {
                            parts.push(txt.to_string());
                        }
                    }
                }
            }
        }
        if !parts.is_empty() {
            return Some(parts.join("\n"));
        }
    }
    None
}

fn call_openai_compatible(
    agent: &ureq::Agent,
    config: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = config.effective_endpoint();
    let body = json!({
        "model": config.effective_model(),
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ],
        "temperature": 0.2
    });

    let mut req = agent
        .post(url)
        .header("Content-Type", "application/json");
    if !config.api_key.trim().is_empty() {
        req = req.header("Authorization", &format!("Bearer {}", config.api_key.trim()));
    }

    let mut resp = req
        .send_json(&body)
        .map_err(|e| format!("เชื่อมต่อ {} ไม่สำเร็จ: {e}", config.provider.display_name()))?;

    let status = resp.status().as_u16();
    let raw_body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("อ่านผลลัพธ์ไม่สำเร็จ: {e}"))?;

    if !(200..300).contains(&status) {
        return Err(format_http_error(config.provider.short_label(), status, &raw_body));
    }

    let val: Value = serde_json::from_str(&raw_body)
        .map_err(|e| format!("ผลลัพธ์ JSON ไม่ถูกต้อง: {e}"))?;
    extract_openai_text(&val)
        .ok_or_else(|| "API ตอบกลับสำเร็จแต่ไม่พบข้อความใน choices[0].message.content".to_string())
}

fn extract_openai_text(val: &Value) -> Option<String> {
    val.get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?
        .as_str()
        .map(|s| s.to_string())
}

fn call_anthropic_claude(
    agent: &ureq::Agent,
    config: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = config.effective_endpoint();
    let body = json!({
        "model": config.effective_model(),
        "max_tokens": 4096,
        "system": system_prompt,
        "messages": [
            { "role": "user", "content": user_prompt }
        ]
    });

    let mut resp = agent
        .post(url)
        .header("x-api-key", config.api_key.trim())
        .header("anthropic-version", "2023-06-01")
        .header("Content-Type", "application/json")
        .send_json(&body)
        .map_err(|e| format!("เชื่อมต่อ Claude API ไม่สำเร็จ: {e}"))?;

    let status = resp.status().as_u16();
    let raw_body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("อ่านผลลัพธ์จาก Claude ไม่สำเร็จ: {e}"))?;

    if !(200..300).contains(&status) {
        return Err(format_http_error("Claude", status, &raw_body));
    }

    let val: Value = serde_json::from_str(&raw_body)
        .map_err(|e| format!("ผลลัพธ์ JSON จาก Claude ไม่ถูกต้อง: {e}"))?;
    extract_claude_text(&val)
        .ok_or_else(|| "Claude ตอบกลับสำเร็จแต่ไม่พบข้อความใน content".to_string())
}

fn extract_claude_text(val: &Value) -> Option<String> {
    let arr = val.get("content")?.as_array()?;
    let mut out = Vec::new();
    for item in arr {
        if let Some(txt) = item.get("text").and_then(|t| t.as_str()) {
            if !txt.trim().is_empty() {
                out.push(txt.to_string());
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out.join("\n"))
    }
}

fn format_http_error(provider: &str, status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message").and_then(|m| m.as_str()))
                .or_else(|| v.get("message").and_then(|m| m.as_str()))
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| body.chars().take(140).collect());

    match status {
        401 | 403 => format!("{provider} ปฏิเสธสิทธิ์ (HTTP {status}): โปรดตรวจสอบ API Key — {detail}"),
        404 => format!("{provider} ไม่พบโมเดลหรือ Endpoint (HTTP 404): โปรดเช็กชื่อโมเดล — {detail}"),
        429 => format!("{provider} ใช้งานเกินโควตา/Rate Limit (HTTP 429): รอสักครู่แล้วลองใหม่"),
        _ => format!("{provider} เกิดข้อผิดพลาด HTTP {status}: {detail}"),
    }
}

// ============================================================================
// Prompt Builders & JSON Extractor
// ============================================================================

fn build_profile_context(profile: &MasterProfile) -> String {
    use crate::consistency::AuditMode;

    let mut lines = Vec::new();
    match profile.effective_audit_mode() {
        AuditMode::General => {
            lines.push("โหมดตรวจ: เอกสารทั่วไป (ไม่ยึดติด Master Profile ของหน่วยงานราชการใด — ใช้หลักเสียงข้างมากภายในเอกสารฉบับนี้เป็นหลัก)".to_string());
            return lines.join("\n");
        }
        AuditMode::ExternalMajority => {
            lines.push("โหมดตรวจ: เอกสารของหน่วยงานอื่น (ระบบเสียงข้างมาก / Majority-Vote Consensus + ระเบียบราชการ/สกร.ทั่วไป)".to_string());
            lines.push("กฎสำคัญของโหมดนี้: ห้ามบังคับเปลี่ยนชื่อหน่วยงาน รหัส ศธ หรือชื่อบุคลากรให้เป็นของหน่วยงานอื่น — ให้ยึดคำ/ชื่อหน่วยงาน/รหัส/ชื่อบุคคลที่ใช้เป็นส่วนใหญ่ (เสียงข้างมาก) ในเอกสารฉบับนี้เป็นค่าที่ถูกต้อง และแจ้งเฉพาะจุดที่สะกดต่างจากพวก พร้อมตรวจคำผิดและคำตกค้าง กศน.→สกร. ตามปกติ".to_string());
            return lines.join("\n");
        }
        AuditMode::AgencyMaster => {}
    }

    lines.push("โหมดตรวจ: เอกสารหน่วยงานของฉัน (อิง Master Profile เต็มรูปแบบ + ราชการไทย / สกร. 4 ชั้น อ้างอิงระเบียบงานสารบรรณ พ.ศ. 2526 และฉบับที่ 4 พ.ศ. 2564, ระเบียบการคลังฯ 2562, พ.ร.บ.จัดซื้อจัดจ้าง 2560, ระเบียบเดินทางไปราชการ 2550, ระเบียบฝึกอบรม 2549, พ.ร.บ.ส่งเสริมการเรียนรู้ 2566)".to_string());
    lines.push("กฎสำคัญของโหมดนี้: ยึดข้อมูล Master Profile ด้านล่างเป็นเกณฑ์ถูกต้องหลักเสมอ หากพบชื่อหน่วยงาน รหัส ศธ ผู้บริหาร บุคลากร หรือปีงบประมาณไม่ตรงกับ Master Profile ให้แจ้งเตือนแก้ไขตาม Master Profile".to_string());
    if let Some(org) = &profile.official_organization {
        lines.push(format!("หน่วยงานหลักใน Master Profile: {org}"));
    }
    if let Some(code) = &profile.agency_code {
        if !code.trim().is_empty() {
            lines.push(format!("รหัส ศธ ประจำหน่วยงานหลัก: {code}"));
        }
    }
    if let Some(fy) = profile.current_fiscal_year {
        lines.push(format!("ปีงบประมาณปัจจุบัน: {fy}"));
    }
    if !profile.executives.is_empty() {
        let execs: Vec<String> = profile
            .executives
            .iter()
            .map(|e| format!("{} ({})", e.full_name, e.title))
            .collect();
        lines.push(format!("ผู้บริหารปัจจุบัน: {}", execs.join(", ")));
    }
    if !profile.staff_members.is_empty() {
        let staff: Vec<String> = profile
            .staff_members
            .iter()
            .take(20)
            .map(|s| format!("[{}] {} {}", s.role_group, s.full_name, s.position))
            .collect();
        lines.push(format!("ทำเนียบบุคลากร: {}", staff.join("; ")));
    }
    lines.join("\n")
}

fn build_single_doc_system_prompt(profile: &MasterProfile, config: &AiConfig) -> String {
    let ctx = build_profile_context(profile);
    let rule2 = if profile.effective_audit_mode().uses_master_profile() {
        "2. ยึดข้อมูล Master Profile ของหน่วยงานเป็นเกณฑ์หลัก (ชื่อหน่วยงาน รหัส ศธ ผู้บริหาร บุคลากร ปีงบประมาณ) และตรวจความสอดคล้องของข้อมูลภายในเอกสาร"
    } else {
        "2. ใช้หลักเสียงข้างมากภายในเอกสาร (Majority-Vote Consensus): คำ/ชื่อเฉพาะ/ชื่อหน่วยงาน/รหัสหนังสือใดที่ถูกใช้ซ้ำเป็นส่วนใหญ่ให้ถือว่าน่าจะถูก และแจ้งเฉพาะจุดที่สะกดต่างจากพวก"
    };
    let extra = if config.extra_instructions.trim().is_empty() {
        String::new()
    } else {
        format!("\nคำสั่งเพิ่มเติมจากผู้ใช้: {}", config.extra_instructions.trim())
    };
    format!(
        r#"คุณคือผู้เชี่ยวชาญตรวจทานเอกสารภาษาไทยระดับมืออาชีพ (เสริมระบบ Local Rust Engine)
{ctx}{extra}

หน้าที่ของคุณ:
1. ตรวจคำสะกดผิดตามบริบท คำพิมพ์ตกอักษร (เช่น "ลักปรัชญา"→"หลักปรัชญา", "ปลูปผัก"→"ปลูกผัก", "ส่งเสริมกรเรียนรู้"→"ส่งเสริมการเรียนรู้") และคำที่ใช้ผิดความหมาย
{rule2}
3. ตรวจความสละสลวย โครงสร้างประโยค และความสอดคล้องเชิงเนื้อหา
4. กฎความแม่นยำเด็ดขาด: ห้ามเดา ห้ามคำนวณเลขซ้ำ Local ห้ามฟ้องคำที่สะกดถูกต้องอยู่แล้ว และห้ามฟ้องแค่เว้นวรรคต่างกัน
5. ช่อง "original_text" ต้องคัดลอกข้อความตรงตัวจากเอกสาร (6–40 ตัวอักษร) — หากคำผิดเกิดจากตัวอักษรหน้าตกหล่น (เช่น "ลักปรัชญา") ต้องติดคำหน้ามาด้วย 1–2 คำ (เช่น "ของลักปรัชญา") เพื่อไม่ให้ค้นหาไปตรงกับคำถูก "หลักปรัชญา"
6. คัดเฉพาะจุดที่ผิดจริงชัดเจน ไม่ซ้ำซ้อน (1 จุดผิดรายงานเพียง 1 รายการ) สูงสุด 12 รายการ (หากเอกสารเรียบร้อยให้คืน "issues": [])
7. สำคัญ: แยกประเภทช่อง "kind" ให้ชัดเจน: ใช้ "spelling" สำหรับคำสะกดผิด/พิมพ์ตก/พิมพ์เกิน/สระวรรณยุกต์ผิด, ใช้ "consistency" สำหรับข้อมูลขัดแย้ง/ชื่อหน่วยงาน/Master Profile, และใช้ "style" สำหรับสำนวนภาษา

ตอบกลับเป็น JSON ล้วนเท่านั้น (ไม่ต้องมีคำอธิบายนอก JSON):
{{
  "summary": "สรุปภาพรวมสั้นๆ 1 ประโยค",
  "issues": [
    {{
      "kind": "spelling" | "consistency" | "style",
      "severity": "error" | "warning" | "info",
      "title": "หัวข้อสั้นชัดเจน",
      "message": "คำอธิบายเหตุผลและแนวทางปรับปรุง",
      "original_text": "วลีที่ผิดจริงคัดลอกตรงตัวจากเอกสารพร้อมคำหน้า 1 คำหากตกอักษรหน้า",
      "suggestion": "ข้อความที่แนะนำให้แก้เป็น",
      "location_hint": "ตำแหน่งสั้นๆ เช่น หน้า #9 หรือ เนื้อหา #17"
    }}
  ]
}}"#
    )
}

fn build_single_doc_user_prompt(
    file_name: &str,
    blocks: &[DocumentBlock],
    existing_local_titles: &[String],
) -> String {
    let mut doc_text = String::new();
    let max_chars = 16_000usize;
    let mut used = 0usize;

    for b in blocks {
        let line = format!("[#{} {}] {}\n", b.index + 1, b.section_type.thai_label(), b.text);
        let len = line.chars().count();
        if used + len > max_chars {
            doc_text.push_str("\n... (ตัดทอนข้อความส่วนท้ายเนื่องจากเอกสารยาว) ...\n");
            break;
        }
        doc_text.push_str(&line);
        used += len;
    }

    let local_note = if existing_local_titles.is_empty() {
        "ไม่มี".to_string()
    } else {
        existing_local_titles
            .iter()
            .take(15)
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ")
    };

    format!(
        "ชื่อเอกสาร: {file_name}\nประเด็นที่ระบบ Local ตรวจพบแล้ว (ห้ามแจ้งซ้ำ): {local_note}\n\n--- เนื้อหาเอกสาร ---\n{doc_text}"
    )
}

fn build_cross_doc_system_prompt(profile: &MasterProfile, config: &AiConfig) -> String {
    let ctx = build_profile_context(profile);
    let extra = if config.extra_instructions.trim().is_empty() {
        String::new()
    } else {
        format!("\nคำสั่งเพิ่มเติมจากผู้ใช้: {}", config.extra_instructions.trim())
    };
    format!(
        r#"คุณคือผู้ตรวจสอบชุดเอกสารหลายฉบับในโครงการเดียวกัน (Layer 4 Cross-Document Auditor)
{ctx}{extra}

หน้าที่ของคุณ:
1. เปรียบเทียบข้อมูลข้ามเอกสารทั้งหมดในชุดนี้ เช่น ชื่อโครงการ วัตถุประสงค์ สถานที่ วันที่ดำเนินการ ขอบเขตงาน รายชื่อผู้รับผิดชอบ/กรรมการ/ผู้เบิก และยอดค่าใช้จ่าย
2. แจ้งเฉพาะความขัดแย้งหรือจุดไม่สอดคล้องที่พบจริงข้ามเอกสาร (ห้ามแจ้งซ้ำกับสิ่งที่ Local L4 จับไปแล้ว) สูงสุด 8 รายการ

ตอบกลับเป็น JSON ล้วนเท่านั้น:
{{
  "summary": "สรุปภาพรวมความสอดคล้องของชุดเอกสาร 1 ประโยค",
  "issues": [
    {{
      "severity": "error" | "warning" | "info",
      "title": "หัวข้อจุดขัดแย้งข้ามเอกสาร",
      "message": "ระบุชื่อไฟล์ที่ขัดแย้งกันและรายละเอียด",
      "original_text": "ข้อมูลที่ขัดแย้ง",
      "suggestion": "แนวทางแก้ไขให้ตรงกันทุกฉบับ",
      "location_hint": "ชื่อไฟล์ที่เกี่ยวข้อง"
    }}
  ]
}}"#
    )
}

fn build_cross_doc_user_prompt(docs: &[CrossDocInput], existing_l4_titles: &[String]) -> String {
    let per_doc_limit = (18_000usize / docs.len().max(1)).clamp(1_200, 5_000);
    let mut out = String::new();
    let local_note = if existing_l4_titles.is_empty() {
        "ไม่มี".to_string()
    } else {
        existing_l4_titles
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ")
    };
    out.push_str(&format!(
        "ประเด็นที่ Local Layer 4 พบแล้ว (ห้ามแจ้งซ้ำ): {local_note}\n\n"
    ));

    for (i, d) in docs.iter().enumerate() {
        out.push_str(&format!("=== เอกสารที่ {}: {} ===\n", i + 1, d.file_name));
        let mut used = 0usize;
        for b in &d.blocks {
            let line = format!("{}\n", b.text);
            let len = line.chars().count();
            if used + len > per_doc_limit {
                out.push_str("... (ย่อส่วนท้าย) ...\n");
                break;
            }
            out.push_str(&line);
            used += len;
        }
        out.push('\n');
    }
    out
}

fn parse_ai_json_response(raw: &str) -> Result<RawAiPayload, String> {
    let trimmed = raw.trim();
    if let Ok(parsed) = serde_json::from_str::<RawAiPayload>(trimmed) {
        return Ok(parsed);
    }

    // ตัด Markdown code fence ```json ... ```
    if let Some(start_fence) = trimmed.find("```") {
        let after = &trimmed[start_fence + 3..];
        let after_lang = after
            .strip_prefix("json")
            .or_else(|| after.strip_prefix("JSON"))
            .unwrap_or(after);
        if let Some(end_fence) = after_lang.rfind("```") {
            let inner = after_lang[..end_fence].trim();
            if let Ok(parsed) = serde_json::from_str::<RawAiPayload>(inner) {
                return Ok(parsed);
            }
        }
    }

    // หา JSON Object ก้อนนอกสุด { ... }
    if let (Some(l), Some(r)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if r > l {
            let slice = &trimmed[l..=r];
            if let Ok(parsed) = serde_json::from_str::<RawAiPayload>(slice) {
                return Ok(parsed);
            }
        }
    }

    Err("AI ตอบกลับไม่ตรงรูปแบบ JSON ที่กำหนด (ลองกดตรวจด้วย AI ใหม่อีกครั้ง)".to_string())
}

fn parse_severity(s: &str) -> Severity {
    match s.trim().to_ascii_lowercase().as_str() {
        "error" | "high" | "critical" => Severity::Error,
        "info" | "low" => Severity::Info,
        _ => Severity::Warning,
    }
}

/// ตรวจยืนยันข้อความที่ AI รายงานกับเนื้อหาจริงในเอกสาร:
/// 1. กัน AI หลอน (หากไม่มีข้อความนั้นจริงในเอกสาร -> คืน None เพื่อตัดทิ้ง!)
/// 2. กันการทับซ้อนกับคำถูกที่เป็น Superstring (เช่น AI แจ้ง "ลักปรัชญา" แต่ในบรรทัดนั้นเขียน "หลักปรัชญา" ถูกต้องแล้ว -> ข้าม!)
/// 3. หากคำผิดเป็น Substring ของคำถูก (เช่น "ลักปรัชญา" ใน "หลักปรัชญา") จะขยายคำหน้าเพิ่ม 1 คำอัตโนมัติ (เช่น "ของลักปรัชญา")
///    เพื่อให้ Preview/Word กระโดดไฮไลต์ตรงจุดผิดเป๊ะ 100% ไม่หลงไปไฮไลต์คำถูกในหน้าอื่น!
/// ดึงเลขตำแหน่ง 1-based จาก location_hint เช่น "เนื้อหา #17" หรือ "หน้า #9" เพื่อจัดลำดับการค้นหาให้ตรงจุดที่สุด
fn parse_hint_block_number(location_hint: &str) -> Option<usize> {
    let hash_pos = location_hint.find('#')?;
    let digits: String = location_hint[hash_pos + 1..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<usize>().ok().filter(|&n| n >= 1)
}

fn locate_ai_quote_in_blocks(
    blocks: &[DocumentBlock],
    quote: &str,
    suggestion: &str,
    location_hint: &str,
) -> Option<(IssueOccurrence, bool)> {
    if !quote.is_empty() {
        let is_superstring_trap =
            !suggestion.is_empty() && suggestion != quote && suggestion.contains(quote);
        let (sugg_prefix, sugg_suffix) = if is_superstring_trap {
            let mut sp = suggestion.splitn(2, quote);
            (sp.next().unwrap_or(""), sp.next().unwrap_or(""))
        } else {
            ("", "")
        };

        // จัดลำดับให้ตรวจบล็อกที่ตรงกับ location_hint (เช่น #17) ก่อน เพื่อไม่ให้ไปชนคำเดียวกันในย่อหน้าอื่น
        let hint_num = parse_hint_block_number(location_hint);
        let mut order: Vec<usize> = Vec::with_capacity(blocks.len());
        if let Some(hn) = hint_num {
            for (idx, b) in blocks.iter().enumerate() {
                if b.index + 1 == hn || b.source_part == format!("pdf:{hn}") {
                    order.push(idx);
                }
            }
        }
        for idx in 0..blocks.len() {
            if !order.contains(&idx) {
                order.push(idx);
            }
        }

        for idx in order {
            let b = &blocks[idx];
            let mut search_from = 0usize;
            while let Some(rel) = b.text[search_from..].find(quote) {
                let pos = search_from + rel;
                let end = pos + quote.len();
                search_from = end;

                // ถ้าตรงจุดนี้จริงๆ แล้วเป็นคำถูกอยู่แล้ว (เช่น มี "ห" นำหน้า "ลักปรัชญา" เป็น "หลักปรัชญา") -> ข้าม!
                if is_superstring_trap {
                    let has_prefix = sugg_prefix.is_empty() || b.text[..pos].ends_with(sugg_prefix);
                    let has_suffix = sugg_suffix.is_empty() || b.text[end..].starts_with(sugg_suffix);
                    if has_prefix && has_suffix {
                        continue;
                    }
                }

                // ขยายบริบทคำนำหน้าเฉพาะเมื่อคำผิดเป็น Substring ที่มีคำนำหน้าหายไป (เช่น "ลักปรัชญา" ใน "หลักปรัชญา")
                // และพบคำถูกตัวเต็มปรากฏอยู่ในเอกสารด้วย เพื่อไม่ให้ Preview/Word ไปไฮไลต์คำถูกในหน้าอื่น!
                let correct_also_in_doc = is_superstring_trap
                    && !sugg_prefix.is_empty()
                    && blocks.iter().any(|ob| ob.text.contains(suggestion));
                let jump_needle = if correct_also_in_doc || (is_superstring_trap && !sugg_prefix.is_empty()) {
                    let anchor_start = b.text[..pos]
                        .char_indices()
                        .rev()
                        .nth(5)
                        .map(|(i, _)| i)
                        .unwrap_or(0);
                    b.text[anchor_start..end].trim().to_string()
                } else {
                    quote.to_string()
                };

                // คำนวณลำดับการปรากฏที่แท้จริงของ `jump_needle` ตั้งแต่ต้นเอกสาร
                let mut occ_idx = 0usize;
                for prev in blocks {
                    if prev.index < b.index {
                        occ_idx += prev.text.matches(&jump_needle).count();
                    } else if prev.index == b.index {
                        occ_idx += prev.text[..pos].matches(&jump_needle).count() + 1;
                        break;
                    }
                }

                let snippet = snippet_around_chars(&b.text, pos, end, 28);
                return Some((
                    IssueOccurrence {
                        block_index: b.index,
                        section_type: b.section_type,
                        matched_value: quote.to_string(),
                        original_text: jump_needle,
                        occurrence_index: occ_idx.max(1),
                        context_snippet: snippet,
                        source_part: b.source_part.clone(),
                    },
                    true,
                ));
            }
        }
        // AI ระบุ original_text แต่ไม่พบในเอกสารจริง (หรือทุกจุดสะกดถูกหมดแล้ว!) -> ตัดทิ้งเพื่อไม่ให้แจ้งเตือนผิดพลาด!
        return None;
    }

    let hint = if location_hint.trim().is_empty() {
        "ภาพรวมเอกสาร".to_string()
    } else {
        location_hint.trim().to_string()
    };
    Some((
        IssueOccurrence {
            block_index: 0,
            section_type: SectionType::Body,
            matched_value: hint.clone(),
            original_text: String::new(),
            occurrence_index: 1,
            context_snippet: hint,
            source_part: String::new(),
        },
        false,
    ))
}

fn snippet_around_chars(text: &str, start: usize, end: usize, radius: usize) -> String {
    let mut s = start.min(text.len());
    while s > 0 && !text.is_char_boundary(s) {
        s -= 1;
    }
    let mut e = end.min(text.len());
    while e > s && !text.is_char_boundary(e) {
        e -= 1;
    }
    let sb = text[..s]
        .char_indices()
        .rev()
        .nth(radius)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let eb = text[e..]
        .char_indices()
        .nth(radius)
        .map(|(o, _)| e + o)
        .unwrap_or(text.len());
    let mut res = String::new();
    if sb > 0 {
        res.push('…');
    }
    res.push_str(text[sb..eb].trim());
    if eb < text.len() {
        res.push('…');
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_config_falls_back_cleanly_when_no_key_or_disabled() {
        let def = AiConfig::default();
        assert!(!def.is_ready());

        let enabled_no_key = AiConfig {
            enabled: true,
            provider: AiProvider::Gemini,
            api_key: "   ".to_string(),
            ..Default::default()
        };
        assert!(!enabled_no_key.is_ready());

        let local_ollama = AiConfig {
            enabled: true,
            provider: AiProvider::CustomOpenAiCompatible,
            api_key: String::new(),
            custom_endpoint: "http://localhost:11434/v1/chat/completions".to_string(),
            model: "qwen2.5:14b".to_string(),
            ..Default::default()
        };
        assert!(local_ollama.is_ready());
    }

    #[test]
    fn builds_gemini_interactions_body_without_deprecated_sampling_params() {
        let body = build_gemini_interactions_body("gemini-helium", "SYS", "USR");
        assert_eq!(body["model"], "gemini-helium");
        assert_eq!(body["store"], false);
        assert_eq!(body["system_instruction"], "SYS");
        assert_eq!(body["input"], "USR");
        assert!(body.get("temperature").is_none());
        assert!(body.get("top_p").is_none());
        assert!(body.get("top_k").is_none());
    }

    #[test]
    fn extracts_text_from_gemini_openai_and_claude_responses() {
        let gemini_resp = json!({
            "id": "int_1",
            "steps": [
                { "type": "thought", "content": [{ "type": "text", "text": "thinking..." }] },
                { "type": "model_output", "content": [{ "type": "text", "text": "{\"summary\":\"ดี\",\"issues\":[]}" }] }
            ]
        });
        assert_eq!(
            extract_gemini_text(&gemini_resp).as_deref(),
            Some("{\"summary\":\"ดี\",\"issues\":[]}")
        );

        let openai_resp = json!({
            "choices": [{ "message": { "content": "{\"summary\":\"ok\",\"issues\":[]}" } }]
        });
        assert_eq!(
            extract_openai_text(&openai_resp).as_deref(),
            Some("{\"summary\":\"ok\",\"issues\":[]}")
        );

        let claude_resp = json!({
            "content": [{ "type": "text", "text": "{\"summary\":\"ok\",\"issues\":[]}" }]
        });
        assert_eq!(
            extract_claude_text(&claude_resp).as_deref(),
            Some("{\"summary\":\"ok\",\"issues\":[]}")
        );
    }

    #[test]
    fn parses_fenced_json_and_maps_quote_to_block_for_jump_replace() {
        let raw = "ผลวิเคราะห์:\n```json\n{\"summary\":\"พบ 1 จุด\",\"issues\":[{\"severity\":\"warning\",\"title\":\"ใช้คำไม่เป็นทางการ\",\"message\":\"ควรเปลี่ยนเป็นคำทางการ\",\"original_text\":\"ไปดูงานกัน\",\"suggestion\":\"เดินทางไปศึกษาดูงาน\",\"location_hint\":\"ย่อหน้า 2\"}]}\n```";
        let parsed = parse_ai_json_response(raw).expect("parse fenced JSON");
        assert_eq!(parsed.issues.len(), 1);

        let blocks = vec![
            DocumentBlock {
                index: 0,
                section_type: SectionType::Body,
                text: "บันทึกข้อความ".to_string(),
                source_part: "word/document.xml".to_string(),
            },
            DocumentBlock {
                index: 1,
                section_type: SectionType::Body,
                text: "ขออนุมัติไปดูงานกันในวันที่ 10 มีนาคม 2569".to_string(),
                source_part: "word/document.xml".to_string(),
            },
        ];
        let (occ, can_replace) = locate_ai_quote_in_blocks(
            &blocks,
            &parsed.issues[0].original_text,
            &parsed.issues[0].suggestion,
            &parsed.issues[0].location_hint,
        )
        .expect("locate quote");
        assert!(can_replace);
        assert_eq!(occ.block_index, 1);
        assert_eq!(occ.occurrence_index, 1);
        assert_eq!(occ.original_text, "ไปดูงานกัน");
    }

    #[test]
    fn prevents_superstring_highlight_trap_like_lak_vs_hlak_philosophy() {
        let blocks = vec![
            DocumentBlock {
                index: 0,
                section_type: SectionType::Body,
                text: "เรื่องหลักปรัชญาของเศรษฐกิจพอเพียง".to_string(),
                source_part: "pdf:2".to_string(),
            },
            DocumentBlock {
                index: 1,
                section_type: SectionType::Body,
                text: "ได้อย่างเหมาะสมบนรากฐานของลักปรัชญาของเศรษฐกิจพอเพียง".to_string(),
                source_part: "pdf:9".to_string(),
            },
        ];

        // ต้องข้ามหน้า #2 ("หลักปรัชญา") และจับหน้า #9 ("ของลักปรัชญา") พร้อมขยายคำนำหน้ากัน Preview ไปไฮไลต์หน้า #2
        let (occ, can_replace) = locate_ai_quote_in_blocks(
            &blocks,
            "ลักปรัชญาของเศรษฐกิจพอเพียง",
            "หลักปรัชญาของเศรษฐกิจพอเพียง",
            "หน้า #9",
        )
        .expect("should find true typo on page 9");
        assert!(can_replace);
        assert_eq!(occ.source_part, "pdf:9");
        assert!(
            occ.original_text.contains("ของลักปรัชญา"),
            "expected expanded prefix anchor to avoid matching หลักปรัชญา, got: {}",
            occ.original_text
        );
        assert!(!blocks[0].text.contains(&occ.original_text));

        // หากทุกหน้าสะกดถูกหมดแล้ว ("หลักปรัชญา") ต้องตัดทิ้งไม่ฟ้องผิดพลาด
        let only_correct = vec![blocks[0].clone()];
        assert!(locate_ai_quote_in_blocks(
            &only_correct,
            "ลักปรัชญาของเศรษฐกิจพอเพียง",
            "หลักปรัชญาของเศรษฐกิจพอเพียง",
            "หน้า #2",
        )
        .is_none());
    }

    #[test]
    fn routes_ai_spelling_errors_to_spelling_tab_and_deduplicates_repeated_ai_cards() {
        let blocks = vec![
            DocumentBlock {
                index: 16,
                section_type: SectionType::Body,
                text: "ช่วยเหลือเด็กที่มีสภาพความขาดแคลในพื้นที่".to_string(),
                source_part: "word/document.xml".to_string(),
            },
            DocumentBlock {
                index: 22,
                section_type: SectionType::Body,
                text: "สกร.ระดับอำเภอเมืองดำเนินการตามแผน".to_string(),
                source_part: "word/document.xml".to_string(),
            },
            DocumentBlock {
                index: 8,
                section_type: SectionType::Body,
                text: "บนรากฐานของลักปรัชญาของเศรษฐกิจพอเพียง".to_string(),
                source_part: "pdf:9".to_string(),
            },
        ];

        let raw_json = r#"{
          "summary": "พบคำสะกดผิดและชื่อหน่วยงาน",
          "issues": [
            {
              "kind": "consistency",
              "severity": "error",
              "title": "ชื่อหน่วยงานไม่ตรงกับ Master Profile",
              "message": "ควรเปลี่ยนเป็น สกร.เสนา",
              "original_text": "สกร.ระดับอำเภอเมือง",
              "suggestion": "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา",
              "location_hint": "เนื้อหา #23"
            },
            {
              "kind": "consistency",
              "severity": "error",
              "title": "ชื่อหน่วยงานไม่ตรงกับ Master Profile",
              "message": "ซ้ำรอบ 2",
              "original_text": "สกร.ระดับอำเภอเมือง",
              "suggestion": "ศูนย์ส่งเสริมการเรียนรู้ระดับอำเภอเสนา",
              "location_hint": "เนื้อหา #23"
            },
            {
              "kind": "spelling",
              "severity": "error",
              "title": "คำสะกดผิด",
              "message": "ตก น ในคำว่า ขาดแคลน",
              "original_text": "สภาพความขาดแคล",
              "suggestion": "สภาพความขาดแคลน",
              "location_hint": "เนื้อหา #17"
            },
            {
              "kind": "spelling",
              "severity": "error",
              "title": "คำสะกดผิด",
              "message": "ซ้ำรอบ 2",
              "original_text": "สภาพความขาดแคล",
              "suggestion": "สภาพความขาดแคลน",
              "location_hint": "เนื้อหา #17"
            },
            {
              "severity": "warning",
              "title": "คำสะกดผิด 'ลักปรัชญา'",
              "message": "ตก ห ในคำว่า หลักปรัชญา",
              "original_text": "ลักปรัชญาของเศรษฐกิจพอเพียง",
              "suggestion": "หลักปรัชญาของเศรษฐกิจพอเพียง",
              "location_hint": "หน้า #9"
            }
          ]
        }"#;

        let parsed = parse_ai_json_response(raw_json).expect("parse json");
        let (cons, spells) = convert_ai_payload_to_issues(parsed, &blocks);

        // 1. ชื่อหน่วยงานซ้ำ 2 รอบต้องถูกยุบเหลือ 1 รายการในแท็บสอดคล้อง
        assert_eq!(cons.len(), 1, "expected 1 deduplicated consistency card, got: {cons:?}");
        assert_eq!(cons[0].occurrences[0].block_index, 22);

        // 2. คำสะกดผิดต้องแยกไปอยู่ใน spelling_issues (แท็บ "คำผิด") และยุบซ้ำเหลือ 2 รายการ
        assert_eq!(spells.len(), 2, "expected 2 deduplicated AI spelling cards, got: {spells:?}");
        assert!(spells.iter().all(|s| s.kind == SpellErrorKind::AiSpelling));
        assert!(spells
            .iter()
            .any(|s| s.word == "สภาพความขาดแคล" && s.suggestions == vec!["สภาพความขาดแคลน"]));

        // 3. คำสะกดผิดที่ติดกับดัก superstring ต้องขยายคำหน้าและปรับ suggestion ให้ตรงกัน
        let phil = spells
            .iter()
            .find(|s| s.word.contains("ของลักปรัชญา"))
            .expect("expected prefix-expanded AI spelling item");
        assert!(
            phil.suggestions[0].contains("ของหลักปรัชญา"),
            "expected prefix-aligned suggestion, got: {:?}",
            phil.suggestions
        );
    }
}
