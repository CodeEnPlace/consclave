//! Each displayed projection owns a stream. Late frames must never update its replacement.
use crate::network::client::Client;
use std::collections::HashMap;
use tokio::{sync::mpsc, task::JoinHandle};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Topic {
    Sidebar,
    Browser,
    History,
    Render,
    Completions,
}
pub(super) struct Update {
    pub topic: Topic,
    pub(super) generation: u64,
    pub data: Result<String, String>,
}
struct Stream {
    source: String,
    generation: u64,
    task: JoinHandle<()>,
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.task.abort();
    }
}
#[derive(Default)]
pub(super) struct Watches {
    streams: HashMap<Topic, Stream>,
    generation: u64,
}
impl Watches {
    pub fn clear(&mut self) {
        self.streams.clear();
    }
    pub fn current(&self, msg: &Update) -> bool {
        self.streams
            .get(&msg.topic)
            .is_some_and(|w| w.generation == msg.generation)
    }
    pub fn sync(
        &mut self,
        client: &Client,
        tx: &mpsc::Sender<Update>,
        desired: Vec<(Topic, String)>,
    ) {
        self.streams
            .retain(|topic, _| desired.iter().any(|(t, _)| topic == t));
        for (topic, source) in desired {
            if self
                .streams
                .get(&topic)
                .is_some_and(|old| old.source == source)
            {
                continue;
            }
            self.generation += 1;
            let generation = self.generation;
            let client = client.clone();
            let tx = tx.clone();
            let expression = source.clone();
            let task = tokio::spawn(async move {
                let consume = async {
                    let mut sub = client.subscribe(&expression).await?;
                    let mut previous = None;
                    loop {
                        let value = sub.next().await?;
                        if previous.as_ref() == Some(&value) {
                            continue;
                        }
                        previous = Some(value.clone());
                        if tx
                            .send(Update {
                                topic,
                                generation,
                                data: Ok(value),
                            })
                            .await
                            .is_err()
                        {
                            return Ok::<(), String>(());
                        }
                    }
                };
                if let Err(e) = consume.await {
                    let _ = tx
                        .send(Update {
                            topic,
                            generation,
                            data: Err(e),
                        })
                        .await;
                }
            });
            self.streams.insert(
                topic,
                Stream {
                    source,
                    generation,
                    task,
                },
            );
        }
    }
}
