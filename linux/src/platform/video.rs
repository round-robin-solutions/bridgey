//! A phone's H.264 stream as pictures for GTK, with GStreamer: appsrc, h264parse, the best known decoder this computer has
//! (hardware first, by GStreamer's own ranks), videoconvert and appsink. The session client ends a stream whose pictures
//! are larger than announced before a frame of it gets here (rust/client/src/h264.rs).
//!
//! Each stream has a thread of its own that pulls whole frames out of the session client. Nothing piles up: it takes a
//! frame only when the decoder has room (the client drops frames and waits for a key frame when nobody takes them), the
//! sink keeps one picture, and the window always gets the newest. A decoder that fails is started again, then the next
//! one is tried; one that never gave a picture counts as not installed (Fedora's stand-in OpenH264 library loads and
//! then decodes nothing).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use bridgey_core::phone::Area;
use bridgey_core::Client;
use gst::prelude::*;
use gtk::{gdk, glib};
use serde_json::json;

/// How long one wait for a frame lasts, so a closed window is noticed soon.
const WAIT: Duration = Duration::from_millis(100);
/// Frames handed to a decoder that has not taken them yet; more wait in the session client.
const AHEAD: u64 = 2;
/// A decoder that shows nothing after this many frames does not work here.
const SILENT_FRAMES: u32 = 60;
/// A working decoder is started again this many times before the next one is tried.
const RESTARTS: u32 = 3;

/// What the thread tells the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Msg {
    /// A newer picture is ready (`Player::take`).
    Picture,
    /// This computer has no H.264 decoder that works.
    NoDecoder,
    /// Every decoder stopped working.
    Failed,
}

struct Picture {
    width: i32,
    height: i32,
    stride: usize,
    bytes: glib::Bytes,
}

struct Shared {
    latest: Mutex<Option<Picture>>,
    /// The window has been told of a picture it has not taken yet.
    told: AtomicBool,
    stop: AtomicBool,
    tx: async_channel::Sender<Msg>,
}

impl Shared {
    fn new(tx: async_channel::Sender<Msg>) -> Arc<Shared> {
        Arc::new(Shared { latest: Mutex::new(None), told: AtomicBool::new(false), stop: AtomicBool::new(false), tx })
    }

