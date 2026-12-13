//! Use a separate process because the playback gain belongs to one running client.

use pf_custom_playback::{command, OUTPUT};
use punktfunk_core::{
    audio::plane::{PlaneDecoder, PlaneFormat},
    quic::AUDIO_CODEC_OPUS,
};

#[test]
fn opus_volume_and_meter_follow_the_decoded_stereo_signal() {
    let mut encoder = opus::Encoder::new(48_000, opus::Channels::Stereo, opus::Application::Audio)
        .expect("create Opus encoder");
    let mut packet = [0u8; 4_000];
    let mut wave = [0.0f32; 480];
    for (i, frame) in wave.chunks_exact_mut(2).enumerate() {
        let tone = (std::f32::consts::TAU * i as f32 / 48.0).sin();
        frame[0] = 0.25 * tone;
        frame[1] = -0.65 * tone;
    }
    // Opus lookahead can consume the entire first 5 ms packet.
    let packets: Vec<_> = (0..4)
        .map(|_| {
            let n = encoder.encode_float(&wave, &mut packet).unwrap();
            packet[..n].to_vec()
        })
        .collect();
    let fmt = PlaneFormat::from_welcome(AUDIO_CODEC_OPUS, 48_000, 16, 2, 5_000, 0);
    let decode = |volume| {
        let level = command(volume, true);
        OUTPUT.sync(level);
        let mut decoder = PlaneDecoder::new(&fmt).unwrap();
        let mut out = [7.0; 482];
        for packet in &packets {
            assert_eq!(decoder.decode(packet, &mut out).unwrap(), 240);
            assert_eq!(&out[480..], &[7.0, 7.0]);
            let peak = OUTPUT.sync(level);
            let measured = out[..480].iter().copied().map(f32::abs).fold(0.0, f32::max);
            assert!((peak - measured.min(1.0)).abs() < 0.000_001);
        }
        let mut missing = [7.0; 480];
        assert_eq!(decoder.conceal(240, &mut missing).unwrap(), 240);
        (out, missing)
    };

    let (full, full_lost) = decode(100);
    assert!(full[..480].iter().any(|s| s.abs() > 0.1));
    assert!(full_lost.iter().any(|s| s.abs() > 0.01));
    for volume in [35, 0] {
        let (quiet, quiet_lost) = decode(volume);
        let gain = volume as f32 / 100.0;
        for i in 0..480 {
            assert!((full[i] * gain - quiet[i]).abs() < 0.000_001);
            assert!((full_lost[i] * gain - quiet_lost[i]).abs() < 0.000_001);
        }
    }
}
