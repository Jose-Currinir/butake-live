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
  const browser = await chromium.launch({
    channel: 'chrome',
    headless: true,
    args: [
      '--use-fake-ui-for-media-stream',
      '--use-fake-device-for-media-stream',
      '--disable-background-timer-throttling',
      '--disable-renderer-backgrounding',
    ],
  });
  const app = spawn(
    process.env.STUDIO_APP ||
      (process.platform === 'win32' ? 'target/debug/midulive.exe' : 'target/debug/midulive'),
    ['--selftest', '--guests', '--secs', '28', '--benchmark-report', path.join(tmp, 'record.json')],
  );
  const exited = once(app, 'exit');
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
    await host.waitForSelector('.person button.primary:enabled');
    assert.equal(await host.textContent('#live'), 'Sin invitados');
    console.log('waiting room x2');
    await pause(1400);
    await host.locator('.person').first().locator('.primary').click();
    await host.locator('.person').last().locator('.primary').click();
    await a.waitForFunction(() => document.querySelector('#status').textContent === 'En escena');
    await pause(1300);
    await a.click('#share');
    await host.waitForFunction(() => document.querySelectorAll('.person video')[1].videoWidth === 640);
    await pause(1700);
    console.log('live and screen', await host.textContent('#live'), await host.textContent('#notice'));
    if (process.env.STUDIO_SCREENSHOT) {
      await host.screenshot({ path: process.env.STUDIO_SCREENSHOT, mask: [host.locator('#link')] });
    }
    await host.locator('.person').first().getByText('Silenciar').click();
    await a.waitForFunction(() => document.querySelector('#hint').textContent.includes('silenciado'));
    await pause(1400);
    await host.locator('.person').first().getByText('Reactivar sonido').click();
    await a.click('#share');
    await pause(1000);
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
