//! Compositor en Windows: convierte la escena en rectángulos que dibuja
//! `platform::render` con Direct3D 11 (el equivalente de `engine/compositor.rs`
//! sobre Metal).
//!
//! Pantallas, ventanas, cámaras, vídeos y páginas llegan como texturas; las
//! imágenes de archivo se decodifican con WIC en otro hilo; textos, cuentas
//! atrás, el mensaje destacado, el chat y las alertas se dibujan en la CPU con
//! Direct2D (`cards`) y se guardan mientras no cambien. Cada fuente lleva su
//! recorte, opacidad, máscara, borde y sombra.
//!
//! No hay recorte de fondo de la persona (Vision en macOS): en Windows la
//! cámara sale entera.

use super::cards::{self, Card};
use crate::config::{ChatHighlight, ChatOverlayStyle, Countdown, Mask, Scene, Source, SourceKind, TwitchAlert, contain};
use crate::engine::overlay::{CHAT_ENTRANCE, CHAT_EXIT, CHAT_RADIUS, CHAT_RELAY, ChatPose, DepartingChat};
use platform::cv::{BufferPool, Format, PixelBuffer};
use platform::render::{Fill, Quad, Renderer};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Medición del tiempo de GPU del compositor (pruebas de rendimiento).
pub(crate) static MEASURE_METAL: AtomicBool = AtomicBool::new(false);
pub(crate) static METAL_NS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCALED_PREVIEWS: AtomicU64 = AtomicU64::new(0);

/// Tamaño en píxeles de una imagen en disco.
pub fn image_size(path: &str) -> Option<(f32, f32)> {
    platform::draw::file_size(path).map(|(w, h)| (w as f32, h as f32))
}

/// Tamaño de la caja de una cuenta atrás.
pub fn countdown_size(countdown: &Countdown) -> Option<(f32, f32)> {
    cards::countdown_size(countdown)
}

/// Imagen del preview ya en memoria (BGRA, `width * 4` bytes por fila) para
/// que la interfaz la pinte. `seq` cambia con cada imagen nueva.
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    /// Se lo lleva quien lo pinta (`take_bgra`), sin copiarlo.
    bgra: std::sync::Mutex<Vec<u8>>,
    pub seq: u64,
}

