//! Hardcoded capability bands are policy. A saved Lisp projection can customize completions,
//! but only the host catalog can assign a model configuration to a band.
use crate::Value;
use im::OrdMap;

// r[impl minds.model-rank]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SandboxRank(Band, std::cmp::Reverse<usize>);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
enum Band {
    Test,
    LegacyMini,
    HaikuWithoutThinking,
    Haiku,
    Sonnet,
    Opus,
    Frontier,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ModelConfig {
    provider: &'static str,
    model: &'static str,
    thinking: &'static str,
    rank: SandboxRank,
    thinking_api: ThinkingApi,
}

impl ModelConfig {
    pub fn lookup(provider: &str, model: &str, thinking: &str) -> Option<Self> {
        let (group, model) = ModelGroup::find(provider, model)?;
        let position = group.levels.iter().position(|level| *level == thinking)?;
        let thinking = group.levels[position];
        let band = match (group.wire, group.band, thinking) {
            (ThinkingApi::MoonshotSwitch, Band::Sonnet, "none") => Band::Haiku,
            (ThinkingApi::AnthropicBudget, Band::Haiku, "none") => Band::HaikuWithoutThinking,
            _ => group.band,
        };
        // A model's highest offered effort shares its band's ceiling with peers.
        let effort = if band == Band::Test || band != group.band {
            0
        } else {
            group.levels.len() - 1 - position
        };
        Some(Self {
            provider: group.provider,
            model,
            thinking,
            rank: SandboxRank(band, std::cmp::Reverse(effort)),
            thinking_api: group.wire,
        })
    }

    pub fn provider(self) -> &'static str {
        self.provider
    }
    pub fn model(self) -> &'static str {
        self.model
    }
    pub fn thinking(self) -> &'static str {
        self.thinking
    }
    pub fn thinking_api(self) -> ThinkingApi {
        self.thinking_api
    }

    pub fn rank(self) -> SandboxRank {
        self.rank
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThinkingApi {
    Test,
    OpenAiEffort,
    NoThinking,
    MoonshotEffort,
    AnthropicBudget,
    AnthropicAdaptive,
    MoonshotSwitch,
}

struct ModelGroup {
    provider: &'static str,
    ids: &'static [&'static str],
    wire: ThinkingApi,
    band: Band,
    levels: &'static [&'static str],
}

impl ModelGroup {
    fn find(provider: &str, model: &str) -> Option<(&'static Self, &'static str)> {
        let provider = if provider == "oai" {
            "openai"
        } else {
            provider
        };
        MODELS
            .iter()
            .filter(|group| group.provider == provider)
            .find_map(|group| {
                group
                    .ids
                    .iter()
                    .find(|id| **id == model)
                    .map(|id| (group, *id))
            })
    }
}

pub fn initial_level(provider: &str, model: &str) -> Option<&'static str> {
    ModelGroup::find(provider, model)?.0.levels.first().copied()
}

const fn group(
    provider: &'static str,
    ids: &'static [&'static str],
    wire: ThinkingApi,
    band: Band,
    levels: &'static [&'static str],
) -> ModelGroup {
    ModelGroup {
        provider,
        ids,
        wire,
        band,
        levels,
    }
}

