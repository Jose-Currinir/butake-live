# Probar Butake Live en Windows

Guía para la primera prueba en un Windows real. Ve en orden: cada bloque usa lo que probó el anterior. Apunta lo que falle con su número (por ejemplo «4.3 la cámara sale negra») y adjunta el registro.

**El registro** está en `%LOCALAPPDATA%\ButakeLive\Logs\butake-live.log`. Pega esa ruta en la barra del Explorador para abrir la carpeta. Si algo falla, el registro casi siempre dice por qué.

## 0. Conseguir la app

Elige una opción:

- **Instalador del CI** (lo más fácil): en GitHub, pestaña *Actions* → flujo *Windows* → la última ejecución en verde → artefacto `butake-live-windows`. Dentro está `ButakeLive-X.Y.Z-windows-x64-setup.exe`.
- **Compilarla tú**: sigue «Compilar en Windows» en [WINDOWS.md](WINDOWS.md) y luego `scripts\package-windows.ps1`.

Para iniciar sesión con Twitch y YouTube, la compilación necesita las credenciales de `.env.local` (ver el README). Un instalador del CI sin ellas abre igual, pero no puede iniciar sesión.

## 0b. Prueba rápida sin interfaz (opcional, 1 minuto)

En PowerShell, en la carpeta de instalación (`%LOCALAPPDATA%\Programs\Butake Live`):

```powershell
.\butake-live.exe --selftest --secs 10 --snapshot $env:TEMP\butake.png
```

**Esperado**: escribe en la consola los fps, el codificador usado y la ruta de un MP4 de prueba, deja una imagen en `%TEMP%\butake.png` y termina con código 0. Si falla aquí, adjunta la salida y el registro: es lo más útil para arreglarlo.

## 1. Instalar y abrir

1. Ejecuta el instalador. SmartScreen avisará porque no va firmado: «Más información» → «Ejecutar de todas formas». **Esperado**: no pide permisos de administrador, no pregunta el idioma (usa el de Windows), está en español y no obliga a aceptar la licencia.
2. Abre Butake Live desde el menú Inicio. **Esperado**: ventana con el icono naranja, sin ventana de consola.
3. Pulsa «Butake Live» arriba a la izquierda → Acerca de. **Esperado**: «Based on Midulive by midudev» con el enlace. En el mismo menú, «Buscar actualizaciones…» responde.
4. Cierra y vuelve a abrir. **Esperado**: conserva el tamaño de la ventana y los ajustes.
5. Con la app abierta, ábrela otra vez desde el menú Inicio. **Esperado**: no se abre una segunda; la que ya estaba pasa al frente (también si estaba minimizada). En la barra de tareas y en Alt+Tab se llama «Butake Live».
6. Acerca de → «Mostrar el registro en el Explorador». **Esperado**: se abre el Explorador con `butake-live.log` seleccionado. Es el archivo que hay que adjuntar si algo falla.

## 2. Audio

1. Ajustes → Audio: elige tu micrófono y activa «Audio del sistema». Habla. **Esperado**: el vúmetro del micrófono se mueve.
2. Pon un vídeo de YouTube en el navegador. **Esperado**: se mueve el vúmetro de «Audio del sistema».
3. Silencia y cambia el volumen de cada uno. **Esperado**: el vúmetro responde.
4. Desenchufa y vuelve a enchufar un micrófono USB (si tienes uno). **Esperado**: mientras está desenchufado, Ajustes sigue mostrando su nombre; al enchufarlo, en unos segundos vuelve a captar.
5. Cambia el dispositivo predeterminado en Configuración de Windows → Sonido, sin emitir. **Esperado**: la app lo sigue.

## 3. Pantallas, ventanas y escenas

