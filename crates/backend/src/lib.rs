pub mod carry;
pub mod highlight;
pub mod repo;
pub mod service;
pub mod store;
pub mod view;
pub mod watch;

use review_core::api::{Request, Transport, Update};
use tokio::sync::mpsc;

pub use repo::load::UserConfig;
pub use service::StartOptions;

/// The in-process connection between an interface and the backend.
pub struct ChannelTransport {
    requests: mpsc::UnboundedSender<Request>,
    updates: mpsc::UnboundedReceiver<Update>,
}

/// Starts the backend on the current tokio runtime. Must be called inside one.
pub fn start(options: StartOptions) -> ChannelTransport {
    let (requests, request_receiver) = mpsc::unbounded_channel();
    let (update_sender, updates) = mpsc::unbounded_channel();
    tokio::spawn(service::run(options, request_receiver, update_sender));
    ChannelTransport { requests, updates }
}

impl Transport for ChannelTransport {
    fn send(&self, request: Request) {
        let _ = self.requests.send(request);
    }

    async fn receive(&mut self) -> Option<Update> {
        self.updates.recv().await
    }
}
