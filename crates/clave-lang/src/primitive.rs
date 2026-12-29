//! A native definition owns its operand convention, handler and effect policy.
use crate::{
    Error, Scope, Value,
    analysis::Rule,
    eval::{self, Context, Step},
    registry::Policy,
};
use futures::future::BoxFuture;
use std::{fmt, num::NonZeroUsize};

// r[impl host.native]
pub type Handler = for<'a> fn(Call<'a>, Vec<Value>) -> BoxFuture<'a, Step<Value>>;

// r[impl host.native]
pub struct Call<'a> {
    pub(crate) scope: &'a mut Scope,
    pub(crate) form: &'a Value,
    pub(crate) ctx: Context,
}

// r[impl eval.namespace]
impl Call<'_> {
    // r[impl scope.root]
    pub fn lookup(&self, name: &str) -> Option<&Value> {
        self.scope.lookup(name)
    }

    // r[impl query.read-only]
    pub fn inspecting(&self) -> bool {
        self.scope.inspect
    }

    // r[impl locks.entries]
    pub fn authority(&self) -> crate::Authority {
        self.scope.effective_authority()
    }

    // r[impl host.native]
    pub fn bind_global(&mut self, name: &str, value: Value) -> Result<(), crate::Error> {
        self.scope.bind_global(name, value)
    }

    // r[impl host.native]
    /// Evaluate an operand or expansion in the caller's frame, depth and preview mode.
    pub async fn eval(&mut self, form: &Value) -> Step<Value> {
        eval::expression(self.scope, form, self.ctx).await
    }
}

// r[impl function.operands]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Eager,
    Raw,
    Expand,
}

// r[impl host.native]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NativeEffect {
    Pure,
    Impure,
}

// r[impl eval.namespace]
/// Accepted operand counts after selecting a primitive by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arity {
    Exact(usize),
    AtLeast(usize),
    Range { min: usize, max: usize },
    MultipleOf(NonZeroUsize),
}

// r[impl eval.namespace]
impl Arity {
    // r[impl eval.namespace]
    pub const fn accepts(self, count: usize) -> bool {
        match self {
            Self::Exact(n) => count == n,
            Self::AtLeast(n) => count >= n,
            Self::Range { min, max } => min <= count && count <= max,
            Self::MultipleOf(n) => count.is_multiple_of(n.get()),
        }
    }

    // r[impl eval.apply]
    /// Whether an apply prefix can still reach an accepted count by adding operands.
    pub const fn allows_prefix(self, count: usize) -> bool {
        match self {
            Self::Exact(n) => count <= n,
            Self::Range { min, max } => min <= max && count <= max,
            Self::AtLeast(_) => true,
            Self::MultipleOf(n) => count.checked_next_multiple_of(n.get()).is_some(),
        }
    }
}

// r[impl error.abort]
impl fmt::Display for Arity {
    // r[impl error.abort]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(1) => f.write_str("1 operand"),
            Self::Exact(n) => write!(f, "{n} operands"),
            Self::AtLeast(1) => f.write_str("at least 1 operand"),
            Self::AtLeast(n) => write!(f, "at least {n} operands"),
            Self::Range { min, max } => write!(f, "{min} to {max} operands"),
            Self::MultipleOf(n) => write!(f, "operands in groups of {n}"),
        }
    }
}

// r[impl eval.namespace]
/// A deterministic, effect-free inspection of raw operands. May also run during static analysis.
pub type SyntaxValidator = fn(&mut dyn Iterator<Item = &Value>) -> Result<(), Error>;

// r[impl host.native]
pub struct Primitive {
    pub name: &'static str,
    pub arity: Arity,
    syntax: Option<SyntaxValidator>,
    pub(crate) mode: Mode,
    policy: Policy,
    handler: Handler,
}

// r[impl host.native]
impl Primitive {
    // r[impl host.native]
    pub(crate) const fn new(
        name: &'static str,
        mode: Mode,
        policy: Policy,
        arity: Arity,
        handler: Handler,
    ) -> Self {
        Self {
            name,
            arity,
            syntax: None,
            mode,
            policy,
            handler,
        }
    }

