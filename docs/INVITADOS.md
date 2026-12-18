# Estudio de invitados

La fuente **Estudio de invitados** añade a la escena una composición WebRTC con hasta cuatro personas. El anfitrión la controla desde una ventana de navegador. Cada invitado puede activar cámara y micrófono y compartir pantalla a la vez. La fuente entrega al motor una composición de hasta 1920 × 1080 a 30 fps y una entrada mono a 48 kHz.

## Primera prueba

1. En la aplicación abre **Fuentes → + → Estudio de invitados**. El panel se abre en el navegador predeterminado. Para las pruebas usamos Chrome. Mantén esa pestaña abierta y visible. Puedes volver a abrirlo con las propiedades de la fuente si cierras la pestaña.
2. Pulsa **Copiar enlace**. El enlace inicial solo funciona en el mismo ordenador. Para ensayar, ábrelo en otra ventana. Comparte únicamente la invitación, nunca la URL privada de control.
3. Escribe un nombre, activa los dispositivos que quieras y pulsa **Entrar en la sala de espera**. El navegador pedirá los permisos. Al compartir una pestaña, puedes incluir su audio si el navegador ofrece la opción.
4. En el panel, comprueba la miniatura y pulsa **Pasar a escena**. La imagen y el audio entran en la mezcla al pasar a escena. Si ya estás emitiendo o grabando esa escena, se verán y oirán de inmediato. El estudio no arranca la emisión por su cuenta.
5. Prueba el volumen individual, **Silenciar**, **Sacar de escena** y **Expulsar**. Sacar de escena devuelve a la sala de espera. Expulsar también invalida la invitación anterior. Para invalidar un enlace sin desconectar a nadie usa **Renovar enlace**.

Al compartir pantalla, el estudio coloca las cámaras a la derecha. Sin pantalla compartida, usa una cuadrícula. Puedes mover y redimensionar la fuente como cualquier otra captura.

## Rendimiento y recuperación

El selector bajo la escena controla el vídeo de los invitados. La resolución y los fps de la emisión se configuran aparte en la aplicación. Por ejemplo, se puede combinar una cuadrícula a 30 fps con un vídeo a 60 fps en un directo a 1080p60.

| Modo | Composición | Uso |
| --- | --- | --- |
| Automática | Empieza a 1080p30 y puede pasar a 720p24 o 540p15 | Ajusta el trabajo según lo que tarda en llegar la imagen al motor y los retrasos del navegador |
| 1080p · 30 fps | 1920 × 1080 hasta 30 fps | Mantiene la resolución aunque el equipo tarde en procesar imágenes |
| Rendimiento | 960 × 540 hasta 15 fps | Reduce el tamaño, la cadencia y la calidad JPEG para equipos modestos |

El modo automático baja un nivel tras tres intervalos consecutivos de sobrecarga. Para volver a subir requiere margen sostenido durante 30 a 120 segundos. El panel pide a los navegadores invitados que adapten también los envíos de cámara y los fps de pantalla. El navegador puede limitar esos ajustes. Con cuatro cámaras cada cuadrante ocupa aproximadamente 960 × 540 en la composición de 1080p.

**WebGL 2** indica que el panel usa texturas y sombreadores para componer vídeo. Si la inicialización falla o se pierde el contexto gráfico, el panel cambia a **Canvas** y conserva la conexión. La aplicación decodifica el JPEG en CPU, fuera del hilo de señalización.

El indicador junto a la escena cuenta los fotogramas que la aplicación confirma por segundo. Con la escena vacía se detiene el envío. Si solo quedan nombres sin cámara ni pantalla, el panel conserva la última composición y muestra **Estático**. El invitado puede comprobar su cámara en una miniatura mientras comparte pantalla.

El panel usa el reloj de audio para actualizar la escena y tiene un temporizador de respaldo. El navegador o el sistema pueden suspender una pestaña oculta. El trayecto local entre el panel y la aplicación usa JPEG con calidad entre 0,82 y 0,91 y un solo fotograma pendiente. La compresión tiene pérdida. Un Web Worker recibe los bloques PCM de 20 ms directamente del procesador de audio para evitar que las pausas de la interfaz interrumpan su envío.

Ante un corte de WebRTC, el invitado intenta renovar la conexión hasta dos veces mientras siga abierta la señalización. Si el anfitrión detecta un fallo definitivo, devuelve al invitado a la sala de espera. Tras recuperar la conexión hay que darle paso otra vez. Si se cierra la sesión, hace falta abrir una invitación vigente.

## Audio y retorno

- **Escuchar invitados** habilita la escucha local. Usa auriculares. Evita que la captura del sistema vuelva a incluir el sonido del navegador.
- **Hablar con invitados** activa el micrófono del navegador para el retorno. Sigue usando el micrófono de la aplicación para el directo.
- Las personas en escena oyen a las demás y el retorno del anfitrión. La mezcla de retorno excluye su propio sonido.
- Una sala vacía deja visible la escena que hay debajo. **Cerrar sala** desconecta a todos. Ocultar o quitar la última fuente visible también cierra la sala, al igual que cambiar a una escena sin esa fuente una vez finalizada la transición.

