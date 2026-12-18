//! Ephemeral WebRTC signaling. Only the local director can publish pixels and PCM.
use super::{
    audio::{AudioInput, Mixer},
    capture::FrameSlot,
    sys::{BufferPool, ColorMatrix, PixelBuffer},
};
use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{collections::HashMap, net::TcpListener, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

// Binary tags select a fixed-size pool. Never allocate based on untrusted JPEG dimensions.
const PROFILES: [(usize, usize); 3] = [(960, 540), (1280, 720), (1920, 1080)];
const MAX_JPEG: usize = 4 * 1024 * 1024;
const LIMIT: usize = 4;
type Mail = mpsc::Sender<Value>;

fn token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("No se pudo crear la clave de sala"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub struct Studio {
    slot: Arc<FrameSlot>,
    audio: Arc<AudioInput>,
    server: Mutex<Option<(String, oneshot::Sender<()>)>>,
}

impl Studio {
    pub fn new(slot: Arc<FrameSlot>, mixer: &Mixer) -> Self {
        let audio = Arc::new(AudioInput::default());
        mixer.add_input(&audio);
        Self {
            slot,
            audio,
            server: Mutex::new(None),
        }
    }

    pub fn open(&self) -> anyhow::Result<String> {
        let mut server = self.server.lock();
        if let Some((url, stop)) = &*server
            && !stop.is_closed()
        {
            return Ok(url.clone());
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let origin = format!("http://{}", listener.local_addr()?);
        let secret = token()?;
        let url = format!("{origin}/#host={secret}");
        let state = Arc::new(Room {
            origin,
            secret,
            active: Mutex::new(None),
            slot: self.slot.clone(),
            audio: self.audio.clone(),
        });
        let (stop, stopped) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new().name("guest-studio".into()).spawn(move || {
            runtime.block_on(async move {
                let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
                let router = Router::new()
                    .route("/",get(async || ([
                        ("cache-control","no-store"),("referrer-policy","no-referrer"),
                        ("content-security-policy","default-src 'self'; img-src 'self' data:; connect-src 'self'; style-src 'self' 'unsafe-inline'; media-src 'self' blob:; frame-ancestors 'none'; base-uri 'none'"),
                    ],Html(include_str!("index.html")))))
                    .route("/relay.js",get(async || ([("content-type","text/javascript")],include_str!("relay.js"))))
                    .route("/stage.js",get(async || ([("content-type","text/javascript")],include_str!("stage.js"))))
                    .route("/studio.js",get(async || ([("content-type","text/javascript")],include_str!("studio.js"))))
                    .route("/mix.js",get(async || ([("content-type","text/javascript")],include_str!("mix.js"))))
                    .route("/director",get(director))
                    .route("/join",get(guest))
                    .with_state(state);
                tokio::select! {
                    _ = stopped => {},
                    _ = axum::serve(listener,router).into_future() => {}
                }
            });
        })?;
        *server = Some((url.clone(), stop));
        Ok(url)
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.server.lock().take();
        self.audio.clear();
    }
}

struct Room {
    origin: String,
    secret: String,
    active: Mutex<Option<Session>>,
    slot: Arc<FrameSlot>,
    audio: Arc<AudioInput>,
}

struct Session {
    invite: String,
    host: Mail,
    peers: HashMap<String, Mail>,
}

async fn hello(ws: &mut WebSocket) -> Option<Value> {
    let Message::Text(s) = tokio::time::timeout(Duration::from_secs(8), ws.recv())
        .await
        .ok()??
        .ok()?
    else {
        return None;
    };
    if s.len() > 512 {
        return None;
    }
    serde_json::from_str(&s).ok()
}

async fn send(ws: &mut WebSocket, data: Value) -> bool {
    ws.send(Message::Text(data.to_string().into()))
        .await
        .is_ok()
}

async fn guest(State(room): State<Arc<Room>>, ws: WebSocketUpgrade) -> Response {
    ws.max_message_size(65536)
        .max_frame_size(65536)
        .on_upgrade(move |socket| guest_socket(room, socket))
}

async fn guest_socket(room: Arc<Room>, mut socket: WebSocket) {
    let Some(auth) = hello(&mut socket).await else {
        return;
    };
    let Ok(id) = token() else { return };
    let (tx, mut rx) = mpsc::channel(64);
    let host = {
        let mut guard = room.active.lock();
        let Some(active) = guard.as_mut() else { return };
        if auth["key"] != active.invite || active.peers.len() >= LIMIT {
            return;
        }
        let name: String = auth["name"]
            .as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect();
        if name.is_empty() {
            return;
        }
        if active
            .host
            .try_send(json!({"type":"join","id":id,"name":name}))
            .is_err()
        {
            return;
        }
        active.peers.insert(id.clone(), tx);
        active.host.clone()
    };
    loop {
        tokio::select! {
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(body))) => {
                    let Ok(signal) = serde_json::from_str::<Value>(&body) else {break};
                    if host.try_send(json!({"type":"signal","id":id,"signal":signal})).is_err() {break;}
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => (),
                _ => break,
            },
            next = rx.recv() => {
                let Some(msg) = next else {break};
                if !send(&mut socket,msg).await {break;}
            }
        }
    }
    if let Some(active) = room.active.lock().as_mut() {
        active.peers.remove(&id);
    }
    let _ = host.try_send(json!({"type":"leave","id":id}));
}

async fn director(
    State(room): State<Arc<Room>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.get("origin").and_then(|o| o.to_str().ok()) != Some(room.origin.as_str()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    ws.max_frame_size(MAX_JPEG + 1)
        .max_message_size(MAX_JPEG + 1)
        .on_upgrade(move |socket| director_socket(room, socket))
}

async fn director_socket(room: Arc<Room>, mut socket: WebSocket) {
    let Some(auth) = hello(&mut socket).await else {
        return;
    };
    if auth["key"] != room.secret {
        return;
    }
    let Ok(invite) = token() else { return };
    let (tx, mut rx) = mpsc::channel(128);
    {
        let mut active = room.active.lock();
        if active.is_some() {
            return;
        }
        *active = Some(Session {
            invite: invite.clone(),
            host: tx.clone(),
            peers: HashMap::new(),
        });
    }
    let mut tunnel = None;
    let _ = tx.try_send(json!({"type":"invite","key":invite}));
    #[cfg(target_os = "macos")]
    use objc2_core_video::kCVPixelFormatType_32BGRA;
    #[cfg(windows)]
    use platform::cv::formats::kCVPixelFormatType_32BGRA;
    let pools = PROFILES.map(|(width, height)| {
        BufferPool::new(
            width as u32,
            height as u32,
            kCVPixelFormatType_32BGRA,
            ColorMatrix::Bt709,
        )
        .map(Arc::new)
    });
    let mut jobs = tokio::task::JoinSet::new();
    let mut cleared = false;
    loop {
        tokio::select! {
            result = jobs.join_next(), if !jobs.is_empty() => {
                let frame = result.and_then(Result::ok).flatten();
                let ok = cleared || frame.is_some();
                if !cleared && let Some(frame) = frame {
                    room.slot.publish(frame);
                }
                if !send(&mut socket,json!({"type":"frame","ok":ok})).await {break;}
            }
            next = rx.recv() => {
                let Some(msg) = next else {break};
                if !send(&mut socket,msg).await {break;}
            }
            msg = socket.recv() => match msg {
                Some(Ok(Message::Binary(body))) => match body.split_first() {
                    // Acknowledge only after decoding. Never queue stale frames or
                    // block PCM and signaling on the single-threaded runtime.
                    Some((&tag @ 3..=5,_)) if jobs.is_empty() => {
                        cleared = false;
                        let index = usize::from(tag-3);
                        let pool = pools[index].clone();
                        jobs.spawn_blocking(move || decode(pool.as_deref()?, PROFILES[index], &body[1..]));
                    }
                    Some((2,pcm)) if pcm.len()==1920 => {
                        let samples = pcm.as_chunks::<2>().0.iter().map(|&s|i16::from_le_bytes(s)).collect::<Vec<_>>();
                        room.audio.push_i16_interleaved(&samples,1,None);
                    }
                    _ => break
                }
                Some(Ok(Message::Text(body))) => {
                    let Ok(msg) = serde_json::from_str::<Value>(&body) else {break};
                    let mut guard = room.active.lock();
                    let Some(active) = guard.as_mut() else {break};
                    let id = msg["id"].as_str().unwrap_or("");
                    match msg["type"].as_str() {
                        Some("signal") => if let Some(peer) = active.peers.get(id) {
                            let _ = peer.try_send(msg["signal"].clone());
                        },
                        Some("remove") => {active.peers.remove(id);}
                        Some("clear") => { cleared = true; room.slot.clear(); room.audio.clear(); }
                        Some("rotate") => if let Ok(key) = token() {
                            active.invite = key.clone();
                            let _ = tx.try_send(json!({"type":"invite","key":key}));
                        },
                        Some("tunnel") if tunnel.as_ref().is_none_or(tokio::task::JoinHandle::is_finished) => {
                            tunnel = Some(tokio::spawn(public_link(room.origin.clone(),tx.clone())));
                        },
                        Some("end") => break,
                        _ => (),
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => (),
                _ => break,
            }
        }
    }
    if let Some(handle) = tunnel {
        handle.abort();
    }
    room.slot.clear();
    room.audio.clear();
    room.active.lock().take();
}

fn decode(pool: &BufferPool, (width, height): (usize, usize), jpeg: &[u8]) -> Option<PixelBuffer> {
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    };
    let pixels = width * height * 4;
    let options = DecoderOptions::default()
        .set_max_width(width)
        .set_max_height(height)
        .jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    decoder.decode_headers().ok()?;
    if decoder.dimensions() != Some((width, height)) || decoder.output_buffer_size() != Some(pixels)
    {
        return None;
    }
    let mut frame = pool.next_mut()?;
    {
        let mut lock = frame.lock()?;
        let plane = lock.plane_mut(0)?;
        if plane.stride == width * 4 {
            decoder.decode_into(plane.data.get_mut(..pixels)?).ok()?;
        } else {
            let data = decoder.decode().ok()?;
            for (src, row) in data
                .chunks_exact(width * 4)
                .zip(plane.data.chunks_mut(plane.stride))
            {
                row.get_mut(..width * 4)?.copy_from_slice(src);
            }
        }
    }
    Some(frame.into_shared())
}

fn tunnel_url(line: &str) -> Option<&str> {
    line.split_whitespace().find(|word| {
        word.strip_prefix("https://")
            .and_then(|s| s.strip_suffix(".trycloudflare.com"))
            .is_some_and(|sub| {
                !sub.is_empty() && sub.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    })
}

async fn public_link(origin: String, tx: Mail) {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};
    // Finder and Explorer may provide a more limited PATH than the terminal.
    let executable = if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<_> = std::env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .collect();
    #[cfg(target_os = "macos")]
    {
        dirs.push("/opt/homebrew/bin".into());
        dirs.push("/usr/local/bin".into());
    }
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
    }
    let Some(path) = dirs
        .into_iter()
        .map(|dir| dir.join(executable))
        .find(|p| p.is_file())
    else {
        let _ = tx.send(json!({"type":"public","url":null})).await;
        return;
    };
    let mut cmd = tokio::process::Command::new(path);
    cmd.args(["tunnel", "--no-autoupdate", "--url", &origin])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    if let Ok(mut child) = cmd.spawn()
        && let Some(stderr) = child.stderr.take()
    {
        let mut lines = BufReader::new(stderr).lines();
        let mut ready = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let line = if ready {
                lines.next_line().await
            } else {
                let Ok(result) = tokio::time::timeout_at(deadline, lines.next_line()).await else {
                    break;
                };
                result
            };
            let Ok(Some(line)) = line else { break };
            if !ready && let Some(url) = tunnel_url(&line) {
                if tx.send(json!({"type":"public","url":url})).await.is_err() {
                    return;
                }
                ready = true;
            }
        }
    }
    let _ = tx.send(json!({"type":"public","url":null})).await;
}

#[test]
fn accepts_only_quick_tunnel_origins() {
    assert!(tunnel_url("| https://test-2.trycloudflare.com |").is_some());
    assert!(tunnel_url("https://fake.test/path.trycloudflare.com").is_none());
    assert!(tunnel_url("https://test.trycloudflare.com.example.com").is_none());
}

#[test]
fn studio_link_lives_only_with_the_visible_source() {
    use super::Engine;
    use crate::config::{Config, SourceKind};
    let mut config = Config::default();
    config.audio.mic_enabled = false;
    config.audio.system_enabled = false;
    let studio = config.new_source("Guest test", SourceKind::GuestStudio);
    config.active_scene_mut().sources = vec![studio];
    let (engine, _) = Engine::new(&config);
    let first = engine.guest_studio().unwrap();
    assert!(first.starts_with("http://127.0.0.1:"));
    assert!(engine.guest_studio().unwrap() == first);
    let secret = first.split_once("#host=").unwrap().1;
    assert_eq!(secret.len(), 48);
    assert!(!serde_json::to_string(&config).unwrap().contains(secret));
    config.active_scene_mut().sources[0].visible = false;
    engine.set_scene(config.active_scene());
    assert!(engine.guest_studio().is_err());
    config.active_scene_mut().sources[0].visible = true;
    engine.set_scene(config.active_scene());
    assert!(!engine.guest_studio().unwrap().ends_with(secret));
    engine.shutdown();
}
