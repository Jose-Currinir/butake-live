const stress = require('./stress-guests.cjs');
const { chromium } = require('playwright-core');
const { spawn, execFileSync } = require('node:child_process');
const { once } = require('node:events');
const { createInterface } = require('node:readline');
const assert = require('node:assert/strict');
const os = require('node:os');
const path = require('node:path');
const fs = require('node:fs');
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
(async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'guest-studio-'));
  const extraArgs = stress.prepare(tmp);
  const browser = await chromium.launch({
    channel: 'chrome',
    headless: true,
    ignoreDefaultArgs: [
      '--disable-background-timer-throttling',
      '--disable-renderer-backgrounding',
      '--disable-backgrounding-occluded-windows',
    ],
    args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream=fps=30'],
  });
  const app = spawn(
    process.env.STUDIO_APP ||
      (process.platform === 'win32' ? 'target/debug/midulive.exe' : 'target/debug/midulive'),
    [
      '--selftest',
      '--guests',
      ...extraArgs,
      '--secs',
      String(stress.duration ? stress.duration + 20 : 28),
      '--benchmark-report',
      path.join(tmp, 'record.json'),
    ],
  );
  // Wait for stdout to drain as well. The MP4 path is the final line.
  const exited = once(app, 'close');
  app.stderr.resume();
  let link, file;
  const stdout = createInterface({ input: app.stdout });
  stdout.on('line', (line) => {
    if (line.startsWith('STUDIO ')) link = line.slice(7);
    else if (line.startsWith('ARCHIVO ')) file = line.slice(8);
    else if (line.includes('FALLO')) console.error(line);
  });
  const errors = [];
  const page = async () => {
    const p = await browser.newPage({ viewport: { width: 1240, height: 800 } });
    p.setDefaultTimeout(8000);
    p.on('pageerror', (e) => {
      errors.push(e.message);
      console.error('pageerror', e.message);
    });
    p.on('console', (m) => {
      if (m.type() === 'error') console.error(m.text().split('http')[0]);
    });
    return p;
  };
  try {
    for (let i = 0; i < 160 && !link; i++) await pause(100);
    assert.ok(link, 'Studio URL missing');
    const host = await page();
    await host.addInitScript(() => {
      const send = Worker.prototype.postMessage;
      window.transfer = { frames: 0, bytes: 0, peakPending: 0 };
      let pending = 0;
      Worker.prototype.postMessage = function (data, ...args) {
        if (!this.tracked) {
          this.tracked = true;
          this.addEventListener('message', ({ data }) => {
            if (data.type === 'frame') pending--;
            if (data.type === 'tick') window.transfer.maxAudioGapMs = data.maxAudioGapMs;
          });
        }
        if (data instanceof ArrayBuffer) {
          window.transfer.peakPending = Math.max(window.transfer.peakPending, ++pending);
          window.transfer.frames++;
          window.transfer.bytes += data.byteLength;
        }
        return send.call(this, data, ...args);
      };
    });
    await host.goto(link);
    await host.waitForFunction(() => document.getElementById('link').value.includes('#guest='));
    const url = await host.inputValue('#link');
    console.log('host ready');
    async function join(name) {
      const g = await page();
      await g.addInitScript(() => {
        // A constant tone makes it possible to distinguish mute from a random gap.
        const media = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
        navigator.mediaDevices.getUserMedia = async (constraints) => {
          if (!constraints.audio) return media(constraints);
          const context = new AudioContext();
          await context.resume();
          const tone = context.createOscillator();
          const dest = context.createMediaStreamDestination();
          tone.connect(dest);
          tone.start();
          window.testTone = context;
          return dest.stream;
        };
        navigator.mediaDevices.getDisplayMedia = async () => {
          const c = document.createElement('canvas');
          c.width = 640;
          c.height = 360;
          const ctx = c.getContext('2d');
          setInterval(() => {
            ctx.fillStyle = '#008aff';
            ctx.fillRect(0, 0, 640, 360);
            ctx.fillStyle = '#fff';
            ctx.font = '50px sans-serif';
            ctx.fillText('Demo  ·  ' + Math.floor(performance.now()), 42, 100);
          }, 60);
          return c.captureStream(15);
        };
      });
      await g.goto(url);
      await g.fill('#name', name);
      await g.click('#cam');
      await g.waitForSelector('#cam:enabled');
      if (name === 'Alicia') {
        await g.click('#mic');
        await g.waitForSelector('#mic:enabled');
      }
      await g.click('#join');
      await g.waitForFunction(() => document.getElementById('status').textContent === 'En espera');
      return g;
    }
    const a = await join('Alicia');
    const b = await join('Dani');
    const extra = stress.duration || process.env.STUDIO_FOUR ? [await join('Ana'), await join('Joel')] : [];
    // Exercise a real offer/answer with fresh ICE credentials, without
    // disrupting the test machine's network or touching real devices.
    await b.evaluate(() => {
      const pc = guestPeer.pc;
      window.previousOffer = pc.localDescription.sdp.match(/a=ice-ufrag:(.+)/)[1];
      Object.defineProperty(pc, 'connectionState', { value: 'failed', configurable: true });
      pc.dispatchEvent(new Event('connectionstatechange'));
    });
    await b.waitForFunction(
      () =>
        guestPeer.pc.localDescription.sdp.match(/a=ice-ufrag:(.+)/)[1] !== window.previousOffer &&
        guestPeer.pc.signalingState === 'stable',
    );
    await b.evaluate(() => {
      delete guestPeer.pc.connectionState;
      guestPeer.pc.dispatchEvent(new Event('connectionstatechange'));
    });
    await b.waitForFunction(() => document.querySelector('#status').textContent === 'En espera');
    console.log('ICE restart OK');
    await host.waitForSelector('.person button.primary:enabled');
    assert.equal(await host.textContent('#live'), 'Sin invitados');
    console.log('waiting room', await host.textContent('#count'));
    assert.equal(await host.evaluate(() => window.transfer.frames), 0);
    await pause(1400);
    for (const take of await host.locator('.person .primary').all()) await take.click();
    await a.waitForFunction(() => document.querySelector('#status').textContent === 'En escena');
    if (stress.duration) {
      await stress.run({
        host,
        exited,
        record: path.join(tmp, 'record.json'),
        errors,
        recording: () => file,
      });
      if (
        path.dirname(fs.realpathSync(file)) === fs.realpathSync(path.join(os.tmpdir(), 'midulive-selftest'))
      )
        fs.unlinkSync(file);
      return;
    }
    await pause(1300);
    // The host UI can stall while the audio clock keeps running.
    await host.evaluate(() => {
      const until = performance.now() + 650;
      while (performance.now() < until) {}
    });
    await pause(200);
    assert.ok(await host.evaluate(() => window.transfer.maxAudioGapMs < 500), 'Audio followed a page stall');
    await a.click('#share');
    await host.waitForFunction(() => document.querySelectorAll('.person video')[1].videoWidth === 640);
    await pause(1700);
    assert.equal(await host.textContent('#live'), 2 + extra.length + ' en escena');
    assert.ok(await a.isVisible('#pip'));
    for (const page of [a, host]) {
      await page.setViewportSize({ width: 375, height: 812 });
      assert.ok(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
        'mobile overflow',
      );
      await page.setViewportSize({ width: 1240, height: 800 });
    }
    console.log('live and screen', await host.textContent('#live'), await host.textContent('#notice'));
    if (process.env.STUDIO_SCREENSHOT) {
      await a.screenshot({ path: process.env.STUDIO_SCREENSHOT + '.guest.png' });
      await host.screenshot({
        path: process.env.STUDIO_SCREENSHOT,
        mask: [host.locator('#link')],
        maskColor: '#101118',
        fullPage: true,
      });
    }
    await host.locator('.person').first().getByText('Silenciar').click();
    await a.waitForFunction(() => document.querySelector('#hint').textContent.includes('silenciado'));
    // Change quality while muted and force a real context loss when available.
    const setQuality = async (mode, height) => {
      await host.selectOption('#quality', mode);
      const baseline = await host.evaluate(() => window.transfer.frames);
      await host.waitForFunction(
        ({ height, baseline }) =>
          stage.height === height && window.transfer.frames > baseline + 2 && delivered > 0,
        { height, baseline },
      );
    };
    await setQuality('eco', 540);
    await a.waitForFunction(() => guestPeer.profile === 0);
    const lost = await host.evaluate(() => {
      if (document.querySelector('#renderer').textContent !== 'WebGL 2') return false;
      const ext = stage.getContext('webgl2').getExtension('WEBGL_lose_context');
      ext?.loseContext();
      return !!ext;
    });
    if (lost) await host.waitForFunction(() => document.querySelector('#renderer').textContent === 'Canvas');
    await setQuality('full', 1080);
    await a.waitForFunction(() => guestPeer.profile === 2);
    await setQuality('auto', 1080);
    console.log('eco, full, auto and fallback OK', await host.textContent('#renderer'));
    await pause(1400);
    await host.locator('.person').first().getByText('Reactivar sonido').click();
    await a.click('#share');
    await pause(1000);
    for (const g of extra) await g.click('#exit');
    await host.waitForFunction(() => document.querySelectorAll('.person').length === 2);
    await host.locator('.person').last().locator('.danger').click();
    await b.waitForFunction(() => document.querySelector('#status').textContent === 'Desconectado');
    await host.waitForFunction((old) => document.querySelector('#link').value !== old, url);
    const interim = await host.inputValue('#link');
    await host.click('#renew');
    await host.waitForFunction((old) => document.querySelector('#link').value !== old, interim);
    await host.waitForFunction((old) => document.querySelector('#link').value !== old, url);
    const c = await page();
    await c.goto(url);
    await c.fill('#name', 'Caducada');
    await c.click('#join');
    await c.waitForFunction(() => document.querySelector('#status').textContent === 'Desconectado');
    await host.locator('.person').first().locator('.primary').click();
    assert.equal(await host.textContent('#live'), 'Sin invitados');
    const transfer = await host.evaluate(() => window.transfer);
    console.log(transfer);
    assert.equal(transfer.peakPending, 1);
    assert.ok(transfer.frames > 40 && transfer.bytes / transfer.frames < 200000);
    await pause(300);
    assert.equal(await host.evaluate(() => window.transfer.frames), transfer.frames);
    await pause(1400);
    await host.click('#exit');
    await a.waitForFunction(() => document.querySelector('#status').textContent === 'Desconectado');
    assert.deepEqual(errors, []);
    console.log('mute, remove, renew, clear, end OK');
    const [code] = await exited;
    assert.equal(code, 0);
    assert.ok(file);
    const ffmpeg = process.env.FFMPEG || 'ffmpeg';
    const decode = (...args) =>
      execFileSync(ffmpeg, ['-v', 'error', '-xerror', '-i', file, ...args, 'pipe:1'], {
        maxBuffer: 8 * 1024 * 1024,
      });
    const pcm = decode('-vn', '-ac', '1', '-ar', '8000', '-f', 's16le');
    // Peak over 100 ms. Verify silence in lobby, sound, mute, sound and exit.
    let sequence = '';
    for (let i = 0; i + 1600 <= pcm.length; i += 1600) {
      let peak = 0;
      for (let j = i; j < i + 1600; j += 2) peak = Math.max(peak, Math.abs(pcm.readInt16LE(j)));
      sequence += peak > 500 ? '1' : '0';
    }
    assert.match(sequence, /^0{10,}1{12,}0{6,}1{4,}0{10,}$/, 'unexpected recorded audio: ' + sequence);
    const rgb = decode('-an', '-vf', 'fps=4,scale=16:9', '-pix_fmt', 'rgb24', '-f', 'rawvideo');
    let slides = 0;
    for (let i = 0; i + 432 <= rgb.length; i += 432) {
      const offset = i + (4 * 16 + 5) * 3;
      if (rgb[offset] < 50 && rgb[offset + 1] > 90 && rgb[offset + 2] > 220) slides++;
    }
    assert.ok(slides >= 3, 'the shared screen was not present in the MP4');
    console.log('Audio and shared screen verified in the recording');
    // Only clean the selftest recording generated in the temporary directory.
    if (path.dirname(fs.realpathSync(file)) === fs.realpathSync(path.join(os.tmpdir(), 'midulive-selftest')))
      fs.unlinkSync(file);
  } finally {
    await browser.close();
    app.kill();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
})().catch((e) => {
  console.error(e.message.replace(/#[^\s]+=[a-f0-9]{48}/g, '#private'));
  process.exitCode = 1;
});
