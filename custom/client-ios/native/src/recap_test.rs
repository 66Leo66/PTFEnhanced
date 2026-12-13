use punktfunk_core::{quic::CODEC_H264, PunktfunkStatus};
use punktfunk_ffi::*;
use std::mem::MaybeUninit;
use std::ptr;

// Exercise the same C drain as Swift. Reading its cached sample must not record twice.
pub(super) fn drain_frame() -> PunktfunkStatsSample {
    let host = punktfunk_demo_host_start(CODEC_H264);
    assert!(!host.is_null());
    let mut pin = [0_u8; 32];
    // SAFETY: The demo host is live and its fingerprint fits the output buffer.
    let port = unsafe {
        assert_eq!(
            punktfunk_demo_host_fingerprint(host, pin.as_mut_ptr()),
            PunktfunkStatus::Ok
        );
        punktfunk_demo_host_port(host)
    };
    let opts = PunktfunkConnectOpts {
        host: c"127.0.0.1".as_ptr(),
        port,
        pin_sha256: pin.as_ptr(),
        width: 1920,
        height: 1080,
        refresh_hz: 60,
        video_codecs: CODEC_H264,
        timeout_ms: 5_000,
        ..Default::default()
    };
    let mut status = 0;
    // SAFETY: The options, host name, pin and output slot outlive the call.
    let client = unsafe { punktfunk_connect_opts(&opts, ptr::null_mut(), &mut status) };
    assert!(!client.is_null(), "loopback status {status}");

    let bytes = vec![0x5a_u8; 30_000];
    let mut frame = MaybeUninit::uninit();
    // Media opens after clock sync. Retry until the first access unit arrives.
    let received = (0..60).any(|_| {
        // SAFETY: Both handles are live. One consumer owns the output slot.
        unsafe {
            punktfunk_demo_host_submit_video(host, bytes.as_ptr(), bytes.len(), true);
            punktfunk_connection_next_au(client, frame.as_mut_ptr(), 100) == PunktfunkStatus::Ok
        }
    });
    // The first window needs at least one whole millisecond.
    std::thread::sleep(std::time::Duration::from_millis(2));
    let mut sample = PunktfunkStatsSample::default();
    // SAFETY: Both handles remain live through the drain. Closing consumes each once.
    let (drained, sampled) = unsafe {
        let drained = punktfunk_connection_hud_drain(client);
        let sampled = punktfunk_connection_hud_sample(client, &mut sample);
        punktfunk_connection_disconnect_quit(client);
        punktfunk_connection_close(client);
        punktfunk_demo_host_stop(host);
        (drained, sampled)
    };
    assert!(received);
    assert_eq!(drained, PunktfunkStatus::Ok);
    assert_eq!(sampled, PunktfunkStatus::Ok);
    assert!(sample.mbps > 0.0);
    sample
}
