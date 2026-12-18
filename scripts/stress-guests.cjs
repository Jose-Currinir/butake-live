// Called by test-guest-studio.cjs with the same synthetic devices as the smoke test.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync, spawnSync } = require('node:child_process');
const ffmpeg = process.env.FFMPEG || 'ffmpeg';
const duration = Number(process.env.STUDIO_STRESS_SECONDS || 0);

function prepare(tmp) {
  if (!duration) return [];
  assert.ok(Number.isInteger(duration) && duration >= 10 && duration <= 86400);
  const video = path.join(tmp, 'video.mp4');
  execFileSync(ffmpeg, [
    '-v',
    'error',
    '-f',
    'lavfi',
    '-i',
    'testsrc2=size=1920x1080:rate=60',
    '-t',
    '10',
    '-pix_fmt',
    'yuv420p',
    '-c:v',
    'libx264',
    '-preset',
    'ultrafast',
    '-crf',
    '22',
    video,
  ]);
  return ['--1080p60', '--video', video];
}

async function run({ host, exited, record, errors, recording }) {
  const output = path.resolve(process.env.STUDIO_REPORT || 'target/guest-stress');
  fs.mkdirSync(output, { recursive: true });
  const samples = [];
  const get = () =>
    host.evaluate(async () => {
      const cameras = await Promise.all(
        [...people.values()].map(async (p) => {
          const stats = await p.pc.getStats();
          let frames = 0;
          stats.forEach((s) => {
            if (s.type === 'inbound-rtp' && s.kind === 'video') frames += s.framesDecoded || 0;
          });
          return frames;
        }),
      );
      return {
        time: performance.now(),
        cameras,
        live: [...people.values()].filter((p) => p.live && p.pc.connectionState === 'connected').length,
        height: stage.height,
        backend: document.querySelector('#renderer').textContent,
        ...window.transfer,
      };
    });
  await host.waitForFunction(
    () => window.transfer.frames > 10 && [...people.values()].every((p) => p.view.videoWidth > 0),
  );
  const start = await get();
  let sample = start;
  const log = path.join(output, 'guests.jsonl');
  fs.writeFileSync(log, JSON.stringify(start) + '\n');
  do {
    await new Promise((resolve) =>
      setTimeout(resolve, Math.min(5000, Math.max(50, duration * 1000 - (sample.time - start.time)))),
    );
    const prev = sample;
    sample = await get();
    fs.appendFileSync(log, JSON.stringify(sample) + '\n');
    samples.push(sample);
    const elapsed = (sample.time - start.time) / 1000;
    if (samples.length === 1 || samples.length % 12 === 0)
      console.log(
        Math.floor(elapsed) + 's',
        sample.backend,
        sample.height + 'p',
        ((sample.frames - start.frames) / elapsed).toFixed(2) + ' fps',
        sample.cameras,
      );
    assert.equal(sample.live, 4);
    if (sample.time - prev.time >= 4000) {
      assert.ok(sample.frames > prev.frames, 'studio video stalled');
      assert.ok(
        sample.cameras.every((count, i) => count > prev.cameras[i]),
        'camera stalled',
      );
    }
  } while (sample.time - start.time < duration * 1000);
  await host.click('#exit');
  const [code] = await exited;
  assert.equal(code, 0);
  const report = JSON.parse(fs.readFileSync(record));
  fs.copyFileSync(record, path.join(output, 'engine.json'));
  const data = report.samples.filter(
    (s) => s.elapsed_s >= start.time / 1000 + 2 && s.elapsed_s <= sample.time / 1000,
  );
  assert.ok(data.length);
  const last = data.at(-1),
    first = data[0];
  const mean = (field) => {
    const available = data.map((item) => item[field]).filter(Number.isFinite);
    return available.length ? available.reduce((sum, n) => sum + n, 0) / available.length : null;
  };
  const summary = {
    seconds: (sample.time - start.time) / 1000,
    cameras: sample.cameras.map((count, i) => count - start.cameras[i]),
    guestFps: ((sample.frames - start.frames) * 1000) / (sample.time - start.time),
    profiles: samples.reduce((map, s) => {
      const key = s.backend + ' ' + s.height + 'p';
      map[key] = (map[key] || 0) + 1;
      return map;
    }, {}),
    peakPending: sample.peakPending,
    maxAudioGapMs: sample.maxAudioGapMs,
    videoFrames: last.video_frames[0] - first.video_frames[0],
    renderFps: mean('render_fps'),
    encodedFps: (last.encoded - first.encoded) / (last.elapsed_s - first.elapsed_s),
    failed: last.failed,
    lagged: last.lagged,
    engineCpu: mean('cpu_percent'),
    systemGpu: mean('gpu_percent'),
    memoryMB: [first.memory_mb, last.memory_mb, Math.max(...data.map((x) => x.memory_mb))],
    hardware: last.hardware,
    codec: last.codec,
    renderer: last.renderer,
    timings: report.timings,
    bytes: report.record_bytes,
  };
  const file = recording();
  // The synthetic mic is a continuous tone. Exclude preroll and shutdown.
  const scan = spawnSync(
    ffmpeg,
    [
      '-hide_banner',
      '-nostats',
      '-ss',
      String(first.elapsed_s),
      '-t',
      String(last.elapsed_s - first.elapsed_s),
      '-i',
      file,
      '-vn',
      '-af',
      'silencedetect=noise=-35dB:d=0.04',
      '-f',
      'null',
      '-',
    ],
    { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 },
  );
  assert.equal(scan.status, 0, 'audio scan failed');
  assert.match(scan.stderr, /Audio:/, 'no audio track');
  summary.audioGapsMs = Array.from(scan.stderr.matchAll(/silence_duration: ([0-9.]+)/g), (match) =>
    Math.round(Number(match[1]) * 1000),
  );
  console.log(summary);
  fs.writeFileSync(path.join(output, 'summary.json'), JSON.stringify(summary, null, 2));
  assert.deepEqual(errors, []);
  assert.equal(summary.peakPending, 1);

  assert.ok(summary.videoFrames > 0 && summary.encodedFps > 0 && summary.bytes > 0);
  for (let i = 5; i < data.length; i++) {
    assert.ok(data[i].video_frames[0] > data[i - 5].video_frames[0], 'looping video stalled');
    assert.ok(data[i].encoded > data[i - 5].encoded, 'encoder stalled');
  }
  for (const t of [first.elapsed_s, (first.elapsed_s + last.elapsed_s) / 2, last.elapsed_s - 1]) {
    const frame = execFileSync(ffmpeg, [
      '-v',
      'error',
      '-ss',
      String(t),
      '-i',
      file,
      '-frames:v',
      '1',
      '-vf',
      'scale=96:54',
      '-pix_fmt',
      'rgb24',
      '-f',
      'rawvideo',
      'pipe:1',
    ]);
    assert.equal(frame.length, 96 * 54 * 3);
    // The central video has SMPTE-like bars, with blue on the right.
    let blue = 0;
    for (let y = 19; y < 35; y++)
      for (let x = 33; x < 63; x++) {
        const i = 3 * (y * 96 + x);
        if (frame[i + 2] > 150 && frame[i + 1] < 100) blue++;
      }
    assert.ok(blue > 10, 'missing video in MP4');
    // Chrome's synthetic camera background is green. Avoid the central video.
    for (const x of [14, 82])
      for (const y of [12, 39]) {
        const offset = 3 * (y * 96 + x);
        assert.ok(
          frame[offset + 1] > frame[offset] + 50 && frame[offset + 1] > frame[offset + 2] + 50,
          'missing camera in MP4',
        );
      }
  }
  console.log('4 cameras and video, MP4 verified');
  assert.equal(summary.failed, 0, 'encoding failures');
}
module.exports = { duration, prepare, run };
