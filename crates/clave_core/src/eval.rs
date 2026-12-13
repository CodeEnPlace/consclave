use crate::{Outcome, Value, Fault};
use futures::future::LocalBoxFuture;
#[derive(Clone)]
pub struct Scope;
pub struct Function;
impl Scope {
    pub fn initial() -> Self { Self }
}
pub fn evaluate(_scope: Scope, _form: Value) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async { Err("evaluator pending".to_owned()) })
}
pub async fn run(scope: Scope, source: &str) -> Result<(Scope, Value), Fault> {
    evaluate(scope, crate::read(source)?).await
}
