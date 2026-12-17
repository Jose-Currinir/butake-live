# Butake Live: instalar y conectar plataformas (guía para agentes)

Esta guía es para un agente de IA (Claude, Codex, Antigravity u otro) que ayuda a una persona a dejar Butake Live instalado en Windows y conectado a YouTube, Twitch, Kick, Instagram, TikTok, Facebook y X. Está escrita para seguirla de arriba abajo. Cada paso dice qué hace el agente, qué tiene que hacer la persona y cómo comprobar que salió bien.

Versión de la app: **0.5.0**. Repositorio: <https://github.com/Jose-Currinir/butake-live>.

> **Para la persona: cómo usar esta guía**
>
> Abre tu agente (Claude, Codex, Antigravity…) y pégale este mensaje:
>
> ```text
> Ayúdame a instalar Butake Live en mi Windows y a conectarlo a mis plataformas de streaming.
> Lee y sigue esta guía al pie de la letra, empezando por las secciones 0 y 1:
> https://raw.githubusercontent.com/Jose-Currinir/butake-live/main/docs/AGENTE-INSTALAR-Y-CONECTAR.md
> Hazme primero las preguntas de la sección 1 y dime qué partes vas a hacer tú y cuáles yo.
> ```
>
> Si tu agente no puede abrir enlaces, descarga el archivo desde esa dirección y adjúntalo al chat. Para preparar un directo otro día, pégale el mismo enlace y dile: «Prepárame el directo de hoy (sección 7)».

---

## 0. Reglas para el agente

1. **Las contraseñas y los códigos de verificación los escribe siempre la persona.** El agente no inicia sesión por ella. Si una página pide contraseña, código 2FA, captcha o confirmar la identidad, el agente se detiene y le pide a la persona que lo haga en esa ventana.
2. **Autorizar una app (OAuth) y aceptar condiciones lo decide la persona.** Antes de pulsar «Autorizar», «Permitir», «Continuar» o «Acepto», el agente explica qué se concede y espera un «sí».
3. **Las claves de emisión y los secretos no salen del equipo.** No se pegan en el chat, en issues ni en ningún servicio. Tampoco se escriben en archivos del repositorio. Solo se escriben en la app o en su `config.json` (ver la sección 5).
4. **No se desactivan protecciones de Windows** (SmartScreen, antivirus, UAC). Si Windows avisa, la persona decide.
5. **Al terminar, el agente informa de qué quedó conectado, qué falta y por qué.** Si un paso falló, lo dice con el mensaje de error.

### Lo que la persona tiene que hacer sí o sí

Ningún agente puede hacer esto por ella. Conviene decírselo al principio:

| Cuándo | Qué hace la persona |
| --- | --- |
| Instalación | Aceptar el aviso de SmartScreen si aparece (el instalador aún no está firmado). |
| Cada plataforma, una sola vez | Iniciar sesión en el navegador con su cuenta (contraseña y 2FA). |
| Twitch, YouTube y Kick | Pulsar «Autorizar» la primera vez que la app se conecta. |
| Instagram y TikTok, **cada directo** | Abrir el directo en la web o la app de la plataforma. La clave cambia cada vez. |

Todo lo demás lo puede hacer el agente: crear las apps de desarrollador, copiar los Client ID, pegarlos en la app, configurar los destinos, comprobar que todo funciona y leer el registro si algo falla.

---

## 1. Antes de empezar: preguntas, modo de trabajo y registro

### 1.1 Preguntas iniciales

El agente hace estas preguntas **antes de tocar nada** y adapta el plan a las respuestas. No hace crear apps ni cuentas que la persona no va a usar.

1. ¿Ya tienes Butake Live instalada? Si es así, ¿qué versión aparece en Ajustes (abajo a la izquierda)?
2. ¿En qué plataformas quieres emitir? (YouTube, Twitch, Kick, Instagram, TikTok, Facebook, X, otra por RTMP)
3. ¿Quieres el chat de YouTube o Twitch dentro de la app? Si no, basta con pegar la clave a mano y no hace falta crear apps de desarrollador (ver la tabla de la sección 3).
4. Solo si eligió Instagram: ¿tu cuenta es profesional (de creador o de empresa)?
5. Solo si eligió TikTok: ¿ves «URL del servidor» y «Clave» en <https://livecenter.tiktok.com/producer>?
6. Solo si eligió Twitch o Kick: ¿tienes activada la verificación en dos pasos en esa plataforma?
7. ¿Vas a emitir en vertical (Instagram, TikTok o Shorts) además de en horizontal?
8. ¿Tienes ya abierta tu sesión de cada plataforma en el navegador?

