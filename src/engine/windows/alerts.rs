//! Fuente «Alertas de Twitch» en Windows: suscripciones y regalos. Es la
//! versión de `engine/compositor/twitch_alerts.rs`.
//!
//! Sus rectángulos no entran en la imagen común del lienzo: el compositor hace
//! una copia con ellos encima que sólo reciben los codificadores que van sólo
//! a Twitch (y el preview).

use super::cards::{Card, CardImage, Fill, Text, chat_lines, rich_text};
use super::compositor::push_card;
use crate::config::{CountdownFont, Source, TwitchAlert, TwitchAlertEvent, TwitchAlertStyle};
use crate::engine::overlay::{CHAT_BACKGROUND, CHAT_RADIUS, ChatPose, chat_initial, ease};
use platform::cv::PixelBuffer;
use platform::draw::{Family, Font};
use platform::render::Quad;
use std::sync::Arc;
use std::time::{Duration, Instant};

const ALERT_ENTRANCE: Duration = Duration::from_millis(700);
const ALERT_EXIT: Duration = Duration::from_millis(300);

fn alert_entrance(elapsed: Duration) -> ChatPose {
    const STIFFNESS: f32 = 8.0;
    let t = elapsed.as_secs_f32() / ALERT_ENTRANCE.as_secs_f32();
    if t >= 1.0 {
        return ChatPose::RESTED;
    }
    let spring = |t: f32| (1.0 + STIFFNESS * t) * (-STIFFNESS * t).exp();
    ChatPose { drop: (spring(t) - spring(1.0)) / (1.0 - spring(1.0)), opacity: ease(t * 3.0) }
}

/// Baja y se desvanece desde donde estuviera; `None` cuando ya se ha ido.
fn alert_leaving(from: ChatPose, elapsed: Duration) -> Option<ChatPose> {
    let t = elapsed.as_secs_f32() / ALERT_EXIT.as_secs_f32();
    (t < 1.0).then(|| ChatPose { drop: from.drop + (1.0 - from.drop) * t * t, opacity: from.opacity * (1.0 - ease(t)) })
}

/// La alerta que se ve, su animación y su tarjeta.
#[derive(Default)]
pub struct AlertState {
    current: Option<Arc<TwitchAlert>>,
    since: Option<Instant>,
    leaving: Option<(Arc<TwitchAlert>, Instant, ChatPose)>,
    /// Tarjeta ya dibujada: alerta, ancho, estilo.
    card: Option<(Arc<TwitchAlert>, u32, TwitchAlertStyle, Option<PixelBuffer>)>,
    /// Lo que va encima de la copia para Twitch.
    pub quads: Vec<Quad>,
    /// Es una prueba del editor: sólo para el preview.
    pub preview_only: bool,
}

impl AlertState {
    fn entrance(&self, clock: Instant) -> ChatPose {
        self.since.map_or(ChatPose::RESTED, |since| alert_entrance(clock.saturating_duration_since(since)))
    }

    fn shown(&self, clock: Instant) -> Option<(Arc<TwitchAlert>, ChatPose)> {
        if let Some((alert, since, from)) = &self.leaving
            && let Some(pose) = alert_leaving(*from, clock.saturating_duration_since(*since))
        {
            return Some((alert.clone(), pose));
        }
        self.current.as_ref().map(|alert| (alert.clone(), self.entrance(clock)))
    }

    fn set(&mut self, alert: Option<Arc<TwitchAlert>>, clock: Instant) {
        if self.current == alert {
            return;
        }
        // La misma alerta con su foto ya descargada no vuelve a entrar.
        let same = matches!((&self.current, &alert), (Some(old), Some(new)) if old.key == new.key);
        if !same {
            let pose = self.entrance(clock);
            if let Some(old) = self.current.take().filter(|_| pose.opacity > 0.0) {
                self.leaving = Some((old, clock, pose));
            }
            let free = self.leaving.as_ref().map_or(clock, |(_, since, _)| clock.max(*since + ALERT_EXIT));
            self.since = alert.is_some().then_some(free);
        }
        self.current = alert;
    }

    /// Empieza un fotograma: se olvidan los rectángulos del anterior.
    pub fn begin(&mut self, alert: Option<Arc<TwitchAlert>>, clock: Instant) {
        self.set(alert, clock);
        self.quads.clear();
        self.preview_only = false;
    }

