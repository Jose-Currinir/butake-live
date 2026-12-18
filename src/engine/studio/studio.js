'use strict';
const $ = (id) => document.getElementById(id);
const params = new URLSearchParams(location.hash.slice(1));
const director = params.has('host');
const key = params.get(director ? 'host' : 'guest');
history.replaceState(null, '', '/');
const people = new Map();
const devices = {};
let ws, relay, audio, micBus, program, monitor, worklet, guestPeer, presenter;
let invite,
  base = location.origin,
  remote = location.protocol === 'https:';
let finished = false,
  sending = false,
  timer;
let revision = 0,
  busy = false,
  nextFrame = 0,
  lastFrame = 0,
  dirty = false;
let delivered = 0,
  measuredAt = 0;

function notice(text) {
  $('notice').textContent = text;
}
function status(text, on = false) {
  $('status').textContent = text;
  $('status').classList.toggle('on', on);
}
function action(fn) {
  return async () => {
    notice('');
    try {
      await fn();
    } catch (e) {
      notice(e.name === 'NotAllowedError' ? 'Permiso denegado o selección cancelada.' : e.message);
    }
  };
}
function send(data) {
  if (relay) relay.postMessage(JSON.stringify(data));
  else if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(data));
}
function finish(reason) {
  if (finished) return;
  finished = true;
  clearInterval(timer);
  sending = false;
  for (const p of people.values()) release(p);
  people.clear();
  if (guestPeer) release(guestPeer);

  $('self').srcObject = $('pip').srcObject = null;
  $('link').value = '';
  if (relay) {
    send({ type: 'end' });
    relay.postMessage(null);
  }
  ws?.close();
  for (const item of Object.values(devices)) item?.stream.getTracks().forEach((t) => t.stop());
  presenter?.getTracks().forEach((t) => t.stop());

  audio?.close();
  $('host').hidden = $('guest').hidden = $('exit').hidden = true;
  status('Desconectado');
  notice(reason);
}
$('exit').onclick = () => finish('Has salido del estudio.');
window.addEventListener('pagehide', () => finish('Sesión finalizada.'));
function connectDirector(handle) {
  relay = new Worker('/relay.js');
  relay.onerror = () => finish('No se pudo iniciar el envío de audio y vídeo. Abre otra vez la fuente.');
  relay.onmessage = ({ data }) => {
    if (finished) return;
    if (data.type === 'open') send({ key });
    else if (data.type === 'closed')
      finish('Sala cerrada o abierta en otra pestaña. Vuelve a abrirla desde la fuente de invitados.');
    else if (data.type === 'tick') {
      if (!sending) return;
      const tick = performance.now();
      if (lastTick && tick - lastTick > 55) stalls++;
      lastTick = tick;
      render();
    } else handle(data);
  };
  $('exit').hidden = false;
}
function connectGuest(auth, handle) {
  ws = new WebSocket(location.origin.replace(/^http/, 'ws') + '/join');
  ws.onopen = () => send(auth);
  ws.onmessage = (ev) => {
    if (!finished) handle(JSON.parse(ev.data));
  };
  ws.onclose = () =>
    finish(
      'La sala está llena, ha terminado o la invitación ha caducado. Vuelve a abrir tu enlace para reconectar.',
    );
  $('exit').hidden = false;
}
async function enableAudio() {
  if (!audio) audio = new AudioContext({ sampleRate: 48000 });
  if (audio.state !== 'running') await audio.resume();
}
function makePeer(signal, internet) {
  const pc = new RTCPeerConnection({
    iceServers: internet ? [{ urls: 'stun:stun.cloudflare.com:3478' }] : [],
  });
  const pending = [];
  let queue = Promise.resolve();
  pc.onicecandidate = ({ candidate }) => {
    if (candidate) signal({ ice: candidate });
  };
  function receive(msg, beforeAnswer) {
    queue = queue
      .then(async () => {
        if (msg.ice) {
          if (pc.remoteDescription) await pc.addIceCandidate(msg.ice);
          else if (pending.length < 64) pending.push(msg.ice);
        } else if (msg.sdp && msg.sdp.type === (director ? 'offer' : 'answer')) {
          if (pc.signalingState !== (director ? 'stable' : 'have-local-offer')) return;
          await pc.setRemoteDescription(msg.sdp);
          if (director) {
            await beforeAnswer();
            await pc.setLocalDescription(await pc.createAnswer());
            signal({ sdp: pc.localDescription });
          }
          for (const ice of pending.splice(0)) await pc.addIceCandidate(ice);
        }
      })
      .catch(() => notice('No se pudo negociar la conexión. Prueba a entrar de nuevo.'));
  }
  return { pc, signal, receive };
}
function button(label, fn, cls = '') {
  const b = document.createElement('button');
  b.textContent = label;
  b.className = cls;
  b.onclick = action(fn);
  return b;
}
function attach(video, track) {
  video.muted = video.autoplay = video.playsInline = true;
  video.srcObject = new MediaStream([track]);
  video.play().catch(() => {});
}
// Chromium starts remote audio playout when a media element consumes the
// track. The muted element drives decoding, Web Audio controls all routing.
function remoteAudio(p, track) {
  const stream = new MediaStream([track]);
  p.player = new Audio();
  p.player.muted = true;
  p.player.srcObject = stream;
  p.player.play().catch(() => notice('Activa el audio haciendo clic en el panel.'));
  return audio.createMediaStreamSource(stream);
}
const quality = new QualityController();
let stage,
  drawStage,
  cost = 0,
  stalls = 0,
  lastTick = 0,
  frameStart = 0,
  pendingRevision = -1;
