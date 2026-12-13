//! Thread-to-async bridge (issue #148, plan section 6.1): the one
//! seam from a blocking std thread / std::mpsc channel into a GPUI
//! foreground consumer task.
//!
//! Shape: a producer closure runs on a dedicated std thread and
//! sends owned values over a BridgeSender; a BridgeReceiver
//! awaits those values as a future inside a cx.spawn consumer.
//! This replaces the onboarding download precedent (producer
//! thread -> std mpsc -> 100 ms timer poll in a cx.spawn consumer,
//! downloads.rs) with a waker-driven receiver, so consumers block
//! on the channel instead of polling it (issue scope: no polling
//! subscriptions).
//!
//! Cancellation (guide docs/task.md Task ownership): the
//! consumer is a GPUI Task owned by the caller. Dropping the Task
//! cancels the consumer and drops the receiver. Run entities also
//! keep the producer cancel flag from spawn_thread_cancellable so
//! blocking loops observe cancellation (plan section 6.1
//! staleness rule). A producer that then tries to send gets a
//! send error and can stop; a producer that already finished its
//! synchronous loop finishes it, and the dropped Task simply
//! never applies its result.
//!
//! Shutdown: dropping every sender closes the receiver
//! (recv() returns None after draining queued items, std mpsc
//! FIFO order). Dropping the receiver closes the sender side:
//! later sends fail with the item handed back.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context as TaskContext, Poll, Waker};

/// Shared state between one bridge sender side and its receiver:
/// the std channel plus the consumer's registered waker and the
/// receiver-dropped flag.
struct BridgeShared {
    waker: Mutex<Option<Waker>>,
    receiver_dropped: Mutex<bool>,
}

/// Sending half of a bridge channel. Cloneable: clones feed the
/// same receiver. send never blocks (std mpsc semantics) and
/// wakes the consumer if it is parked in recv.
pub(crate) struct BridgeSender<T> {
    tx: mpsc::Sender<T>,
    shared: Arc<BridgeShared>,
}

impl<T> Clone for BridgeSender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            shared: self.shared.clone(),
        }
    }
}

impl<T> Drop for BridgeSender<T> {
    fn drop(&mut self) {
        // Closing the channel must wake a parked consumer: it
        // re-polls, drains any queued items, and sees the
        // closed state. A spurious wake (a clone dropping while
        // siblings remain) is harmless - the consumer re-parks.
        if let Some(waker) = self
            .shared
            .waker
            .lock()
            .expect("bridge waker poisoned")
            .take()
        {
            waker.wake();
        }
    }
}

impl<T> BridgeSender<T> {
    /// Queue one item for the consumer, waking it if parked.
    /// Returns the item back in the error when the receiver has
    /// been dropped (the consumer handle was cancelled) - the
    /// producer's cue to stop its loop.
    pub(crate) fn send(&self, item: T) -> Result<(), mpsc::SendError<T>> {
        if *self
            .shared
            .receiver_dropped
            .lock()
            .expect("bridge receiver flag poisoned")
        {
            return Err(mpsc::SendError(item));
        }
        self.tx.send(item)?;
        if let Some(waker) = self
            .shared
            .waker
            .lock()
            .expect("bridge waker poisoned")
            .take()
        {
            waker.wake();
        }
        Ok(())
    }
}

/// Receiving half of a bridge channel: an async stream of the
/// producer's items in strict send order. Awaiting recv()
/// returns None once every sender has dropped and the queue is
/// drained (closed-channel shutdown).
pub(crate) struct BridgeReceiver<T> {
    rx: mpsc::Receiver<T>,
    shared: Arc<BridgeShared>,
}

impl<T> BridgeReceiver<T> {
    /// Next queued item, or None when the channel is closed and
    /// drained. Use as: while let Some(item) = rx.recv().await
    pub(crate) async fn recv(&mut self) -> Option<T> {
        std::future::poll_fn(|cx| self.poll_recv(cx)).await
    }

    fn poll_recv(&mut self, cx: &mut TaskContext<'_>) -> Poll<Option<T>> {
        match self.rx.try_recv() {
            Ok(item) => Poll::Ready(Some(item)),
            Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
            Err(mpsc::TryRecvError::Empty) => {
                // Register before re-checking: a producer send
                // racing the registration either lands in the
                // re-check below or finds and wakes the stored
                // waker. Either way the wakeup is not lost.
                *self.shared.waker.lock().expect("bridge waker poisoned") =
                    Some(cx.waker().clone());
                match self.rx.try_recv() {
                    Ok(item) => Poll::Ready(Some(item)),
                    Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
                    Err(mpsc::TryRecvError::Empty) => Poll::Pending,
                }
            }
        }
    }
}

impl<T> Future for BridgeReceiver<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        self.get_mut().poll_recv(cx)
    }
}

impl<T> Drop for BridgeReceiver<T> {
    fn drop(&mut self) {
        *self
            .shared
            .receiver_dropped
            .lock()
            .expect("bridge receiver flag poisoned") = true;
        let _ = self
            .shared
            .waker
            .lock()
            .expect("bridge waker poisoned")
            .take();
    }
}