    fn show(&self, picture: Picture) {
        *self.latest.lock().unwrap() = Some(picture);
        if !self.told.swap(true, Ordering::AcqRel) {
            let _ = self.tx.try_send(Msg::Picture);
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// One stream being shown. Dropping it ends its thread.
pub struct Player {
    shared: Arc<Shared>,
    done: mpsc::Receiver<()>,
}

impl Player {
    /// Pulls and decodes `stream` of `device` until it ends or this is dropped; `tx` hears about pictures and trouble.
    pub fn start(client: Arc<Client>, device: String, stream: u64, tx: async_channel::Sender<Msg>) -> Player {
        let shared = Shared::new(tx);
        let (running, done) = mpsc::channel::<()>();
        let s = shared.clone();
        let spawned = std::thread::Builder::new().name("bridgey-screen".into()).spawn(move || {
            // Dropped when the thread ends, which is what `finish` waits for.
            let _running = running;
            pump(&s, &client, &device, stream);
        });
        if spawned.is_err() {
            let _ = shared.tx.try_send(Msg::Failed);
        }
        Player { shared, done }
    }

    /// The newest picture, once.
    pub fn take(&self) -> Option<gdk::Texture> {
        self.shared.told.store(false, Ordering::Release);
        let p = self.shared.latest.lock().unwrap().take()?;
        Some(gdk::MemoryTexture::new(p.width, p.height, gdk::MemoryFormat::B8g8r8x8, &p.bytes, p.stride).upcast())
    }

    /// Ends the thread and waits a moment for its decoder to close (Bridgey is quitting).
    pub fn finish(self) {
        self.shared.stop.store(true, Ordering::Release);
        let _ = self.done.recv_timeout(Duration::from_secs(1));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

// MARK: - What is installed

fn h264() -> gst::Caps {
    gst::Caps::builder("video/x-h264").field("stream-format", "byte-stream").field("alignment", "au").build()
}

/// The decoders a phone's video may go to, each looked at by its own project: FFmpeg's and Cisco's in software, and the
/// graphics card's through VA-API, NVIDIA, Intel and V4L2. GStreamer would take any other plugin that says it decodes H.264.
const KNOWN: [&str; 9] =
    ["avdec_h264", "openh264dec", "vah264dec", "vaapih264dec", "nvh264dec", "nvh264sldec", "qsvh264dec", "v4l2h264dec", "v4l2slh264dec"];

/// The H.264 decoders this computer has, best first.
fn installed() -> Vec<gst::ElementFactory> {
    if !["appsrc", "h264parse", "videoconvert", "appsink"].iter().all(|e| gst::ElementFactory::find(e).is_some()) {
        return Vec::new();
    }
    let any = gst::Caps::builder("video/x-h264").build();
    let mut found: Vec<gst::ElementFactory> = gst::ElementFactory::factories_with_type(gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO, gst::Rank::MARGINAL)
        .into_iter()
        .filter(|f| KNOWN.contains(&f.name().as_str()) && f.can_sink_any_caps(&any))
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.rank()));
    found
}

/// Starts GStreamer and lists the decoders; packages installed since Bridgey started are found too. The first call can
/// take a few seconds (GStreamer looks through its plugins), so never on the GTK thread.
fn decoders() -> Vec<gst::ElementFactory> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if gst::init().is_err() {
        return Vec::new();
    }
    let found = installed();
    if !found.is_empty() {
        return found;
    }
    let _ = gst::Registry::update();
    installed()
}

/// Whether this computer has what a phone's screen needs, looked up off the GTK thread.
pub async fn can_decode() -> bool {
    let (tx, rx) = async_channel::bounded(1);
    let spawned = std::thread::Builder::new().name("bridgey-decoders".into()).spawn(move || {
        let _ = tx.send_blocking(!decoders().is_empty());
    });
    spawned.is_ok() && rx.recv().await.unwrap_or(false)
}

/// The command that installs a decoder on this system, where Bridgey knows the package names.
pub fn install_command() -> Option<&'static str> {
    let release = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    command_for(&release)
}

fn command_for(os_release: &str) -> Option<&'static str> {
    let value = |key: &str| os_release.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim_matches(['"', '\'']).to_ascii_lowercase()).unwrap_or_default();
    let ids = format!("{} {}", value("ID"), value("ID_LIKE"));
    let is = |id: &str| ids.split_whitespace().any(|i| i == id);
    if is("debian") || is("ubuntu") {
        Some("sudo apt install gstreamer1.0-plugins-bad gstreamer1.0-libav")
    } else if is("fedora") {
        // openh264 by name: it takes the place of the stand-in library, which the plugin alone does not.
        Some("sudo dnf install openh264 gstreamer1-plugin-openh264 gstreamer1-plugins-bad-free")
    } else {
        None
    }
}

// MARK: - Decoding

#[derive(Default)]
struct Progress {
    shown: AtomicU32,
    /// How long the last picture took, in milliseconds.
    took_ms: AtomicU32,
    /// When each frame went in, by its timestamp.
    sent: Mutex<VecDeque<(gst::ClockTime, Instant)>>,
}

/// One running decoder; dropping it closes it.
struct Decoder {
    pipeline: gst::Pipeline,
    source: gst_app::AppSrc,
    bus: gst::Bus,
    progress: Arc<Progress>,
    last: Option<gst::ClockTime>,
}

fn element(name: &str) -> Result<gst::Element, glib::BoolError> {
    gst::ElementFactory::make(name).build()
}

