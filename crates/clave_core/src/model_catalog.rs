//! Hardcoded capability bands are policy. A saved Lisp projection can customize completions,
//! but only the host catalog can assign a model configuration to a band.
use crate::Value;
use im::OrdMap;

// r[impl minds.model-rank]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum SandboxRank {
    Test,
    LegacyMini,
    HaikuWithoutThinking,
    Haiku,
    Sonnet,
    Opus,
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
        let provider = if provider == "oai" {
            "openai"
        } else {
            provider
        };
        let entry = MODELS
            .iter()
            .find(|m| m.provider == provider && m.name == model)?;
        let &(thinking, rank) = entry.modes.iter().find(|(level, _)| *level == thinking)?;
        Some(Self {
            provider: entry.provider,
            model: entry.name,
            thinking,
            rank,
            thinking_api: entry.thinking_api,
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
    AnthropicBudget,
    AnthropicAdaptive,
    MoonshotSwitch,
}

struct Model {
    provider: &'static str,
    name: &'static str,
    thinking_api: ThinkingApi,
    modes: &'static [(&'static str, SandboxRank)],
}

const fn model(
    provider: &'static str,
    name: &'static str,
    thinking_api: ThinkingApi,
    modes: &'static [(&'static str, SandboxRank)],
) -> Model {
    Model {
        provider,
        name,
        thinking_api,
        modes,
    }
}

use SandboxRank::{Haiku, HaikuWithoutThinking, LegacyMini, Opus, Sonnet, Test};
const TEST_MODES: &[(&str, SandboxRank)] = &[
    ("none", Test),
    ("low", Test),
    ("medium", Test),
    ("high", Test),
];
const MODELS: &[Model] = &[
    model("test", "echo", ThinkingApi::Test, TEST_MODES),
    model("test", "pause-once", ThinkingApi::Test, TEST_MODES),
    model("test", "stream", ThinkingApi::Test, TEST_MODES),
    model("test", "tool", ThinkingApi::Test, TEST_MODES),
    model(
        "openai",
        "gpt-4.1-mini",
        ThinkingApi::OpenAiEffort,
        &[("none", LegacyMini)],
    ),
    model(
        "anthropic",
        "claude-haiku-4-5",
        ThinkingApi::AnthropicBudget,
        &[
            ("none", HaikuWithoutThinking),
            ("low", Haiku),
            ("medium", Haiku),
            ("high", Haiku),
        ],
    ),
    model(
        "openai",
        "gpt-5.4-nano",
        ThinkingApi::OpenAiEffort,
        &[("xhigh", Haiku)],
    ),
    model(
        "moonshot",
        "kimi-k2.6",
        ThinkingApi::MoonshotSwitch,
        &[("none", Haiku), ("enabled", Sonnet)],
    ),
    model(
        "anthropic",
        "claude-sonnet-4-6",
        ThinkingApi::AnthropicAdaptive,
        &[("max", Sonnet)],
    ),
    model(
        "openai",
        "gpt-5.4-mini",
        ThinkingApi::OpenAiEffort,
        &[("xhigh", Sonnet)],
    ),
    model(
        "anthropic",
        "claude-opus-4-7",
        ThinkingApi::AnthropicAdaptive,
        &[("max", Opus)],
    ),
    model(
        "openai",
        "gpt-5.4",
        ThinkingApi::OpenAiEffort,
        &[("xhigh", Opus)],
    ),
];

pub fn options() -> Value {
    let mut providers = OrdMap::<Value, OrdMap<Value, Value>>::new();
    for model in MODELS {
        providers
            .entry(Value::sym(model.provider))
            .or_default()
            .insert(
                Value::sym(model.name),
                Value::list(model.modes.iter().map(|(mode, _)| Value::sym(*mode))),
            );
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
        let mini = ModelConfig::lookup("oai", "gpt-5.4-mini", "xhigh").unwrap();
        let kimi = ModelConfig::lookup("moonshot", "kimi-k2.6", "enabled").unwrap();
        assert_ne!(sonnet, mini);
        assert_eq!(sonnet.rank(), mini.rank());
        assert_eq!(kimi.rank(), mini.rank());
        assert_eq!(
            Some(mini),
            ModelConfig::lookup("openai", "gpt-5.4-mini", "xhigh")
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
