//! Fuente «Chat» en Windows: los últimos mensajes en columna; los nuevos
//! entran por abajo. Es la versión de `engine/compositor/chat_feed.rs`.
//!
//! Cada mensaje se dibuja una sola vez, en otro hilo, y los que caben se juntan
//! en una imagen. Cuando llegan mensajes sólo se desplaza esa imagen. Se
//! prepara como mucho una columna por `STEP`: lo que llega mientras tanto
//! entra junto. (En macOS el borde que corta el texto en movimiento se funde;
//! aquí se corta sin fundido.)

use super::cards::{Card, CardImage, Fill, Text, chat_lines, rich_text};
use super::compositor::FULL_UV;
use crate::config::{ChatBackground, ChatFeed, ChatHighlight, ChatMessage, CountdownFont, Platform, Source};
use crate::engine::overlay::{LEAD, glide};
use crate::i18n::{is_english, tr};
use platform::cv::{Format, PixelBuffer};
use platform::draw::{Bitmap, Family, Font};
use platform::render::{Fill as QuadFill, Quad};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

/// Al desplazar varias filas damos más tiempo para seguir leyendo el texto.
fn slide_time(distance: f32) -> Duration {
    Duration::from_millis(300 + (distance * 0.8).min(260.0).round() as u64)
}

/// Lo mínimo entre una tanda de mensajes y la siguiente.
const STEP: Duration = Duration::from_millis(360);
/// Lo que se añade si la tanda cambió la columna entera (menos, en proporción).
const READ: Duration = Duration::from_millis(1000);

/// Una fuente «Chat» en un lienzo.
pub struct Feed {
    style: Option<ChatFeed>,
    size: (u32, u32),
    messages: Option<Arc<Vec<ChatMessage>>>,
    live: bool,
    /// Los mensajes han cambiado desde la última columna pedida.
    stale: bool,
    /// Lo han hecho el estilo o el tamaño, o se ha borrado un mensaje a la vista: no espera.
    urgent: bool,
    job: Option<Receiver<Column>>,
    column: Option<Column>,
    image: Option<PixelBuffer>,
    /// Si una ráfaga reemplaza toda la columna, la anterior sale desde donde estaba.
    outgoing: Option<(PixelBuffer, f32)>,
    since: Instant,
    moving: bool,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            style: None,
            size: (0, 0),
            messages: None,
            live: false,
            stale: true,
            urgent: false,
            job: None,
            column: None,
            image: None,
            outgoing: None,
            since: Instant::now(),
            moving: false,
        }
    }
}

/// Mensajes preparados en segundo plano. De arriba abajo, la imagen lleva los
/// que se van, los que se quedan y los que entran.
struct Column {
    style: ChatFeed,
    size: (u32, u32),
    bitmap: Option<Bitmap>,
    leaving: f32,
    entering: f32,
    keys: Vec<u64>,
    sample: bool,
    english: bool,
    rows: Vec<Row>,
}

impl Column {
    fn replaces_all(&self, height: f32) -> bool {
        self.entering > 0.0 && self.entering == height
    }

    /// ¿Se ha borrado alguno de los mensajes que enseña?
    fn lost(&self, messages: &[ChatMessage]) -> bool {
        !self.sample
            && self.rows.iter().map(|row| &row.message).filter(|shown| self.keys.contains(&shown.content.key)).any(|shown| {
                let mut keys = messages.iter().filter(|m| m.platform == shown.platform).map(|m| m.content.key);
                keys.next().is_none_or(|oldest| oldest < shown.content.key && keys.all(|key| key != shown.content.key))
            })
    }
}

#[derive(Clone)]
struct Row {
    message: ChatMessage,
    image: Option<Arc<Bitmap>>,
}