use Band::{Frontier, Haiku, LegacyMini, Opus, Sonnet};
use ThinkingApi::{
    AnthropicAdaptive, AnthropicBudget, MoonshotEffort, MoonshotSwitch, NoThinking, OpenAiEffort,
};
const OFF: &[&str] = &["none"];
const BUDGET: &[&str] = &["none", "low", "medium", "high"];
const TO_XHIGH: &[&str] = &["none", "low", "medium", "high", "xhigh"];
const ALWAYS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const ALL: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];
const MODELS: &[ModelGroup] = &[
    group(
        "test",
        &["echo", "pause-once", "stream", "tool"],
        ThinkingApi::Test,
        Band::Test,
        BUDGET,
    ),
    group(
        "anthropic",
        &["claude-haiku-4-5-20251001"],
        AnthropicBudget,
        Haiku,
        BUDGET,
    ),
    group(
        "anthropic",
        &["claude-opus-4-5-20251101"],
        AnthropicBudget,
        Opus,
        BUDGET,
    ),
    group(
        "anthropic",
        &["claude-sonnet-4-6"],
        AnthropicAdaptive,
        Sonnet,
        &["none", "low", "medium", "high", "max"],
    ),
    group(
        "anthropic",
        &["claude-opus-4-6"],
        AnthropicAdaptive,
        Opus,
        &["none", "low", "medium", "high", "max"],
    ),
    group(
        "anthropic",
        &["claude-opus-4-7", "claude-opus-4-8"],
        AnthropicAdaptive,
        Opus,
        ALL,
    ),
    group(
        "anthropic",
        &["claude-sonnet-5", "claude-haiku-5-5"],
        AnthropicAdaptive,
        Sonnet,
        ALL,
    ),
    group(
        "anthropic",
        &["claude-sonnet-5-5", "claude-sonnet-5-6"],
        AnthropicAdaptive,
        Opus,
        ALWAYS,
    ),
    group(
        "anthropic",
        &["claude-opus-5"],
        AnthropicAdaptive,
        Frontier,
        ALL,
    ),
    group(
        "anthropic",
        &[
            "claude-opus-5-5",
            "claude-opus-5-6",
            "claude-fable-5",
            "claude-fable-5-1",
            "claude-fable-5-2",
        ],
        AnthropicAdaptive,
        Frontier,
        ALWAYS,
    ),
    group(
        "openai",
        &["gpt-4o-mini-2024-07-18", "gpt-4.1-mini-2025-04-14"],
        NoThinking,
        LegacyMini,
        OFF,
    ),
    group(
        "openai",
        &[
            "gpt-4o-2024-08-06",
            "gpt-4o-2024-11-20",
            "gpt-4.1-2025-04-14",
        ],
        NoThinking,
        Haiku,
        OFF,
    ),
    group(
        "openai",
        &["gpt-5.1-2025-11-13"],
        OpenAiEffort,
        Sonnet,
        BUDGET,
    ),
    group(
        "openai",
        &["gpt-5.4-nano-2026-03-17"],
        OpenAiEffort,
        Haiku,
        TO_XHIGH,
    ),
    group(
        "openai",
        &["gpt-5.4-mini-2026-03-17"],
        OpenAiEffort,
        Sonnet,
        TO_XHIGH,
    ),
    group(
        "openai",
        &[
            "gpt-5.2-2025-12-11",
            "gpt-5.4-2026-03-05",
            "gpt-5.5-2026-04-23",
        ],
        OpenAiEffort,
        Opus,
        TO_XHIGH,
    ),
    group(
        "openai",
        &[
            "gpt-5.2-pro-2025-12-11",
            "gpt-5.4-pro-2026-03-05",
            "gpt-5.5-pro-2026-04-23",
        ],
        OpenAiEffort,
        Frontier,
        &["medium", "high", "xhigh"],
    ),
    group(
        "openai",
        &["gpt-5.3-codex"],
        OpenAiEffort,
        Opus,
        &["low", "medium", "high", "xhigh"],
    ),
    group(
        "openai",
        &["gpt-5.6-luna", "gpt-6-luna"],
        OpenAiEffort,
        Sonnet,
        ALL,
    ),
    group(
        "openai",
        &["gpt-5.6-terra", "gpt-6.1-terra"],
        OpenAiEffort,
        Opus,
        ALL,
    ),
    group(
        "openai",
        &["gpt-5.6-sol", "gpt-6-sol"],
        OpenAiEffort,
        Frontier,
        ALL,
    ),
    group(
        "openai",
        &[
            "gpt-6-astra",
            "gpt-6.2-astra",
            "gpt-6.3-astra",
            "gpt-6.1-sol",
            "gpt-6.2-sol",
        ],
        OpenAiEffort,
        Frontier,
        ALWAYS,
    ),
    group(
        "moonshot",
        &["kimi-k2.6"],
        MoonshotSwitch,
        Sonnet,
        &["none", "enabled"],
    ),
    group(
        "moonshot",
        &["kimi-k2.7-code", "kimi-k2.7-code-highspeed"],
        MoonshotSwitch,
        Sonnet,
        &["enabled"],
    ),
    group(
        "moonshot",
        &["kimi-k3", "kimi-k3.1-pro", "kimi-k3.1-pro-highspeed"],
        MoonshotEffort,
        Opus,
        &["low", "high", "max"],
    ),
    group(
        "moonshot",
        &["kimi-k3.2-flash"],
        MoonshotEffort,
        Sonnet,
        ALWAYS,
    ),
];

pub fn options() -> Value {
    let mut providers = OrdMap::<Value, OrdMap<Value, Value>>::new();
    for group in MODELS {
        let models = providers.entry(Value::sym(group.provider)).or_default();
        let levels = Value::list(group.levels.iter().map(|mode| Value::sym(*mode)));
        for id in group.ids {
            models.insert(Value::sym(*id), levels.clone());
        }
    }
    let openai = providers[&Value::sym("openai")].clone();
    providers.insert(Value::sym("oai"), openai);
    Value::Map(
        providers
            .into_iter()
            .map(|(provider, models)| (provider, Value::Map(models)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.model-rank]
    #[test]
    fn peers_share_a_band_but_have_distinct_identity() {
        let sonnet = ModelConfig::lookup("anthropic", "claude-sonnet-4-6", "max").unwrap();
        let mini = ModelConfig::lookup("oai", "gpt-5.4-mini-2026-03-17", "xhigh").unwrap();
        let kimi = ModelConfig::lookup("moonshot", "kimi-k2.6", "enabled").unwrap();
        assert_ne!(sonnet, mini);
        assert_eq!(sonnet.rank(), mini.rank());
        assert_eq!(kimi.rank(), mini.rank());
        assert_eq!(
            Some(mini),
            ModelConfig::lookup("openai", "gpt-5.4-mini-2026-03-17", "xhigh")
        );
        assert!(
            ModelConfig::lookup("anthropic", "claude-opus-4-7", "max")
                .unwrap()
                .rank()
                > sonnet.rank()
        );
        assert!(ModelConfig::lookup("oai", "unlisted", "xhigh").is_none());
        assert!(ModelConfig::lookup("anthropic", "claude-sonnet-4-6", "xhigh").is_none());
    }
}