Con las respuestas, el agente presenta un plan corto: qué plataformas se conectan, en qué orden y qué hará la persona en cada una. Después espera un «sí» para empezar.

**Orden recomendado:**

1. Instalar y comprobar (sección 2).
2. Plataformas con clave fija y sin app de desarrollador: Facebook, X, RTMP.
3. Twitch.
4. Kick.
5. YouTube (la más larga, por Google Cloud).
6. Instagram y TikTok, que se preparan justo antes de cada directo (sección 7).

### 1.2 Modo de trabajo según lo que puede hacer el agente

El agente mira qué herramientas tiene y elige un modo. Si tiene dudas, se lo dice a la persona.

| El agente tiene… | Modo | Cómo trabaja |
| --- | --- | --- |
| Solo chat | **Guía paso a paso** | Da **un paso cada vez**, con el texto exacto de cada botón y cada campo, y espera a que la persona diga «hecho» o mande una captura. Los comandos de PowerShell se los da para que los copie y pegue. |
| Consola o terminal en el Windows de la persona | **Comandos** | Ejecuta él mismo la instalación, la comprobación y la sección 5 (configuración por archivo). Las webs de las plataformas las sigue guiando como en el modo anterior. |
| Navegador controlable | **Navegador** | Rellena él los formularios de dev.twitch.tv, Google Cloud y Kick, y copia los Client ID. Se detiene en cada inicio de sesión y en cada «Autorizar» (reglas 1 y 2). |
| Control del escritorio (computer use) | **Completo** | Además, maneja la ventana de Butake Live: pega los datos en Ajustes y pulsa «Probar» y «Conectar». |

En todos los modos:

- Un paso cada vez. Se comprueba que ha salido bien antes de pasar al siguiente.
- Si la persona manda una captura donde se ve una clave o un secreto, el agente no lo repite en su respuesta y le recuerda que no hace falta enseñarlo (regla 3).
- Los Client ID de Twitch, Google y Kick **no son secretos** y se pueden mencionar. Los **secretos de cliente y las claves de emisión, sí**.

### 1.3 Registro de avance

Para poder retomar si la sesión se corta, el agente lleva un registro en el equipo de la persona: `%USERPROFILE%\Documents\ButakeLive-conexiones.md`. Si no puede escribir archivos, lo mantiene en el chat y se lo da a la persona al final para que lo guarde.

**El registro nunca contiene claves, secretos ni tokens.** Sí puede contener los Client ID y los nombres de las apps creadas.

Plantilla:

```markdown
# Butake Live: estado de las conexiones
Actualizado: AAAA-MM-DD

| Paso | Estado | Notas |
| --- | --- | --- |
| Instalación | pendiente / hecho | versión instalada |
| Twitch | pendiente / app creada / conectado / no se usa | nombre de la app, Client ID |
| YouTube | pendiente / proyecto creado / cliente creado / conectado / no se usa | proyecto de Google Cloud, «Prueba» o «En producción» |
| Kick | pendiente / app creada / conectado / no se usa | |
| Instagram | no se usa / cuenta profesional lista | clave nueva en cada directo |
| TikTok | no se usa / con acceso RTMP / sin acceso | clave nueva en cada directo |
| Facebook / X / RTMP | pendiente / hecho / no se usa | |
| Prueba sin público | pendiente / hecho | plataforma y resultado |

## Siguiente paso
(lo que falta, quién lo hace)
```

**Al empezar cualquier sesión**, el agente pregunta si existe este registro (o lo lee, si tiene acceso a archivos) y continúa desde el primer paso que no esté hecho. **Al terminar cada plataforma**, lo actualiza.

---

## 2. Instalar en Windows

Requisitos: Windows 10 1903 o posterior, o Windows 11, de 64 bits. No hacen falta permisos de administrador: se instala solo para el usuario actual.

### 2.1 Descargar y verificar

