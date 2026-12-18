// 20 ms of 48 kHz mono PCM per message. The first byte identifies audio.
class ProgramAudio extends AudioWorkletProcessor {
  constructor() {
    super();
    this.offset = 0;
    this.block = new Uint8Array(1921);
    this.block[0] = 2;
    this.view = new DataView(this.block.buffer);
  }
  process(inputs) {
    const channels = inputs[0];
    if (!channels.length) return true;
    for (let i = 0; i < channels[0].length; i++) {
      let sample = channels[0][i];
      for (let ch = 1; ch < channels.length; ch++) sample += channels[ch][i];
      sample /= channels.length;
      this.view.setInt16(1 + 2 * this.offset++, Math.max(-1, Math.min(1, sample)) * 32767, true);
      if (this.offset === 960) {
        this.port.postMessage(this.block);
        this.offset = 0;
      }
    }
    return true;
  }
}
registerProcessor('program-audio', ProgramAudio);
