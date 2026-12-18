const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const { test } = require('node:test');

const source = fs.readFileSync(require.resolve('../src/engine/studio/stage.js'), 'utf8');
const QualityController = vm.runInNewContext(source + '\nQualityController;');

test('Automatic quality ignores isolated spikes and a static scene', () => {
  const quality = new QualityController();
  assert.equal(quality.profile.height, 1080);
  assert.equal(quality.profile.fps, 30);
  for (let i = 0; i < 60; i++) {
    assert.equal(quality.sample(10, 800, 0), false);
    assert.equal(quality.sample(0, 0, 0), false);
    assert.equal(quality.sample(4, 25, 0), false);
  }
  assert.equal(quality.index, 2);
});

test('Sustained round-trip or main thread delays step down, recovery waits for headroom', () => {
  const quality = new QualityController();
  for (let i = 0; i < 3; i++) quality.sample(20, 800, 0);
  assert.equal(quality.profile.height, 720);
  assert.equal(quality.profile.fps, 24);
  for (let i = 0; i < 3; i++) quality.sample(10, 10, 4);
  assert.equal(quality.profile.height, 540);
  assert.equal(quality.profile.fps, 15);
  for (let i = 0; i < 59; i++) assert.equal(quality.sample(15, 150, 0), false);
  assert.equal(quality.sample(15, 150, 0), true);
  assert.equal(quality.index, 1);
  for (let i = 0; i < 60; i++) quality.sample(24, 240, 0);
  assert.equal(quality.index, 2);
});

test('Manual quality survives load changes and can return to automatic', () => {
  const quality = new QualityController();
  quality.reset('eco');
  for (let i = 0; i < 180; i++) quality.sample(15, 25, 0);
  assert.equal(quality.index, 0);
  quality.reset('full');
  for (let i = 0; i < 10; i++) quality.sample(12, 950, 6);
  assert.equal(quality.index, 2);
  quality.reset('auto');
  for (let i = 0; i < 3; i++) quality.sample(12, 950, 6);
  assert.equal(quality.index, 1);
});

test('Keep 1080p while the panel delivers its target rate even near the time budget', () => {
  const quality = new QualityController();
  for (let i = 0; i < 60; i++) quality.sample(30, 960, 0, 1005);
  assert.equal(quality.index, 2);
});
