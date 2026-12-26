//! Hardcoded capability bands are policy. A saved Lisp projection can customize completions,
//! but only the host catalog can assign a model configuration to a band.
use clave_lang::Value;

// r[impl minds.model-rank]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct SandboxRank(Band, std::cmp::Reverse<usize>);

/// Capability bands, ascending. Ranking compares the band first, then descending effort.
// r[impl minds.model-rank]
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

/// A resolved, ranked tuple. Every field is interned in the table, so the whole struct is Copy.
// r[impl minds.model-rank]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ModelConfig {
    provider: &'static str,
    model: &'static str,
    thinking: &'static str,
    rank: SandboxRank,
    thinking_api: ThinkingApi,
}

// r[impl minds.model-rank]
impl ModelConfig {
    // r[impl minds.model-rank]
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

    // r[impl minds.model-rank]
    pub fn provider(self) -> &'static str {
        self.provider
    }
    // r[impl minds.model-rank]
    pub fn model(self) -> &'static str {
        self.model
    }
    // r[impl minds.model-rank]
    pub fn thinking(self) -> &'static str {
        self.thinking
    }
    // r[impl minds.remote]
    pub fn thinking_api(self) -> ThinkingApi {
        self.thinking_api
    }

    // r[impl minds.model-rank]
    pub fn rank(self) -> SandboxRank {
        self.rank
    }

    /// Limits a requested tuple to its mind's ceiling: a request above the ceiling dispatches as
    /// the ceiling tuple instead. An equal-ranked but distinct tuple is a band peer, not an
    /// excess, and dispatches as requested. Both sides are ranked, so an unranked tuple has
    /// already failed `lookup` before this is reached.
    // r[impl minds.model-rank]
    pub fn clamped_to(self, ceiling: Self) -> Self {
        if self.rank > ceiling.rank {
            ceiling
        } else {
            self
        }
    }

    /// The persisted form of a tuple: three symbols, provider first. The driver stores this in
    /// minds/default-model and in each mind's ceiling.
    // r[impl minds.model-change]
    pub fn to_value(self) -> Value {
        Value::list([
            Value::sym(self.provider),
            Value::sym(self.model),
            Value::sym(self.thinking),
        ])
    }

    /// Recovers a stored tuple. An entry naming an unlisted model or level yields None, so a
    /// catalog revision cannot silently widen a saved ceiling.
    // r[impl minds.model-change]
    pub fn from_value(value: &Value) -> Option<Self> {
        let Value::List(items) = value else {
            return None;
        };
        if items.len() != 3 {
            return None;
        }
        let name = |index| match items.get(index)? {
            Value::Symbol(name) => Some(name.as_str()),
            _ => None,
        };
        Self::lookup(name(0)?, name(1)?, name(2)?)
    }
}

/// The tuple a fresh installation seeds into minds/default-model.
// r[impl minds.model-change]
pub fn default_config() -> ModelConfig {
    ModelConfig::lookup("test", "echo", "none").expect("the test echo tuple is always ranked")
}

/// How a vendor accepts a thinking level on the wire. Chosen by the table, applied in `remote`.
// r[impl minds.remote]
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

/// One table row: the models that share a provider, wire mode, band and level ladder.
// r[impl minds.model-rank]
struct ModelGroup {
    provider: &'static str,
    ids: &'static [&'static str],
    wire: ThinkingApi,
    band: Band,
    levels: &'static [&'static str],
}

// r[impl minds.model-rank]
impl ModelGroup {
    // r[impl minds.model-rank]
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

// r[impl minds.model-rank]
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
// The level ladders a group can offer. Position in the ladder is the effort order within a band.
// r[impl minds.model-rank]
const OFF: &[&str] = &["none"];
// r[impl minds.model-rank]
const BUDGET: &[&str] = &["none", "low", "medium", "high"];
// r[impl minds.model-rank]
const TO_XHIGH: &[&str] = &["none", "low", "medium", "high", "xhigh"];
// r[impl minds.model-rank]
const ALWAYS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
// r[impl minds.model-rank]
const ALL: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];
/// The host catalog. Only this table may assign a model configuration to a band.
// r[impl minds.model-rank]
// r[impl minds.remote]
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

// r[verify minds.model-rank]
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

    // r[verify minds.model-change]
    // r[verify minds.model-rank]
    #[test]
    fn a_stored_tuple_round_trips_and_a_ceiling_bounds_dispatch() {
        let seed = default_config();
        assert_eq!(
            (seed.provider(), seed.model(), seed.thinking()),
            ("test", "echo", "none")
        );
        assert_eq!(ModelConfig::from_value(&seed.to_value()), Some(seed));
        assert_eq!(
            seed.to_value(),
            Value::list([Value::sym("test"), Value::sym("echo"), Value::sym("none")])
        );
        assert!(ModelConfig::from_value(&Value::sym("test")).is_none());
        assert!(
            ModelConfig::from_value(&Value::list([
                Value::sym("anthropic"),
                Value::sym("claude-opus-5"),
                Value::sym("unlisted"),
            ]))
            .is_none()
        );
        assert!(
            ModelConfig::from_value(&Value::list([Value::sym("test"), Value::sym("echo")]))
                .is_none()
        );
    }

    // r[verify minds.model-rank]
    #[test]
    fn a_request_above_its_ceiling_dispatches_as_the_ceiling_tuple() {
        let ceiling = ModelConfig::lookup("anthropic", "claude-sonnet-5", "high").unwrap();
        let under = ModelConfig::lookup("anthropic", "claude-haiku-4-5-20251001", "high").unwrap();
        let over = ModelConfig::lookup("anthropic", "claude-opus-5", "high").unwrap();
        let peer = ModelConfig::lookup("oai", "gpt-5.6-luna", "high").unwrap();
        assert_eq!(under.clamped_to(ceiling), under);
        assert_eq!(ceiling.clamped_to(ceiling), ceiling);
        assert_eq!(over.clamped_to(ceiling), ceiling);
        // A distinct tuple of equal rank is a band peer, so it survives the clamp unchanged.
        assert_eq!(peer.rank(), ceiling.rank());
        assert_ne!(peer, ceiling);
        assert_eq!(peer.clamped_to(ceiling), peer);
    }
}
