//! Tarjetas en Windows: textos, cuenta atrás, mensaje destacado del chat y
//! alertas, dibujados en la CPU con Direct2D y DirectWrite
//! (`platform::draw`) y subidos como textura. Es la misma maquetación que en
//! macOS (`engine/compositor.rs`), con el origen arriba a la izquierda.

use crate::config::{ChatHighlight, ChatOverlayStyle, Countdown, CountdownFont, CountdownStyle, CountdownWeight};
use crate::engine::overlay::{CHAT_BACKGROUND, CHAT_RADIUS, EMOTE, LEAD, chat_initial, emote_size, wrap_lines};
use platform::cv::{Format, PixelBuffer};
use platform::draw::{Bitmap, Canvas, Family, Font, TextLayout};

/// Un texto maquetado y su color.
pub(super) struct Text {
    layout: TextLayout,
    rgb: u32,
}

impl Text {
    pub(super) fn new(text: &str, font: &Font, rgb: u32) -> Option<Self> {
        Some(Self { layout: platform::draw::layout(text, font)?, rgb })
    }

    pub(super) fn width(&self) -> f32 {
        self.layout.width
    }

    pub(super) fn height(&self) -> f32 {
        self.layout.height.ceil()
    }
}

/// Rectángulo redondeado relleno.
pub(super) struct Fill {
    pub rect: [f32; 4],
    pub rgb: u32,
    pub alpha: f32,
    pub radius: f32,
}

impl Fill {
    /// Ocupa toda la tarjeta (el fondo).
    pub(super) fn whole((w, h): (f32, f32), rgb: u32, alpha: f32, radius: f32) -> Self {
        Self { rect: [0.0, 0.0, w, h], rgb, alpha, radius }
    }
}

pub(super) struct CardImage {
    pub image: Bitmap,
    pub rect: [f32; 4],
    pub radius: f32,
}

impl CardImage {
    /// `image` entera y centrada en `area`, sin deformarla.
    pub(super) fn contained(image: Bitmap, [x, y, w, h]: [f32; 4]) -> Self {
        let (iw, ih) = (image.width.max(1) as f32, image.height.max(1) as f32);
        let scale = (w / iw).min(h / ih);
        let (dw, dh) = (iw * scale, ih * scale);
        Self { image, rect: [x + (w - dw) / 2.0, y + (h - dh) / 2.0, dw, dh], radius: 0.0 }
    }
}

/// Imagen hecha de rectángulos redondeados (el primero, el fondo), imágenes y
/// textos encima, con el origen arriba a la izquierda.
#[derive(Default)]
pub(super) struct Card {
    pub size: (f32, f32),
    pub fills: Vec<Fill>,
    pub images: Vec<CardImage>,
    /// Cada texto con la esquina superior izquierda de su caja.
    pub texts: Vec<(Text, f32, f32)>,
    /// Desenfoque de la sombra de imágenes y textos (0 = sin sombra).
    pub shadow: f32,
}

impl Card {
    /// Un texto suelto, del tamaño de su caja.
    pub(super) fn text(text: Text) -> Self {
        let size = (text.width().ceil(), text.height());
        Self { size, texts: vec![(text, 0.0, 0.0)], ..Self::default() }
    }

    pub(super) fn pixel_size(&self) -> (f32, f32) {
        (self.size.0.ceil(), self.size.1.ceil())
    }

    /// Pone las líneas de un mensaje, con sus emojis en orden, desde `top` hacia abajo.
    pub(super) fn add_lines(&mut self, lines: Vec<Line>, emotes: Vec<Option<Bitmap>>, left: f32, mut top: f32) {
        let mut emotes = emotes.into_iter();
        for line in lines {
            for (x, part) in line.parts {
                let height = part.as_ref().map_or(line.emote, Text::height);
                let y = top + ((line.height - height) / 2.0).round();
                match part {
                    Some(text) => self.texts.push((text, left + x, y)),
                    None => {
                        if let Some(image) = emotes.next().flatten() {
                            self.images.push(CardImage::contained(image, [left + x, y, line.emote, line.emote]));
                        }
                    }
                }
            }
            top += line.height;
        }
    }
}

