'use strict';

// Positions use a 960 × 540 reference grid. Video textures and text are drawn
// directly at the negotiated output resolution.
const profiles = [
  { width: 960, height: 540, fps: 15, quality: 0.82 },
  { width: 1280, height: 720, fps: 24, quality: 0.88 },
  { width: 1920, height: 1080, fps: 30, quality: 0.91 },
];

class QualityController {
  constructor() {
    this.reset('auto');
  }
  reset(mode) {
    this.mode = mode;
    this.index = mode === 'eco' ? 0 : 2;
    this.pressure = 0;
    this.headroom = 0;
    this.recovery = 15;
  }
  get profile() {
    return profiles[this.index];
  }
  // Count consecutive one-second windows. Sparse camera frames alone do
  // not imply overload. Acknowledge time includes encoding and native decode.
  sample(count, milliseconds, stalls, elapsed = 1000) {
    if (this.mode !== 'auto') return false;
    const cost = count ? milliseconds / count : 0;
    // At 30 fps, a 31 ms turnaround still leaves time for the next frame.
    // Only downshift when the delay also causes missed frame deadlines.
    const belowTarget = (count * 1000) / elapsed < this.profile.fps * 0.92;
    const loaded = stalls >= 3 || (count > 0 && belowTarget && cost > 900 / this.profile.fps);
    const spare = count >= 3 && stalls === 0 && cost < 650 / (profiles[this.index + 1]?.fps || 30);
    this.pressure = loaded ? this.pressure + 1 : 0;
    this.headroom = spare ? this.headroom + 1 : 0;
    if (this.pressure >= 3 && this.index > 0) {
      this.index--;
      this.recovery = Math.min(120, this.recovery * 2);
    } else if (this.headroom >= this.recovery && this.index < 2) {
      this.index++;
    } else return false;
    this.pressure = this.headroom = 0;
    return true;
  }
}

function stageTiles(live) {
  const screens = live.filter((p) => p.screen);
  const tiles = [];
  if (screens.length) {
    const height = 540 / screens.length;
    screens.forEach((p, i) => tiles.push([p.slides, p.name + ' · Pantalla', 0, i * height, 728, height - 2]));
    live.forEach((p, i) =>
      tiles.push([p.camera && p.view, p.name, 732, (i * 540) / live.length, 228, 540 / live.length - 2]),
    );
  } else {
    const w = live.length > 1 ? 480 : 960;
    const h = live.length > 2 ? 270 : 540;
    live.forEach((p, i) =>
      tiles.push([p.camera && p.view, p.name, (i % 2) * w, Math.floor(i / 2) * h, w - 2, h - 2]),
    );
  }
  return tiles;
}

function drawLabel(ctx, name, x, y, w, h) {
  ctx.font = '600 18px system-ui';
  const label = Math.min(ctx.measureText(name).width, w - 46);
  ctx.fillStyle = '#0c0d12dd';
  ctx.fillRect(x + 10, y + h - 43, label + 24, 33);
  ctx.fillStyle = 'white';
  ctx.fillText(name, x + 22, y + h - 20, label);
}

function fitVideo(video, x, y, w, h) {
  if (!video || video.readyState < 2 || !video.videoWidth) return;
  const scale = Math.min(w / video.videoWidth, h / video.videoHeight);
  const vw = video.videoWidth * scale,
    vh = video.videoHeight * scale;
  return [x + (w - vw) / 2, y + (h - vh) / 2, vw, vh];
}

function softwareStage(canvas) {
  const ctx = canvas.getContext('2d');
  return (tiles) => {
    const scale = canvas.width / 960;
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    ctx.fillStyle = '#0c0d12';
    ctx.fillRect(0, 0, 960, 540);
    for (const [video, name, x, y, w, h] of tiles) {
      ctx.fillStyle = '#182331';
      ctx.fillRect(x, y, w, h);
      const rect = fitVideo(video, x, y, w, h);
      if (rect) ctx.drawImage(video, ...rect);
      drawLabel(ctx, name, x, y, w, h);
    }
  };
}

function gpuStage(canvas) {
  const gl = canvas.getContext('webgl2', {
    alpha: false,
    antialias: false,
    depth: false,
    failIfMajorPerformanceCaveat: true,
    preserveDrawingBuffer: true,
  });
  if (!gl) return null;
  const program = gl.createProgram();
  function shader(type, source) {
    const part = gl.createShader(type);
    gl.shaderSource(part, source);
    gl.compileShader(part);
    gl.attachShader(program, part);
    gl.deleteShader(part);
  }
  shader(
    gl.VERTEX_SHADER,
    `#version 300 es
    out vec2 uv;
    void main(){
      vec2 p=vec2(gl_VertexID==1?2.:0.,gl_VertexID==2?2.:0.);
      uv=vec2(p.x,1.-p.y);
      gl_Position=vec4(p*2.-1.,0.,1.);
    }`,
  );
  shader(
    gl.FRAGMENT_SHADER,
    `#version 300 es
    precision mediump float;
    uniform sampler2D source;
    in vec2 uv;
    out vec4 color;
    void main(){color=texture(source,uv);}`,
  );
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  function texture() {
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    for (const axis of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T])
      gl.texParameteri(gl.TEXTURE_2D, axis, gl.CLAMP_TO_EDGE);
    return tex;
  }
  const labels = texture();
  const videos = Array.from({ length: 8 }, texture);
  const overlay = document.createElement('canvas').getContext('2d');
  let previous = -1;
  function upload(source) {
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
  }
  return (tiles, version) => {
    const scale = canvas.width / 960;
    gl.clearColor(0.094, 0.137, 0.192, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    tiles.forEach(([video, , x, y, w, h], i) => {
      const rect = fitVideo(video, x, y, w, h);
      if (!rect) return;
      const [left, top, width, height] = rect.map((n) => Math.round(n * scale));
      gl.viewport(left, canvas.height - top - height, width, height);
      gl.bindTexture(gl.TEXTURE_2D, videos[i]);
      upload(video);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    });
    gl.bindTexture(gl.TEXTURE_2D, labels);
    if (version !== previous) {
      overlay.canvas.width = canvas.width;
      overlay.canvas.height = canvas.height;
      overlay.scale(scale, scale);
      for (const [, ...args] of tiles) drawLabel(overlay, ...args);
      upload(overlay.canvas);
      previous = version;
    }
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.disable(gl.BLEND);
  };
}