## Invitación por Internet en pruebas

Instala [cloudflared](https://developers.cloudflare.com/tunnel/get-started/quick-tunnels/) y comprueba que su ejecutable esté en el PATH de la aplicación. En macOS se buscan también las rutas habituales de Homebrew y en ambos sistemas la carpeta personal `.local/bin`.

Pulsa **Invitar por Internet** y confirma la apertura del túnel de prueba de Cloudflare. Espera a que aparezca la dirección HTTPS antes de copiar el enlace. La página y la señalización pasan por el túnel. El navegador intercambia audio y vídeo por WebRTC y puede revelar la IP de cada extremo al otro. La comunicación remota usa STUN de Cloudflare. No hay retransmisión TURN, de modo que algunas redes restrictivas impedirán conectar. El túnel se solicita solo desde el panel de control y se cierra al finalizar la sesión.

Las invitaciones se generan en memoria. Quien tenga el enlace puede solicitar entrada mientras siga vigente. Al cerrar la sesión caducan las invitaciones de esa sala. Mantén visible la ventana del anfitrión porque el navegador puede limitar la frecuencia de las pestañas ocultas.

## Prueba de extremo a extremo

Requiere Node.js 20 o posterior, Chrome, FFmpeg y la compilación de desarrollo. Desde la raíz en macOS

```sh
cargo build --locked
npm install --prefix target/studio-test playwright-core@1.66.1
NODE_PATH="$PWD/target/studio-test/node_modules" node scripts/test-guest-studio.cjs
```

En PowerShell

```powershell
cargo build --locked
npm install --prefix target/studio-test playwright-core@1.66.1
$env:NODE_PATH = "$PWD/target/studio-test/node_modules"
node scripts/test-guest-studio.cjs
```

La prueba usa dos invitados con medios sintéticos. Define la variable de entorno `STUDIO_FOUR=1` para probar cuatro. El ensayo simula un fallo de conexión, comprueba la renegociación WebRTC y mide los bytes de vídeo entre el navegador y la aplicación. También revisa el ancho de la interfaz a 375 píxeles. Comprueba la sala de espera, admisión, pantalla, silenciamiento, expulsión, renovación, cierre y el contenido de la grabación con FFmpeg. No necesita conectarse a una plataforma ni abrir un túnel. Las variables `STUDIO_APP` y `FFMPEG` permiten elegir otros ejecutables.


## Prueba de estrés con cuatro invitados y un vídeo

Ejecuta primero los pasos de instalación anteriores. Cierra otras pruebas de rendimiento y deja varios GB libres para el MP4 temporal. El ensayo requiere FFmpeg con libx264 y usa Chrome con cuatro cámaras sintéticas a 30 fps y un tono de audio. El programa reproduce además un vídeo independiente en bucle de 1920 × 1080 a 60 fps y graba H.264 con la vista previa activa. El periodo medido empieza cuando las cuatro cámaras ya están en escena. La preparación y el cierre añaden algo de tiempo.

En macOS

```sh
node --test scripts/test-guest-quality.cjs
STUDIO_STRESS_SECONDS=1800 NODE_PATH="$PWD/target/studio-test/node_modules" caffeinate -i node scripts/test-guest-studio.cjs
```

En Windows con PowerShell

```powershell
node --test scripts/test-guest-quality.cjs
$env:NODE_PATH = "$PWD/target/studio-test/node_modules"
$env:STUDIO_STRESS_SECONDS = "1800"
node scripts/test-guest-studio.cjs
Remove-Item Env:STUDIO_STRESS_SECONDS
```

Los resultados se escriben en `target/guest-stress` o en la carpeta indicada con `STUDIO_REPORT`. El ensayo comprueba que las cámaras, el vídeo y la codificación avanzan, que solo queda un fotograma pendiente y que las cinco fuentes aparecen en tres momentos del MP4. Tras verificarlo elimina la grabación de prueba.

- `guests.jsonl` registra los contadores de WebRTC, el modo gráfico y la resolución cada cinco segundos.
- `engine.json` contiene las muestras de la aplicación y los tiempos de renderizado de toda la sesión.
- `summary.json` resume el rendimiento. La CPU y la memoria corresponden a la aplicación. Chrome se ejecuta aparte. La utilización de GPU, cuando está disponible, corresponde al sistema. El intervalo máximo entre envíos PCM mide el ritmo de entrega del navegador. `audioGapsMs` indica los silencios de al menos 40 ms detectados por FFmpeg bajo −35 dB en el tono grabado durante el periodo de medición.

Los resultados de una grabación local con medios sintéticos no miden una conexión a Internet. Repite la prueba en el PC de emisión para evaluar su GPU, su codificador y su carga habitual.

En el flujo manual **Windows** de GitHub Actions, activa la opción de grabar cuatro invitados y un vídeo durante 30 minutos, sin especificar paquetes de comparación. Los informes quedan en el artefacto `windows-guest-stress`. La máquina virtual puede ejecutar el compositor y el codificador por software.