    // r[impl function.operands]
    pub const fn function(name: &'static str, effect: NativeEffect, handler: Handler) -> Self {
        Self::new(
            name,
            Mode::Eager,
            Policy::Host(effect),
            Arity::AtLeast(0),
            handler,
        )
    }

    // r[impl host.native]
    /// The handler chooses which raw operands to evaluate.
    pub const fn form(name: &'static str, effect: NativeEffect, handler: Handler) -> Self {
        Self {
            mode: Mode::Raw,
            ..Self::function(name, effect, handler)
        }
    }

    // r[impl form.macro]
    /// The handler receives syntax; the evaluator runs its expansion in the caller's frame.
    pub const fn expander(name: &'static str, effect: NativeEffect, handler: Handler) -> Self {
        Self {
            mode: Mode::Expand,
            ..Self::function(name, effect, handler)
        }
    }

    // r[impl eval.namespace]
    pub const fn with_arity(mut self, arity: Arity) -> Self {
        self.arity = arity;
        self
    }

    // r[impl eval.namespace]
    /// Attach an effect-free source validator to a raw form or expander.
    /// An eager handler receives evaluated values and performs its own value-type checks.
    pub const fn with_syntax(mut self, validator: SyntaxValidator) -> Self {
        assert!(
            !matches!(self.mode, Mode::Eager),
            "syntax validators require a raw form or expander"
        );
        self.syntax = Some(validator);
        self
    }

    // r[impl host.native]
    pub(crate) fn approved(&self, scope: &Scope) -> bool {
        match self.policy {
            Policy::Reserved(..) => true,
            Policy::Host(NativeEffect::Pure) => scope
                .host
                .as_ref()
                .is_some_and(|host| host.pure_native(self.name)),
            Policy::Host(NativeEffect::Impure) => false,
        }
    }

    // r[impl inspect.effects]
    pub(crate) fn syntax_rule(&self) -> Option<Rule> {
        match self.policy {
            Policy::Reserved(rule) => Some(rule),
            Policy::Host(_) => None,
        }
    }

    // r[impl eval.namespace]
    pub(crate) fn check_arity(&self, count: usize) -> Result<(), Error> {
        if self.arity.accepts(count) {
            Ok(())
        } else {
            Err(Error::PrimitiveOperands {
                name: self.name,
                expected: self.arity,
                count,
            })
        }
    }

    // r[impl eval.namespace]
    pub(crate) fn has_syntax(&self) -> bool {
        self.syntax.is_some()
    }

    // r[impl eval.namespace]
    pub(crate) fn check_operands<'a>(
        &self,
        mut args: impl ExactSizeIterator<Item = &'a Value>,
    ) -> Result<(), Error> {
        self.check_arity(args.len())?;
        if let Some(validate) = self.syntax {
            validate(&mut args)?;
        }
        Ok(())
    }

    // r[impl eval.namespace]
    pub(crate) fn check_values(&self, values: &[Value]) -> Result<(), Error> {
        self.check_operands(values.iter())
    }

    // r[impl eval.namespace]
    pub(crate) fn check_form(&self, form: &im::Vector<Value>) -> Result<(), Error> {
        self.check_operands(form.iter().skip(1))
    }

    // r[impl eval.namespace]
    pub(crate) fn accepts_form(&self, form: &im::Vector<Value>) -> bool {
        self.check_form(form).is_ok()
    }

    // r[impl host.native]
    pub(crate) fn call<'a>(
        &'static self,
        scope: &'a mut Scope,
        form: &'a Value,
        args: Vec<Value>,
        ctx: Context,
    ) -> BoxFuture<'a, Step<Value>> {
        if let Err(error) = self.check_values(&args) {
            return Box::pin(async move { Err(error.into()) });
        }
        (self.handler)(Call { scope, form, ctx }, args)
    }
}
