//! Client side of the existing run and query protocols.
use super::{exchange, identity, message, query, validate_source};
use iroh::{
    Endpoint, EndpointId,
    endpoint::{Connection, RecvStream, presets},
};
use tokio::io::{AsyncBufReadExt, BufReader, Lines};

/// Query streams share a single QUIC connection. Run uses its own ALPN on the same endpoint.
#[derive(Clone)]
pub(crate) struct Client {
    endpoint: Endpoint,
    queries: Connection,
}

// r[impl tui.transport]
impl Client {
    pub(crate) async fn connect(peer: &str) -> Result<Self, String> {
        let peer: EndpointId = peer.parse().map_err(message)?;
        let endpoint = Endpoint::bind(presets::N0).await.map_err(message)?;
        match endpoint.connect(identity::address(peer), query::ALPN).await {
            Ok(queries) => Ok(Self { endpoint, queries }),
            Err(err) => {
                endpoint.close().await;
                Err(message(err))
            }
        }
    }

    pub(crate) async fn run(&self, source: &str) -> Result<String, String> {
        exchange(&self.endpoint, self.queries.remote_id(), source).await
    }

    pub(crate) async fn subscribe(&self, source: &str) -> Result<Subscription, String> {
        validate_source(source)?;
        let (mut send, recv) = self.queries.open_bi().await.map_err(message)?;
        send.write_all(source.as_bytes()).await.map_err(message)?;
        send.finish().map_err(message)?;
        Ok(Subscription {
            frames: BufReader::new(recv).lines(),
        })
    }

    pub(crate) async fn close(&self) {
        self.queries.close(0u32.into(), b"query complete");
        self.endpoint.close().await;
    }
}

/// Dropping the QUIC receive stream cancels this subscription while leaving sibling streams live.
pub(crate) struct Subscription {
    frames: Lines<BufReader<RecvStream>>,
}

impl Subscription {
    pub(crate) async fn next(&mut self) -> Result<String, String> {
        let mut frame = self
            .frames
            .next_line()
            .await
            .map_err(message)?
            .ok_or("query stream ended")?;
        match frame.as_bytes().first() {
            Some(0) => {
                frame.remove(0);
                Ok(frame)
            }
            Some(1) => {
                frame.remove(0);
                Err(frame)
            }
            _ => Err("invalid Clave query frame".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{network, store::Store};

    // r[verify tui.transport]
    #[tokio::test]
    async fn one_shot_updates_active_subscriptions_and_failed_query_is_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        let peer = network::identity::key(&path).unwrap().public();
        let store = Store::open(&path).await.unwrap();
        let exercise = async {
            while network::identity::address(peer).ip_addrs().next().is_none() {
                tokio::task::yield_now().await;
            }
            let client = Client::connect(&peer.to_string()).await.unwrap();
            client.run("(let n 1)").await.unwrap();
            let mut n = client.subscribe("n").await.unwrap();
            assert_eq!(n.next().await.unwrap(), "1");
            let mut rejected = client.subscribe("(let other 2)").await.unwrap();
            assert!(rejected.next().await.unwrap_err().contains("error"));
            drop(rejected);
            client.run("(let n 2)").await.unwrap();
            assert_eq!(n.next().await.unwrap(), "2");
            drop(n);
            let mut again = client.subscribe("n").await.unwrap();
            assert_eq!(again.next().await.unwrap(), "2");
            assert!(client.run("other").await.is_err());
            drop(again);
            client.close().await;
        };
        tokio::select! {
            result = network::serve(store) => panic!("server stopped: {result:?}"),
            result = tokio::time::timeout(std::time::Duration::from_secs(20), exercise) => result.unwrap(),
        }
    }
}
