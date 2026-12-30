#![recursion_limit = "256"]

use clave_lang::{
    Call, Error, Host, Interpreter, NativeEffect::Pure, Primitive, Scope, Step, Value, evaluate,
    read,
};
use futures::{FutureExt, executor::block_on, future::BoxFuture};
use std::{
    num::NonZeroUsize,
    sync::{Arc, OnceLock, mpsc},
    thread,
    time::Duration,
};

// r[verify interpreter.readers]
type Arrival = mpsc::Sender<(thread::ThreadId, mpsc::Sender<()>)>;
// r[verify interpreter.readers]
static ARRIVAL: OnceLock<Arrival> = OnceLock::new();
// r[verify interpreter.readers]
const DEADLINE: Duration = Duration::from_secs(5);

// r[verify interpreter.readers]
// r[verify host.native]
fn identify(call: Call<'_>, _: Vec<Value>) -> BoxFuture<'_, Step<Value>> {
    async move {
        let (release, wait) = mpsc::channel();
        ARRIVAL
            .get()
            .unwrap()
            .send((thread::current().id(), release))
            .unwrap();
        wait.recv_timeout(DEADLINE).unwrap();
        Ok(call.lookup("x").unwrap().clone())
    }
    .boxed()
}

// r[verify host.native]
struct ThreadProbe;
// r[verify host.native]
impl Host for ThreadProbe {
    // r[verify host.native]
    fn pure_native(&self, name: &str) -> bool {
        name == "identify"
    }
    // r[verify host.native]
    fn call(&self, _: &Value, _: Vec<Value>) -> Result<Value, Error> {
        Err(Error::NoHost)
    }
}

// r[verify host.native]
static IDENTIFY: Primitive = Primitive::function("identify", Pure, identify);

// r[verify interpreter.readers]
// r[verify value.persistence]
// r[verify host.native]
#[test]
fn readers_use_distinct_threads_and_keep_their_snapshot_across_publication() {
    let mut scope = Scope {
        host: Some(Arc::new(ThreadProbe)),
        ..Scope::default()
    };
    scope.bind_global("x", Value::num(1.)).unwrap();
    scope.install(&IDENTIFY).unwrap();
    let mut interpreter =
        Interpreter::new(scope.globals.clone(), NonZeroUsize::new(2).unwrap()).unwrap();
    let (tx, arrivals) = mpsc::channel();
    ARRIVAL.set(tx).unwrap();
    let form = read("(identify)").unwrap();
    let first = interpreter.read(scope.clone(), form.clone(), true);
    let second = interpreter.read(scope.clone(), form, true);
    let (a, release_a) = arrivals.recv_timeout(DEADLINE).unwrap();
    let (b, release_b) = arrivals.recv_timeout(DEADLINE).unwrap();
    assert_ne!(a, b);
    assert_ne!(a, thread::current().id());
    assert_ne!(b, thread::current().id());
    let (next, _) = block_on(evaluate(scope.clone(), &read("(let x 2)").unwrap())).unwrap();
    interpreter.publish(next.globals);
    release_a.send(()).unwrap();
    release_b.send(()).unwrap();
    assert_eq!(block_on(first).unwrap(), Value::num(1.));
    assert_eq!(block_on(second).unwrap(), Value::num(1.));
    assert_eq!(
        block_on(interpreter.read(scope.clone(), Value::sym("x"), true)).unwrap(),
        Value::num(2.)
    );
    assert!(matches!(
        block_on(interpreter.read(scope, read("(let x 3)").unwrap(), true)),
        Err(Error::ReadOnly(_))
    ));
}

// r[verify volatile.demand]
#[test]
fn demanding_plain_collections_preserves_their_persistent_storage() {
    use clave_lang::{Value, force};
    let list = Value::list((0..256).map(|i| Value::num(i as f64)));
    let Value::List(original) = &list else {
        unreachable!()
    };
    let Value::List(ready) = block_on(force(list.clone(), false)).unwrap() else {
        unreachable!()
    };
    assert!(original.ptr_eq(&ready));

    let map = clave_lang::read("{a 1}").unwrap();
    let Value::Map(original) = &map else {
        unreachable!()
    };
    let Value::Map(ready) = block_on(force(map.clone(), false)).unwrap() else {
        unreachable!()
    };
    assert!(original.entries.ptr_eq(&ready.entries));
}