fn paint_shapes(canvas: &Canvas, card: &Card) {
    for fill in &card.fills {
        let [x, y, w, h] = fill.rect;
        canvas.fill_rounded(x, y, w, h, fill.radius, fill.rgb, fill.alpha);
    }
}

fn paint_content(canvas: &Canvas, card: &Card) {
    for CardImage { image, rect: [x, y, w, h], radius } in &card.images {
        canvas.draw_image(image, *x, *y, *w, *h, *radius, 1.0);
    }
    for (text, x, y) in &card.texts {
        canvas.draw_text(&text.layout, *x, *y, text.rgb, 1.0);
    }
}

/// Desenfoque de caja horizontal y vertical sobre un canal (tres pasadas ≈ gaussiano).
fn blur_alpha(alpha: &mut [f32], w: usize, h: usize, radius: usize) {
    if radius == 0 {
        return;
    }
    let mut tmp = vec![0f32; alpha.len()];
    let pass = |src: &[f32], dst: &mut [f32], len: usize, count: usize, at: &dyn Fn(usize, usize) -> usize| {
        let norm = 1.0 / (2 * radius + 1) as f32;
        for line in 0..count {
            let mut sum = 0.0;
            for i in 0..=radius.min(len - 1) {
                sum += src[at(line, i)];
            }
            for i in 0..len {
                dst[at(line, i)] = sum * norm;
                if i + radius + 1 < len {
                    sum += src[at(line, i + radius + 1)];
                }
                if i >= radius {
                    sum -= src[at(line, i - radius)];
                }
            }
        }
    };
    for _ in 0..3 {
        pass(alpha, &mut tmp, w, h, &|row, i| row * w + i);
        pass(&tmp, alpha, h, w, &|col, i| i * w + col);
    }
}

/// `top` sobre `bottom` (premultiplicados, mismo tamaño).
fn over(bottom: &mut [u8], top: &[u8]) {
    for (b, t) in bottom.chunks_exact_mut(4).zip(top.chunks_exact(4)) {
        let inv = 255 - u32::from(t[3]);
        for i in 0..4 {
            b[i] = (u32::from(t[i]) + (u32::from(b[i]) * inv + 127) / 255).min(255) as u8;
        }
    }
}

/// Dibuja `card` en BGRA premultiplicado.
pub(super) fn rasterize_bitmap(card: &Card) -> Option<Bitmap> {
    let (w, h) = card.pixel_size();
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 || w > 16384.0 || h > 16384.0 {
        return None;
    }
    let (wu, hu) = (w as u32, h as u32);
    if card.shadow <= 0.0 {
        let canvas = Canvas::new(wu, hu)?;
        paint_shapes(&canvas, card);
        paint_content(&canvas, card);
        return canvas.finish();
    }
    // Con sombra: fondo, sombra (de imágenes y textos) y encima el contenido.
    let shapes = Canvas::new(wu, hu)?;
    paint_shapes(&shapes, card);
    let mut out = shapes.finish()?;
    let content = Canvas::new(wu, hu)?;
    paint_content(&content, card);
    let content = content.finish()?;
    let (ws, hs) = (wu as usize, hu as usize);
    let dy = (card.shadow * 0.25).round() as usize;
    let mut alpha = vec![0f32; ws * hs];
    for y in 0..hs.saturating_sub(dy) {
        for x in 0..ws {
            alpha[(y + dy) * ws + x] = f32::from(content.data[(y * ws + x) * 4 + 3]);
        }
    }
    blur_alpha(&mut alpha, ws, hs, (card.shadow / 2.0).round().max(1.0) as usize);
    let shadow: Vec<u8> =
        alpha.iter().flat_map(|a| [0, 0, 0, (a * 0.9).round().clamp(0.0, 255.0) as u8]).collect();
    over(&mut out.data, &shadow);
    over(&mut out.data, &content.data);
    Some(out)
}

/// `card` como textura.
pub(super) fn rasterize(card: &Card) -> Option<PixelBuffer> {
    let bitmap = rasterize_bitmap(card)?;
    PixelBuffer::from_pixels(bitmap.width, bitmap.height, Format::Pbgra, &bitmap.data)
}

/// Una imagen ya decodificada como textura.
pub(super) fn upload(bitmap: &Bitmap) -> Option<PixelBuffer> {
    PixelBuffer::from_pixels(bitmap.width, bitmap.height, Format::Pbgra, &bitmap.data)
}