1. Añade una fuente «Captura de pantalla». **Esperado**: el preview muestra tu pantalla, con el nombre real del monitor en la lista (por ejemplo «DELL U2723QE», no «DISPLAY1»).
2. Mueve y redimensiona la fuente en el preview. Arrastra un borde para recortarla (en las esquinas, con Alt). **Esperado**: sigue al ratón sin tirones.
3. Añade una «Captura de ventana» de, por ejemplo, el Bloc de notas. Escribe en él. **Esperado**: se ve al momento. Cierra el Bloc de notas y vuelve a abrirlo: **esperado** que la fuente se recupere sola en unos segundos. Cierra Butake Live con el Bloc de notas abierto, ciérralo también, ábrelo de nuevo y luego abre Butake Live: **esperado** que la fuente encuentre la ventana sin volver a elegirla.
4. Crea una segunda escena y cambia entre ellas con la transición (el botón «Transición al cambiar de escena», junto a las escenas) en «Fundido» y luego en «Fundido a negro». **Esperado**: el cambio se ve suave en el preview.
5. Si tienes dos monitores, prueba los dos.
6. Mantén pulsado Ctrl. **Esperado**: junto a las escenas sale «Ctrl+1», «Ctrl+2»…; Ctrl+2 cambia a la segunda escena.
7. Con un destino activo, pulsa el botón del globo de la barra superior. **Esperado**: se abren sus páginas (por ejemplo el panel de Twitch) en tu navegador predeterminado.

## 4. Cámara, imagen, vídeo y textos

1. Añade tu cámara. **Esperado**: imagen en movimiento y con los colores bien (ni azulada ni al revés). En el registro, la línea de la cámara dice un formato cercano a la altura del lienzo (por ejemplo 1280×720 a 30 fps con un lienzo de 720p), no siempre el máximo.
1b. Minimiza la app 40 segundos sin emitir. **Esperado**: la luz de la cámara se apaga a los ~30 s y vuelve a encenderse (con imagen) al restaurar la ventana.
2. Dale forma de círculo y borde. **Esperado**: se ve recortada y con borde.
3. Añade una imagen PNG con transparencia. **Esperado**: los bordes transparentes no salen negros.
4. Añade un vídeo `.mp4` con sonido. **Esperado**: se reproduce en bucle, suena (vúmetro), y al silenciarlo deja de sonar. Desactiva el bucle: **esperado** que se quede en el último fotograma.
5. Añade un texto con un emoji (🔥). **Esperado**: el emoji sale en color. Edita el texto letra a letra. **Esperado**: no parpadea ni desaparece mientras escribes.
6. Añade una cuenta atrás de 1 minuto. **Esperado**: los números no «bailan» al cambiar.
7. Activa la sombra en alguna fuente. **Esperado**: sombra suave debajo.
8. Añade un vídeo grabado con el móvil en vertical. **Esperado**: sale derecho (no tumbado) y con la proporción vertical. Un vídeo 1080p grabado con otra app no muestra una franja verde o negra abajo.
9. Con un vídeo en bucle, minimiza la app un minuto y vuelve. **Esperado**: el vídeo sigue por donde iba (no empezó de nuevo) y su sonido no se cortó.

## 4b. Páginas web

1. Añade una fuente «Navegador (web)» con `https://example.com`. **Esperado**: la página se ve en unos segundos. Si no carga ninguna página, el registro dice «WebView2 no está disponible»: instala el «Runtime de WebView2» de Microsoft y prueba de nuevo.
2. Pon una página con fondo transparente (por ejemplo una alerta de Streamlabs o StreamElements, o un archivo local con `body { background: transparent }` escrito como `C:\ruta\alerta.html`). **Esperado**: se ve la escena detrás, sin un fondo blanco ni negro.
3. Cambia el CSS de la fuente (por ejemplo `body { zoom: 2 }`) y pulsa Intro. **Esperado**: la página se recarga con el cambio.
4. Pon una alerta con sonido con «Audio del sistema» activado. **Esperado**: se oye y el vúmetro del sistema se mueve.
5. Abre el Administrador de tareas → Detalles y cierra a la fuerza los procesos `msedgewebview2.exe`. **Esperado**: la página vuelve sola en unos segundos.

## 5. Chat y alertas (con la cuenta de Twitch)