impl Decoder {
    fn start(factory: &gst::ElementFactory, shared: &Arc<Shared>) -> Result<Decoder, glib::BoolError> {
        let pipeline = gst::Pipeline::new();
        let source = gst_app::AppSrc::builder().caps(&h264()).format(gst::Format::Time).is_live(true).block(false).build();
        let parse = element("h264parse")?;
        let decode = factory.create().build()?;
        // FFmpeg's decoder would hold back a frame per thread; slices keep it immediate.
        if decode.find_property("thread-type").is_some() {
            decode.set_property_from_str("thread-type", "slice");
        }
        let convert = element("videoconvert")?;
        if convert.find_property("n-threads").is_some() {
            convert.set_property_from_str("n-threads", "2");
        }
        let raw = gst::Caps::builder("video/x-raw").field("format", "BGRx").build();
        let sink = gst_app::AppSink::builder().caps(&raw).sync(false).async_(false).qos(false).enable_last_sample(false).max_buffers(1).drop(true).build();

        let progress = Arc::new(Progress::default());
        let (p, s) = (progress.clone(), shared.clone());
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let picture = picture(&sample).ok_or(gst::FlowError::Error)?;
                    if let Some(at) = sample.buffer().and_then(|b| b.pts()) {
                        let mut sent = p.sent.lock().unwrap();
                        while sent.front().is_some_and(|(pts, _)| *pts <= at) {
                            if let Some((_, since)) = sent.pop_front() {
                                p.took_ms.store(since.elapsed().as_millis().min(60_000) as u32, Ordering::Relaxed);
                            }
                        }
                    }
                    p.shown.fetch_add(1, Ordering::Relaxed);
                    s.show(picture);
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        let bus = pipeline.bus().ok_or_else(|| glib::bool_error!("no bus"))?;
        // Built before it can fail, so every way out below closes the pipeline.
        let decoder = Decoder { pipeline, source, bus, progress, last: None };
        let chain = [decoder.source.upcast_ref::<gst::Element>(), &parse, &decode, &convert, sink.upcast_ref()];
        decoder.pipeline.add_many(chain)?;
        gst::Element::link_many(chain)?;
        decoder.pipeline.set_state(gst::State::Playing).map_err(|_| glib::bool_error!("the decoder did not start"))?;
        Ok(decoder)
    }

    /// Hands over one whole frame. Timestamps only ever go up, whatever the phone's clock did.
    fn push(&mut self, data: Vec<u8>, capture_micros: i64) -> bool {
        let wanted = gst::ClockTime::from_useconds(capture_micros.clamp(0, i64::MAX / 2_000) as u64);
        let at = self.last.map_or(wanted, |l| wanted.max(l + gst::ClockTime::from_useconds(1)));
        self.last = Some(at);
        let mut buffer = gst::Buffer::from_mut_slice(data);
        if let Some(b) = buffer.get_mut() {
            b.set_pts(at);
        }
        {
            let mut sent = self.progress.sent.lock().unwrap();
            sent.push_back((at, Instant::now()));
            while sent.len() > 120 {
                sent.pop_front();
            }
        }
        self.source.push_buffer(buffer).is_ok()
    }

    fn full(&self) -> bool {
        self.source.current_level_buffers() >= AHEAD
    }

    fn shown(&self) -> u32 {
        self.progress.shown.load(Ordering::Relaxed)
    }