// ---------- Texto ----------

pub(super) fn text_card(text: &str, size: f32, rgb: u32) -> Option<Card> {
    Text::new(text, &Font::bold(size.clamp(4.0, 2000.0)), rgb).map(Card::text)
}

// ---------- Cuenta atrás ----------

/// Fuente de la cuenta atrás, siempre con cifras de ancho fijo.
fn countdown_font(style: &CountdownStyle) -> Font {
    let weight = match style.weight {
        CountdownWeight::Regular => 400,
        CountdownWeight::Semibold => 600,
        CountdownWeight::Bold => 700,
        CountdownWeight::Black => 900,
    };
    let family = match style.font {
        CountdownFont::System => Family::System,
        CountdownFont::Mono => Family::Mono,
        CountdownFont::Rounded => Family::Rounded,
        CountdownFont::Serif => Family::Serif,
    };
    Font { family, size: style.size.clamp(4.0, 2000.0), weight, tabular: true }
}

/// Texto de la cuenta atrás con su caja de fondo opcional (esquinas redondeadas).
pub(super) fn countdown_card(text: &str, style: &CountdownStyle) -> Option<Card> {
    let text = Text::new(text, &countdown_font(style), style.rgb)?;
    if !style.background {
        return Some(Card::text(text));
    }
    let pad = style.bg_padding.clamp(0.0, 1000.0).round();
    let (w, h) = (text.width().ceil() + pad * 2.0, text.height() + pad * 2.0);
    let radius = style.bg_radius.max(0.0).min(w.min(h) / 2.0);
    let background = Fill::whole((w, h), style.bg_rgb, style.bg_opacity.clamp(0.0, 1.0), radius);
    Some(Card { size: (w, h), fills: vec![background], texts: vec![(text, pad, pad)], ..Card::default() })
}

/// Tamaño de la caja de una cuenta atrás: el de su texto más ancho (duración
/// completa o texto final), en píxeles de lienzo.
pub fn countdown_size(countdown: &Countdown) -> Option<(f32, f32)> {
    countdown
        .layout_texts()
        .iter()
        .filter_map(|text| countdown_card(text, &countdown.style))
        .map(|card| card.pixel_size())
        .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
}

// ---------- Mensaje del chat ----------

/// Línea de un mensaje: textos y emojis (`None`), cada uno con su x.
pub(super) struct Line {
    pub parts: Vec<(f32, Option<Text>)>,
    pub width: f32,
    pub height: f32,
    /// Lado de sus emojis.
    pub emote: f32,
}

/// El texto del mensaje con `EMOTE` en lugar de cada emoji con imagen, y esas
/// imágenes en orden. Las que no se pueden leer se quedan como texto; las que
/// aún no han llegado (sin bytes), como un hueco.
pub(super) fn rich_text(
    message: &str,
    emotes: &[(std::ops::Range<usize>, std::sync::Arc<Vec<u8>>)],
) -> (String, Vec<Option<Bitmap>>) {
    let (mut text, mut images, mut at) = (String::new(), Vec::new(), 0);
    let plain = |part: &str| part.replace([EMOTE, LEAD], "");
    for (range, bytes) in emotes {
        let (Some(before), true) = (message.get(at..range.start), message.is_char_boundary(range.end)) else { continue };
        let image = platform::draw::decode(bytes);
        if image.is_none() && !bytes.is_empty() {
            continue;
        }
        text.push_str(&plain(before));
        text.push(EMOTE);
        images.push(image);
        at = range.end;
    }
    text.push_str(&plain(message.get(at..).unwrap_or_default()));
    (text, images)
}

