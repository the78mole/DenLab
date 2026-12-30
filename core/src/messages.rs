//! Messages between the service and its drivers over ZeroMQ.
//!
//! The library `zeromq` 0.7 waits for its list of connections in two ways, one
//! of which blocks the thread. If several drivers connect or leave at the same
//! time on several threads, the task that would free the list can be waiting
//! for just this thread. Then no message gets through any more, not even the
//! one to switch off. On a single thread nobody ever has to wait for the list,
//! so everything that uses the socket runs on a thread of its own.
//!
//! @relation(ARCH-008, ARCH-009, scope=file)

use std::error::Error;

use tokio::sync::{mpsc, oneshot};
use zeromq::{RouterRecvHalf, RouterSendHalf, RouterSocket, Socket, SocketRecv, SocketSend};
use zeromq::{ZmqError, ZmqMessage};

/// Received messages that wait for the service. After that, the drivers wait.
const RECEIVED_WAITING: usize = 64;

/// What became of a message.
#[derive(Debug)]
pub enum Sent {
    Yes,
    /// The queue to the driver is full, so nothing was sent.
    QueueFull,
}

struct Outgoing {
    message: ZmqMessage,
    result: oneshot::Sender<Result<Sent, String>>,
}

/// Sends to the drivers. The thread ends when this is dropped.
pub struct Messages {
    pub endpoint: String,
    outgoing: mpsc::UnboundedSender<Outgoing>,
}

impl Messages {
    /// Waits for drivers on this computer only (SAF-020).
    pub async fn bind() -> Result<(Self, mpsc::Receiver<ZmqMessage>), Box<dyn Error>> {
        let (bound, endpoint) = oneshot::channel();
        let (outgoing, to_send) = mpsc::unbounded_channel();
        let (received, incoming) = mpsc::channel(RECEIVED_WAITING);
        std::thread::Builder::new()
            .name("messages".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let runtime = match runtime {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = bound.send(Err(error.to_string()));
                        return;
                    }
                };
                runtime.block_on(async {
                    let mut socket = RouterSocket::new();
                    let endpoint = socket.bind("tcp://127.0.0.1:0").await;
                    let endpoint = endpoint.map_err(|e| e.to_string());
                    let ok = endpoint.is_ok();
                    let _ = bound.send(endpoint);
                    if ok {
                        let (sender, receiver) = socket.split();
                        tokio::spawn(receive(receiver, received));
                        send(sender, to_send).await;
                    }
                });
            })?;
        let endpoint = endpoint.await??.to_string();
        Ok((Self { endpoint, outgoing }, incoming))
    }

    /// Messages are sent in the order of the calls.
    pub async fn send(&self, message: ZmqMessage) -> Result<Sent, String> {
        let ended = "the connection to the drivers has ended";
        let (result, sent) = oneshot::channel();
        self.outgoing
            .send(Outgoing { message, result })
            .map_err(|_| ended)?;
        sent.await.map_err(|_| ended)?
    }
}

async fn receive(mut receiver: RouterRecvHalf, received: mpsc::Sender<ZmqMessage>) {
    loop {
        match receiver.recv().await {
            Ok(message) => {
                if received.send(message).await.is_err() {
                    return;
                }
            }
            Err(error) => {
                eprintln!("The connection to the drivers has ended: {error}");
                return;
            }
        }
    }
}

/// Sends without waiting in the library: while its `send` waits for a full
/// queue, it holds a lock that this thread needs to go on. So it is only polled
/// once, and never awaited.
async fn send(mut sender: RouterSendHalf, mut to_send: mpsc::UnboundedReceiver<Outgoing>) {
    while let Some(Outgoing { message, result }) = to_send.recv().await {
        // Nobody waits for it any more, for example after a timeout.
        if result.is_closed() {
            continue;
        }
        let sent = tokio::select! {
            biased;
            sent = sender.send(message) => sent.map(|()| Sent::Yes).map_err(|e: ZmqError| e.to_string()),
            _ = std::future::ready(()) => Ok(Sent::QueueFull),
        };
        let _ = result.send(sent);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::task::JoinSet;
    use tokio::time::timeout;
    use zeromq::DealerSocket;

    use super::*;

    /// Drivers that connect and leave at the same time must not block it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn many_drivers_connect_and_leave_at_the_same_time() {
        let (messages, mut incoming) = Messages::bind().await.unwrap();
        for _ in 0..5 {
            let mut drivers = JoinSet::new();
            for _ in 0..20 {
                let endpoint = messages.endpoint.clone();
                drivers.spawn(async move {
                    let mut socket = DealerSocket::new();
                    socket.connect(&endpoint).await.unwrap();
                    socket.send("hello".into()).await.unwrap();
                    socket.recv().await.unwrap();
                });
            }
            let answered = async {
                for _ in 0..20 {
                    // Begins with the driver's name, so it goes back there.
                    let hello = incoming.recv().await.unwrap();
                    assert!(matches!(messages.send(hello).await, Ok(Sent::Yes)));
                }
                while let Some(driver) = drivers.join_next().await {
                    driver.unwrap();
                }
            };
            let answered = timeout(Duration::from_secs(10), answered).await;
            answered.expect("messages do not get through any more");
        }
    }

    #[tokio::test]
    async fn sending_to_an_unknown_driver_is_an_error() {
        let (messages, _incoming) = Messages::bind().await.unwrap();
        let mut message = ZmqMessage::from("nobody");
        message.push_back("hello".into());
        let error = messages.send(message).await.unwrap_err();
        assert!(error.contains("not found"), "{error}");
    }
}
