//! One thread publishes persistent roots. Reader tasks retain their root across suspension.
use crate::{Error, Object, Scope, Value, evaluate_read_only, force};
use futures::{FutureExt, future::RemoteHandle};
use std::{io, marker::PhantomData, num::NonZeroUsize, rc::Rc};
use tokio::runtime::{Builder, Runtime};

// r[impl interpreter.readers]
pub struct Interpreter {
    root: Object,
    readers: Option<Runtime>,
    // Publication belongs to the thread that opened the interpreter.
    owner: PhantomData<Rc<()>>,
}

// r[impl interpreter.readers]
impl Interpreter {
    // r[impl kernel.evaluation-stack]
    pub const STACK_BYTES: usize = 32 * 1024 * 1024;

    // r[impl interpreter.readers]
    pub fn new(root: Object, workers: NonZeroUsize) -> io::Result<Self> {
        let readers = Builder::new_multi_thread()
            .worker_threads(workers.get())
            .thread_name("clave-reader")
            .thread_stack_size(Self::STACK_BYTES)
            .enable_all()
            .build()?;
        Ok(Self {
            root,
            readers: Some(readers),
            owner: PhantomData,
        })
    }

    // r[impl interpreter.readers]
    pub fn root(&self) -> &Object {
        &self.root
    }

    // r[impl interpreter.readers]
    pub fn publish(&mut self, root: Object) {
        self.root = root;
    }

    // r[impl interpreter.readers]
    /// Dropping the returned handle cancels a suspended read. Only the resulting value leaves the reader.
    pub fn read(
        &self,
        mut scope: Scope,
        form: Value,
        preview: bool,
    ) -> RemoteHandle<Result<Value, Error>> {
        scope.globals = self.root.clone();
        let (task, result) = async move {
            let value = evaluate_read_only(&scope, &form).await?;
            force(value, preview).await
        }
        .remote_handle();
        self.readers.as_ref().unwrap().spawn(task);
        result
    }
}

// r[impl interpreter.readers]
impl Drop for Interpreter {
    // r[impl interpreter.readers]
    fn drop(&mut self) {
        if let Some(pool) = self.readers.take() {
            pool.shutdown_background();
        }
    }
}