/// Reparte el texto de un mensaje (ver `rich_text`) en líneas de como mucho
/// `max` píxeles, con sus textos (los crea `block`, a tamaño `size`) y emojis
/// colocados. Si empieza por `LEAD`, deja ahí un hueco de ancho `lead`.
pub(super) fn chat_lines(text: &str, size: f32, max: f32, lead: f32, block: impl Fn(&str) -> Option<Text>) -> Vec<Line> {
    let (emote, space) = (emote_size(f64::from(size)) as f32, (size * 0.28).round());
    let place = |line: &str| {
        let (line, mut x) = line.strip_prefix(LEAD).map_or((line, 0.0), |rest| (rest, lead));
        let mut parts = Vec::new();
        for (i, part) in line.split(EMOTE).enumerate() {
            if i > 0 {
                parts.push((x, None));
                x += emote;
            }
            let word = part.trim();
            if part.starts_with(' ') {
                x += space;
            }
            if let Some(text) = block(word) {
                let width = text.width();
                parts.push((x, Some(text)));
                x += width;
                if part.ends_with(' ') {
                    x += space;
                }
            }
        }
        (parts, x)
    };
    wrap_lines(text, f64::from(max), |line| f64::from(place(line).1))
        .iter()
        .map(|line| {
            let (parts, width) = place(line);
            let height = parts.iter().map(|(_, part): &(f32, Option<Text>)| part.as_ref().map_or(emote, Text::height));
            Line { width: width.ceil(), height: height.fold(0.0, f32::max), parts, emote }
        })
        .filter(|line| line.width > 0.0)
        .collect()
}

