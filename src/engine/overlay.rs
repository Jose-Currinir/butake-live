//! Lo común a macOS y Windows de los textos superpuestos (mensaje destacado,
//! chat y alertas): cómo se reparten en líneas y cómo entran y salen.

/// Reparte `text` en líneas que no superan `max` según `measure`. Las palabras
/// más largas que una línea se parten por caracteres. Busca cada corte por
/// bisección: medir texto es lo que más cuesta, y un enlace o un mensaje de spam
/// de cientos de caracteres no puede costar una medida por carácter.
pub(crate) fn wrap_lines(text: &str, max: f64, mut measure: impl FnMut(&str) -> f64) -> Vec<String> {
    // El mayor `n` de `1..=len` con el que cabe `text(n)`; 0 si no cabe ninguno.
    let mut longest = |len: usize, text: &dyn Fn(usize) -> String| {
        let (mut lo, mut hi, mut mid) = (0, len, len);
        while lo < hi {
            if measure(&text(mid)) <= max { lo = mid } else { hi = mid - 1 }
            mid = (lo + hi).div_ceil(2);
        }
        lo
    };
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut words: std::collections::VecDeque<String> = paragraph.split_whitespace().map(String::from).collect();
        while !words.is_empty() {
            let line = |n: usize| words.range(..n).map(String::as_str).collect::<Vec<_>>().join(" ");
            let fit = longest(words.len(), &line);
            if fit > 0 {
                lines.push(line(fit));
                words.drain(..fit);
                continue;
            }
            // No cabe ni una palabra: lo que quepa de ella, y el resto sigue en la siguiente línea.
            let chars: Vec<char> = words.pop_front().unwrap_or_default().chars().collect();
            let fit = longest(chars.len(), &|n| chars[..n].iter().collect()).max(1);
            lines.push(chars.iter().take(fit).collect());
            if fit < chars.len() {
                words.push_front(chars[fit..].iter().collect());
            }
        }
    }
    lines
}

/// Interpolación de quinto grado con velocidad y aceleración nulas en
/// ambos extremos. La simetría evita sobrepasar el destino por redondeo.
pub(crate) fn glide(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    let x = t.min(1. - t);
    let value = x * x * x * (10. + x * (6. * x - 15.));
    if t < 0.5 { value } else { 1. - value }
}

/// Lo que tarda en entrar el mensaje del chat.
pub(crate) const CHAT_ENTRANCE: std::time::Duration = std::time::Duration::from_millis(520);
/// Lo que tarda en irse.
pub(crate) const CHAT_EXIT: std::time::Duration = std::time::Duration::from_millis(280);
pub(crate) const CHAT_RELAY: std::time::Duration = std::time::Duration::from_millis(140);

pub(crate) struct DepartingChat {
    pub(crate) chat: std::sync::Arc<crate::config::ChatHighlight>,
    pub(crate) since: std::time::Instant,
    pub(crate) age: std::time::Duration,
    pub(crate) replaced: bool,
}

impl DepartingChat {
    pub(crate) fn pose(&self, clock: std::time::Instant) -> ChatPose {
        let elapsed = clock.saturating_duration_since(self.since);
        let t = elapsed.as_secs_f32() / CHAT_EXIT.as_secs_f32();
        // Si se interrumpe la subida, conserva su velocidad y cambia de
        // dirección gradualmente. No recupera opacidad al empezar a salir.
        let rising = ChatPose::entering(self.age + elapsed);
        let from = ChatPose::entering(self.age);
        // En el relevo ambas tarjetas avanzan hacia arriba, sin cruzarse.
        let target = if self.replaced { -0.62 } else { 0.72 };
        let fade = if self.replaced { t * 1.18 } else { t };
        ChatPose {
            drop: rising.drop + (target - rising.drop) * glide(t),
            opacity: from.opacity * (1. - glide(fade)),
        }
    }
}

/// Dónde está el mensaje del chat mientras entra o sale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChatPose {
    /// Desplazamiento vertical relativo. Cero es reposo, negativo sube al dar paso al siguiente.
    pub(crate) drop: f32,
    pub(crate) opacity: f32,
}

impl ChatPose {
    pub(crate) const RESTED: Self = Self { drop: 0.0, opacity: 1.0 };

    /// La tarjeta se vuelve legible antes de asentarse. La trayectoria
    /// tiene un frenado largo, sin rebote ni cambios de escala del texto.
    pub(crate) fn entering(elapsed: std::time::Duration) -> Self {
        let t = elapsed.as_secs_f32() / CHAT_ENTRANCE.as_secs_f32();
        if t >= 1. {
            return Self::RESTED;
        }
        Self {
            drop: (1. - t).powi(4) * (1. + 4. * t + 10. * t * t),
            opacity: glide(t * 2.6),
        }
    }
}

/// Fondo de la tarjeta del chat (y color de la inicial del autor).
pub(crate) const CHAT_BACKGROUND: u32 = 0x101116;
/// Radio de la tarjeta del chat, en proporción al tamaño de letra.
pub(crate) const CHAT_RADIUS: f64 = 0.55;

/// Inicial del autor para su círculo: la primera letra o cifra del nombre (sin
/// la @ de YouTube), en mayúscula.
pub(crate) fn chat_initial(name: &str) -> Option<String> {
    let name = name.trim();
    let first = name.chars().find(|c| c.is_alphanumeric()).or_else(|| name.chars().next())?;
    Some(first.to_uppercase().collect())
}

/// Ocupa en el texto el sitio de un emoji con imagen.
pub(crate) const EMOTE: char = '\u{FFFC}';
/// Al principio del texto, deja un hueco para lo que vaya delante.
pub(crate) const LEAD: char = '\u{FFFB}';

pub(crate) fn emote_size(size: f64) -> f64 {
    (size * 1.35).round()
}


/// Suave al empezar y al acabar (smoothstep).
pub(crate) fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
