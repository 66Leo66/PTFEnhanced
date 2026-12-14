//! A worker opens on a captured picture and encodes the requested view of it.

use pf_driver_proto::encode::{Framing, SetEncodeRequest};
use std::time::Duration;

/// The pool reads the monitor at its native size. The encoder reads the pool's output.
pub(crate) fn framed_request(
    mut request: SetEncodeRequest,
    captured: (u32, u32),
) -> Option<(SetEncodeRequest, Framing)> {
    let framing = request.framing()?;
    if captured != framing.source {
        return None;
    }
    (request.width, request.height) = framing.encode;
    Some((request, framing))
}

/// A still desktop can supply just one frame. Leave room for device setup inside
/// the host's five-second source deadline.
pub(crate) fn wait_for_picture(
    mut ready: impl FnMut() -> bool,
    mut elapsed: impl FnMut() -> Duration,
    mut pause: impl FnMut(Duration),
) -> bool {
    while !ready() {
        if elapsed() >= Duration::from_millis(1500) {
            return false;
        }
        pause(Duration::from_millis(4));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;
    use std::cell::Cell;

    #[test]
    fn worker_opens_the_encoder_at_the_pool_output() {
        let native = (3840, 2160);
        for (out, crop, expected) in [
            ((0, 0), [0; 4], native),
            ((1920, 1080), [0; 4], (1920, 1080)),
            ((0, 0), [320, 0, 3200, 2160], (3200, 2160)),
            ((1600, 1080), [320, 0, 3200, 2160], (1600, 1080)),
        ] {
            let req = SetEncodeRequest {
                width: native.0,
                height: native.1,
                bitrate_kbps: 24_000,
                encode_width: out.0,
                encode_height: out.1,
                src_rect: crop,
                ..SetEncodeRequest::zeroed()
            };
            let (backend, pool) = framed_request(req, native).unwrap();
            assert_eq!(pool.source, native);
            assert_eq!(pool.encode, expected);
            assert_eq!((backend.width, backend.height), expected);
            assert_eq!(backend.bitrate_kbps, 24_000);
            assert!(framed_request(req, (2560, 1440)).is_none());
            assert!(framed_request(
                SetEncodeRequest {
                    encode_height: 0,
                    encode_width: 1,
                    ..req
                },
                native
            )
            .is_none());
        }
    }

    #[test]
    fn open_requires_pixels_even_when_the_monitor_has_a_size() {
        for delay in [0, 80, 60_000] {
            let now = Cell::new(Duration::ZERO);
            let ready = wait_for_picture(
                || now.get() >= Duration::from_millis(delay),
                || now.get(),
                |d| now.set(now.get() + d),
            );
            assert_eq!(ready, delay < 1500);
            assert_eq!(now.get(), Duration::from_millis(delay.min(1500)));
        }
    }
}
