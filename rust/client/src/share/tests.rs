//! The source's messages are what the viewers' own decoders take, and the pacing follows ScreenPacing.kt.

use super::*;

const STREAM: &str = "5b6c7d8e-9f01-4a2b-8c3d-4e5f60718293";
const REQUEST: &str = "0b9e3f5c-1d2a-4b6c-8e7f-9a0b1c2d3e4f";

fn bytes(v: Value) -> Vec<u8> {
    v.to_string().into_bytes()
}

#[test]
fn the_viewers_take_the_start_and_it_offers_no_control() {
    let own = screen::decode_start(&bytes(start_payload(Lane::Phone, STREAM, None, 736, 1600, START_BITRATE))).unwrap();
    assert_eq!((own.width, own.height, own.fps, own.sequence, own.request_id.as_deref()), (736, 1600, 30, 1, None));
    assert!(own.control.is_none() && !own.screenshots, "view only, video");
    let asked = screen::decode_start(&bytes(start_payload(Lane::Phone, STREAM, Some(REQUEST), 736, 1600, START_BITRATE))).unwrap();
    assert_eq!(asked.request_id.as_deref(), Some(REQUEST));

    let display = crate::display::decode_start(&bytes(start_payload(Lane::Display, STREAM, Some(REQUEST), 886, 1920, START_BITRATE))).unwrap();
    assert_eq!((display.geometry.width, display.geometry.height, display.request_id.as_str()), (886, 1920, REQUEST));
    assert!(!display.control && display.capabilities.screen_source);
    assert!(sc::Capabilities::negotiated_input(display.capabilities, crate::display::viewer_capabilities()).is_err(), "nothing to control with");
}

#[test]
fn what_viewers_send_is_read_as_they_write_it() {
    assert_eq!(decode_request(Lane::Phone, &bytes(screen::request_payload(REQUEST))), Some((REQUEST.into(), true)));
    assert_eq!(decode_request(Lane::Display, &bytes(crate::display::request_payload(REQUEST))), Some((REQUEST.into(), true)));
    let blind = json!({"version": 1, "requestId": REQUEST, "capabilities": {"v": 1, "screenViewer": true}});
    assert_eq!(decode_request(Lane::Display, &bytes(blind)), Some((REQUEST.into(), false)), "no H.264: refused, not streamed to");
    assert_eq!(decode_request(Lane::Display, &bytes(screen::request_payload(REQUEST))), None);
    assert_eq!(decode_started(&bytes(screen::started_payload(STREAM, 1))), Some((STREAM.into(), 1)));
    let ack = decode_ack(&bytes(screen::ack_payload(STREAM, 7, 3, 12, true))).unwrap();
    assert_eq!((ack.sequence, ack.frame, ack.decode_ms, ack.keyframe), (7, 3, 12, true));
    assert!(decode_ack(&bytes(json!({"version": 1, "streamId": STREAM, "sequence": 1, "frame": 0, "decodeMs": 0}))).is_none());
    assert!(decode_ack(&bytes(json!({"version": 1, "streamId": STREAM, "sequence": 1, "frame": 1, "decodeMs": 0, "keyframe": 1}))).is_none());
}

#[test]
fn every_reason_and_answer_is_one_the_lane_knows() {
    for reason in ["user", "ended", "locked", "disabled", "timeout", "failed", "anything"] {
        for lane in [Lane::Phone, Lane::Display] {
            let word = lane.stop_reason(reason);
            let plain = bytes(screen::stop_payload(STREAM, 2, word));
            let read = if lane == Lane::Phone { screen::decode_stop(&plain) } else { crate::display::decode_stop(&plain) };
            assert_eq!(read.unwrap().2, word, "{reason} on {lane:?}");
        }
    }
    assert_eq!(Lane::Phone.answer("locked"), None);
    assert_eq!(Lane::Display.answer("locked"), Some("locked"));
}

#[test]
fn a_full_window_drops_up_to_the_next_key_frame() {
    let mut p = FramePacer::new();
    assert_eq!(p.admit(10, false, START_BITRATE), Verdict::Skip, "the first frame is a key frame");
    assert_eq!(p.admit(500_000, true, START_BITRATE), Verdict::Send, "an empty pipe takes a key frame of any size");
    p.sent(1, 500_000, 0, 0);
    assert_eq!(p.admit(10, false, START_BITRATE), Verdict::Drop);
    assert_eq!(p.acknowledge(1, 5, 45), Some((40, 25)));
    assert_eq!(p.admit(10, false, START_BITRATE), Verdict::Skip, "still waiting for a key frame");
    for n in 2..8 {
        assert_eq!(p.admit(10, true, START_BITRATE), Verdict::Send);
        p.sent(n, 10, 0, 0);
    }
    assert_eq!(p.admit(10, true, START_BITRATE), Verdict::Drop, "6 frames at most");
    assert_eq!(p.acknowledge(99, 0, 50), None, "an unknown frame drains the pipe but measures nothing");
    assert_eq!(FramePacer::window(MIN_BITRATE), 64 * 1_024);
    assert_eq!(FramePacer::window(8_000_000), 250_000);
}

#[test]
fn the_bit_rate_follows_the_link() {
    let mut r = Rate::new(0);
    assert_eq!(r.on_rtt(10, 100), None);
    assert_eq!(r.on_rtt(91, 200), Some(3_000_000), "80 ms over the least round trip");
    assert_eq!(r.congested(400), None, "at most every 500 ms");
    assert_eq!(r.congested(700), Some(2_250_000));
    assert_eq!(r.grow(2_000), None);
    assert_eq!(r.grow(2_700), Some(2_587_500));
    let mut low = Rate::new(0);
    for t in 1..40 {
        low.congested(t * 600);
    }
    assert_eq!(low.bitrate, MIN_BITRATE);
    let mut high = Rate::new(0);
    for t in 1..40 {
        high.grow(t * 2_000);
    }
    assert_eq!(high.bitrate, MAX_BITRATE);
}