    fn broken(&self) -> bool {
        self.bus.pop_filtered(&[gst::MessageType::Error]).is_some()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// A decoded sample as GTK takes it: the decoder's memory itself, not a copy.
fn picture(sample: &gst::Sample) -> Option<Picture> {
    let caps = sample.caps()?;
    let s = caps.structure(0)?;
    let (width, height) = (s.get::<i32>("width").ok()?, s.get::<i32>("height").ok()?);
    if width <= 0 || height <= 0 {
        return None;
    }
    let map = sample.buffer_owned()?.into_mapped_buffer_readable().ok()?;
    let stride = width as usize * 4;
    if map.as_slice().len() < stride * height as usize {
        return None;
    }
    Some(Picture { width, height, stride, bytes: glib::Bytes::from_owned(map) })
}

/// The stream's thread: frames from the session client into a decoder until the stream ends or the window closes.
fn pump(shared: &Arc<Shared>, client: &Client, device: &str, stream: u64) {
    let decoders = decoders();
    let (mut using, mut restarts, mut worked) = (0, 0, false);
    while !shared.stopped() {
        let Some(factory) = decoders.get(using) else {
            let _ = shared.tx.try_send(if worked { Msg::Failed } else { Msg::NoDecoder });
            return;
        };
        let Ok(mut decoder) = Decoder::start(factory, shared) else {
            using += 1;
            continue;
        };
        let (mut wait_for_key, mut pushed) = (true, 0u32);
        let mut reported = Instant::now();
        loop {
            if shared.stopped() {
                return;
            }
            if decoder.broken() || (pushed >= SILENT_FRAMES && decoder.shown() == 0) {
                break;
            }
            if decoder.full() {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            match client.screen_frame(stream, WAIT, usize::MAX) {
                // A decoder that has just started needs a whole picture first.
                Ok(Some(f)) if wait_for_key && !f.key => {}
                Ok(Some(f)) => {
                    wait_for_key = false;
                    if !decoder.push(f.data, f.capture_micros) {
                        break;
                    }
                    pushed = pushed.saturating_add(1);
                }
                Ok(None) => {}
                // The stream ended: the window hears why through the client's events.
                Err(_) => return,
            }
            // The phone sets its bitrate by how long decoding takes here.
            if reported.elapsed() >= Duration::from_secs(1) && decoder.shown() > 0 {
                reported = Instant::now();
                client.phone(Area::Screen, device, &json!({"op": "decoded", "ms": decoder.progress.took_ms.load(Ordering::Relaxed)}));
            }
        }
        let shown = decoder.shown() > 0;
        drop(decoder);
        worked |= shown;
        restarts += 1;
        if !shown || restarts > RESTARTS {
            using += 1;
            restarts = 0;
        }
        if using < decoders.len() {
            client.phone(Area::Screen, device, &json!({"op": "keyframe"}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The session client's synthetic test clip: 96 by 160, never a real screen.
    const CLIP: &[u8] = include_bytes!("../../../rust/client/tests/fixtures/screen.h264");

    /// The clip's first access unit: everything up to and including its first picture slice.
    fn first_frame() -> Vec<u8> {
        let starts: Vec<usize> = (0..CLIP.len() - 3).filter(|i| CLIP[*i..*i + 3] == [0, 0, 1]).collect();
        let slice = starts.iter().position(|s| CLIP[s + 3] & 0x1f == 5).expect("a key frame");
        let mut end = starts.get(slice + 1).copied().unwrap_or(CLIP.len());
        if end < CLIP.len() && CLIP[end - 1] == 0 {
            end -= 1;
        }
        CLIP[..end].to_vec()
    }

    #[test]
    fn a_frame_is_shown_without_waiting_for_the_next() {
        let decoders = decoders();
        assert!(!decoders.is_empty(), "the build image has an H.264 decoder");
        assert!(decoders.iter().all(|f| KNOWN.contains(&f.name().as_str())));
        let (tx, rx) = async_channel::unbounded();
        let shared = Shared::new(tx);
        // One that needs hardware this machine lacks does not start; the next one does, as in `pump`.
        let shown = decoders.iter().any(|f| {
            let Ok(mut d) = Decoder::start(f, &shared) else { return false };
            assert!(d.push(first_frame(), 0));
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end && d.shown() == 0 && !d.broken() {
                std::thread::sleep(Duration::from_millis(10));
            }
            d.shown() == 1
        });
        assert!(shown);
        assert_eq!(rx.try_recv(), Ok(Msg::Picture));
        let p = shared.latest.lock().unwrap().take().expect("a picture");
        assert_eq!((p.width, p.height), (96, 160));
    }

    #[test]
    fn the_package_to_install_follows_the_system() {
        assert!(command_for("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n").unwrap().contains("gstreamer1.0-libav"));
        assert!(command_for("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n").unwrap().starts_with("sudo apt"));
        assert!(command_for("ID=fedora\nVERSION_ID=43\n").unwrap().contains("openh264"));
        assert_eq!(command_for("ID=arch\n"), None);
        assert_eq!(command_for(""), None);
    }
}
