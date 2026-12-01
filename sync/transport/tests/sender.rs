use std::{
    sync::{
        mpsc::{self, TryRecvError},
        Arc,
    },
    thread,
};

use exact_sync_transport::{Exchange, Sender};

type Outcome = Result<Vec<u8>, &'static str>;

struct Controlled {
    requests: mpsc::Sender<Vec<u8>>,
    replies: mpsc::Receiver<Outcome>,
}

impl Exchange for Controlled {
    type Error = &'static str;

    fn exchange(&mut self, request: &[u8]) -> Outcome {
        self.requests
            .send(request.to_vec())
            .map_err(|_| "request receiver closed")?;
        self.replies.recv().map_err(|_| "reply sender closed")?
    }
}

struct Peer {
    requests: mpsc::Receiver<Vec<u8>>,
    replies: mpsc::Sender<Outcome>,
}

fn controlled_sender() -> (Sender, Peer, mpsc::Receiver<Outcome>) {
    let (send_request, requests) = mpsc::channel();
    let (replies, recv_reply) = mpsc::channel();
    let (send_done, done) = mpsc::channel();
    let sender = Sender::start(
        Controlled {
            requests: send_request,
            replies: recv_reply,
        },
        move |result| {
            assert_eq!(thread::current().name(), Some("exact.sync.send"));
            let _ = send_done.send(result);
        },
    )
    .unwrap();
    (sender, Peer { requests, replies }, done)
}

#[test]
fn results_reach_done_once_in_order() {
    let (sender, peer, done) = controlled_sender();

    assert_eq!(sender.send(vec![1]), Ok(()));
    assert_eq!(peer.requests.recv().unwrap(), vec![1]);
    peer.replies.send(Ok(vec![11])).unwrap();
    assert_eq!(done.recv().unwrap(), Ok(vec![11]));

    assert_eq!(sender.send(vec![2]), Ok(()));
    assert_eq!(peer.requests.recv().unwrap(), vec![2]);
    peer.replies.send(Ok(vec![22])).unwrap();
    assert_eq!(done.recv().unwrap(), Ok(vec![22]));

    drop(sender);
    assert_eq!(done.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn a_second_request_is_returned_until_the_first_exchange_finishes() {
    let (sender, peer, done) = controlled_sender();

    assert_eq!(sender.send(vec![1]), Ok(()));
    assert_eq!(peer.requests.recv().unwrap(), vec![1]);
    let second = sender.send(vec![2, 3]);
    peer.replies.send(Ok(vec![11])).unwrap();
    assert_eq!(done.recv().unwrap(), Ok(vec![11]));
    assert_eq!(second, Err(vec![2, 3]));

    assert_eq!(sender.send(second.unwrap_err()), Ok(()));
    assert_eq!(peer.requests.recv().unwrap(), vec![2, 3]);
    peer.replies.send(Ok(vec![22])).unwrap();
    assert_eq!(done.recv().unwrap(), Ok(vec![22]));
}

#[test]
fn dropping_an_idle_sender_ends_its_thread() {
    let (sender, peer, done) = controlled_sender();

    drop(sender);
    assert_eq!(peer.requests.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(done.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn dropping_a_busy_sender_finishes_the_exchange_and_callback() {
    let (sender, peer, done) = controlled_sender();
    let sender = Arc::new(sender);
    let dropping = Arc::downgrade(&sender);

    assert_eq!(sender.send(vec![1]), Ok(()));
    assert_eq!(peer.requests.recv().unwrap(), vec![1]);
    thread::scope(|scope| {
        scope.spawn(move || {
            // The last owner starts dropping while the exchange is still blocked.
            while dropping.strong_count() != 0 {
                thread::yield_now();
            }
            peer.replies.send(Ok(vec![11])).unwrap();
        });
        drop(sender);
        assert_eq!(done.try_recv(), Ok(Ok(vec![11])));
        assert_eq!(done.try_recv(), Err(TryRecvError::Disconnected));
    });
}

#[test]
fn exchange_errors_reach_done() {
    let (sender, peer, done) = controlled_sender();

    assert_eq!(sender.send(vec![1]), Ok(()));
    assert_eq!(peer.requests.recv().unwrap(), vec![1]);
    peer.replies.send(Err("exchange failed")).unwrap();
    drop(sender);

    assert_eq!(done.try_recv(), Ok(Err("exchange failed")));
    assert_eq!(done.try_recv(), Err(TryRecvError::Disconnected));
}