function useCanvas() {
  const fresh = stage.cloneNode(false);
  stage.replaceWith(fresh);
  stage = fresh;
  drawStage = softwareStage(stage);
  $('renderer').textContent = 'Canvas';
  revision++;
  dirty = true;
}
function resizeStage() {
  const { width, height } = quality.profile;
  stage.width = width;
  stage.height = height;
  $('rate').textContent = height + 'p';
  delivered = cost = stalls = lastTick = nextFrame = 0;
  measuredAt = performance.now();
  revision++;
  dirty = true;
  for (const p of people.values()) p.signal({ profile: quality.index });
}
function createHost() {
  stage = $('stage');
  try {
    drawStage = gpuStage(stage);
  } catch {}
  if (drawStage) {
    $('renderer').textContent = 'WebGL 2';
    stage.addEventListener('webglcontextlost', useCanvas, { once: true });
  } else useCanvas();
  $('quality').onchange = () => {
    quality.reset($('quality').value);
    resizeStage();
    render();
  };
  $('host').hidden = false;
  $('exit').textContent = 'Cerrar sala';
  audio = new AudioContext({ sampleRate: 48000 });
  program = audio.createGain();
  monitor = audio.createGain();
  monitor.gain.value = 0;
  program.connect(monitor).connect(audio.destination);
  micBus = audio.createGain();
  const ready = audio.audioWorklet
    .addModule('/mix.js')
    .then(() => {
      worklet = new AudioWorkletNode(audio, 'program-audio');
      // No sound on this output. Local monitoring is a separate opt-in path.
      program.connect(worklet).connect(audio.destination);
      relay.postMessage(worklet.port, [worklet.port]);
      return true;
    })
    .catch(() => false);
  $('listen').onclick = action(async () => {
    await enableAudio();
    monitor.gain.value = monitor.gain.value ? 0 : 1;
    $('listen').setAttribute('aria-pressed', String(!!monitor.gain.value));
    $('listen').textContent = monitor.gain.value ? 'Dejar de escuchar' : 'Escuchar invitados';
  });
  $('talk').onclick = action(async () => {
    await enableAudio();
    if (presenter) {
      presenter.getTracks().forEach((t) => t.stop());
      presenter = null;
    } else {
      $('talk').disabled = true;
      try {
        const stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true } });
        if (finished) return stream.getTracks().forEach((t) => t.stop());
        presenter = stream;
        const track = stream.getAudioTracks()[0];
        track.onended = () => {
          if (presenter === stream) $('talk').click();
        };
        audio.createMediaStreamSource(presenter).connect(micBus);
      } finally {
        $('talk').disabled = false;
      }
    }
    $('talk').setAttribute('aria-pressed', String(!!presenter));
    $('talk').textContent = presenter ? 'Apagar mi micrófono' : 'Hablar con invitados';
  });
  $('copy').onclick = action(async () => {
    await navigator.clipboard.writeText($('link').value);
    notice('Enlace de invitación copiado.');
  });
  $('renew').onclick = () => {
    send({ type: 'rotate' });
    notice('Invitación anterior invalidada.');
  };
  $('public').onclick = () => {
    if (
      !confirm(
        '¿Abrir un túnel temporal con Cloudflare para las invitaciones? Se cerrará al salir del estudio.',
      )
    )
      return;
    $('public').disabled = true;
    notice('Preparando enlace público…');
    send({ type: 'tunnel' });
  };
  connectDirector((msg) => {
    if (msg.type === 'frame') {
      busy = false;
      if (!msg.ok) {
        dirty = true;
        notice('No se pudo procesar el vídeo. Reintentando…');
      } else if (sending && pendingRevision === revision) {
        delivered++;
        cost += performance.now() - frameStart;
        render();
      }
      return;
    }
    if (msg.type === 'invite') {
      invite = msg.key;
      $('copy').disabled = $('renew').disabled = false;
      $('public').disabled = remote;
      status('Sala abierta', true);
    } else if (msg.type === 'public') {
      remote = !!msg.url;
      base = msg.url || location.origin;
      $('public').disabled = remote;
      $('scope').textContent = remote
        ? 'Enlace temporal de Internet. Compártelo solo con tus invitados.'
        : 'Prueba local en este equipo.';
      notice(
        remote
          ? ''
          : 'Túnel no disponible. Comprueba que cloudflared esté instalado en el PATH y vuelve a intentarlo.',
      );
    } else if (msg.type === 'join') {
      addPerson(msg, ready);
    } else if (msg.type === 'leave') {
      removePerson(msg.id);
    } else if (msg.type === 'signal') {
      const p = people.get(msg.id);
      const s = msg.signal;
      if (!p || !s) return;
      if (s.media) {
        p.mic = s.media.mic === true;
        p.camera = s.media.cam === true;
        p.screen = s.media.share === true;
        p.view.hidden = !p.camera;
        p.slides.hidden = !p.screen;
        refresh();
      } else {
        p.receive(s, async () => {
          const trans = p.pc.getTransceivers().find((t) => t.receiver.track.kind === 'audio');
          if (trans) {
            trans.direction = 'sendrecv';
            await trans.sender.replaceTrack(p.back.stream.getAudioTracks()[0]);
          }
        });
      }
    }
    if (invite && ['public', 'invite'].includes(msg.type)) $('link').value = base + '/#guest=' + invite;
  });
  document.addEventListener('visibilitychange', () => {
    dirty = true;
    render();
  });
  audio.onstatechange = () => {
    if (sending && audio.state !== 'running') notice('Audio en pausa. Pulsa el panel para reanudarlo.');
  };
  document.addEventListener('click', () => {
    if (!finished && audio.state !== 'running') audio.resume().catch(() => {});
  });
}

