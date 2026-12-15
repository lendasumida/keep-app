use super::*;
use crate::association::AssociationState;
use crate::chunk::chunk_payload_data::PayloadProtocolIdentifier::{Binary, String};
use crate::stream::{ReliabilityType, Stream};
use bytes::Bytes;
use portable_atomic::{AtomicU32, AtomicU8};
use std::sync::Arc;

fn stream(q: &Arc<PendingQueue>, unordered: bool) -> Stream {
    let (wake, _) = tokio::sync::mpsc::channel(1);
    let s = Stream::new(
        "keep".to_owned(),
        u16::from(unordered),
        1200,
        Arc::new(AtomicU32::new(16384)),
        Arc::new(AtomicU8::new(AssociationState::Established as u8)),
        Arc::new(wake),
        q.clone(),
    );
    let reliability = if unordered { ReliabilityType::Rexmit } else { ReliabilityType::Reliable };
    s.set_reliability_params(unordered, reliability, 0);
    s
}

#[tokio::test]
async fn keep_control_passes_queued_video_only_between_messages() {
    let q = Arc::new(PendingQueue::new());
    let video = stream(&q, true);
    let control = stream(&q, false);
    let take = || {
        let p = q.peek().unwrap();
        q.pop(p.beginning_fragment, p.unordered).unwrap()
    };
    let frame = Bytes::from(vec![0; 2400]);
    video.write_sctp(&frame, Binary).await.unwrap();
    video.write_sctp(&frame, Binary).await.unwrap();
    assert!(!take().ending_fragment);
    for b in [b"1", b"2"] {
        control.write_sctp(&Bytes::from_static(b), String).await.unwrap();
    }
    let end = take();
    assert!(end.unordered && end.ending_fragment);
    for seq in 0..2 {
        let c = take();
        assert_eq!(c.payload_type, String);
        assert_eq!(c.stream_sequence_number, seq);
    }
    assert!(take().beginning_fragment);
    assert!(take().ending_fragment);
    assert_eq!(q.get_num_bytes(), 0);
}