En PowerShell:

```powershell
$dir = "$env:USERPROFILE\Downloads\ButakeLive"
New-Item -ItemType Directory -Force $dir | Out-Null
$rel = Invoke-RestMethod https://api.github.com/repos/Jose-Currinir/butake-live/releases/latest
$exe = $rel.assets | Where-Object name -like '*windows-x64-setup.exe' | Select-Object -First 1
$sum = $rel.assets | Where-Object name -like '*windows-x64-setup.exe.sha256' | Select-Object -First 1
Invoke-WebRequest $exe.browser_download_url -OutFile "$dir\$($exe.name)"
Invoke-WebRequest $sum.browser_download_url -OutFile "$dir\$($sum.name)"
$expected = ((Get-Content "$dir\$($sum.name)" -Raw).Trim() -split '\s+')[0].ToLower()
$actual = (Get-FileHash "$dir\$($exe.name)" -Algorithm SHA256).Hash.ToLower()
if ($expected -eq $actual) { "SHA-256 correcto: $actual" } else { throw "SHA-256 no coincide: esperado $expected, obtenido $actual" }
```

Si el SHA-256 no coincide, **no se instala**: se borra la descarga y se vuelve a intentar. Si vuelve a fallar, se avisa a la persona.

Sin PowerShell, la persona puede descargar `ButakeLive-<versión>-windows-x64-setup.exe` desde <https://github.com/Jose-Currinir/butake-live/releases/latest>.

### 2.2 Instalar

Para instalar sin preguntas (crea el acceso en el menú Inicio, no en el escritorio):

```powershell
Start-Process "$dir\$($exe.name)" -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART' -Wait
```

Si aparece **«Windows protegió su PC»**, la persona pulsa «Más información → Ejecutar de todas formas». El aviso sale porque el instalador aún no lleva firma de código. Si la persona prefiere el asistente con ventanas, basta con hacer doble clic en el `.exe`.

Dónde queda cada cosa:

| Qué | Ruta |
| --- | --- |
| Programa | `%LOCALAPPDATA%\Programs\Butake Live\butake-live.exe` |
| Ajustes (escenas, destinos) | `%APPDATA%\ButakeLive\config.json` |
| Claves y tokens, cifrados con DPAPI | `%APPDATA%\ButakeLive\secrets.bin` |
| Registro | `%LOCALAPPDATA%\ButakeLive\Logs\butake-live.log` |

Para actualizar se usa el mismo instalador: la app avisa sola cuando hay una versión nueva y la instala sin perder los ajustes.

### 2.3 Comprobar la instalación

Esta prueba compone, codifica y graba unos segundos sin abrir la ventana y sin tocar los ajustes de la persona:

```powershell
$app = "$env:LOCALAPPDATA\Programs\Butake Live\butake-live.exe"
$p = Start-Process $app -ArgumentList '--selftest','--secs','5' -Wait -PassThru
"Código de salida: $($p.ExitCode)"   # 0 = bien
```

Si no sale 0, se revisan las últimas líneas del registro:

```powershell
Get-Content "$env:LOCALAPPDATA\ButakeLive\Logs\butake-live.log" -Tail 60
```

Después se abre la app normalmente (menú Inicio → Butake Live). Solo puede haber una copia abierta: si ya lo está, la segunda trae la primera al frente.

---

## 3. Cómo conecta la app con cada plataforma

| Plataforma | Cómo se obtiene la clave | Qué hace falta | ¿Chat en la app? |
| --- | --- | --- | --- |
| **YouTube** | Botón «Conectar»: la clave se rellena sola | Cliente OAuth de Google (Client ID y secreto) | Sí |
| **Twitch** | Botón «Conectar»: la clave se rellena sola | App de Twitch (Client ID) | Sí |
| **Kick** | Botón «Conectar»: la clave se rellena sola | App de Kick (Client ID y secreto) | No (Kick solo lo da por webhooks) |
| **Instagram** | Se pega a mano, **una nueva en cada directo** | Cuenta profesional | No |
| **TikTok** | Se pega a mano, **una nueva en cada directo** | Cuenta con acceso a LIVE por RTMP | No |
| **Facebook** | Se pega a mano (puede ser persistente) | Página o perfil con Live Producer | No |
| **X** | Se pega a mano | X Premium | No |
| **RTMP personalizado** | Se pega a mano | Cualquier servidor RTMP o RTMPS | No |