/// Create a bridge channel pair without spawning any thread: for
/// producers that already own their thread (or receiver) and only
/// need the async consumer side.
pub(crate) fn channel<T>() -> (BridgeSender<T>, BridgeReceiver<T>) {
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(BridgeShared {
        waker: Mutex::new(None),
        receiver_dropped: Mutex::new(false),
    });
    (
        BridgeSender {
            tx,
            shared: shared.clone(),
        },
        BridgeReceiver { rx, shared },
    )
}

/// Spawn the producer closure on a dedicated std thread with a
/// caller-supplied cancel flag (the engine dispatch service
/// shares one flag between its job guard and the thread).
pub(crate) fn spawn_thread_with_cancel<T: Send + 'static>(
    producer: impl FnOnce(BridgeSender<T>, Arc<AtomicBool>) + Send + 'static,
    cancel: Arc<AtomicBool>,
) -> BridgeReceiver<T> {
    let (tx, rx) = channel();
    std::thread::spawn(move || producer(tx, cancel));
    rx
}

/// Spawn the producer closure on a dedicated std thread and
/// return its receiver plus the cancel flag handed to the
/// producer. Setting the flag is the producer loop's cue to
/// stop; its sends also start failing once the consumer drops
/// the receiver.
pub(crate) fn spawn_thread_cancellable<T: Send + 'static>(
    producer: impl FnOnce(BridgeSender<T>, Arc<AtomicBool>) + Send + 'static,
) -> (BridgeReceiver<T>, Arc<AtomicBool>) {
    let cancel = Arc::new(AtomicBool::new(false));
    let rx = spawn_thread_with_cancel(producer, cancel.clone());
    (rx, cancel)
}

#[cfg(test)]
mod tests {
    use std::future::Future as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context as TaskContext, Poll, Wake, Waker};

    use super::channel;

    struct CountingWaker {
        wakes: AtomicUsize,
    }

    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.wakes.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn counting_waker() -> (Arc<CountingWaker>, Waker) {
        let counter = Arc::new(CountingWaker {
            wakes: AtomicUsize::new(0),
        });
        let waker = Waker::from(counter.clone());
        (counter, waker)
    }

    fn poll_once<F: std::future::Future + Unpin>(future: &mut F, waker: &Waker) -> Poll<F::Output> {
        std::pin::Pin::new(future).poll(&mut TaskContext::from_waker(waker))
    }

    /// Drive a recv future to completion with a yield loop: the
    /// producer runs on a real thread, so items arrive
    /// asynchronously; bounded so a broken bridge fails the test
    /// instead of hanging it.
    fn recv_blocking<T>(rx: &mut super::BridgeReceiver<T>) -> Option<T> {
        let (_counter, waker) = counting_waker();
        let mut future = Box::pin(rx.recv());
        for _ in 0..10_000 {
            if let Poll::Ready(output) = poll_once(&mut future, &waker) {
                return output;
            }
            std::thread::yield_now();
        }
        panic!("bridge receiver never became ready");
    }

    #[test]
    fn ordering_is_fifo_and_closure_ends_the_stream() {
        let (tx, mut rx) = channel::<i32>();
        let producer = std::thread::spawn(move || {
            for item in [10, 20, 30] {
                assert!(tx.send(item).is_ok());
            }
            // tx drops here: channel closes after draining.
        });
        assert_eq!(recv_blocking(&mut rx), Some(10));
        assert_eq!(recv_blocking(&mut rx), Some(20));
        assert_eq!(recv_blocking(&mut rx), Some(30));
        assert_eq!(recv_blocking(&mut rx), None);
        producer.join().expect("producer thread");
    }

    #[test]
    fn send_wakes_a_parked_consumer() {
        let (tx, mut rx) = channel::<i32>();
        let (counter, waker) = counting_waker();
        let mut future = Box::pin(rx.recv());
        // Empty channel parks and registers the waker.
        assert!(matches!(poll_once(&mut future, &waker), Poll::Pending));
        assert!(tx.send(7).is_ok());
        assert!(
            counter.wakes.load(Ordering::SeqCst) >= 1,
            "send must wake the parked consumer"
        );
        match poll_once(&mut future, &waker) {
            Poll::Ready(Some(7)) => {}
            other => panic!("expected Ready(Some(7)), got {other:?}"),
        }
    }

    #[test]
    fn dropping_the_receiver_fails_later_sends_and_hands_items_back() {
        let (tx, rx) = channel::<String>();
        drop(rx);
        match tx.send("hello".to_string()) {
            Err(err) => assert_eq!(err.0, "hello"),
            Ok(()) => panic!("send to a dropped receiver must fail"),
        }
    }

    #[test]
    fn dropping_all_senders_closes_an_empty_receiver() {
        let (tx, mut rx) = channel::<i32>();
        drop(tx);
        assert_eq!(recv_blocking(&mut rx), None);
    }

    #[test]
    fn producer_thread_observes_the_cancel_flag_and_channel_closes() {
        let (mut rx, cancel) = super::spawn_thread_cancellable(|tx, flag| {
            let _ = tx.send(9);
            // Park like a blocking recv loop until told to stop.
            while !flag.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
        });
        assert_eq!(recv_blocking(&mut rx), Some(9));
        cancel.store(true, Ordering::SeqCst);
        // Producer exits, drops its sender, channel closes.
        assert_eq!(recv_blocking(&mut rx), None);
    }
}