impl PreviewImage {
    /// Los píxeles (BGRA); la segunda vez, vacío.
    pub fn take_bgra(&self) -> Vec<u8> {
        std::mem::take(&mut *self.bgra.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Lecturas sin esperas de cada compositor (ver `Renderer::read_async`).
const READ_PREVIEW: u32 = 0;
const READ_PROGRAM: u32 = 1;
const READ_ALERT: u32 = 2;

/// Ancho, alto, rectángulos, programa y alerta de un fotograma recién dibujado.
pub(super) type Remembered = (u32, u32, Vec<Quad>, PixelBuffer, Option<(PixelBuffer, bool)>);

/// Lo dibujado en el último fotograma: si el siguiente pide exactamente lo
/// mismo, se reutiliza sin volver a dibujar.
struct LastFrame {
    size: (u32, u32),
    quads: Vec<Quad>,
    alert: Option<(Vec<Quad>, bool)>,
    program: PixelBuffer,
    alert_image: Option<(PixelBuffer, bool)>,
}

pub(super) const FULL_UV: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// Qué versión de la imagen de una fuente es (las que cambian solas).
#[derive(Clone, PartialEq)]
enum Detail {
    Static,
    Countdown { seconds: u64, finished: bool },
    Chat(Arc<ChatHighlight>, u32),
}

struct Cached {
    kind: SourceKind,
    detail: Detail,
    image: Option<PixelBuffer>,
    /// Imagen de archivo aún decodificándose.
    loading: Option<Receiver<Option<platform::draw::Bitmap>>>,
}

/// Lo que mira el compositor además de la escena.
#[derive(Clone, Default)]
pub struct Overlays {
    pub chat: Option<Arc<ChatHighlight>>,
    pub messages: Arc<Vec<crate::config::ChatMessage>>,
    pub alert: Option<Arc<TwitchAlert>>,
    /// En directo (el chat en vivo cambia su aspecto).
    pub live: bool,
}

/// Estado del mensaje destacado: el que entra y los que se van.
#[derive(Default)]
struct ChatState {
    chat: Option<Arc<ChatHighlight>>,
    since: Option<Instant>,
    leaving: Vec<DepartingChat>,
}

impl ChatState {
    fn update(&mut self, chat: Option<Arc<ChatHighlight>>, clock: Instant) {
        let same_message = matches!((&self.chat, &chat), (Some(old), Some(new)) if old.key == new.key);
        if self.chat != chat && !same_message {
            let age = self.since.map_or(CHAT_ENTRANCE, |since| clock.saturating_duration_since(since));
            if let Some(old) = self.chat.take().filter(|_| age > Duration::ZERO) {
                self.leaving.push(DepartingChat { chat: old, since: clock, age, replaced: chat.is_some() });
            }
            let start = self.leaving.last().map_or(clock, |old| clock.max(old.since + CHAT_RELAY));
            self.since = chat.is_some().then_some(start);
        }
        self.chat = chat;
        self.leaving.retain(|old| clock < old.since + CHAT_EXIT);
    }
}

pub(super) fn pool_for(pool: &mut Option<BufferPool>, (w, h): (u32, u32)) -> Option<PixelBuffer> {
    if pool.as_ref().is_none_or(|p| p.size() != (w, h)) {
        *pool = Some(BufferPool::new(w, h, Format::Bgra));
    }
    pool.as_ref()?.get()
}

/// Compositor de un lienzo: su imagen de programa y su preview.
pub struct Compositor {
    renderer: Renderer,
    program: Option<BufferPool>,
    preview: Option<BufferPool>,
    cache: HashMap<u64, Vec<Cached>>,
    last: Option<LastFrame>,
    chat: ChatState,
    feeds: HashMap<u64, super::chat_feed::Feed>,
    alert: super::alerts::AlertState,
    clock: Instant,
    canvas: (f32, f32),
    /// Tamaño de la imagen de cada fuente (para el editor).
    pub native_sizes: HashMap<u64, (f32, f32)>,
    /// Dónde quedó el mensaje destacado en el lienzo.
    pub chat_rect: Option<(f32, f32, f32, f32)>,
    /// Fuentes compuestas en este fotograma (una o dos escenas).
    seen: Vec<u64>,
    now_ms: u64,
    /// Lecturas NV12 propias de las calidades de Twitch Enhanced: con alerta,
    /// tamaño y divisor de fps (cada una con su anillo y su cuenta de ciclos).
    encoder_reads: Vec<(bool, (u32, u32), u32)>,
}

impl Compositor {
    pub fn new() -> Option<Self> {
        match Renderer::new() {
            Ok(renderer) => Some(Self {
                renderer,
                program: None,
                preview: None,
                cache: HashMap::new(),
                last: None,
                chat: ChatState::default(),
                feeds: HashMap::new(),
                alert: Default::default(),
                clock: Instant::now(),
                canvas: (1920.0, 1080.0),
                native_sizes: HashMap::new(),
                chat_rect: None,
                encoder_reads: Vec::new(),
                seen: Vec::new(),
                now_ms: 0,
            }),
            Err(e) => {
                log::error!("No se pudo crear el compositor Direct3D 11: {e}");
                None
            }
        }
    }

    /// Imagen de la fuente para esta versión, de la caché o hecha con `make`
    /// en otro hilo (dibujar una tarjeta puede costar varios milisegundos, más
    /// que un fotograma). Mientras tanto sigue la versión anterior; en el chat,
    /// que cambia de mensaje, nada hasta que esté.
    fn cached(
        &mut self,
        source: &Source,
        detail: Detail,
        make: impl FnOnce() -> Option<Card> + Send + 'static,
    ) -> Option<PixelBuffer> {
        let chat = matches!(detail, Detail::Chat(..));
        let entries = self.cache.entry(source.id).or_default();
        // Otra versión de la fuente (texto o estilo cambiado): la última
        // imagen lista se queda para verse hasta que esté la nueva.
        entries.retain(|e| e.kind == source.kind || (!chat && e.loading.is_none() && e.image.is_some()));
        let previous = |entries: &[Cached]| {
            if chat {
                return None;
            }
            entries.iter().rev().find(|e| e.loading.is_none() && e.image.is_some()).and_then(|e| e.image.clone())
        };
        if let Some(i) = entries.iter().position(|e| e.kind == source.kind && e.detail == detail) {
            if let Some(rx) = &entries[i].loading {
                match rx.try_recv() {
                    Ok(bitmap) => {
                        entries[i].loading = None;
                        entries[i].image = bitmap.as_ref().and_then(cards::upload);
                        if !chat {
                            // Lista la nueva versión: las anteriores sobran.
                            let ready = entries.remove(i);
                            entries.clear();
                            entries.push(ready);
                            return entries[0].image.clone();
                        }
                    }
                    Err(TryRecvError::Empty) => return previous(entries),
                    Err(TryRecvError::Disconnected) => entries[i].loading = None,
                }
            }
            return entries[i].image.clone();
        }
        if !chat {
            // De las anteriores basta la última lista (se ve mientras tanto).
            let keep = entries.iter().rposition(|e| e.loading.is_none() && e.image.is_some());
            let kept = keep.map(|k| entries.swap_remove(k));
            entries.clear();
            entries.extend(kept);
        }
        // Se quedan las versiones anteriores del mensaje (salen mientras entra el nuevo).
        while entries.len() >= 4 {
            entries.remove(0);
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        platform::process::spawn_detached("butake-live-card", move || {
            let _ = tx.send(make().and_then(|card| cards::rasterize_bitmap(&card)));
        });
        let shown = previous(entries);
        entries.push(Cached { kind: source.kind.clone(), detail, image: None, loading: Some(rx) });
        shown
    }

    /// Imagen de archivo: se decodifica en otro hilo; mientras tanto no se dibuja.
    fn file_image(&mut self, source: &Source, path: &str) -> Option<PixelBuffer> {
        let entries = self.cache.entry(source.id).or_default();
        if let Some(entry) = entries.iter_mut().find(|e| e.kind == source.kind && e.detail == Detail::Static) {
            if let Some(rx) = &entry.loading {
                match rx.try_recv() {
                    Ok(bitmap) => {
                        entry.loading = None;
                        entry.image = bitmap.as_ref().and_then(cards::upload);
                    }
                    Err(TryRecvError::Empty) => return None,
                    Err(TryRecvError::Disconnected) => entry.loading = None,
                }
            }
            return entry.image.clone();
        }
        entries.clear();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let path = path.to_string();
        platform::process::spawn_detached("butake-live-image", move || {
            let bitmap = platform::draw::decode_file(&path);
            if bitmap.is_none() {
                log::warn!("No se pudo leer la imagen {path}");
            }
            let _ = tx.send(bitmap);
        });
        entries.push(Cached { kind: source.kind.clone(), detail: Detail::Static, image: None, loading: Some(rx) });
        None
    }

    /// Imagen de las fuentes que no son captura (o `None` si no tienen).
    fn raster_for(&mut self, source: &Source, now_ms: u64) -> Option<PixelBuffer> {
        match &source.kind {
            SourceKind::Image { path } => self.file_image(source, path),
            SourceKind::Text { text, size, rgb } => {
                let (text, size, rgb) = (text.clone(), *size, *rgb);
                self.cached(source, Detail::Static, move || cards::text_card(&text, size, rgb))
            }
            SourceKind::Countdown(countdown) => {
                let detail = Detail::Countdown {
                    seconds: countdown.remaining_secs(now_ms),
                    finished: countdown.is_finished(now_ms),
                };
                let (text, style) = (countdown.display_text(now_ms), countdown.style.clone());
                self.cached(source, detail, move || cards::countdown_card(&text, &style))
            }
            _ => None,
        }
    }

    /// Rectángulos de la escena, de atrás adelante. `frame_for` da la última
    /// imagen de una fuente con captura.
    pub fn quads(
        &mut self,
        scene: &Scene,
        overlays: &Overlays,
        mut frame_for: impl FnMut(&SourceKind) -> Option<PixelBuffer>,
    ) -> Vec<Quad> {
        let now_ms = self.now_ms;
        // En una transición se componen dos escenas: la alerta es la de la última.
        self.alert.quads.clear();
        let mut quads = Vec::with_capacity(scene.sources.len() + 4);
        for source in &scene.sources {
            self.seen.push(source.id);
            if !source.visible || source.w < 1.0 || source.h < 1.0 || source.opacity <= 0.001 {
                continue;
            }
            let frame = match &source.kind {
                SourceKind::Color { rgb } => {
                    self.native_sizes.insert(source.id, (source.w, source.h));
                    let rect = [source.x, source.y, source.w, source.h];
                    let mut quad = Quad::plain(Fill::Color(*rgb), rect, FULL_UV, source.opacity);
                    shape_quad(&mut quad, source, source.w, source.h, &mut quads);
                    quads.push(quad);
                    continue;
                }
                SourceKind::Chat(style) => {
                    self.compose_chat(source, style, &mut quads);
                    continue;
                }
                SourceKind::ChatFeed(style) => {
                    self.native_sizes.insert(source.id, (source.w, source.h));
                    let feed = self.feeds.entry(source.id).or_default();
                    feed.draw(source, style, &overlays.messages, overlays.live, self.clock, &mut quads);
                    continue;
                }
                SourceKind::TwitchAlerts(style) => {
                    self.native_sizes.insert(source.id, (source.w, source.h));
                    self.alert.draw(source, style, self.clock);
                    continue;
                }
                SourceKind::Display { .. }
                | SourceKind::Window { .. }
                | SourceKind::Camera { .. }
                | SourceKind::Video { .. }
                | SourceKind::Browser(_) => frame_for(&source.kind),
                SourceKind::Image { .. } | SourceKind::Text { .. } | SourceKind::Countdown(_) => {
                    self.raster_for(source, now_ms)
                }
            };
            let Some(frame) = frame else { continue };
            let (iw, ih) = (frame.width() as f32, frame.height() as f32);
            if iw < 1.0 || ih < 1.0 {
                continue;
            }
            self.native_sizes.insert(source.id, (iw, ih));
            // "Contain": la parte visible nunca se deforma dentro de su rectángulo.
            let ((x, y, w, h), _) = contain(source.rect(), source.crop.visible((iw, ih)));
            let mut quad = Quad::plain(Fill::Image(frame), [x, y, w, h], source.crop.uv((iw, ih)), source.opacity);
            shape_quad(&mut quad, source, w, h, &mut quads);
            quads.push(quad);
        }
        quads
    }

    fn compose_chat(&mut self, source: &Source, style: &ChatOverlayStyle, quads: &mut Vec<Quad>) {
        if self.chat.chat.is_none() && self.chat.leaving.is_empty() {
            self.cache.remove(&source.id);
            return;
        }
        let clock = self.clock;
        let wrap = source.w.max(120.0);
        let mut shown: Vec<(Arc<ChatHighlight>, ChatPose, bool)> =
            self.chat.leaving.iter().map(|old| (old.chat.clone(), old.pose(clock), false)).collect();
        if let Some(chat) = &self.chat.chat {
            let age = self.chat.since.map_or(CHAT_ENTRANCE, |since| clock.saturating_duration_since(since));
            shown.push((chat.clone(), ChatPose::entering(age), true));
        }
        let any_leaving = !self.chat.leaving.is_empty();
        for (chat, pose, current) in shown {
            let detail = Detail::Chat(chat.clone(), wrap.round() as u32);
            let (card_chat, card_style) = (chat.clone(), style.clone());
            let Some(image) = self.cached(source, detail, move || cards::chat_card(&card_chat, &card_style, wrap)) else {
                continue;
            };
            let (iw, ih) = (image.width() as f32, image.height() as f32);
            if current {
                self.native_sizes.insert(source.id, (iw, ih));
            }
            let fit = (source.w / iw).min(source.h / ih).min(1.0);
            let opacity = source.opacity * pose.opacity;
            if opacity == 0.0 && any_leaving {
                continue;
            }
            // En horizontal va pegado al borde inferior izquierdo del rectángulo;
            // en vertical, centrado en él.
            let (w, h) = (iw * fit, ih * fit);
            let (x, y) = if self.canvas.1 > self.canvas.0 {
                (source.x + (source.w - w) / 2.0, source.y + (source.h - h) / 2.0)
            } else {
                (source.x, source.y + source.h - h)
            };
            if current {
                self.chat_rect = Some((x, y, w, h));
            }
            let y = y + pose.drop * (h * 0.24).clamp(14.0, 36.0);
            let size = style.size.clamp(8.0, 400.0) * fit;
            push_card(quads, image, [x, y, w, h], size, opacity, opacity);
        }
    }

    /// Empieza un fotograma: la hora de las animaciones, el tamaño del lienzo
    /// y lo que se superpone. Luego `quads` por cada escena y `end`.
    pub fn begin(&mut self, size: (u32, u32), clock: Instant, overlays: &Overlays) {
        self.clock = clock;
        self.now_ms = crate::config::now_ms();
        self.canvas = (size.0 as f32, size.1 as f32);
        self.seen.clear();
        self.chat_rect = None;
        self.chat.update(overlays.chat.clone(), clock);
        self.alert.begin(overlays.alert.clone(), clock);
    }

    /// Suelta lo de las fuentes que ya no se han compuesto.
    pub fn end(&mut self) {
        let seen = std::mem::take(&mut self.seen);
        self.cache.retain(|id, _| seen.contains(id));
        self.feeds.retain(|id, _| seen.contains(id));
        self.native_sizes.retain(|id, _| seen.contains(id));
        self.seen = seen;
    }

    /// Dibuja `quads` en una imagen nueva de `size`.
    pub fn draw(&mut self, size: (u32, u32), quads: &[Quad]) -> Option<PixelBuffer> {
        let target = pool_for(&mut self.program, (size.0.max(2), size.1.max(2)))?;
        self.renderer.render(&target, 0x000000, quads);
        Some(target)
    }

    /// Rectángulos de la alerta de Twitch del último `quads` (si hay) y si
    /// es una prueba que sólo va al preview.
    pub fn alert_quads(&self) -> Option<(&[Quad], bool)> {
        (!self.alert.quads.is_empty()).then_some((self.alert.quads.as_slice(), self.alert.preview_only))
    }

    /// `image` en NV12 (BT.709, rango limitado) para el codificador, sin
    /// esperar a la GPU: deja en `out` el de uno o dos ciclos antes y devuelve
    /// su `pts`. `alert`: la versión con la alerta de Twitch.
    /// `size`: el del codificador (las calidades de Twitch Enhanced se
    /// escalan en la GPU al convertir); `divisor`: se convierte uno de cada
    /// tantos ticks del lienzo, y `cycle` cuenta esas conversiones de una en una.
    #[allow(clippy::too_many_arguments)]
    pub fn nv12(
        &mut self,
        image: &PixelBuffer,
        alert: bool,
        size: (u32, u32),
        divisor: u32,
        pts: u64,
        cycle: u64,
        out: &mut Vec<u8>,
    ) -> Option<u64> {
        let native = (size.0 & !1, size.1 & !1) == (image.width() & !1, image.height() & !1);
        let key = match (native && divisor <= 1, alert) {
            (true, false) => READ_PROGRAM,
            (true, true) => READ_ALERT,
            (false, _) => {
                let stream = (alert, size, divisor);
                let index = match self.encoder_reads.iter().position(|s| *s == stream) {
                    Some(index) => index,
                    None => {
                        self.encoder_reads.push(stream);
                        self.encoder_reads.len() - 1
                    }
                };
                16 + index as u32
            }
        };
        self.renderer.nv12_async(key, image, size, pts, cycle, out)
    }

    /// Sin codificar: suelta las texturas de lectura y conversión del codificador.
    pub fn stop_encoding(&mut self) {
        self.renderer.drop_readback(READ_PROGRAM);
        self.renderer.drop_readback(READ_ALERT);
        for index in 0..self.encoder_reads.len() {
            self.renderer.drop_readback(16 + index as u32);
        }
        self.encoder_reads.clear();
        self.renderer.drop_nv12();
    }

    /// Escala `program` al tamaño del preview y lo lee a la memoria sin
    /// esperar a la GPU: devuelve el de uno o dos ciclos antes, si hay.
    /// `last`: la escena se ha quedado quieta y no habrá más lecturas; lo
    /// pendiente se lee ya, esperando a la GPU.
    pub fn render_preview(
        &mut self,
        program: &PixelBuffer,
        size: (u32, u32),
        seq: u64,
        cycle: u64,
        last: bool,
    ) -> Option<PreviewImage> {
        let (pw, ph) = (size.0.max(2), size.1.max(2));
        let target = pool_for(&mut self.preview, (pw, ph))?;
        let quad = Quad::plain(Fill::Image(program.clone()), [0.0, 0.0, pw as f32, ph as f32], FULL_UV, 1.0);
        self.renderer.render(&target, 0x000000, &[quad]);
        let mut bgra = Vec::new();
        let read = self.renderer.read_async(READ_PREVIEW, &target, seq, cycle, &mut bgra);
        let seq = if last { self.renderer.flush_readback(READ_PREVIEW, &mut bgra).or(read) } else { read }?;
        Some(PreviewImage { width: pw, height: ph, bgra: std::sync::Mutex::new(bgra), seq })
    }

    /// Guarda lo dibujado para `reuse`; `None` lo olvida (transiciones).
    pub(super) fn remember(&mut self, frame: Option<Remembered>) {
        self.last = frame.map(|(w, h, quads, program, alert_image)| LastFrame {
            size: (w, h),
            quads,
            alert: self.alert_quads().map(|(q, t)| (q.to_vec(), t)),
            program,
            alert_image,
        });
    }

    /// El fotograma anterior si `quads` (y las de la alerta) son las mismas.
    pub(super) fn reuse(&self, size: (u32, u32), quads: &[Quad]) -> Option<(PixelBuffer, Option<(PixelBuffer, bool)>)> {
        let last = self.last.as_ref()?;
        let alert = self.alert_quads();
        let same_alert = match (&last.alert, alert) {
            (None, None) => true,
            (Some((a, t)), Some((b, u))) => a.as_slice() == b && *t == u,
            _ => false,
        };
        (last.size == size && last.quads == quads && same_alert).then(|| (last.program.clone(), last.alert_image.clone()))
    }
}

/// Máscara, borde y sombra de la fuente sobre `quad` (ya en su rectángulo de
/// `w`×`h`); la sombra va antes, en `quads`.
fn shape_quad(quad: &mut Quad, source: &Source, w: f32, h: f32, quads: &mut Vec<Quad>) {
    let effects = &source.effects;
    let radius = match effects.mask {
        Mask::None => 0.0,
        Mask::Rounded => effects.radius.max(0.0),
        Mask::Circle => 1.0e6,
    };
    // El círculo es un círculo centrado en la imagen, no una cápsula.
    let shape = if effects.mask == Mask::Circle { (w.min(h), w.min(h)) } else { (w, h) };
    quad.shape = shape;
    quad.radius = radius.min(shape.0.min(shape.1) / 2.0);
    quad.border = effects.border_width.clamp(0.0, w.min(h) / 2.0);
    quad.border_rgb = effects.border_rgb;
    if effects.shadow {
        let blur = (w.min(h) * 0.05).clamp(6.0, 48.0);
        let [x, y, _, _] = quad.rect;
        let (sx, sy) = (x + (w - shape.0) / 2.0, y + (h - shape.1) / 2.0);
        quads.push(Quad::shadow([sx, sy, shape.0, shape.1], quad.radius, blur, source.opacity * 0.5));
    }
}

/// Una tarjeta (chat, alerta) con su sombra.
pub(super) fn push_card(quads: &mut Vec<Quad>, image: PixelBuffer, rect: [f32; 4], size: f32, opacity: f32, shadow: f32) {
    let radius = (f64::from(size) * CHAT_RADIUS) as f32;
    let blur = (size * 0.6).clamp(6.0, 48.0);
    quads.push(Quad::shadow(rect, radius, blur, shadow * 0.45));
    quads.push(Quad::plain(Fill::Image(image), rect, FULL_UV, opacity));
}
