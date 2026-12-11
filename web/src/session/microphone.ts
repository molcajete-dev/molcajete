import {translate, type TranslateFn} from '../i18n';

export type MediaDeviceOption = {
  deviceId: string;
  label: string;
};

export function isMicrophoneSupported(): boolean {
  return (
    typeof navigator !== 'undefined' &&
    Boolean(navigator.mediaDevices?.getUserMedia) &&
    typeof AudioContext !== 'undefined'
  );
}

export function classifyMicrophoneError(err: unknown, t: TranslateFn = translate): string {
  if (err instanceof DOMException) {
    if (err.name === 'NotAllowedError' || err.name === 'PermissionDeniedError') {
      return t('session.devices.micDenied');
    }
    if (err.name === 'NotFoundError' || err.name === 'DevicesNotFoundError') {
      return t('session.devices.micNotFound');
    }
  }
  return t('session.devices.micError');
}

export async function listAudioInputDevices(): Promise<MediaDeviceOption[]> {
  if (typeof navigator === 'undefined' || !navigator.mediaDevices?.enumerateDevices) {
    return [];
  }
  const all = await navigator.mediaDevices.enumerateDevices();
  return all
    .filter(d => d.kind === 'audioinput' && d.deviceId)
    .map((d, index) => ({
      deviceId: d.deviceId,
      label: d.label || `Microphone ${index + 1}`,
    }));
}

export type MicrophoneStartOptions = {
  sampleRate?: number;
  deviceId?: string;
  onChunk: (pcm16: Uint8Array) => void;
  onEnded?: () => void;
};

export type MicrophoneStarted = {
  sampleRate: number;
  channels: number;
  devices: MediaDeviceOption[];
  selectedDeviceId: string;
};

/** Captures mono 16-bit PCM microphone audio via AudioWorklet. */
export class MicrophoneCapture {
  #stream: MediaStream | null = null;
  #ctx: AudioContext | null = null;
  #source: MediaStreamAudioSourceNode | null = null;
  #node: AudioWorkletNode | null = null;

  async start(options: MicrophoneStartOptions): Promise<MicrophoneStarted> {
    this.stop();

    const stream = await navigator.mediaDevices.getUserMedia({
      audio: {
        channelCount: 1,
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
        ...(options.deviceId ? {deviceId: {exact: options.deviceId}} : {}),
      },
    });

    try {
      const targetRate = options.sampleRate ?? 48000;
      const ctx = new AudioContext({sampleRate: targetRate, latencyHint: 'interactive'});
      try {
        await ctx.audioWorklet.addModule(new URL('mic-processor.js', document.baseURI).href);
        const node = new AudioWorkletNode(ctx, 'molcajete-mic', {
          numberOfInputs: 1,
          numberOfOutputs: 0,
          channelCount: 1,
          channelCountMode: 'explicit',
        });
        node.port.addEventListener('message', (event: MessageEvent<Int16Array>) => {
          const samples = event.data;
          if (!samples) return;
          options.onChunk(new Uint8Array(samples.buffer, samples.byteOffset, samples.byteLength));
        });
        node.port.start();

        const source = ctx.createMediaStreamSource(stream);
        source.connect(node);
        if (ctx.state !== 'running') {
          await ctx.resume();
        }

        const track = stream.getAudioTracks()[0];
        if (track && options.onEnded) {
          track.addEventListener('ended', options.onEnded, {once: true});
        }

        this.#stream = stream;
        this.#ctx = ctx;
        this.#source = source;
        this.#node = node;

        const devices = await listAudioInputDevices().catch(() => []);
        const selectedDeviceId = track?.getSettings().deviceId ?? options.deviceId ?? '';
        return {
          sampleRate: ctx.sampleRate,
          channels: 1,
          devices,
          selectedDeviceId,
        };
      } catch (err) {
        await ctx.close().catch(() => {});
        throw err;
      }
    } catch (err) {
      for (const track of stream.getTracks()) track.stop();
      throw err;
    }
  }

  stop(): void {
    if (this.#node) {
      this.#node.port.close();
      this.#node.disconnect();
      this.#node = null;
    }
    if (this.#source) {
      this.#source.disconnect();
      this.#source = null;
    }
    if (this.#stream) {
      for (const track of this.#stream.getTracks()) track.stop();
      this.#stream = null;
    }
    if (this.#ctx) {
      void this.#ctx.close().catch(() => {});
      this.#ctx = null;
    }
  }
}