function addPerson({ id, name }, ready) {
  const p = makePeer((signal) => send({ type: 'signal', id, signal }), remote);
  p.id = id;
  p.name = name;
  p.back = audio.createMediaStreamDestination();
  p.input = audio.createGain();
  p.input.gain.value = 0;
  p.view = document.createElement('video');
  p.slides = document.createElement('video');
  p.view.hidden = p.slides.hidden = true;
  p.routes = new Set();
  p.routed = false;
  for (const video of [p.view, p.slides]) {
    const changed = () => {
      if (p.live && !video.hidden) {
        dirty = true;
        render();
      }
      video.callback = video.requestVideoFrameCallback?.(changed);
    };
    changed();
  }
  p.pc.ontrack = ({ track, transceiver }) => {
    if (track.kind === 'audio') {
      p.source = remoteAudio(p, track);
      p.source.connect(p.input);
    } else {
      const cameras = p.pc.getTransceivers().filter((t) => t.receiver.track.kind === 'video');
      attach(cameras.indexOf(transceiver) === 1 ? p.slides : p.view, track);
    }
  };
  p.pc.onconnectionstatechange = () => {
    if (p.pc.connectionState === 'failed') {
      p.live = false;
      notice('Conexión fallida. Una red restrictiva puede bloquear WebRTC.');
    }
    refresh();
  };
  p.el = document.createElement('section');
  p.el.className = 'person';
  const top = document.createElement('div');
  top.className = 'row';
  const info = document.createElement('div');
  info.className = 'grow';
  const label = document.createElement('strong');
  label.textContent = name;
  p.state = document.createElement('small');
  p.media = document.createElement('small');
  info.append(label, p.state, p.media);
  top.append(p.view, p.slides, info);
  const controls = document.createElement('div');
  controls.className = 'actions';
  p.take = button(
    'Pasar a escena',
    async () => {
      await enableAudio();
      if (!(await ready)) throw Error('La mezcla requiere un navegador con AudioWorklet.');
      p.live = !p.live;
      refresh();
    },
    'primary',
  );
  p.mute = button('Silenciar', () => {
    p.muted = !p.muted;
    refresh();
  });
  const kick = button(
    'Expulsar',
    () => {
      send({ type: 'remove', id });
      removePerson(id);
      $('renew').click();
    },
    'danger',
  );
  const volume = (p.volumeSlider = document.createElement('input'));
  const level = document.createElement('output');
  level.textContent = '100 %';
  const sound = document.createElement('div');
  sound.className = 'row sound';
  sound.append('Volumen', volume, level);
  volume.type = 'range';
  volume.min = 0;
  volume.max = 100;
  volume.value = 100;
  volume.setAttribute('aria-label', 'Volumen de ' + name);
  volume.oninput = () => {
    level.textContent = volume.value + ' %';
    p.volume = volume.valueAsNumber / 100;
    p.input.gain.value = p.live && !p.muted ? p.volume : 0;
  };
  controls.append(p.take, p.mute, kick);
  p.el.append(top, sound, controls);
  $('people').append(p.el);
  people.set(id, p);
  refresh();
}
function removePerson(id) {
  const p = people.get(id);
  if (!p) return;
  people.delete(id);
  if (p.routed) micBus.disconnect(p.back);
  release(p);
  p.el.remove();
  refresh();
}
function release(p) {
  clearTimeout(p.retry);
  p.input?.disconnect();
  p.source?.disconnect();
  if (p.player) p.player.srcObject = null;
  for (const video of [p.view, p.slides]) {
    if (!video) continue;
    if (video.callback != null) video.cancelVideoFrameCallback(video.callback);
    video.srcObject = null;
  }
  p.pc.onconnectionstatechange = p.pc.ontrack = null;
  p.pc.close();
  p.back?.stream.getTracks().forEach((t) => t.stop());
}
function refresh() {
  revision++;
  dirty = true;
  const live = [...people.values()].filter((p) => p.live);
  $('count').textContent = people.size + ' / 4';
  $('waiting').hidden = people.size > 0;
  $('live').textContent = live.length ? live.length + ' en escena' : 'Sin invitados';
  $('live').classList.toggle('on', live.length > 0);
  $('empty').hidden = live.length > 0;
  // Each guest hears the others and the host, never their own input.

  for (const p of people.values()) {
    const state = p.pc.connectionState;
    const connected = state === 'connected';
    p.state.textContent = connected
      ? p.live
        ? 'En escena'
        : 'En espera'
      : state === 'failed'
        ? 'Sin conexión'
        : state === 'disconnected'
          ? 'Reconectando…'
          : 'Conectando…';
    p.state.classList.toggle('active', connected && !!p.live);
    p.media.textContent = [p.mic ? 'Micro activo' : 'Micro apagado', p.screen && 'Pantalla']
      .filter(Boolean)
      .join(' · ');
    p.volumeSlider.disabled = !!p.muted;
    p.take.disabled = !connected && !p.live;
    p.take.textContent = p.live ? 'Sacar de escena' : 'Pasar a escena';
    p.mute.textContent = p.muted ? 'Reactivar sonido' : 'Silenciar';
    p.input.gain.value = p.live && !p.muted ? (p.volume ?? 1) : 0;
    if (p.routed !== !!p.live) {
      const route = p.live ? 'connect' : 'disconnect';
      p.input[route](program);
      micBus[route](p.back);
      p.routed = !!p.live;
    }
    const targets = new Set(p.live ? live.filter((other) => other !== p).map((other) => other.back) : []);
    for (const old of p.routes) if (!targets.has(old)) p.input.disconnect(old);
    for (const target of targets) if (!p.routes.has(target)) p.input.connect(target);
    p.routes = targets;
    if (p.sentLive !== !!p.live || p.sentMute !== !!p.muted) {
      p.sentLive = !!p.live;
      p.sentMute = !!p.muted;
      p.signal({ live: p.sentLive, muted: p.sentMute, profile: quality.index });
    }
  }
  if (!sending && live.length) {
    delivered = cost = stalls = lastTick = 0;
    measuredAt = performance.now();
    relay.postMessage(true);
    timer = setInterval(render, 250);
  }
  if (sending && !live.length) {
    clearInterval(timer);
    $('rate').textContent = quality.profile.height + 'p';
    relay.postMessage(false);
    send({ type: 'clear' });
    stage.width = stage.width;
  }
  sending = !!live.length;
  render();
}
function render() {
  if (!sending || finished) return;
  const now = performance.now();
  if (now - measuredAt >= 1000) {
    const label = quality.profile.height + 'p · ';
    $('rate').textContent = delivered
      ? label + Math.round((delivered * 1000) / (now - measuredAt)) + ' fps'
      : busy
        ? 'Vídeo en pausa'
        : label + 'Estático';
    if (quality.sample(delivered, cost, stalls, now - measuredAt)) resizeStage();
    delivered = cost = stalls = 0;
    measuredAt = now;
  }
  if (busy || now < nextFrame) return;
  const live = [...people.values()].filter((p) => p.live);
  const moving = live.some((p) => p.camera || p.screen);
  if (
    !dirty &&
    (!moving ||
      (!document.hidden &&
        'requestVideoFrameCallback' in HTMLVideoElement.prototype &&
        now - lastFrame < 500))
  )
    return;
  const interval = 1000 / quality.profile.fps;
  nextFrame = Math.max(now - interval * 0.5, nextFrame) + interval;
  lastFrame = now;
  dirty = false;
  const tiles = stageTiles(live);
  frameStart = now;
  pendingRevision = revision;
  const jpegTag = Uint8Array.of(3 + quality.index);
  try {
    drawStage(tiles, revision);
  } catch {
    if ($('renderer').textContent === 'WebGL 2') useCanvas();
    dirty = true;
    return;
  }
  const current = revision;
  busy = true;
  stage.toBlob(
    async (blob) => {
      // Resolve the blob before enqueueing it. A pending blob read on the
      // WebSocket would hold subsequent PCM and control messages behind it.
      const packet = blob && (await new Blob([jpegTag, blob]).arrayBuffer().catch(() => null));
      if (!packet || !sending || current !== revision || finished) {
        busy = false;
        dirty = true;
        return;
      }
      relay.postMessage(packet, [packet]);
    },
    'image/jpeg',
    quality.profile.quality,
  );
}

