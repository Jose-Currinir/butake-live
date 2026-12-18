'use strict';

// Keep PCM off the page's event loop. The worklet's MessagePort is transferred
// directly to this worker. Video and control messages retain their ordering.
const socket = new WebSocket(location.origin.replace(/^http/, 'ws') + '/director');
let live = false;
let lastAudio = 0;
let maxAudioGapMs = 0;
socket.onopen = () => postMessage({ type: 'open' });
socket.onmessage = ({ data }) => postMessage(JSON.parse(data));
socket.onclose = () => {
  postMessage({ type: 'closed' });
  close();
};

function audio({ data }) {
  if (!live || socket.readyState !== WebSocket.OPEN) return;
  const now = performance.now();
  if (socket.bufferedAmount < 256000) {
    socket.send(data);
    if (lastAudio) maxAudioGapMs = Math.max(maxAudioGapMs, Math.round(now - lastAudio));
    lastAudio = now;
  }
  postMessage({ type: 'tick', maxAudioGapMs });
}
self.onmessage = ({ data }) => {
  if (data instanceof MessagePort) {
    data.onmessage = audio;
  } else if (typeof data === 'boolean') {
    live = data;
    lastAudio = 0;
  } else if (data === null) {
    live = false;
    socket.close();
  } else if (socket.readyState === WebSocket.OPEN) {
    socket.send(data);
  }
};
