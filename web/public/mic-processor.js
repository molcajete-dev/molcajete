// AudioWorkletProcessor that captures mono float audio in 20 ms 16-bit PCM frames.
class MolcajeteMicProcessor extends AudioWorkletProcessor {
  #buf = [];
  #frameSamples = Math.max(160, Math.round(sampleRate / 50));

  process(inputs) {
    const channel = inputs[0]?.[0];
    if (!channel) return true;
    for (let i = 0; i < channel.length; i++) {
      this.#buf.push(channel[i]);
    }
    while (this.#buf.length >= this.#frameSamples) {
      const pcm = new Int16Array(this.#frameSamples);
      for (let i = 0; i < this.#frameSamples; i++) {
        const s = Math.max(-1, Math.min(1, this.#buf[i]));
        pcm[i] = s < 0 ? s * 32768 : s * 32767;
      }
      this.#buf.splice(0, this.#frameSamples);
      this.port.postMessage(pcm, [pcm.buffer]);
    }
    return true;
  }
}

registerProcessor("molcajete-mic", MolcajeteMicProcessor);