El instalador publicado **no trae Client ID integrados**. Por eso, para usar «Conectar» en YouTube, Twitch y Kick, primero hay que crear una app de desarrollador gratuita en cada plataforma y pegar sus datos en la app (sección 4). Se hace una sola vez.

**Atajo sin apps de desarrollador:** en YouTube, Twitch y Kick también se puede copiar la clave de emisión desde su web y pegarla a mano, como en las demás. Las claves de estas tres no cambian entre directos. Se pierde lo que da «Conectar»:
- el chat en la app (YouTube y Twitch);
- editar el título y la categoría de Twitch;
- recuperar la clave sola si se cambia.

Dónde está cada clave:
- **YouTube**: YouTube Studio → Emitir en directo → Clave de emisión.
- **Twitch**: Panel de control del creador → Configuración → Emisión.
- **Kick**: Dashboard → Settings → Stream URL & Key. Aquí se pega también la URL del servidor.

Dentro de la app hay dos sitios importantes:

- **Ajustes → Cuentas y seguridad**: aquí se pegan los Client ID y secretos. Cada cliente tiene un botón «Probar», cada cuenta un botón «Verificar sesión», y está «Quitar» para cerrar y revocar una sesión.
- **Ajustes → Emisión**: aquí están los destinos. Cada uno tiene su interruptor, su servidor y su clave, y los de YouTube, Twitch y Kick tienen el botón «Conectar». «Obtener clave» abre la página de la plataforma donde se saca la clave.

En cada campo de clave se puede pegar también la URL completa (`rtmps://servidor/app/CLAVE`): la app la separa sola en servidor y clave.

---

## 4. Conectar cada plataforma

En todas, la persona debe tener abierta su sesión en el navegador antes de empezar (regla 1).

### 4.1 Twitch

**Crear la app (una vez):**

1. Twitch exige tener activada la **verificación en dos pasos** para registrar apps. Si no lo está, la persona la activa en <https://www.twitch.tv/settings/security>.
2. Abrir <https://dev.twitch.tv/console/apps> → **Registrar tu aplicación** y rellenar:
   - **Nombre**: único en todo Twitch, por ejemplo `Butake Live <nombre del canal>`.
   - **URL de redireccionamiento de OAuth**: `http://localhost`
   - **Categoría**: `Broadcasting Suite`
   - **Tipo de cliente**: **Público**
3. Guardar, abrir **Administrar** y copiar el **Client ID**. Las apps públicas no tienen secreto, y no hace falta generar uno.

**Pegarlo en la app:** Ajustes → Cuentas y seguridad → Twitch → Client ID → **Probar**. Tiene que decir «Twitch acepta este Client ID».

**Conectar la cuenta:** Ajustes → Emisión → Twitch → **Conectar**. La app muestra un código y abre `twitch.tv/activate`. La persona comprueba que el código coincide y pulsa **Autorizar**. Se piden permisos para leer la clave, editar el título y la categoría, usar el chat y moderar.

**Comprobar:** el destino Twitch ya tiene clave, el panel lateral muestra el chat y la información del directo, y «Verificar sesión» responde bien.

**Opcional:** en el destino Twitch se pueden activar **Enhanced Broadcasting**, que envía varias calidades a la vez, y **Modo prueba**, en el que Twitch recibe la emisión pero no la publica.

### 4.2 YouTube

**Requisito previo:** el canal debe tener activadas las emisiones en directo. La persona entra en <https://www.youtube.com/features>. Si es la primera vez, YouTube pide verificar el teléfono y **puede tardar hasta 24 horas** en habilitarlas.

**Crear el cliente OAuth (una vez) en Google Cloud:**

1. Entrar en <https://console.cloud.google.com/> con la misma cuenta de Google del canal. Crear un proyecto nuevo, por ejemplo `butake-live`. Si pide aceptar condiciones, lo hace la persona (regla 2).
2. **APIs y servicios → Biblioteca** → buscar **YouTube Data API v3** → **Habilitar**.
3. **Google Auth Platform** (o **Pantalla de consentimiento de OAuth** en la consola antigua):
   - Tipo de usuario: **Externo**.
   - Nombre de la app, por ejemplo `Butake Live`, y el correo de asistencia de la persona.
   - En **Público** o **Usuarios de prueba**, añadir el correo de Google del canal.
