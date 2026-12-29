//! A native definition owns its operand convention, handler and effect policy.
use crate::{
    Scope, Value,
    eval::{self, Context, Step},
};
use futures::future::BoxFuture;

// r[impl host.native]
pub type Handler = for<'a> fn(Call<'a>, Vec<Value>) -> BoxFuture<'a, Step<Value>>;

// r[impl host.native]
pub struct Call<'a> {
    pub(crate) scope: &'a mut Scope,
    pub(crate) form: &'a Value,
    pub(crate) primitive: &'static Primitive,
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

// r[impl host.native]
pub struct Primitive {
    pub name: &'static str,
    pub(crate) mode: Mode,
    effect: NativeEffect,
    handler: Handler,
}

// r[impl host.native]
impl Primitive {
    // r[impl function.operands]
    pub const fn function(name: &'static str, effect: NativeEffect, handler: Handler) -> Self {
        Self {
            name,
            mode: Mode::Eager,
            effect,
            handler,
        }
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

    // r[impl host.native]
    pub(crate) fn approved(&self, scope: &Scope) -> bool {
        self.effect == NativeEffect::Pure
            && scope
                .host
                .as_ref()
                .is_some_and(|host| host.pure_native(self.name))
    }

    // r[impl host.native]
    pub(crate) fn call<'a>(
        &'static self,
        scope: &'a mut Scope,
        form: &'a Value,
        args: Vec<Value>,
        ctx: Context,
    ) -> BoxFuture<'a, Step<Value>> {
        (self.handler)(
            Call {
                scope,
                form,
                primitive: self,
                ctx,
            },
            args,
        )
    }
}