1. Inicia sesión con Twitch y abre el panel de chat. Escribe en tu chat desde el navegador. **Esperado**: los mensajes llegan, con emotes.
2. Añade la fuente «Chat». **Esperado**: los mensajes aparecen en pantalla y se apilan.
3. Elige un mensaje en el panel para destacarlo. **Esperado**: entra con una animación, con el nombre en su color.
4. Añade «Alertas de Twitch» y pulsa «Probar alerta». **Esperado**: la alerta se ve en el preview.

## 6. Grabar

1. Ajustes → Grabación: elige una carpeta. Pulsa «Grabar» durante 30 segundos con pantalla, cámara y micrófono.
2. Abre el MP4 con la app Fotos o VLC. **Esperado**: imagen fluida, audio sincronizado con la imagen (aplaude delante de la cámara), duración correcta.
3. Al final de la grabación, haz algo visible justo antes de pararla (por ejemplo, levanta la mano y pulsa «Detener» enseguida). **Esperado**: el gesto sale en el MP4, y la interfaz no se congela al pulsar «Detener».
4. Busca en el registro la línea «Codificador H.264: …» y apunta qué codificador usó (NVIDIA, AMD, Intel o el de Microsoft por software).
5. Ajustes → Grabación → Códec «HEVC». Graba 20 segundos. **Esperado**: el registro dice «Codificador HEVC: …» (o «Sin codificador HEVC… se codifica en H.264» en tarjetas antiguas) y el MP4 se abre en VLC. La app Fotos solo lo abre si tienes las «Extensiones de vídeo HEVC».
6. Ajustes → Grabación → Calidad «Alta» (con calidad propia). Graba con texto pequeño en pantalla. **Esperado**: el texto se ve nítido; el registro no avisa de errores del codificador.

## 7. Emitir

1. Añade un destino de prueba: lo más sencillo es Twitch con el modo de prueba de banda (`?bandwidthtest=true` al final de la clave) o un destino «No listado» de YouTube.
2. Emite 5 minutos. **Esperado**: el panel de estadísticas muestra bitrate estable y sin fotogramas perdidos; la emisión se ve en la web de la plataforma.
3. Durante la emisión, cambia de escena varias veces. **Esperado**: sin cortes ni pantallazo negro.
4. Prueba la alerta de Twitch con «Probar alerta» mientras emites. **Esperado**: sale solo en el preview (las pruebas no van a la emisión).
5. Si puedes, limita la red (por ejemplo, descargando algo grande a la vez). **Esperado**: el registro dice «Bitrate dinámico: X → Y kbps» y la emisión no se corta.
6. Emite a dos destinos a la vez (por ejemplo Twitch y YouTube). **Esperado**: los dos funcionan.
7. Si tienes lienzo vertical, emite el vertical a un destino. **Esperado**: sale el vertical. Cierra y abre la app con el vertical activado: **esperado** que sus fuentes se vean desde el principio.
8. Ajustes → Salida → codificador «Media Foundation HEVC» y emite a YouTube. **Esperado**: YouTube recibe la emisión (en «Estadísticas para nerds», códec `hev1`/`hvc1`).
9. Durante una emisión de 30 fps, cambia el lienzo a 60 fps sin emitir y vuelve a emitir. **Esperado**: las pantallas y la cámara dan 60 fps de verdad (los fps del panel de rendimiento).

## 7b. Twitch Enhanced Broadcasting

1. Ajustes → Emisión → destino de Twitch: activa «Enhanced Broadcasting» y «Modo prueba». Emite 3 minutos. **Esperado**: el ajuste dice «Activo» con las calidades (por ejemplo «1080p60 · 720p60 · 480p30»); en el panel de GPU sale un codificador «Twitch 1280×720…» por calidad. Si dice «No disponible (…)», apunta el motivo: Twitch emite igual de forma normal.
2. En el panel de Twitch (Inspector de emisión, `inspector.twitch.tv`), mira la emisión de prueba. **Esperado**: varias pistas de vídeo, sin errores de keyframes.
3. Busca en el registro «Twitch Enhanced Broadcasting:» y «Codificador H.264: …» (uno por calidad) y adjúntalo.
4. Con el lienzo vertical activado, activa «Dual Format» y repite. **Esperado**: Twitch recibe también el vertical.
5. Durante la emisión, desconecta la red 1 minuto y vuelve a conectarla. **Esperado**: Twitch vuelve solo (en el registro, «se vuelve a pedir la configuración a Twitch»).