4. **Clientes** (o **Credenciales → Crear credenciales → ID de cliente de OAuth**):
   - Tipo de aplicación: **App de escritorio**. No vale «Aplicación web».
   - Copiar el **ID de cliente** y el **secreto del cliente**. En las apps de escritorio Google no considera confidencial el secreto, pero igualmente no se comparte (regla 3).
5. **Estado de publicación:**
   - Si la app queda en **Prueba**, Google **caduca la sesión cada 7 días** y hay que volver a pulsar «Conectar».
   - Si se pulsa **Publicar app** (En producción), la sesión no caduca. Como la app no está verificada por Google, al conectar sale «Google no ha verificado esta app»; la persona pulsa «Configuración avanzada → Ir a Butake Live».
   - Para uso personal se recomienda publicarla, con el permiso de la persona.

**Pegarlo en la app:** Ajustes → Cuentas y seguridad → YouTube → Client ID y secreto → **Probar**. Tiene que decir «Google acepta este cliente OAuth».

**Conectar la cuenta:** Ajustes → Emisión → YouTube → **Conectar**. Se abre el navegador, la persona elige la cuenta del canal y pulsa **Permitir**. El navegador vuelve a `http://127.0.0.1:<puerto>` y muestra «YouTube conectado». El permiso pedido es `https://www.googleapis.com/auth/youtube`, para la clave y el chat del directo.

**Comprobar:** el destino YouTube ya tiene servidor y clave, y «Verificar sesión» responde bien. Durante el directo, el chat aparece en el panel.

**Opcional:** para emitir a la vez en horizontal y en vertical (Shorts), usar **Ajustes → Emisión → Añadir YouTube vertical**. Ese destino usa el lienzo vertical, que se activa en Ajustes → Vídeo.

### 4.3 Kick

**Crear la app (una vez):**

1. Abrir <https://kick.com/settings/developer>. Si pide activar la verificación en dos pasos, la persona la activa.
2. **Crear app** y rellenar:
   - **Nombre**: por ejemplo `Butake Live`.
   - **URL de redirección**: `http://127.0.0.1:47913/callback`, **exacta**: Kick no admite otra y la app usa siempre ese puerto.
   - **Permisos (scopes)**: leer usuario (`user:read`), leer canal (`channel:read`) y leer clave de emisión (`streamkey:read`).
3. Copiar el **Client ID** y el **Client Secret**.

**Pegarlo en la app:** Ajustes → Cuentas y seguridad → Kick → Client ID y secreto → **Probar**. Tiene que decir «Kick acepta este Client ID y su secreto».

**Conectar la cuenta:** Ajustes → Emisión → Kick → **Conectar**. Se abre el navegador, la persona pulsa **Autorizar** y el navegador vuelve a `127.0.0.1:47913`. La clave y el servidor se rellenan solos.

**Si falla con «No se pudo abrir el puerto 47913»:** otro programa lo está usando. Se puede ver cuál con `Get-NetTCPConnection -LocalPort 47913 | Select OwningProcess`, y luego se le pregunta a la persona antes de cerrarlo.

**Comprobar:** el destino Kick tiene clave y «Verificar sesión» responde bien. El chat de Kick no aparece en la app, y es lo esperado.

### 4.4 Instagram

Instagram no deja que apps de terceros obtengan la clave. Además, **da una clave nueva en cada directo**. Por eso este paso se repite antes de cada emisión.

**Requisitos:**

- La cuenta debe ser **profesional** (de creador o de empresa). Se cambia en la app de Instagram → Configuración → Tipo de cuenta y herramientas.
- La opción de emitir desde el ordenador puede no estar disponible para todas las cuentas. Si no aparece, la cuenta todavía no es elegible y no hay forma de saltárselo.

**Antes de cada directo:**

