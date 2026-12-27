//! Response-body read inactivity and absolute total deadline enforcement.
//!
//! Timers start on the consuming runtime's first poll; the total deadline
//! remains absolute and takes precedence when expired.

use std::future::Future as _;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_core::Stream;
use pin_project_lite::pin_project;
use tokio::time::{Instant, Sleep};

use crate::body::BoxBytesStream;
use crate::error::{Error, Result};
use crate::timeout::{ResponseDeadline, TimeoutPhase};

pub(crate) struct BodyDeadlineGate {
    read: Option<Duration>,
    read_sleep: Option<Pin<Box<Sleep>>>,
    total: Option<ResponseDeadline>,
    total_sleep: Option<Pin<Box<Sleep>>>,
    started: bool,
}

impl BodyDeadlineGate {
    pub(crate) fn new(read: Option<Duration>, total: Option<ResponseDeadline>) -> Self {
        Self {
            read,
            read_sleep: None,
            total,
            total_sleep: None,
            started: false,
        }
    }

    pub(crate) fn read_timeout(&self) -> Option<Duration> {
        self.read
    }

    fn total_timeout_error(total: &ResponseDeadline) -> Error {
        Error::Timeout {
            phase: TimeoutPhase::Total,
            elapsed: total.elapsed(),
        }
    }

    pub(crate) fn start(&mut self) -> Option<Error> {
        if self.started {
            return None;
        }
        self.started = true;
        if let Some(total) = self.total.as_ref() {
            if total.is_expired() {
                return Some(Self::total_timeout_error(total));
            }
            let tokio_deadline = Instant::from_std(total.deadline());
            self.total_sleep = Some(Box::pin(tokio::time::sleep_until(tokio_deadline)));
        }
        if let Some(read) = self.read {
            self.read_sleep = Some(Box::pin(tokio::time::sleep(read)));
        }
        None
    }

    pub(crate) fn check_total(&mut self) -> Option<Error> {
        let expired = match self.total.as_ref() {
            Some(total) if total.is_expired() => Some(Self::total_timeout_error(total)),
            _ => None,
        };
        if expired.is_some() {
            self.clear_timers();
        }
        expired
    }

    pub(crate) fn on_ready(&mut self) -> Option<Error> {
        if let Some(error) = self.check_total() {
            return Some(error);
        }
        if let (Some(read_sleep), Some(read)) = (self.read_sleep.as_mut(), self.read.as_ref()) {
            let next = crate::timeout::saturating_tokio_now_plus(*read);
            read_sleep.as_mut().reset(next);
        }
        None
    }

    pub(crate) fn clear_timers(&mut self) {
        self.read_sleep = None;
        self.total_sleep = None;
    }

    pub(crate) fn poll_pending(&mut self, cx: &mut Context<'_>) -> Poll<Error> {
        let total_fired = match self.total_sleep.as_mut() {
            Some(sleep) => sleep.as_mut().poll(cx).is_ready(),
            None => false,
        };
        if total_fired {
            if let Some(total) = self.total.as_ref() {
                let error = Self::total_timeout_error(total);
                self.clear_timers();
                return Poll::Ready(error);
            }
        }
        if let (Some(read_sleep), Some(read)) = (self.read_sleep.as_mut(), self.read.as_ref()) {
            if read_sleep.as_mut().poll(cx).is_ready() {
                let elapsed = *read;
                self.clear_timers();
                return Poll::Ready(Error::Timeout {
                    phase: TimeoutPhase::Read,
                    elapsed,
                });
            }
        }
        Poll::Pending
    }
}

pin_project! {
    /// Stream wrapper enforcing read inactivity and total deadlines.
    ///
    /// Fuses after a timeout error; dropping remains cancellation.
    #[must_use = "streams do nothing unless polled"]
    pub struct BodyTimeoutStream<S> {
        #[pin]
        inner: S,
        gate: BodyDeadlineGate,
        timed_out: bool,
    }
}

impl<S> BodyTimeoutStream<S> {
    /// Wrap `stream` with an optional per-chunk read timeout and an
    /// optional absolute total deadline.
    pub(crate) fn new(stream: S, read: Option<Duration>, total: Option<ResponseDeadline>) -> Self {
        Self {
            inner: stream,
            gate: BodyDeadlineGate::new(read, total),
            timed_out: false,
        }
    }
}

impl<S> Stream for BodyTimeoutStream<S>
where
    S: Stream<Item = Result<Bytes>>,
{
    type Item = Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let mut me = self.project();

        if *me.timed_out {
            return Poll::Ready(None);
        }

        if let Some(error) = me.gate.start() {
            *me.timed_out = true;
            return Poll::Ready(Some(Err(error)));
        }

        if let Some(error) = me.gate.check_total() {
            *me.timed_out = true;
            return Poll::Ready(Some(Err(error)));
        }

        match me.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(bytes))) => {
                if let Some(error) = me.gate.on_ready() {
                    *me.timed_out = true;
                    return Poll::Ready(Some(Err(error)));
                }
                Poll::Ready(Some(Ok(bytes)))
            }
            Poll::Ready(Some(Err(error))) => {
                me.gate.clear_timers();
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(None) => {
                me.gate.clear_timers();
                Poll::Ready(None)
            }
            Poll::Pending => match me.gate.poll_pending(cx) {
                Poll::Ready(error) => {
                    *me.timed_out = true;
                    Poll::Ready(Some(Err(error)))
                }
                Poll::Pending => Poll::Pending,
            },
        }
    }
}

