//! The provider boundary. The driver assembles a neutral request and consumes a neutral reply;
//! every vendor wire format terminates in `providers::remote`. Providers own no durable state,
//! never retry a dispatched request, and never execute a tool call.
// r[impl minds.remote]
pub mod remote;
// r[impl minds.provider]
pub mod test;

/// The Lisp tool offered on every inference request.
// r[impl minds.tool]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub required_string_argument: &'static str,
}

// r[impl minds.tool]
pub const CLAVE: ToolDefinition = ToolDefinition {
    name: "clave",
    description: "Evaluate one Clave S-expression in the shared state. Successful calls can change global bindings.",
    required_string_argument: "source",
};

/// One tool invocation as the transcript already records it. `wire_id` is the provider's own
/// call identifier, which a continuation request must echo back verbatim.
///
/// A terminal hook can mark its own idempotent call safe to retry after an interrupted claim.
// r[impl minds.tool]
// r[impl minds.synthetic-tool]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Call<'a> {
    pub started: bool,
    pub synthetic: bool,
    pub id: &'a str,
    pub wire_id: &'a str,
    pub request_id: &'a str,
    pub source: &'a str,
    pub retry_safe: bool,
}

/// The neutral conversation. `Replay` carries one vendor's opaque blocks — reasoning signatures,
/// encrypted content — standing in for the `count` canonical messages immediately before it.
// r[impl minds.remote]
#[derive(Clone, Debug, PartialEq)]
pub enum Message<'a> {
    Text(&'a str, &'a str),
    Replay {
        provider: &'a str,
        data: &'a str,
        count: usize,
    },
    Call(Call<'a>),
    Result {
        call: Call<'a>,
        output: Result<&'a clave_lang::Value, &'a str>,
    },
}

// r[impl minds.remote]
pub struct Request<'a> {
    pub messages: Vec<Message<'a>>,
    pub tools: &'static [ToolDefinition],
    pub model: Option<&'a str>,
    pub thinking_level: Option<&'a str>,
    pub paused: bool,
}

// r[impl minds.tool]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderCall {
    pub source: String,
    pub wire_id: Option<String>,
}

// r[impl minds.history-authority]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderReplay {
    pub provider: &'static str,
    pub data: String,
}

/// What a turn consumed. The driver renders these into the transcript; providers do not build
/// Lisp values. Anthropic's `input_tokens` already includes its cache read and creation counts.
// r[impl minds.remote]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub reasoning_output_tokens: Option<u64>,
    pub cost: Option<Cost>,
}

/// Reported spend for one turn. Only the test provider fills this in today.
// r[impl minds.remote]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cost {
    pub currency: &'static str,
    pub micros: u64,
    pub source: &'static str,
}

/// One completed turn. `reason` is normalised; `raw_reason` keeps the vendor's own word.
// r[impl minds.remote]
pub struct Response {
    pub calls: Vec<ProviderCall>,
    pub summary: Option<String>,
    pub answer: Option<String>,
    pub usage: Usage,
    /// end_turn, tool_use, max_tokens, pause_turn, refusal or unsupported.
    pub reason: &'static str,
    pub raw_reason: String,
    pub replay: Option<ProviderReplay>,
}

/// Provisional stream content: channel, the provider's own output or block index, and the new
/// text. Channels are "text", "thinking" and "tool_arguments". An error aborts the stream.
// r[impl minds.stream-volatile]
pub type Emit<'a> = dyn FnMut(&str, usize, &str) -> Result<(), String> + 'a;

/// Desugared rather than `async fn` because the trait is public and the future is deliberately
/// not `Send`: `Emit` is a plain `FnMut` the single-threaded driver owns.
// r[impl minds.provider]
pub trait InferenceProvider {
    fn infer(
        &self,
        request: &Request<'_>,
        emit: &mut Emit<'_>,
    ) -> impl std::future::Future<Output = Result<Response, String>>;
}

/// Dispatch over the four configurations r[minds.remote] names. Fixed at compile time, so the
/// driver holds this by value rather than behind a trait object.
// r[impl minds.remote]
pub enum Provider {
    Test,
    Remote(remote::Provider),
}

// r[impl minds.remote]
impl Provider {
    // r[impl minds.remote]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "test" => Some(Self::Test),
            name => remote::Provider::named(name).map(Self::Remote),
        }
    }

    // r[impl minds.remote]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Remote(provider) => provider.name(),
        }
    }
}

// r[impl minds.provider]
impl InferenceProvider for Provider {
    // r[impl minds.provider]
    async fn infer(&self, request: &Request<'_>, emit: &mut Emit<'_>) -> Result<Response, String> {
        match self {
            Self::Test => test::TestProvider.infer(request, emit).await,
            Self::Remote(provider) => provider.infer(request, emit).await,
        }
    }
}

/// Text-only providers receive Clave source. Their fault representation remains distinct from a successful string.
// r[impl minds.tool]
pub(crate) fn result_text(output: Result<&clave_lang::Value, &str>) -> String {
    match output {
        Ok(value) => clave_lang::print(value),
        Err(message) => clave_lang::print(&clave_lang::Value::list([
            clave_lang::Value::sym("error"),
            clave_lang::Value::String(message.into()),
        ])),
    }
}

// r[verify minds.provider]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.provider]
    // r[verify minds.remote]
    #[test]
    fn every_configured_provider_resolves_by_name_and_nothing_else_does() {
        for (name, canonical) in [
            ("test", "test"),
            ("openai", "openai"),
            ("oai", "openai"),
            ("anthropic", "anthropic"),
            ("moonshot", "moonshot"),
        ] {
            assert_eq!(Provider::named(name).map(|p| p.name()), Some(canonical));
        }
        for name in ["", "Test", "gemini", "openai "] {
            assert!(Provider::named(name).is_none(), "{name}");
        }
    }

    // r[verify minds.tool]
    #[test]
    fn a_fault_renders_as_a_quoted_clave_form() {
        assert_eq!(result_text(Err("boom")), r#"(error "boom")"#);
        assert_eq!(result_text(Err(r#"say "hi""#)), r#"(error "say \"hi\"")"#);
    }
}