1. En <https://www.instagram.com/>, pulsar **Crear (+) → Vídeo en directo**. Poner título y público, y pulsar **Siguiente**.
2. Instagram muestra la **URL de la transmisión** y la **clave de la transmisión**.
3. En la app: Ajustes → Emisión → Instagram. Pegar la URL en «Servidor» y la clave en «Clave», y activar el destino. Si se tiene la URL completa con la clave, basta con pegarla en «Clave».
4. **Empezar a emitir en Butake Live.** Cuando Instagram reciba la señal y muestre la vista previa, pulsar **Emitir en directo** en Instagram. La pestaña de Instagram debe quedar abierta durante todo el directo.

**Detalles:**

- Instagram usa el **lienzo vertical**, que se activa en Ajustes → Vídeo, y la app se lo envía automáticamente.
- El audio va a 44,1 kHz porque Instagram lo exige; la app lo ajusta sola.
- Si se emite con una clave ya usada, la app avisa de que hay que pegar la nueva.

Con la sesión de Instagram abierta en el navegador, un agente con acceso al navegador puede hacer los pasos 1 a 3 por la persona antes de cada directo. El paso 4, salir en directo, lo confirma la persona.

### 4.5 TikTok

TikTok solo da la clave RTMP a **cuentas con acceso a LIVE por RTMP**. Los requisitos los decide TikTok, cambian según el país y suelen incluir un mínimo de seguidores y de edad de la cuenta. La clave también **cambia en cada directo**.

**Comprobar si la cuenta tiene acceso:** abrir <https://livecenter.tiktok.com/producer> (LIVE Producer) con la sesión iniciada. Si aparecen **URL del servidor** y **Clave de transmisión**, tiene acceso. Si no aparecen, no hay forma oficial de obtener la clave. **No se usan herramientas de terceros que dicen generar claves de TikTok**: van contra las normas de TikTok y pueden hacer que suspendan la cuenta.

**Antes de cada directo:**

1. En LIVE Producer, configurar el directo (título, tema) y copiar la **URL del servidor** y la **clave**.
2. En la app: Ajustes → Emisión → TikTok. Pegar el servidor y la clave, y activar el destino.
3. Empezar a emitir en Butake Live y, si LIVE Producer lo pide, pulsar **Emitir** allí.

TikTok también usa el **lienzo vertical**.

### 4.6 Facebook

En <https://www.facebook.com/live/producer>, pulsar **Software de streaming** y copiar la clave. Para no tener que cambiarla en cada directo, activar **Usar clave de transmisión persistente**. Después pegarla en Ajustes → Emisión → Facebook.

### 4.7 X

Solo para cuentas **X Premium**. En <https://x.com/i/live-studio> (Media Studio → Producer → Sources), crear una fuente **RTMP**. Copiar el servidor y la clave a Ajustes → Emisión → X.

### 4.8 RTMP personalizado

Para Restream, un servidor propio, etc. Ajustes → Emisión → **RTMP personalizado** → pegar el servidor (`rtmp://…` o `rtmps://…`) y la clave.

---

## 5. Configurar sin la interfaz (para agentes con acceso a archivos)

Si el agente no puede manejar la ventana de la app, puede escribir los datos directamente en `config.json`. Esto vale para destinos, claves, Client ID y secretos. Al abrir la app, todo lo secreto se pasa solo a `secrets.bin`, cifrado con DPAPI, y se borra de `config.json`.

**Pasos obligatorios:**

1. **La app debe estar cerrada.** Si está abierta, al cerrarse sobrescribe el archivo.

   ```powershell
   Get-Process butake-live -ErrorAction SilentlyContinue   # si sale algo, pedir a la persona que la cierre
   ```

2. **Hacer una copia** antes de tocar nada:

   ```powershell
   $cfg = "$env:APPDATA\ButakeLive\config.json"
   Copy-Item $cfg "$cfg.bak-$(Get-Date -Format yyyyMMdd-HHmmss)"
   ```

   Si `config.json` no existe, se abre y se cierra la app una vez para que lo cree.