impl Feed {
    fn update(&mut self, messages: &Arc<Vec<ChatMessage>>, live: bool, clock: Instant) {
        let changed = live != self.live || !self.messages.as_ref().is_some_and(|m| Arc::ptr_eq(m, messages));
        if changed {
            self.messages = Some(messages.clone());
            self.live = live;
        }
        self.stale |= changed;
        let mut arrived = false;
        match self.job.as_ref().map(Receiver::try_recv) {
            Some(Ok(mut column)) => {
                let bitmap = column.bitmap.take();
                let height = bitmap.as_ref().map_or(0.0, |b| b.height as f32);
                self.outgoing = self.column.as_ref().and_then(|old| {
                    (column.replaces_all(height) && !old.sample && !column.sample && !old.lost(messages))
                        .then(|| Some((self.image.take()?, old.leaving)))
                        .flatten()
                });
                self.image = bitmap.and_then(|b| PixelBuffer::from_pixels(b.width, b.height, Format::Pbgra, &b.data));
                self.column = Some(column);
                self.job = None;
                self.since = clock;
                self.moving = true;
                arrived = true;
            }
            Some(Err(TryRecvError::Disconnected)) => self.job = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        let elapsed = clock.saturating_duration_since(self.since);
        let column = self.column.as_ref();
        self.urgent |= self.stale && (changed || arrived) && column.is_some_and(|c| c.lost(messages));
        self.urgent |= self.job.is_none() && column.is_some_and(|c| c.sample && c.english != is_english());
        let pause = column.filter(|c| c.entering > 0.).map_or(Duration::ZERO, |c| {
            STEP + READ.mul_f32((c.entering / c.size.1.max(1) as f32).min(1.0))
        });
        let due = self.urgent || (self.stale && elapsed >= pause);
        if due && self.job.is_none() && (!self.moving || self.urgent) && self.size.0 > 0 && self.size.1 > 0 {
            (self.stale, self.urgent) = (false, false);
            self.prepare(messages.clone(), live);
        }
    }

    fn prepare(&mut self, messages: Arc<Vec<ChatMessage>>, live: bool) {
        let Some(style) = self.style.clone() else { return };
        let size = self.size;
        let (mut shown, mut rows) = (None, Vec::new());
        if let Some(column) = &self.column
            && column.style == style
            && column.size.0 == size.0
        {
            shown = Some((column.keys.clone(), column.sample));
            rows = column.rows.clone();
        }
        let (tx, rx) = sync_channel(1);
        self.job = Some(rx);
        platform::process::spawn_detached("butake-live-chat-feed", move || {
            let _ = tx.send(build(style, size, &messages, live, shown, rows));
        });
    }

    /// Pone al día la columna y añade sus rectángulos. En directo nunca pinta
    /// los mensajes de ejemplo.
    pub fn draw(
        &mut self,
        source: &Source,
        style: &ChatFeed,
        messages: &Arc<Vec<ChatMessage>>,
        live: bool,
        clock: Instant,
        quads: &mut Vec<Quad>,
    ) {
        let (mut x, mut y) = (source.x.round(), source.y.round());
        let (mut w, mut h) = (source.w.round(), source.h.round());
        if style.background == ChatBackground::Panel {
            let mut panel = Quad::plain(QuadFill::Color(style.bg_rgb), [x, y, w, h], FULL_UV, source.opacity * style.bg_opacity);
            panel.radius = style.bg_radius.max(0.0).min(w.min(h) / 2.0);
            quads.push(panel);
            let pad = (style.size * 0.6).round();
            (x, y, w, h) = (x + pad, y + pad, w - pad * 2.0, h - pad * 2.0);
        }
        let size = (w.clamp(0.0, 8000.0) as u32, h.clamp(0.0, 8000.0) as u32);
        if self.size != size || self.style.as_ref() != Some(style) {
            self.size = size;
            self.style = Some(style.clone());
            self.urgent = true;
        }
        self.update(messages, live, clock);
        let (Some(column), Some(image)) = (&self.column, &self.image) else {
            self.moving = false;
            return;
        };
        if (live && column.sample) || w <= 0.0 || h <= 0.0 {
            self.moving = false;
            self.outgoing = None;
            return;
        }
        let elapsed = clock.saturating_duration_since(self.since);
        let bottom = y + h;
        let ih = image.height() as f32;
        let replace = column.replaces_all(ih);
        let distance = if replace { (style.size * 0.75).min(32.) } else { column.entering };
        let duration = if self.outgoing.is_some() { slide_time(ih * 0.45) } else { slide_time(distance) };
        let t = if distance > 0. { (elapsed.as_secs_f32() / duration.as_secs_f32()).min(1.) } else { 1. };
        self.moving = t < 1.;
        // Parte de la imagen entre `from` y `to` (desde su borde de arriba),
        // colocada con su borde de arriba en `top` y recortada a la columna.
        let mut part = |image: &PixelBuffer, top: f32, from: f32, to: f32, opacity: f32| {
            let (iw, ih) = (image.width() as f32, image.height() as f32);
            let (from, to) = (from.max(y - top), to.min(bottom - top));
            if to <= from || opacity <= 0.0 {
                return;
            }
            let width = iw.min(w);
            quads.push(Quad::plain(
                QuadFill::Image(image.clone()),
                [x, top + from, width, to - from],
                [0.0, from / ih, width / iw, to / ih],
                source.opacity * opacity.clamp(0.0, 1.0),
            ));
        };
        if !self.moving {
            self.outgoing = None;
            part(image, bottom - ih, column.leaving, ih, 1.);
        } else if let Some((old, from)) = &self.outgoing {
            // Una ráfaga sustituye toda la columna: la anterior sube y se
            // desvanece mientras aparece la nueva.
            let height = old.height() as f32;
            part(old, bottom - height - distance * glide(t), *from, height, 1. - glide(t));
            part(image, bottom - ih, 0., ih, glide(t));
        } else {
            let top = bottom - ih + distance * (1. - glide(t));
            let stay = ih - column.entering;
            part(image, top, 0., column.leaving, 1. - glide(t / 0.70));
            part(image, top, column.leaving, stay, 1.);
            part(image, top, stay, ih, glide(t / 0.87));
        }
    }
}

/// Junta los últimos mensajes que caben en `size`. `shown` son las claves de la
/// columna anterior (y si eran de ejemplo); sin ella, aparecen sin animación.
fn build(
    style: ChatFeed,
    size: (u32, u32),
    messages: &[ChatMessage],
    live: bool,
    shown: Option<(Vec<u64>, bool)>,
    mut cache: Vec<Row>,
) -> Column {
    let wanted = |message: &&ChatMessage| style.platforms.includes(message.platform);
    let sample = !live && !messages.iter().any(|m| wanted(&m));
    let english = is_english();
    let samples;
    let messages = if sample {
        samples = sample_messages();
        samples.as_slice()
    } else {
        messages
    };
    let shown = shown.filter(|(_, was_sample)| *was_sample == sample).map(|(keys, _)| keys);
    let newest = shown.as_ref().map(|keys| keys.iter().copied().max().unwrap_or(0));
    let (width, limit, gap) = (size.0 as usize, size.1 as usize, style.gap.max(0.0).round() as usize);

    let (mut column, mut rows, mut keys) = (Vec::new(), Vec::new(), Vec::new());
    let (mut height, mut entering, mut leaving) = (0, 0, 0);
    let mut full = false;
    let mut logos = Logos::default();
    for message in messages.iter().rev().filter(wanted) {
        let key = message.content.key;
        let was_shown = shown.as_ref().is_some_and(|keys| keys.contains(&key));
        if full && !was_shown {
            continue;
        }
        let row = match cache.iter().position(|row| row.message == *message) {
            Some(i) => cache.swap_remove(i),
            None => {
                let logo = if style.logos { logos.get(message.platform) } else { None };
                let image = message_card(message, &style, width as f32, logo).and_then(|card| super::cards::rasterize_bitmap(&card));
                Row { message: message.clone(), image: image.map(Arc::new) }
            }
        };
        if let Some(image) = row.image.clone() {
            let h = (image.height as usize).min(limit);
            full |= !keys.is_empty() && height + h > limit;
            if !full {
                height += h + gap;
                entering += if newest.is_some_and(|newest| key > newest) { h + gap } else { 0 };
                keys.push(key);
                column.push((image, h));
            } else if was_shown && entering > 0 && entering < height {
                leaving += h + gap;
                column.push((image, h));
            }
        }
        rows.push(row);
        if full && (entering == 0 || entering == height) {
            break;
        }
    }
    let bitmap = stack(&column, width, height + leaving, gap);
    Column { style, size, bitmap, leaving: leaving as f32, entering: entering as f32, keys, sample, english, rows }
}

/// Una imagen con las de `rows`, la primera abajo del todo.
fn stack(rows: &[(Arc<Bitmap>, usize)], width: usize, height: usize, gap: usize) -> Option<Bitmap> {
    if rows.is_empty() || width == 0 || height == 0 {
        return None;
    }
    let mut data = vec![0u8; width * height * 4];
    let mut bottom = height;
    for (image, h) in rows {
        let top = bottom.checked_sub(*h)?;
        let iw = image.width as usize;
        let len = iw.min(width) * 4;
        for y in 0..*h {
            let src = &image.data.get(y * iw * 4..y * iw * 4 + len)?;
            let start = (top + y) * width * 4;
            data.get_mut(start..start + len)?.copy_from_slice(src);
        }
        bottom = top.saturating_sub(gap);
    }
    Some(Bitmap { width: width as u32, height: height as u32, data })
}

/// Un mensaje: el logo de su plataforma, el nombre y el texto seguido, en
/// líneas de como mucho `width` píxeles.
fn message_card(message: &ChatMessage, style: &ChatFeed, width: f32, logo: Option<Bitmap>) -> Option<Card> {
    let chat: &ChatHighlight = &message.content;
    let size = style.size.clamp(4.0, 400.0);
    let fill = match (chat.background, style.background) {
        (Some(rgb), _) => Some((rgb, 1.0)),
        (None, ChatBackground::Bubbles) => Some((style.bg_rgb, style.bg_opacity)),
        (None, _) => None,
    };
    let (text_rgb, name_rgb) = match chat.background {
        Some(_) => (chat.color, chat.color),
        None => (style.rgb, style.name_rgb.unwrap_or(chat.color)),
    };
    let shadow = if style.shadow && chat.background.is_none() { size * 0.2 } else { 0.0 };
    let (pad_x, pad_y) = match fill {
        Some(_) => ((size * 0.5).round(), (size * 0.32).round()),
        None => (shadow.ceil(), (shadow * 0.75).ceil()),
    };
    let family = match style.font {
        CountdownFont::System => Family::System,
        CountdownFont::Mono => Family::Mono,
        CountdownFont::Rounded => Family::Rounded,
        CountdownFont::Serif => Family::Serif,
    };
    let font = Font { family, size, weight: 400, tabular: false };
    let bold = Font { weight: 700, ..font };
    let name = Text::new(chat.name.trim(), &bold, name_rgb);
    let logo_size = (size * 0.9).round();
    let name_x = if logo.is_some() { logo_size + (size * 0.3).round() } else { 0.0 };
    let (name_w, name_h) = name.as_ref().map_or((0.0, 0.0), |name| (name.width().ceil(), name.height()));
    let lead = name_x + name_w + (size * 0.12).round();

    let (text, emotes) = rich_text(&chat.text, &chat.emotes);
    let inner = (width - pad_x * 2.0).max(size);
    let mut lines = chat_lines(&format!("{LEAD} {text}"), size, inner, lead, |text| Text::new(text, &font, text_rgb));
    let first = lines.first_mut()?;
    first.height = first.height.max(name_h).max(if logo.is_some() { logo_size } else { 0.0 });
    let first = first.height;
    let w = (lines.iter().map(|line| line.width).fold(0.0, f32::max) + pad_x * 2.0).min(width).ceil();
    let h = (lines.iter().map(|line| line.height).sum::<f32>() + pad_y * 2.0).ceil();

    let mut card = Card { size: (w, h), shadow, ..Card::default() };
    card.fills.extend(fill.map(|(rgb, alpha)| Fill::whole((w, h), rgb, alpha, style.bg_radius)));
    // Centrados en la primera línea.
    let top = |height: f32| pad_y + ((first - height) / 2.0).round();
    if let Some(logo) = logo {
        card.images.push(CardImage::contained(logo, [pad_x, top(logo_size), logo_size, logo_size]));
    }
    if let Some(name) = name {
        card.texts.push((name, pad_x + name_x, top(name_h)));
    }
    card.add_lines(lines, emotes, pad_x, pad_y);
    Some(card)
}

/// Los logos ya decodificados.
#[derive(Default)]
struct Logos(Vec<(Platform, Option<Bitmap>)>);

impl Logos {
    fn get(&mut self, platform: Platform) -> Option<Bitmap> {
        if let Some((_, logo)) = self.0.iter().find(|(p, _)| *p == platform) {
            return logo.clone();
        }
        let file: &[u8] = match platform {
            Platform::Twitch => include_bytes!("../../../resources/platforms/twitch.png"),
            Platform::YouTube => include_bytes!("../../../resources/platforms/youtube.png"),
            _ => return None,
        };
        let logo = platform::draw::decode(file);
        self.0.push((platform, logo.clone()));
        logo
    }
}

/// Lo que se ve al colocar la fuente si el chat está vacío, en el idioma de la
/// interfaz. Nunca sale en el directo ni en la grabación.
fn sample_messages() -> Vec<ChatMessage> {
    [
        (Platform::Twitch, "ana_dev", 0xFF8FB1, tr("¡Hola a todos! 👋", "Hi everyone! 👋")),
        (Platform::YouTube, "@carlos", 0x7FB2FF, tr("¿Qué toca hoy?", "What's on today?")),
        (Platform::Twitch, "lucia", 0x6FE3C1, tr("Qué ganas de empezar 🔥", "Can't wait to get started 🔥")),
        (
            Platform::YouTube,
            "@pablo",
            0xFFC46B,
            tr("Se ve y se oye perfecto, gracias por el directo", "Looks and sounds perfect, thanks for the stream"),
        ),
        (Platform::Twitch, "marta", 0xC4A1FF, tr("Saludos desde Barcelona", "Greetings from Barcelona")),
        (
            Platform::YouTube,
            tr("@ejemplo", "@example"),
            0xFF9D7A,
            tr(
                "Así se verá tu chat. Estos mensajes no salen en el directo.",
                "This is how your chat will look. These messages never go out on stream.",
            ),
        ),
    ]
    .into_iter()
    .zip(1..)
    .map(|((platform, name, color, text), key)| ChatMessage {
        platform,
        content: ChatHighlight { key, name: name.into(), color, text: text.into(), ..Default::default() }.into(),
    })
    .collect()
}
