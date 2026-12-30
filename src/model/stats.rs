use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::Provider;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TurnUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    #[serde(default)]
    pub context_tokens: u64,
    pub total_tokens: u64,
    pub tool_calls: u64,
}

impl TurnUsage {
    pub fn effective_total(&self) -> u64 {
        if self.total_tokens > 0 {
            self.total_tokens
        } else {
            self.input_tokens
                .saturating_add(self.output_tokens)
                .saturating_add(self.thinking_tokens)
        }
    }

    pub fn since(&self, earlier: &TurnUsage) -> TurnUsage {
        let parts = |u: &TurnUsage| {
            [
                u.input_tokens,
                u.output_tokens,
                u.thinking_tokens,
                u.cache_read_tokens,
                u.cache_creation_tokens,
                u.total_tokens,
            ]
        };
        let (now, then) = (parts(self), parts(earlier));
        let counters_restarted = now.iter().zip(&then).any(|(n, t)| n < t);
        if counters_restarted {
            return self.clone();
        }
        TurnUsage {
            input_tokens: now[0] - then[0],
            output_tokens: now[1] - then[1],
            thinking_tokens: now[2] - then[2],
            cache_read_tokens: now[3] - then[3],
            cache_creation_tokens: now[4] - then[4],
            total_tokens: now[5] - then[5],
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HermesSession {
    pub session_id: String,
    pub launch: String,
    pub totals: TurnUsage,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentUsageStats {
    pub agent_id: Uuid,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
    pub total_turns: u64,
    pub total_tool_calls: u64,
    pub total_duration_secs: f64,
    pub last_active: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_context_tokens: u64,
}

impl AgentUsageStats {
    pub fn empty(agent_id: Uuid) -> Self {
        Self {
            agent_id,
            input_tokens: 0,
            output_tokens: 0,
            thinking_tokens: 0,
            cache_read_tokens: 0,
            total_turns: 0,
            total_tool_calls: 0,
            total_duration_secs: 0.0,
            last_active: None,
            last_context_tokens: 0,
        }
    }

    pub fn record_turn(&mut self, usage: &TurnUsage, duration_secs: f64) {
        self.input_tokens = self.input_tokens.saturating_add(usage.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(usage.output_tokens);
        self.thinking_tokens = self.thinking_tokens.saturating_add(usage.thinking_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(usage.cache_read_tokens);
        self.total_turns = self.total_turns.saturating_add(1);
        self.total_tool_calls = self.total_tool_calls.saturating_add(usage.tool_calls);
        self.total_duration_secs += duration_secs.max(0.0);
        self.last_active = Some(Utc::now());
        if usage.context_tokens > 0 {
            self.last_context_tokens = usage.context_tokens;
        }
    }

    pub fn touch(&mut self) {
        self.last_active = Some(Utc::now());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaBucket {
    pub id: String,
    pub name: String,
    pub window: String,
    pub remaining_fraction: f64,
    pub reset_time: Option<String>,
    pub description: Option<String>,
}

impl QuotaBucket {
    pub fn remaining_percent(&self) -> f32 {
        if self.remaining_fraction.is_finite() {
            (self.remaining_fraction.clamp(0.0, 1.0) * 100.0) as f32
        } else {
            0.0
        }
    }

    pub fn used_percent(&self) -> f32 {
        (100.0 - self.remaining_percent()).clamp(0.0, 100.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaGroup {
    pub name: String,
    pub description: String,
    pub buckets: Vec<QuotaBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgyQuotaSnapshot {
    pub fetched_at: DateTime<Utc>,
    pub groups: Vec<QuotaGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub provider: Provider,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaudeDailyActivity {
    pub date: String,
    pub message_count: u64,
    pub session_count: u64,
    pub tool_call_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClaudeRateLimitWindow {
    pub window: String,
    pub utilization: f64,
    pub resets_at: Option<DateTime<Utc>>,
    pub status: String,
}

impl ClaudeRateLimitWindow {
    pub fn used_percent(&self) -> f32 {
        if self.utilization.is_finite() {
            (self.utilization.clamp(0.0, 1.0) * 100.0) as f32
        } else {
            0.0
        }
    }

    pub fn remaining_percent(&self) -> f32 {
        (100.0 - self.used_percent()).clamp(0.0, 100.0)
    }

    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.resets_at.map(|r| r <= now).unwrap_or(false)
    }

    pub fn short_window_label(&self) -> &str {
        match self.window.as_str() {
            "five_hour" | "5h" => "5h",
            "seven_day" | "weekly" | "7d" => "Wk",
            other => other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClaudeUsageSnapshot {
    pub fetched_at: DateTime<Utc>,
    pub source: String,
    pub last_computed_date: Option<String>,
    pub prompts_today: u64,
    pub sessions_today: u64,
    pub prompts_7d: u64,
    pub sessions_7d: u64,
    pub latest_messages: u64,
    pub latest_sessions: u64,
    pub latest_tool_calls: u64,
    pub total_messages_7d: u64,
    pub total_tool_calls_7d: u64,
    pub recent_days: Vec<ClaudeDailyActivity>,
    pub rate_limits: Vec<ClaudeRateLimitWindow>,
}

impl ClaudeUsageSnapshot {
    pub fn active_rate_limits(&self, now: DateTime<Utc>) -> Vec<&ClaudeRateLimitWindow> {
        self.rate_limits
            .iter()
            .filter(|rl| !rl.is_expired(now))
            .collect()
    }
}
