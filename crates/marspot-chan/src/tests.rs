use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

#[test]
fn fifo_and_queued_messages_outlive_the_senders() {
    let (tx, rx) = channel();
    let tx2 = tx.clone();
    tx.send(1).unwrap();
    tx2.send(2).unwrap();
    drop(tx);
    tx2.send(3).unwrap();
    drop(tx2);
    assert_eq!(rx.iter().collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(rx.recv(), Err(RecvError));
    assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(rx.recv_timeout(Duration::from_millis(1)), Err(RecvTimeoutError::Disconnected));
}

#[test]
fn empty_and_timeout() {
    let (tx, rx) = channel::<u8>();
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    let t = Instant::now();
    assert_eq!(rx.recv_timeout(Duration::from_millis(30)), Err(RecvTimeoutError::Timeout));
    assert!(t.elapsed() >= Duration::from_millis(30));
    assert_eq!(rx.try_iter().count(), 0);
    drop(tx);
}

#[test]
fn a_huge_timeout_waits_like_recv() {
    let (tx, rx) = channel();
    let h = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        tx.send(7u8).unwrap();
    });
    assert_eq!(rx.recv_timeout(Duration::MAX), Ok(7));
    h.join().unwrap();
}

#[test]
fn recv_wakes_on_send_and_on_the_last_drop() {
    let (tx, rx) = channel();
    let h = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        tx.send(5u32).unwrap();
        thread::sleep(Duration::from_millis(20));
    });
    assert_eq!(rx.recv(), Ok(5));
    assert_eq!(rx.recv(), Err(RecvError));
    h.join().unwrap();
}

#[test]
fn bounded_full_blocks_until_space() {
    let (tx, rx) = sync_channel(2);
    tx.send(1).unwrap();
    tx.try_send(2).unwrap();
    assert_eq!(tx.try_send(3), Err(TrySendError::Full(3)));
    let h = thread::spawn(move || {
        tx.send(3).unwrap();
        tx.send(4).unwrap();
    });
    thread::sleep(Duration::from_millis(20));
    assert_eq!(rx.recv(), Ok(1));
    assert_eq!(rx.into_iter().collect::<Vec<_>>(), vec![2, 3, 4]);
    h.join().unwrap();
}

#[test]
fn a_blocked_sender_sees_the_receiver_go() {
    let (tx, rx) = sync_channel(1);
    tx.send(1).unwrap();
    let h = thread::spawn(move || tx.send(2));
    thread::sleep(Duration::from_millis(20));
    drop(rx);
    assert_eq!(h.join().unwrap(), Err(SendError(2)));
}

#[test]
fn dropping_the_receiver_drops_the_queue_and_refuses_sends() {
    struct Counted<'a>(&'a AtomicUsize);
    impl Drop for Counted<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let dropped = AtomicUsize::new(0);
    let (tx, rx) = channel();
    tx.send(Counted(&dropped)).unwrap();
    tx.send(Counted(&dropped)).unwrap();
    drop(rx);
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
    assert!(tx.send(Counted(&dropped)).is_err());
    assert_eq!(dropped.load(Ordering::SeqCst), 3);
    let (stx, srx) = sync_channel(1);
    drop(srx);
    assert_eq!(stx.try_send(1), Err(TrySendError::Disconnected(1)));
}

#[test]
fn many_senders_one_receiver() {
    let (tx, rx) = sync_channel(4);
    let hs: Vec<_> = (0..4)
        .map(|k| {
            let tx = tx.clone();
            thread::spawn(move || {
                for i in 0..1000 {
                    tx.send(k * 1000 + i).unwrap();
                }
            })
        })
        .collect();
    drop(tx);
    let mut got: Vec<u32> = rx.iter().collect();
    for h in hs {
        h.join().unwrap();
    }
    got.sort_unstable();
    assert_eq!(got, (0..4000).collect::<Vec<_>>());
}

// Compile-time: a receiver is Send and not Sync, like std's; the
// senders are both.  `<Receiver<u8> as NotSync<_>>` names one impl when
// the type is not Sync and is ambiguous, an error, when it is.
trait NotSync<A> {
    fn check() {}
}
impl<T: ?Sized> NotSync<()> for T {}
struct IfSync;
impl<T: ?Sized + Sync> NotSync<IfSync> for T {}
const _: fn() = || {
    fn send_sync<T: Send + Sync>() {}
    fn send<T: Send>() {}
    <Receiver<u8> as NotSync<_>>::check();
    send::<Receiver<u8>>();
    send_sync::<Sender<u8>>();
    send_sync::<SyncSender<u8>>();
};

#[test]
fn a_receiver_moved_to_another_thread_gets_what_was_sent() {
    let (tx, rx) = sync_channel(1);
    let h = thread::spawn(move || rx.iter().collect::<Vec<u32>>());
    for i in 0..100 {
        tx.send(i).unwrap();
    }
    drop(tx);
    assert_eq!(h.join().unwrap(), (0..100).collect::<Vec<_>>());
}

#[test]
fn a_timed_wait_ends_when_the_last_sender_goes() {
    let (tx, rx) = channel::<u8>();
    let h = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        drop(tx);
    });
    let t = Instant::now();
    assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Err(RecvTimeoutError::Disconnected));
    assert!(t.elapsed() < Duration::from_secs(5), "waited {:?}", t.elapsed());
    h.join().unwrap();
}

#[test]
fn try_iter_takes_what_is_queued_and_stops() {
    let (tx, rx) = channel();
    for i in 0..5 {
        tx.send(i).unwrap();
    }
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
    tx.send(5).unwrap();
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![5]);
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
}
