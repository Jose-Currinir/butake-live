'use strict';
const $ = (id) => document.getElementById(id);
const params = new URLSearchParams(location.hash.slice(1));
const director = params.has('host');
const key = params.get(director ? 'host' : 'guest');
history.replaceState(null, '', '/');
const people = new Map();
const devices = {};
let ws, audio, micBus, program, monitor, worklet, guestPeer, presenter;
let invite,
  base = location.origin,
  remote = location.protocol === 'https:';
let finished = false,
  sending = false,
  timer;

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
  if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(data));
}
function finish(reason) {
  if (finished) return;
  finished = true;
  clearInterval(timer);
  if (director) send({ type: 'end' });
  ws?.close();
  for (const item of Object.values(devices)) item?.stream.getTracks().forEach((t) => t.stop());
  presenter?.getTracks().forEach((t) => t.stop());
  for (const p of people.values()) p.pc.close();
  guestPeer?.pc.close();
  audio?.close();
  $('host').hidden = $('guest').hidden = $('exit').hidden = true;
  status('Desconectado');
  notice(reason);
}
$('exit').onclick = () => finish('Has salido del estudio.');
window.addEventListener('pagehide', () => finish('Sesión finalizada.'));
function connect(path, auth, handle) {
  ws = new WebSocket(location.origin.replace(/^http/, 'ws') + path);
  ws.onopen = () => send(auth);
  ws.onmessage = (ev) => handle(JSON.parse(ev.data));
  ws.onclose = () =>
    finish(
      director
        ? 'Sala cerrada o abierta en otra pestaña. Vuelve a abrirla desde la fuente de invitados.'
        : 'La sala está llena, ha terminado o la invitación ha caducado. Vuelve a abrir tu enlace para reconectar.',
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
          else pending.push(msg.ice);
        } else if (msg.sdp && msg.sdp.type === (director ? 'offer' : 'answer')) {
          if (pc.remoteDescription) return;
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
function createHost() {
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
      worklet.port.onmessage = ({ data }) => {
        if (sending && ws.readyState === 1 && ws.bufferedAmount < 4194304) ws.send(data);
      };
      return true;
    })
    .catch(() => false);
  $('listen').onclick = action(async () => {
    await enableAudio();
    monitor.gain.value = monitor.gain.value ? 0 : 1;
    $('listen').textContent = monitor.gain.value ? 'Dejar de escuchar' : 'Escuchar invitados';
  });
  $('talk').onclick = action(async () => {
    await enableAudio();
    if (presenter) {
      presenter.getTracks().forEach((t) => t.stop());
      presenter = null;
    } else {
      presenter = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true } });
      audio.createMediaStreamSource(presenter).connect(micBus);
    }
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
  connect('/director', { key }, (msg) => {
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
    if (invite) $('link').value = base + '/#guest=' + invite;
  });
  timer = setInterval(render, 1000 / 24);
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
  p.slides.hidden = true;
  p.pc.ontrack = ({ track, transceiver }) => {
    if (track.kind === 'audio') {
      p.source = remoteAudio(p, track);
      p.source.connect(p.input);
    } else attach(transceiver.mid === '1' ? p.slides : p.view, track);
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
  info.append(label, p.state);
  top.append(p.view, p.slides, info);
  const controls = document.createElement('div');
  controls.className = 'row';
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
  const volume = document.createElement('input');
  volume.type = 'range';
  volume.min = 0;
  volume.max = 100;
  volume.value = 100;
  volume.setAttribute('aria-label', 'Volumen de ' + name);
  volume.oninput = () => {
    p.volume = volume.valueAsNumber / 100;
    p.input.gain.value = p.live && !p.muted ? p.volume : 0;
  };
  controls.append(p.take, p.mute, kick, volume);
  p.el.append(top, controls);
  $('people').append(p.el);
  people.set(id, p);
  refresh();
}
function removePerson(id) {
  const p = people.get(id);
  if (!p) return;
  people.delete(id);
  p.input.disconnect();
  p.source?.disconnect();
  if (p.player) p.player.srcObject = null;
  p.pc.close();
  p.back.stream.getTracks().forEach((t) => t.stop());
  p.el.remove();
  refresh();
}
function refresh() {
  const live = [...people.values()].filter((p) => p.live);
  $('count').textContent = people.size + ' / 4';
  $('waiting').hidden = people.size > 0;
  $('live').textContent = live.length ? live.length + ' en escena' : 'Sin invitados';
  $('live').classList.toggle('on', live.length > 0);
  $('empty').hidden = live.length > 0;
  // Each guest hears the others and the host, never their own input.
  micBus.disconnect();
  for (const p of people.values()) {
    const connected = p.pc.connectionState === 'connected';
    p.state.textContent = !connected ? 'Conectando…' : p.live ? 'En escena' : 'En espera';
    p.take.disabled = !connected && !p.live;
    p.take.textContent = p.live ? 'Sacar de escena' : 'Pasar a escena';
    p.mute.textContent = p.muted ? 'Reactivar sonido' : 'Silenciar';
    p.input.disconnect();
    p.input.gain.value = p.live && !p.muted ? (p.volume ?? 1) : 0;
    if (p.live) {
      p.input.connect(program);
      micBus.connect(p.back);
      for (const other of live) if (other !== p) p.input.connect(other.back);
    }
    p.signal({ live: !!p.live, muted: !!p.muted });
  }
  if (sending && !live.length) {
    send({ type: 'clear' });
    ctx.clearRect(0, 0, 960, 540);
  }
  sending = !!live.length;
}
const ctx = $('stage').getContext('2d', { willReadFrequently: true });
const packet = new Uint8Array(1 + 960 * 540 * 4);
packet[0] = 1;
function tile(video, name, x, y, w, h) {
  ctx.fillStyle = '#182331';
  ctx.fillRect(x, y, w, h);
  if (video && video.readyState >= 2 && video.videoWidth) {
    const scale = Math.min(w / video.videoWidth, h / video.videoHeight);
    const vw = video.videoWidth * scale,
      vh = video.videoHeight * scale;
    ctx.drawImage(video, x + (w - vw) / 2, y + (h - vh) / 2, vw, vh);
  }
  ctx.font = '600 18px system-ui';
  const label = Math.min(ctx.measureText(name).width, w - 46);
  ctx.fillStyle = '#0c0d12dd';
  ctx.fillRect(x + 10, y + h - 43, label + 24, 33);
  ctx.fillStyle = 'white';
  ctx.fillText(name, x + 22, y + h - 20, label);
}
function render() {
  if (!sending || ws.readyState !== 1 || ws.bufferedAmount > 128000) return;
  const live = [...people.values()].filter((p) => p.live);
  const slides = live.filter((p) => p.screen);
  ctx.fillStyle = '#0c0d12';
  ctx.fillRect(0, 0, 960, 540);
  if (slides.length) {
    const height = 540 / slides.length;
    slides.forEach((p, i) => tile(p.slides, p.name + ' · Pantalla', 0, i * height, 728, height - 2));
    live.forEach((p, i) =>
      tile(p.camera && p.view, p.name, 732, (i * 540) / live.length, 228, 540 / live.length - 2),
    );
  } else {
    const w = live.length > 1 ? 480 : 960;
    const h = live.length > 2 ? 270 : 540;
    live.forEach((p, i) =>
      tile(p.camera && p.view, p.name, (i % 2) * w, Math.floor(i / 2) * h, w - 2, h - 2),
    );
  }
  packet.set(ctx.getImageData(0, 0, 960, 540).data, 1);
  ws.send(packet);
}