/// Wrap a response stream with read and/or total deadlines.
pub(crate) fn body_timeout_stream(
    stream: BoxBytesStream,
    read: Option<Duration>,
    total: Option<ResponseDeadline>,
) -> BoxBytesStream {
    if read.is_none() && total.is_none() {
        return stream;
    }
    Box::pin(BodyTimeoutStream::new(stream, read, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream, StreamExt};

    #[tokio::test]
    async fn total_only_stall_reports_total() {
        let inner = stream::pending::<Result<Bytes>>();
        let deadline = ResponseDeadline::new(
            std::time::Instant::now() + Duration::from_millis(40),
            Duration::from_millis(40),
        );
        let mut s = Box::pin(BodyTimeoutStream::new(inner, None, Some(deadline)));
        let err = s.next().await.unwrap().unwrap_err();
        assert!(matches!(
            err,
            Error::Timeout {
                phase: TimeoutPhase::Total,
                ..
            }
        ));
        assert!(s.next().await.is_none());
    }

    #[tokio::test]
    async fn already_expired_total_wins_without_polling_inner() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let polls = Arc::new(AtomicUsize::new(0));
        let polls_inner = polls.clone();
        let inner = stream::unfold((), move |()| {
            let polls_inner = polls_inner.clone();
            async move {
                polls_inner.fetch_add(1, Ordering::SeqCst);
                Some((Ok(Bytes::from_static(b"late")), ()))
            }
        });
        let deadline = ResponseDeadline::new(
            std::time::Instant::now()
                .checked_sub(Duration::from_millis(1))
                .unwrap_or_else(std::time::Instant::now),
            Duration::from_millis(10),
        );
        let mut s = Box::pin(BodyTimeoutStream::new(inner, None, Some(deadline)));
        // Delay first poll until after the deadline; the ready inner chunk
        // must not extend the request.
        tokio::time::sleep(Duration::from_millis(5)).await;
        let err = s.next().await.unwrap().unwrap_err();
        assert!(matches!(
            err,
            Error::Timeout {
                phase: TimeoutPhase::Total,
                ..
            }
        ));
        assert_eq!(polls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn read_wins_when_shorter() {
        let inner = stream::pending::<Result<Bytes>>();
        let deadline = ResponseDeadline::new(
            std::time::Instant::now() + Duration::from_secs(5),
            Duration::from_secs(5),
        );
        let mut s = Box::pin(BodyTimeoutStream::new(
            inner,
            Some(Duration::from_millis(30)),
            Some(deadline),
        ));
        let err = s.next().await.unwrap().unwrap_err();
        assert!(matches!(
            err,
            Error::Timeout {
                phase: TimeoutPhase::Read,
                ..
            }
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn total_wins_when_shorter_despite_trickle() {
        // Chunks arrive within the read budget but aggregate past total.
        let inner = stream::unfold(0, |i| async move {
            if i < 10 {
                tokio::time::sleep(Duration::from_millis(10)).await;
                Some((Ok(Bytes::from_static(b"x")), i + 1))
            } else {
                None
            }
        });
        let deadline = ResponseDeadline::new(
            std::time::Instant::now() + Duration::from_millis(45),
            Duration::from_millis(45),
        );
        let mut s = Box::pin(BodyTimeoutStream::new(
            inner,
            Some(Duration::from_secs(5)),
            Some(deadline),
        ));
        let mut saw_total = false;
        while let Some(item) = s.next().await {
            if let Err(Error::Timeout {
                phase: TimeoutPhase::Total,
                ..
            }) = item
            {
                saw_total = true;
                break;
            }
        }
        assert!(saw_total, "trickle must not extend total");
    }

    #[tokio::test]
    async fn read_timer_resets_per_chunk() {
        let inner = stream::iter(vec![
            Ok(Bytes::from_static(b"a")),
            Ok(Bytes::from_static(b"b")),
        ]);
        let mut s = Box::pin(BodyTimeoutStream::new(
            inner,
            Some(Duration::from_secs(1)),
            None,
        ));
        assert_eq!(s.next().await.unwrap().unwrap(), "a");
        assert_eq!(s.next().await.unwrap().unwrap(), "b");
        assert!(s.next().await.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn read_only_stall_reports_read() {
        let inner = stream::pending::<Result<Bytes>>();
        let mut s = Box::pin(BodyTimeoutStream::new(
            inner,
            Some(Duration::from_millis(50)),
            None,
        ));
        let err = s.next().await.unwrap().unwrap_err();
        assert!(matches!(
            err,
            Error::Timeout {
                phase: TimeoutPhase::Read,
                ..
            }
        ));
        assert!(s.next().await.is_none());
    }

    #[tokio::test]
    async fn read_only_propagates_inner_error() {
        let inner = stream::iter(vec![Err(Error::Body("oops".into()))]);
        let mut s = Box::pin(BodyTimeoutStream::new(
            inner,
            Some(Duration::from_secs(1)),
            None,
        ));
        let err = s.next().await.unwrap().unwrap_err();
        assert!(matches!(err, Error::Body(_)));
    }

    #[tokio::test]
    async fn read_only_eof_terminates() {
        let inner = stream::empty::<Result<Bytes>>();
        let mut s = Box::pin(BodyTimeoutStream::new(
            inner,
            Some(Duration::from_secs(1)),
            None,
        ));
        assert!(s.next().await.is_none());
    }
}