function announceMedia() {
  guestPeer?.signal({ media: { mic: !!devices.mic, cam: !!devices.cam, share: !!devices.share } });
  const preview = devices.share || devices.cam;
  $('pip').hidden = !(devices.share && devices.cam);
  $('pip').srcObject = $('pip').hidden ? null : devices.cam.stream;
  for (const kind of ['mic', 'cam', 'share']) $(kind).setAttribute('aria-pressed', String(!!devices[kind]));
  $('self').srcObject = preview?.stream || null;
  $('placeholder').hidden = !!preview;
  $('cam').textContent = devices.cam ? 'Apagar cámara' : 'Activar cámara';
  $('mic').textContent = devices.mic ? 'Apagar micrófono' : 'Activar micrófono';
  $('share').textContent = devices.share ? 'Dejar de compartir' : 'Compartir pantalla';
}
async function toggle(kind) {
  const current = devices[kind];
  if (current) {
    delete devices[kind];
    current.audio?.disconnect();
    current.stream.getTracks().forEach((t) => t.stop());
  } else {
    const resume = enableAudio();
    const request =
      kind === 'share'
        ? navigator.mediaDevices.getDisplayMedia({
            video: { frameRate: { ideal: 30, max: 30 }, width: { ideal: 1920 }, height: { ideal: 1080 } },
            audio: true,
          })
        : navigator.mediaDevices.getUserMedia(
            kind === 'cam'
              ? {
                  video: { width: { ideal: 960 }, height: { ideal: 540 }, frameRate: { ideal: 30, max: 30 } },
                }
              : { audio: { echoCancellation: true, noiseSuppression: true } },
          );
    const [stream] = await Promise.all([request, resume]).catch((error) => {
      // A permission prompt may resolve after the room or audio context closes.
      request.then(
        (media) => media.getTracks().forEach((t) => t.stop()),
        () => {},
      );
      throw error;
    });
    if (finished) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }
    const entry = (devices[kind] = { stream });
    if (stream.getAudioTracks().length) {
      entry.audio = audio.createMediaStreamSource(stream);
      entry.audio.connect(micBus);
    }
    const track = kind === 'mic' ? stream.getAudioTracks()[0] : stream.getVideoTracks()[0];
    track.onended = () => {
      if (devices[kind] === entry) action(() => toggle(kind))();
    };
  }
  if (kind !== 'mic' && guestPeer?.[kind]) {
    try {
      await guestPeer[kind].sender.replaceTrack(devices[kind]?.stream.getVideoTracks()[0] || null);
    } catch (error) {
      const failed = devices[kind];
      failed?.audio?.disconnect();
      failed?.stream.getTracks().forEach((t) => t.stop());
      delete devices[kind];
      announceMedia();
      throw error;
    }
  }
  announceMedia();
  if (kind !== 'mic') limitSenders(guestPeer);
}
// Reduce upstream video work as well as the local canvas. Screen capture
// keeps its resolution for text legibility and follows the selected cadence.
async function limitSenders(p) {
  if (!p || p.pc.connectionState !== 'connected' || !profiles[p.profile]) return;
  for (const kind of ['cam', 'share']) {
    const sender = p[kind]?.sender;
    if (!sender?.track) continue;
    const params = sender.getParameters();
    if (!params.encodings?.length) continue;
    const encoding = params.encodings[0];
    encoding.maxFramerate = profiles[p.profile].fps;
    if (kind === 'cam') encoding.scaleResolutionDownBy = [2, 1.5, 1][p.profile];
    try {
      await sender.setParameters(params);
    } catch {
      /* Some browsers only support capture constraints. */
    }
  }
}
function createGuest() {
  $('guest').hidden = false;
  status('Preparación');
  audio = new AudioContext({ sampleRate: 48000 });
  micBus = audio.createMediaStreamDestination();
  for (const kind of ['cam', 'mic', 'share']) {
    $(kind).onclick = action(async () => {
      $(kind).disabled = true;
      try {
        await toggle(kind);
      } finally {
        $(kind).disabled = false;
      }
    });
  }
  $('share').disabled = !navigator.mediaDevices?.getDisplayMedia;
  $('name').onkeydown = (event) => {
    if (event.key === 'Enter') $('join').click();
  };
  $('join').onclick = action(async () => {
    const name = $('name').value.trim();
    if (!name) throw Error('Escribe tu nombre antes de entrar.');
    $('join').disabled = $('name').disabled = true;
    try {
      await enableAudio();
    } catch (error) {
      $('join').disabled = $('name').disabled = false;
      throw error;
    }
    if (finished) return;
    status('Conectando…');
    const p = (guestPeer = makePeer(send, remote));
    p.pc.ontrack = ({ track }) => {
      if (track.kind === 'audio') {
        p.returnAudio = remoteAudio(p, track);
        p.returnAudio.connect(audio.destination);
      }
    };
    let attempts = 0;
    let admission;
    function showAdmission() {
      if (!admission || finished) return;
      const { live, muted } = admission;
      $('privacy').hidden = $('join').hidden = true;
      $('guestTitle').textContent = live ? 'Estás en escena' : 'Sala de espera';
      status(live ? 'En escena' : 'En espera', live);
      $('hint').textContent = live
        ? muted
          ? 'El anfitrión ha silenciado tu audio.'
          : 'Tu señal está en la escena del anfitrión.'
        : 'El anfitrión decidirá cuándo darte paso.';
    }
    // Only the guest offers. Keep devices and the existing WebSocket throughout
    // a short ICE outage. Never rejoin a room after a removal or closed socket.
    async function offer(iceRestart) {
      await p.pc.setLocalDescription(await p.pc.createOffer({ iceRestart }));
      send({ sdp: p.pc.localDescription });
    }
    function recover() {
      if (finished || p.pc.connectionState === 'connected') return;
      if (++attempts > 2) {
        finish('Conexión interrumpida. Abre la invitación de nuevo o prueba otra red.');
        return;
      }
      if (p.pc.signalingState === 'stable')
        offer(true).catch(() => notice('No se pudo renovar la conexión.'));
      p.retry = setTimeout(recover, 10000);
    }
    p.pc.onconnectionstatechange = () => {
      const state = p.pc.connectionState;
      if (state === 'connected') {
        attempts = 0;
        clearTimeout(p.retry);
        p.retry = null;
        showAdmission();
        limitSenders(p);
      } else if ((state === 'failed' || state === 'disconnected') && !p.retry) {
        status('Reconectando…');
        $('guestTitle').textContent = 'Conexión interrumpida';
        $('hint').textContent = 'Intentando recuperar la señal…';
        p.retry = setTimeout(recover, state === 'failed' ? 200 : 3000);
      }
    };
    connectGuest({ key, name }, (msg) => {
      if (Number.isInteger(msg.profile) && profiles[msg.profile] && p.profile !== msg.profile) {
        p.profile = msg.profile;
        limitSenders(p);
      }
      if (typeof msg.live === 'boolean') {
        admission = msg;
        if (p.pc.connectionState === 'connected') showAdmission();
      } else p.receive(msg);
    });
    const auth = ws.onopen;
    ws.onopen = action(async () => {
      auth();
      for (const kind of ['cam', 'share']) {
        p[kind] = p.pc.addTransceiver(devices[kind]?.stream.getVideoTracks()[0] || 'video', {
          direction: 'sendonly',
        });
      }
      p.pc.addTransceiver(micBus.stream.getAudioTracks()[0], { direction: 'sendrecv' });
      await offer(false);
      announceMedia();
    });
  });
}
if (!key || !/^[a-f0-9]{48}$/.test(key)) {
  status('Falta el enlace');
  notice('Usa el enlace privado que te ha enviado el anfitrión.');
} else if (
  !window.isSecureContext ||
  !window.RTCPeerConnection ||
  !window.AudioContext ||
  !navigator.mediaDevices?.getUserMedia ||
  (director && !window.AudioWorkletNode)
) {
  status('Navegador no compatible');
  notice('Abre el enlace HTTPS en un navegador actualizado.');
} else if (director) createHost();
else createGuest();