## 8. Ratón, rendimiento y sistema

1. Ajustes → General → Botones del ratón: asigna el botón «atrás» del ratón a una escena. **Esperado**: funciona con la app en segundo plano y ese botón deja de ir «atrás» en el navegador mientras está asignado.
2. Abre el panel de rendimiento. **Esperado**: muestra el uso de GPU (parecido al del Administrador de tareas), CPU, núcleos y la versión de Windows («Windows 11 Pro 24H2 (26100.xxxx)» o similar). En el panel de GPU, «Composición» dice «Direct3D 11 · » y el nombre de tu tarjeta, y la codificación dice «Media Foundation H.264».
3. Con un monitor de 60 Hz, pon el vídeo a 30 fps y captura una pantalla con algo en movimiento (un vídeo de YouTube). Graba 20 segundos. **Esperado**: movimiento parejo, sin saltitos irregulares.
4. Con 1080p a 60 fps emitiendo, mira el Administrador de tareas. Apunta CPU y GPU de Butake Live.
5. En el panel de rendimiento, mira los fps y los fotogramas retrasados. **Esperado**: fps cerca de 60 y retrasados en 0 o casi. Si tu monitor es de 120 o 144 Hz, captura esa pantalla y confirma que siguen cerca de 60.
6. Con una escena quieta (solo una imagen y un texto) y sin emitir, mira el uso de GPU. **Esperado**: muy bajo, porque no se vuelve a dibujar lo que no cambia.
6b. Captura una pantalla 4K (o con texto pequeño) en un lienzo de 720p. **Esperado**: el texto se ve suave, sin escalones ni brillos al moverse. Si en el registro aparece «Sombreador con muestreo de área no disponible», apúntalo.
6c. Si tu portátil tiene dos tarjetas gráficas: Ajustes → Vídeo → «Tarjeta gráfica», elige la dedicada y reabre la app. **Esperado**: el panel de GPU dice esa tarjeta en «Composición» y la codificación usa su codificador.
6d. Activa el «Ahorro de batería» de Windows. **Esperado**: el panel de GPU lo avisa.
6e. Con «Preview ahorrador» activado y el vídeo a 60 fps, emite o graba con una cámara en la escena. **Esperado**: el preview sigue moviéndose (a 30 fps), no se queda congelado.
6f. Con la cámara en una escena, desconéctala por USB y vuelve a conectarla. **Esperado**: la imagen vuelve sola en unos segundos; en el registro no aparecen errores repetidos.
7. Emite o graba 15 minutos sin tocar el equipo. **Esperado**: Windows no se suspende ni apaga la pantalla mientras tanto; al parar, vuelve a hacerlo con normalidad.
8. Emite mientras juegas a algo exigente. **Esperado**: la emisión sigue fluida (si no, apunta los fotogramas retrasados).

## 9. Desinstalar

1. Configuración → Aplicaciones → Butake Live → Desinstalar. **Esperado**: se borra sin errores y pregunta si borrar también la configuración; responde «No». En `%LOCALAPPDATA%\ButakeLive` ya no quedan las carpetas `Logs`, `WebView2` ni `Update`.
2. Vuelve a instalar. **Esperado**: conserva tu configuración y tus escenas.
3. Desinstala otra vez respondiendo «Sí». **Esperado**: desaparece `%APPDATA%\ButakeLive` (configuración y claves).

## Qué no probar (aún no existe en Windows)

Quitar el fondo de la cámara y ocultar las notificaciones en la captura (no se ofrecen en Windows). Ver «Qué no hace todavía» en [WINDOWS.md](WINDOWS.md).