function announceMedia() {
  guestPeer?.signal({ media: { cam: !!devices.cam, share: !!devices.share } });
  const preview = devices.cam || devices.share;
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
    const request =
      kind === 'share'
        ? navigator.mediaDevices.getDisplayMedia({ video: true, audio: true })
        : navigator.mediaDevices.getUserMedia(
            kind === 'cam'
              ? { video: { width: { ideal: 1280 }, height: { ideal: 720 } } }
              : { audio: { echoCancellation: true, noiseSuppression: true } },
          );
    await enableAudio();
    const stream = await request;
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
  if (guestPeer && kind !== 'mic') {
    await guestPeer[kind].sender.replaceTrack(devices[kind]?.stream.getVideoTracks()[0] || null);
  }
  announceMedia();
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
  $('join').onclick = action(async () => {
    const name = $('name').value.trim();
    if (!name) throw Error('Escribe tu nombre antes de entrar.');
    await enableAudio();
    $('join').disabled = $('name').disabled = true;
    status('Conectando…');
    const p = (guestPeer = makePeer(send, remote));
    p.pc.ontrack = ({ track }) => {
      if (track.kind === 'audio') {
        p.returnAudio = remoteAudio(p, track);
        p.returnAudio.connect(audio.destination);
      }
    };
    p.pc.onconnectionstatechange = () => {
      if (p.pc.connectionState === 'failed') notice('No se pudo establecer WebRTC. Prueba desde otra red.');
    };
    connect('/join', { key, name }, (msg) => {
      if (typeof msg.live === 'boolean') {
        status(msg.live ? 'En escena' : 'En espera', msg.live);
        $('hint').textContent = msg.live
          ? msg.muted
            ? 'El anfitrión ha silenciado tu audio.'
            : 'Tu señal está en la escena del anfitrión.'
          : 'El anfitrión decidirá cuándo darte paso.';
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
      await p.pc.setLocalDescription(await p.pc.createOffer());
      send({ sdp: p.pc.localDescription });
      announceMedia();
    });
  });
}
if (!key || !/^[a-f0-9]{48}$/.test(key)) {
  status('Falta el enlace');
  notice('Usa el enlace privado que te ha enviado el anfitrión.');
} else if (!window.isSecureContext || !window.RTCPeerConnection || !window.AudioContext) {
  status('Navegador no compatible');
  notice('Abre el enlace HTTPS en un navegador actualizado.');
} else if (director) createHost();
else createGuest();