    /// Añade a `self.quads` la alerta de esta fuente, si hay una que mostrar.
    pub fn draw(&mut self, source: &Source, style: &TwitchAlertStyle, clock: Instant) {
        let shown = self.shown(clock).filter(|(alert, _)| alert.test || style.shows(alert.event));
        let Some((alert, pose)) = shown else {
            self.card = None;
            return;
        };
        let wrap = source.w.max(160.0);
        let fresh = self.card.as_ref().is_some_and(|(a, w, s, _)| Arc::ptr_eq(a, &alert) && *w == wrap as u32 && s == style);
        if !fresh {
            let drawing = Instant::now();
            let image = alert_card(&alert, style, wrap).and_then(|card| super::cards::rasterize(&card));
            self.card = Some((alert.clone(), wrap as u32, style.clone(), image));
            // Lo que tarda en dibujarse no se descuenta de su entrada.
            if let Some(since) = &mut self.since {
                *since += drawing.elapsed();
            }
        }
        let Some(image) = self.card.as_ref().and_then(|c| c.3.clone()) else { return };
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        if iw < 1.0 || ih < 1.0 {
            return;
        }
        // Centrada en su rectángulo; si no cabe, se reduce.
        let fit = (source.w / iw).min(source.h / ih).min(1.0);
        let (w, h) = (iw * fit, ih * fit);
        let x = source.x + (source.w - w) / 2.0;
        let y = source.y + (source.h - h) / 2.0 + pose.drop * (h * 0.4).clamp(16.0, 64.0);
        let opacity = source.opacity * pose.opacity;
        let size = style.size.clamp(8.0, 400.0) * fit;
        let shadow = opacity * style.bg_opacity.clamp(0.0, 1.0);
        push_card(&mut self.quads, image, [x, y, w, h], size, opacity, shadow);
        self.preview_only |= alert.test;
    }
}

fn alert_font(font: CountdownFont, size: f32, weight: u16) -> Font {
    let family = match font {
        CountdownFont::System => Family::System,
        CountdownFont::Mono => Family::Mono,
        CountdownFont::Rounded => Family::Rounded,
        CountdownFont::Serif => Family::Serif,
    };
    Font { family, size, weight, tabular: false }
}

/// Tarjeta de la alerta: la foto del autor (o un círculo de su color con su
/// inicial), su nombre y qué ha hecho, y debajo su mensaje.
fn alert_card(alert: &TwitchAlert, style: &TwitchAlertStyle, max_width: f32) -> Option<Card> {
    let size = style.size.clamp(8.0, 400.0);
    let (pad_x, pad_y) = ((size * 0.7).round(), (size * 0.6).round());
    let avatar = (size * 1.9).round();
    let (beside, below) = ((size * 0.45).round(), (size * 0.4).round());
    let name_font = alert_font(style.font, size, 700);
    let title_font = alert_font(style.font, size * 0.62, 600);
    let text_size = size * 0.72;
    let text_font = alert_font(style.font, text_size, 500);
    let initial_font = Font::bold(size * 0.95);
    let name = Text::new(alert.name.trim(), &name_font, style.rgb)?;
    let icon = match alert.event {
        TwitchAlertEvent::Subscription | TwitchAlertEvent::Resubscription => "⭐",
        TwitchAlertEvent::Gift => "🎁",
    };
    let title = Text::new(&format!("{icon} {}", alert.title.trim()), &title_font, style.rgb);
    let (name_w, name_h) = (name.width().ceil(), name.height());
    let (title_w, title_h) = title.as_ref().map_or((0.0, 0.0), |t| (t.width().ceil(), t.height()));
    let header_h = avatar.max(name_h + title_h);
    let header_w = avatar + beside + name_w.max(title_w);
    let (text, emotes) = if style.message { rich_text(&alert.text, &alert.emotes) } else { Default::default() };
    let inner = (max_width - pad_x * 2.0).max(size * 4.0);
    let lines = chat_lines(&text, text_size, inner, 0.0, |text| Text::new(text, &text_font, style.rgb));
    let lines_w = lines.iter().map(|line| line.width).fold(0.0, f32::max);
    let lines_h: f32 = lines.iter().map(|line| line.height).sum();
    let spacing = if lines.is_empty() { 0.0 } else { below };
    let (w, h) = ((header_w.max(lines_w) + pad_x * 2.0).ceil(), (header_h + spacing + lines_h + pad_y * 2.0).ceil());
    let alpha = style.bg_opacity.clamp(0.0, 1.0);
    let mut card = Card {
        size: (w, h),
        fills: vec![Fill::whole((w, h), style.bg_rgb, alpha, (f64::from(size) * CHAT_RADIUS) as f32)],
        ..Card::default()
    };
    let circle_top = pad_y + ((header_h - avatar) / 2.0).round();
    let circle = [pad_x, circle_top, avatar, avatar];
    card.fills.push(Fill { rect: circle, rgb: alert.color, alpha: 1.0, radius: avatar / 2.0 });
    if let Some(image) = alert.avatar.as_deref().and_then(|bytes| platform::draw::decode(bytes)) {
        card.images.push(CardImage { image, rect: circle, radius: avatar / 2.0 });
    } else if let Some(letter) = chat_initial(&alert.name).and_then(|c| Text::new(&c, &initial_font, CHAT_BACKGROUND)) {
        let (lw, lh) = (letter.width().ceil(), letter.height());
        card.texts.push((letter, pad_x + ((avatar - lw) / 2.0).round(), circle_top + ((avatar - lh) / 2.0).round()));
    }
    // Nombre y título, juntos y centrados junto al círculo.
    let left = pad_x + avatar + beside;
    let top = pad_y + ((header_h - name_h - title_h) / 2.0).round();
    card.texts.push((name, left, top));
    if let Some(title) = title {
        card.texts.push((title, left, top + name_h));
    }
    card.add_lines(lines, emotes, pad_x, pad_y + header_h + spacing);
    Some(card)
}