3. Editar el JSON. Se cambian solo estos campos; el resto se deja como está.

   ```jsonc
   {
     "twitch_client":  { "id": "CLIENT_ID_DE_TWITCH" },
     "youtube_client": { "id": "CLIENT_ID.apps.googleusercontent.com", "secret": "SECRETO_DE_GOOGLE" },
     "kick_client":    { "id": "CLIENT_ID_DE_KICK", "secret": "SECRETO_DE_KICK" },
     "destinations": [
       {
         "id": 1001,                 // único: si se añade uno nuevo, un número mayor que todos los existentes
         "platform": "Instagram",    // YouTube | Twitch | Kick | Instagram | TikTok | X | Facebook | Custom
         "name": "Instagram",
         "enabled": true,
         "server": "rtmps://live-upload.instagram.com:443/rtmp",
         "key": "CLAVE_DE_EMISION",
         "canvas": "Vertical"        // "Main" (horizontal) o "Vertical"
       }
     ]
   }
   ```

   - Si un destino ya existe, se cambia su `key` (y su `server` si hace falta) **sin cambiar su `id`**.
   - Los valores de `platform` y `canvas` distinguen mayúsculas y minúsculas.

4. Comprobar que el JSON sigue siendo válido:

   ```powershell
   Get-Content $cfg -Raw | ConvertFrom-Json | Out-Null; "JSON válido"
   ```

5. Abrir la app. En el registro debe aparecer `Secretos migrados a …secrets.bin (cifrados)`, y en `config.json` las claves deben quedar vacías.

**Lo que no se puede hacer por archivo:** iniciar sesión en Twitch, YouTube o Kick. Los tokens solo se obtienen con el botón «Conectar» y la autorización de la persona. Si la app no puede leer el JSON, aparta una copia `config.json.unreadable-*` y arranca con los ajustes por defecto; en ese caso se restaura la copia del paso 2.

---

## 6. Comprobación final

El agente repasa esta lista y se la presenta a la persona:

- [ ] La app abre, y Ajustes muestra «Butake Live 0.5.0» o una versión posterior.
- [ ] En **Ajustes → Cuentas y seguridad**:
  - «Probar» da bien en cada cliente pegado (Twitch, YouTube, Kick).
  - «Verificar sesión» da bien en cada cuenta conectada.
- [ ] En **Ajustes → Emisión**, cada destino que se va a usar tiene el interruptor activado, servidor y clave.
  - El lienzo vertical está activado (Ajustes → Vídeo) si se usa Instagram, TikTok o YouTube vertical.
- [ ] Hay al menos una fuente en la escena (pantalla, cámara o ventana) y el micrófono se mueve en el mezclador.
- [ ] **Prueba sin público:**
  - Twitch con **Modo prueba** activado, o un directo de YouTube con visibilidad **Oculto**.
  - Se mantiene pulsado **Iniciar transmisión**, se espera 30 segundos y se comprueba en la plataforma que llega imagen y sonido.
- [ ] Instagram y TikTok quedan anotados como «pegar clave nueva antes de cada directo».

Si una plataforma rechaza la conexión, el registro dice por qué:

```powershell
Select-String -Path "$env:LOCALAPPDATA\ButakeLive\Logs\butake-live.log" -Pattern 'error|rechaz|denied|401|403' | Select-Object -Last 20
```

### Errores comunes

| Síntoma | Causa probable | Solución |
| --- | --- | --- |
| «Probar» de Twitch falla | Client ID mal copiado o app de tipo «Confidencial» | Volver a copiarlo, o crear la app como **Pública** |
| Google: `redirect_uri_mismatch` | El cliente no es «App de escritorio» | Crear un cliente nuevo de tipo **App de escritorio** |
| Google: `access_denied` o «app no verificada» sin opción de seguir | El correo no está en usuarios de prueba | Añadirlo en Público → Usuarios de prueba, o publicar la app |
| YouTube pide reconectar cada semana | La app de Google está en «Prueba» | Publicarla (sección 4.2, paso 5) |
| YouTube no da clave | Directos no habilitados en el canal | <https://www.youtube.com/features>; puede tardar 24 h |
| Kick: error de redirección | URL distinta de `http://127.0.0.1:47913/callback` | Corregirla en kick.com/settings/developer |
| Instagram o TikTok no reciben señal | Clave de un directo anterior | Sacar una clave nueva y pegarla |
| TikTok no muestra clave | La cuenta no tiene acceso a RTMP | No hay solución oficial; esperar a cumplir los requisitos de TikTok |
| «Clave no válida» en cualquier plataforma | Se pegó con espacios o se pegó la URL en el campo equivocado | Pegar la URL completa en «Clave»: la app la separa sola |

---

