# Instrucciones para agentes de IA

Lo leen Codex, Antigravity, Claude y otros agentes que trabajen en este repositorio.

## Si te piden instalar Butake Live o conectar plataformas

Sigue [docs/AGENTE-INSTALAR-Y-CONECTAR.md](docs/AGENTE-INSTALAR-Y-CONECTAR.md). Empieza por las reglas (sección 0) y las preguntas iniciales (sección 1). Cubre:

- la instalación en Windows (descarga, verificación SHA-256, instalación silenciosa y prueba);
- la conexión de YouTube, Twitch, Kick, Instagram, TikTok, Facebook, X y RTMP;
- la configuración por archivo y la comprobación final;
- la rutina de cada directo y qué hacer si una web cambia.

Las contraseñas, los códigos 2FA y las autorizaciones OAuth las hace siempre la persona.

## Si te piden cambiar el código

- Rust 2024. El crate de la app tiene `#![forbid(unsafe_code)]`: todo el código nativo (FFI) va en `crates/platform`.
- Antes de entregar, deben pasar `cargo check --all-targets` y `cargo test`. Lo propio de Windows está en [docs/WINDOWS.md](docs/WINDOWS.md) y lo general en [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).
- No subas secretos. Los Client ID y secretos de desarrollo van en `.env.local`, que git ignora.
- No uses el nombre ni el icono de Midulive (ver `TRADEMARKS.md`).