#[tokio::test]
async fn keep_cancelled_video_or_control_never_owns_unqueued_bytes() {
    use std::{future::Future, task::Poll};
    let q = Arc::new(PendingQueue::new());
    for unordered in [true, false] {
        let s = stream(&q, unordered);
        let ty = if unordered { Binary } else { String };
        let body = Bytes::from(vec![0; if unordered { 16384 } else { 107 }]);
        let full = q.semaphore.acquire_many(QUEUE_BYTES_LIMIT as u32).await.unwrap();
        {
            let mut send = std::pin::pin!(s.write_sctp(&body, ty));
            std::future::poll_fn(|cx| {
                assert!(send.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
        }
        assert_eq!(s.buffered_amount(), 0);
        assert_eq!(s.sequence_number.load(Ordering::SeqCst), 0);
        assert_eq!(q.get_num_bytes(), 0);
        drop(full);
        assert_eq!(q.semaphore.available_permits(), QUEUE_BYTES_LIMIT);
        s.write_sctp(&body, ty).await.unwrap();
        assert_eq!(s.buffered_amount(), body.len());
        assert_eq!(q.get_num_bytes(), body.len());
        assert_eq!(q.peek().unwrap().stream_sequence_number, 0);
        while let Some(p) = q.peek() {
            q.pop(p.beginning_fragment, p.unordered).unwrap();
        }
    }
}

#[tokio::test]
async fn keep_cancelled_lock_wait_and_closed_stream_return_all_capacity() {
    use std::{future::Future, task::Poll};
    let q = Arc::new(PendingQueue::new());
    let s = stream(&q, false);
    let body = Bytes::from_static(b"control");
    {
        let _guard = q.semaphore_lock.lock().await;
        let mut send = std::pin::pin!(s.write_sctp(&body, String));
        std::future::poll_fn(|cx| {
            assert!(send.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }
    assert_eq!(s.buffered_amount(), 0);
    assert_eq!(s.sequence_number.load(Ordering::SeqCst), 0);
    let full = q.semaphore.acquire_many(QUEUE_BYTES_LIMIT as u32).await.unwrap();
    let mut send = std::pin::pin!(s.write_sctp(&body, String));
    std::future::poll_fn(|cx| {
        assert!(send.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    s.write_shutdown.store(true, Ordering::SeqCst);
    drop(full);
    assert!(matches!(send.await, Err(crate::error::Error::ErrStreamClosed)));
    assert_eq!(q.semaphore.available_permits(), QUEUE_BYTES_LIMIT);
    assert_eq!(s.buffered_amount(), 0);
    assert_eq!(s.sequence_number.load(Ordering::SeqCst), 0);
    assert_eq!(q.get_num_bytes(), 0);
}

#[cfg(feature = "keep-pending")]
#[tokio::test]
async fn keep_saturated_video_leaves_control_free_and_resumes_before_ack() {
    use std::{future::Future, task::Poll, time::Duration};
    let q = Arc::new(PendingQueue::new());
    let video = stream(&q, true);
    let control = stream(&q, false);
    let body = Bytes::from(vec![1; 16384]);
    video.write_sctp(&body, Binary).await.unwrap();
    let mut second = std::pin::pin!(video.write_sctp(&body, Binary));
    std::future::poll_fn(|cx| {
        assert!(second.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    assert_eq!(q.get_num_bytes(), 16384);
    assert_eq!(video.buffered_amount(), 16384);
    tokio::time::timeout(
        Duration::from_millis(200),
        control.write_sctp(&Bytes::from_static(b"ping"), String),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(q.pop(true, false).unwrap().user_data.as_ref(), b"ping");
    while let Some(p) = q.peek() {
        q.pop(p.beginning_fragment, p.unordered).unwrap();
    }
    tokio::time::timeout(Duration::from_millis(200), second).await.unwrap().unwrap();
    // The first message has left the pending queue, but is still in flight.
    assert_eq!(video.buffered_amount(), 32768);
    assert_eq!(q.get_num_bytes(), 16384);
}

#[cfg(feature = "keep-pending")]
#[tokio::test]
async fn keep_cancelled_video_wait_never_sends_a_stale_message_after_recovery() {
    use std::{future::Future, task::Poll, time::Duration};
    let q = Arc::new(PendingQueue::new());
    let v = stream(&q, true);
    let body = Bytes::from(vec![1; 16384]);
    v.write_sctp(&body, Binary).await.unwrap();
    {
        let mut wait = std::pin::pin!(v.write_sctp(&body, Binary));
        std::future::poll_fn(|cx| {
            assert!(wait.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }
    assert_eq!(v.buffered_amount(), 16384);
    // The extra limit never applies to ordinary reliable messages.
    let ctl = stream(&q, false);
    tokio::time::timeout(Duration::from_millis(200), ctl.write_sctp(&body, Binary))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(q.get_num_bytes(), 32768);
    while let Some(p) = q.peek() {
        q.pop(p.beginning_fragment, p.unordered).unwrap();
    }
    assert_eq!(q.semaphore.available_permits(), QUEUE_BYTES_LIMIT);
    v.write_sctp(&Bytes::from_static(b"next"), Binary).await.unwrap();
    assert_eq!(q.get_num_bytes(), 4);
    assert_eq!(q.peek().unwrap().user_data.as_ref(), b"next");
}

#[cfg(feature = "keep-pending")]
#[tokio::test]
async fn keep_closing_saturated_video_wakes_pending_sender_without_drain() {
    use std::{future::Future, net::Shutdown, task::Poll, time::Duration};
    let q = Arc::new(PendingQueue::new());
    let v = stream(&q, true);
    let body = Bytes::from(vec![1; 16384]);
    v.write_sctp(&body, Binary).await.unwrap();
    let mut wait = std::pin::pin!(v.write_sctp(&body, Binary));
    std::future::poll_fn(|cx| {
        assert!(wait.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    v.shutdown(Shutdown::Write).await.unwrap();
    assert!(matches!(
        tokio::time::timeout(Duration::from_millis(200), wait).await,
        Ok(Err(crate::error::Error::ErrStreamClosed))
    ));
    assert_eq!(q.get_num_bytes(), 16384);
    assert_eq!(v.buffered_amount(), 16384);
}
