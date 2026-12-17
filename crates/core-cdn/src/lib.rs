pub mod discovery;
mod pool;
mod prober;

use std::{future::Future, pin::Pin};

pub use pool::{CdnPool, PersistedScore, PoolOptions, PrewarmedNode};
pub use prober::{ProbeOutcome, ProbeTarget, probe_node};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteKind {
    ReadQuery,
    StickyWrite,
}

pub trait RequestGate: Send + Sync {
    fn acquire(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
    fn observe(&self, status: u16);
}

pub type QueryFeedback = ProbeOutcome;