/// Tarjeta del mensaje destacado: cabecera con la foto del autor (o un círculo
/// de su color con su inicial) y su nombre, y debajo el texto partido en líneas
/// de como mucho `max_width` píxeles, sobre una caja redondeada oscura.
pub(super) fn chat_card(chat: &ChatHighlight, style: &ChatOverlayStyle, max_width: f32) -> Option<Card> {
    let size = style.size.clamp(8.0, 400.0);
    let (pad_x, pad_y) = ((size * 0.7).round(), (size * 0.6).round());
    let avatar = (size * 1.2).round();
    let (beside, below) = ((size * 0.35).round(), (size * 0.35).round());
    let name_font = Font::bold(size * 0.8);
    let initial_font = Font::bold(size * 0.62);
    let text_font = Font::system(size, 500);
    let inner = (max_width - pad_x * 2.0).max(size * 4.0);
    let (background, text_color) = chat.background.map_or((CHAT_BACKGROUND, 0xFFFFFF), |rgb| (rgb, chat.color));
    let name = Text::new(chat.name.trim(), &name_font, chat.color);
    let (text, emotes) = rich_text(&chat.text, &chat.emotes);
    let lines = chat_lines(&text, size, inner, 0.0, |text| Text::new(text, &text_font, text_color));
    if name.is_none() && lines.is_empty() {
        return None;
    }
    let (header_w, header_h) =
        name.as_ref().map_or((0.0, 0.0), |name| (avatar + beside + name.width().ceil(), avatar.max(name.height())));
    let lines_w = lines.iter().map(|line| line.width).fold(0.0, f32::max);
    let lines_h: f32 = lines.iter().map(|line| line.height).sum();
    let spacing = if name.is_some() && !lines.is_empty() { below } else { 0.0 };
    let (w, h) = ((header_w.max(lines_w) + pad_x * 2.0).ceil(), (header_h + spacing + lines_h + pad_y * 2.0).ceil());
    let alpha = if chat.background.is_some() { 1.0 } else { 0.92 };
    let mut card = Card {
        size: (w, h),
        fills: vec![Fill::whole((w, h), background, alpha, (f64::from(size) * CHAT_RADIUS) as f32)],
        ..Card::default()
    };
    if let Some(name) = name {
        let circle_top = pad_y + ((header_h - avatar) / 2.0).round();
        let circle = [pad_x, circle_top, avatar, avatar];
        card.fills.push(Fill { rect: circle, rgb: chat.color, alpha: 1.0, radius: avatar / 2.0 });
        if let Some(image) = chat.avatar.as_deref().and_then(|bytes| platform::draw::decode(bytes)) {
            card.images.push(CardImage { image, rect: circle, radius: avatar / 2.0 });
        } else if let Some(letter) = chat_initial(&chat.name).and_then(|c| Text::new(&c, &initial_font, background)) {
            let (lw, lh) = (letter.width().ceil(), letter.height());
            card.texts.push((letter, pad_x + ((avatar - lw) / 2.0).round(), circle_top + ((avatar - lh) / 2.0).round()));
        }
        let nh = name.height();
        card.texts.push((name, pad_x + avatar + beside, pad_y + ((header_h - nh) / 2.0).round()));
    }
    card.add_lines(lines, emotes, pad_x, pad_y + header_h + spacing);
    Some(card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ChatOverlayStyle, CountdownStyle};

    fn opaque_pixels(bitmap: &Bitmap) -> usize {
        bitmap.data.chunks_exact(4).filter(|p| p[3] > 128).count()
    }

    #[test]
    fn text_is_measured_and_drawn() {
        let card = text_card("Hola mundo", 48.0, 0xFFFFFF).expect("DirectWrite");
        let (w, h) = card.pixel_size();
        assert!(w > 150.0 && w < 400.0 && h > 40.0 && h < 90.0, "{w}×{h}");
        let bitmap = rasterize_bitmap(&card).expect("Direct2D");
        assert_eq!((bitmap.width, bitmap.height), (w as u32, h as u32));
        assert!(opaque_pixels(&bitmap) > 500, "el texto tiene que verse");
        // Premultiplicado: ningún canal pasa de su alfa.
        assert!(bitmap.data.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
    }

    #[test]
    fn countdown_digits_have_fixed_width() {
        let style = CountdownStyle::default();
        let a = countdown_card("11:11", &style).unwrap().pixel_size();
        let b = countdown_card("00:00", &style).unwrap().pixel_size();
        assert_eq!(a, b, "cifras tabulares");
    }

    #[test]
    fn chat_card_wraps_to_width() {
        let chat = ChatHighlight {
            key: 1,
            name: "ana".into(),
            color: 0xFF8FB1,
            text: "Un mensaje bastante largo que tiene que partirse en varias líneas 🔥".into(),
            ..Default::default()
        };
        let style = ChatOverlayStyle::default();
        let narrow = chat_card(&chat, &style, 300.0).unwrap().pixel_size();
        let wide = chat_card(&chat, &style, 2000.0).unwrap().pixel_size();
        assert!(narrow.0 <= 300.0 && narrow.1 > wide.1, "{narrow:?} {wide:?}");
        let bitmap = rasterize_bitmap(&chat_card(&chat, &style, 300.0).unwrap()).unwrap();
        assert!(opaque_pixels(&bitmap) > bitmap.data.len() / 8, "la caja de fondo");
    }

    #[test]
    fn shadowed_card_keeps_its_content() {
        let mut card = text_card("Sombra", 40.0, 0xFFFFFF).unwrap();
        card.shadow = 8.0;
        card.size = (card.size.0 + 20.0, card.size.1 + 20.0);
        card.texts[0].1 = 10.0;
        card.texts[0].2 = 6.0;
        let shadowed = rasterize_bitmap(&card).unwrap();
        card.shadow = 0.0;
        let plain = rasterize_bitmap(&card).unwrap();
        let width = plain.width as usize;
        let row_has = |b: &Bitmap, y: usize| (0..width).any(|x| b.data[(y * width + x) * 4 + 3] > 0);
        // Justo bajo la última fila con texto queda sombra (negro semitransparente)
        // donde sin sombra no hay nada.
        let last = (0..plain.height as usize).rev().find(|&y| row_has(&plain, y)).expect("texto");
        assert!(last + 3 < plain.height as usize, "cabe la sombra");
        assert!(!row_has(&plain, last + 3) && row_has(&shadowed, last + 3));
        // El texto sigue encima, sin oscurecerse.
        assert!(opaque_pixels(&shadowed) >= opaque_pixels(&plain));
    }

    #[test]
    fn images_decode_from_memory() {
        let png = include_bytes!("../../../resources/platforms/twitch.png");
        let image = platform::draw::decode(png).expect("WIC");
        assert!(image.width > 0 && image.height > 0);
        assert_eq!(image.data.len(), (image.width * image.height * 4) as usize);
        assert!(platform::draw::decode(b"no es una imagen").is_none());
    }

    #[test]
    fn cards_become_textures() {
        let card = text_card("GPU", 32.0, 0xFFFFFF).unwrap();
        let texture = rasterize(&card).expect("Direct3D 11 (WARP vale)");
        assert_eq!(texture.format(), Format::Pbgra);
        let pixels = texture.read_bgra().unwrap();
        assert!(pixels.chunks_exact(4).any(|p| p[3] > 128));
    }
}
