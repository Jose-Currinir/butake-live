<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Icono de Butake Live">
</p>

<h1 align="center">Butake Live</h1>

<p align="center">
  <b>Emite en todas partes a la vez. Nativo, en Rust, para macOS y (en camino) Windows.</b><br>
  Fork de <a href="https://github.com/midudev/midulive">Midulive</a>, de midudev.
</p>

> **Based on Midulive by midudev (https://github.com/midudev/midulive)**

## Qué es

Butake Live es un fork de Midulive, una alternativa nativa a OBS escrita en Rust: varias plataformas a la vez (YouTube, Twitch, Kick, TikTok, Instagram, X, Facebook o cualquier RTMP), lienzo horizontal y vertical a la vez, chat de Twitch y YouTube integrado, grabación MP4 y ajuste del bitrate a la conexión.

El objetivo del fork es **llevarlo a Windows** sin perder lo que funciona en macOS.

## Estado

| | macOS | Windows |
| --- | --- | --- |
| Compila | ✅ | ✅ (comprobado de forma cruzada; falta probarlo en un Windows real) |
| Interfaz, escenas y ajustes | ✅ | ✅ |
| Cuentas de Twitch/YouTube y chat | ✅ | ✅ (por probar en Windows) |
| Micrófono, audio del sistema y vúmetros | ✅ | ✅ (WASAPI; por probar en Windows) |
| Codificador de audio | ✅ (AudioToolbox) | ✅ (Media Foundation; por probar) |
| Captura de pantalla, ventana y cámara | ✅ | ✅ (Graphics.Capture y Media Foundation; por probar, aún no se ve sin compositor) |
| Compositor y preview | ✅ (Metal) | 🟡 (Direct3D 11: pantallas, ventanas, cámaras y colores; por probar) |
| Codificador de vídeo | ✅ (VideoToolbox) | ✅ (Media Foundation H.264, GPU o software; por probar) |
| Emitir y grabar | ✅ | ✅ (RTMP multidestino y MP4; por probar) |

En Windows ya se puede emitir y grabar, pero todavía no se ha probado en un equipo real; faltan algunas fuentes (imágenes, textos, vídeos, páginas web) y Twitch Enhanced Broadcasting. El plan, paso a paso, está en [docs/WINDOWS.md](docs/WINDOWS.md).

## Compilar

### macOS

```sh
cargo run --release
```

Requiere macOS 14 o posterior con Apple Silicon. Más detalles en [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

### Windows

Requisitos: [Rust](https://rustup.rs) con la toolchain `x86_64-pc-windows-msvc` y Visual Studio 2022 Build Tools con «Desarrollo para el escritorio con C++» (MSVC y Windows SDK).

```powershell
cargo run --release
```

Más detalles en [docs/WINDOWS.md](docs/WINDOWS.md).

### Credenciales de Twitch y YouTube

Iniciar sesión con Twitch o YouTube necesita apps OAuth propias. Ponlas en `.env.local` (git lo ignora):

```sh
BUTAKE_LIVE_TWITCH_CLIENT_ID=...
BUTAKE_LIVE_YOUTUBE_CLIENT_ID=...
BUTAKE_LIVE_YOUTUBE_CLIENT_SECRET=...
```

Para las actualizaciones automáticas (solo macOS por ahora) hay que fijar al compilar `BUTAKE_LIVE_REPO` (`owner/repo` de GitHub donde publicas las versiones) y `BUTAKE_LIVE_TEAM_ID` (equipo de Apple que las firma). Sin esos dos datos la app no busca actualizaciones, así que nunca instala versiones de otro proyecto.

## Cambios respecto a Midulive

Fork de Midulive 0.4.0 (commit `577a8e7`, 14-12-2026), modificado desde el 15-12-2026:

- Nombre, icono e identificador propios (`cl.butake.live`), como exigen [NOTICE.md](NOTICE.md) y [TRADEMARKS.md](TRADEMARKS.md).
- La ventana «Acerca de» muestra la atribución a Midulive.
- El actualizador queda desactivado si no se configura (antes apuntaba a las versiones y al certificado de midudev).
- `crates/platform` es ahora la frontera entre sistemas: mismos módulos en macOS y Windows.
- El motor separa lo común (RTMP, FLV, MP4, mezcla de audio, Enhanced Broadcasting, estadísticas) de lo propio de cada sistema.
- En Windows: micrófono y audio del sistema con WASAPI y AAC con Media Foundation; pantallas y ventanas con Windows.Graphics.Capture y cámaras con Media Foundation, sobre un dispositivo Direct3D 11 compartido; compositor Direct3D 11 con preview; codificador H.264 de Media Foundation y emisión y grabación con los módulos comunes; atajos con Ctrl, registros en `%LOCALAPPDATA%\ButakeLive\Logs`, icono y datos de versión en el `.exe`, sin ventana de consola en release.

## Licencia

Software libre bajo la [GNU GPL v3](LICENSE), con los [términos adicionales](NOTICE.md) del proyecto original:

- **Atribución**: todo trabajo basado en Midulive tiene que decir *"Based on Midulive by midudev"* en su ventana «Acerca de».
- **Nombre e icono**: los forks usan nombre e icono propios. Ver [TRADEMARKS.md](TRADEMARKS.md).

Copyright © 2026 Miguel Ángel Durán (midudev) por el código original. Las licencias de terceros están en [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). Los logos de las plataformas son marcas de sus dueños.

## Gracias

A midudev por Midulive, y a [OBS Studio](https://obsproject.com) por más de una década haciendo libre la emisión en directo.