## 7. Rutina de cada directo

Cuando la persona diga algo como «prepárame el directo», el agente sigue esta lista:

1. **Lee el registro** (sección 1.3) para saber qué plataformas usa la persona.
2. **Abre Butake Live.** Si ofrece una actualización y no hay prisa, se acepta: los ajustes no se pierden.
3. **Twitch, YouTube y Kick** no necesitan nada: la clave se mantiene.
   - Si «Verificar sesión» falla, se vuelve a pulsar «Conectar».
   - YouTube con la app de Google en «Prueba» caduca cada 7 días.
4. **Instagram** (sección 4.4): crear el directo en instagram.com, copiar la URL y la clave nuevas y pegarlas en el destino. La pestaña de Instagram queda abierta.
5. **TikTok** (sección 4.5): sacar la clave nueva en LIVE Producer y pegarla.
6. **Facebook**: solo hace falta una clave nueva si no se activó la clave persistente.
7. **Revisión rápida en la app:**
   - Los destinos de hoy están activados y los que no se usan, desactivados. Debajo del botón de emitir pone «Emitirás a N destinos».
   - El lienzo vertical está activado si hay Instagram, TikTok o YouTube vertical.
   - El micrófono se mueve en el mezclador y la escena muestra lo que debe.
   - Los avisos de comprobación previa (micro en silencio, fuente en negro, destino sin clave) están resueltos.
8. **Avisar a la persona de que está todo listo.** **La persona** mantiene pulsado «Iniciar transmisión». En Instagram y TikTok pulsa además el botón de salir en directo de la plataforma cuando llegue la señal.
9. **Al terminar el directo**, en Instagram y TikTok la clave usada ya no sirve. La app avisará la próxima vez.

El agente no inicia la transmisión por su cuenta: salir en directo es público y lo decide la persona.

---

## 8. Si una web no coincide con la guía

Twitch, Google, Kick, Instagram y TikTok cambian sus páginas a menudo. Si un botón, un menú o un campo no está donde dice esta guía:

1. **Buscar el equivalente** por su función, no por el texto exacto. Por ejemplo, «Credenciales», «Clientes» o «Credentials» para el cliente OAuth de Google.
2. **Buscar la documentación oficial actual** de la plataforma, si el agente puede buscar en la web:
   - Twitch: «register app dev.twitch.tv».
   - Google: «create OAuth client ID desktop app».
   - Kick: «docs.kick.com OAuth app».
   - Instagram: «Instagram Live Producer stream key».
   - TikTok: «TikTok LIVE Producer stream key».
3. **Mantener lo que no cambia**:
   - Las direcciones de retorno exactas: `http://localhost` en Twitch y `http://127.0.0.1:47913/callback` en Kick.
   - El tipo de cliente: Público en Twitch, App de escritorio en Google.
   - Los permisos de Kick: `user:read channel:read streamkey:read`.
4. **Si no lo encuentra**, pedir a la persona una captura de la página y decidir con ella. No se inventan pasos.
5. **Si la app se comporta distinto a esta guía** (un botón con otro nombre, un error nuevo), leer el registro (sección 6). Con permiso de la persona, abrir un *issue* en <https://github.com/Jose-Currinir/butake-live/issues> con el error, sin claves ni datos personales.

---

## 9. Desinstalar o empezar de cero

- **Cerrar todas las sesiones:** Ajustes → Cuentas y seguridad → **Borrar todas las credenciales** (se pulsa dos veces). Revoca los tokens y no deja ningún secreto en el equipo.
- **Desinstalar:** Configuración de Windows → Aplicaciones → Butake Live → Desinstalar. Al final pregunta si también se borran los ajustes.

---

## 10. macOS

No hay instalador publicado para macOS: se compila desde el código fuente (ver «Compilar» en el `README.md`). Lo que dice esta guía sobre las plataformas vale igual. Solo cambian las rutas:

- Ajustes: `~/Library/Application Support/ButakeLive/config.json`
- Registro: `~/Library/Logs/ButakeLive/butake-live.log`
- Los secretos se cifran con una clave guardada en el Llavero.

Al compilar se pueden integrar los Client ID en `.env.local` para no tener que pegarlos (ver «Credenciales de Twitch, YouTube y Kick» en el `README.md`).
