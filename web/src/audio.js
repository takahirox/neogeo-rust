let context;
let gain;
let queueEnd = 0;
let sources = new Set();
let volume = 1;
let muted = false;

export function settings(value, mute) {
  volume = value;
  muted = mute;
  if (gain) gain.gain.value = muted ? 0 : volume;
  if (muted) clear();
}

export async function unlock() {
  if (!context) {
    context = new AudioContext({ latencyHint: "interactive" });
    gain = context.createGain();
    gain.gain.value = muted ? 0 : volume;
    gain.connect(context.destination);
  }
  await context.resume();
}

export function clear(suspend = false) {
  for (const source of sources) {
    source.stop();
    source.disconnect();
  }
  sources = new Set();
  queueEnd = 0;
  if (suspend && context?.state === "running") void context.suspend().catch(() => {});
}

export function append(samples, rate) {
  if (muted || !samples.length || context?.state !== "running") return;
  const time = context.currentTime;
  if (queueEnd > time + 0.10) return;
  const buffer = context.createBuffer(2, samples.length / 2, rate);
  for (let channel = 0; channel < 2; channel++) {
    const out = buffer.getChannelData(channel);
    for (let i = 0; i < out.length; i++) out[i] = samples[i * 2 + channel] / 32768;
  }
  const source = context.createBufferSource();
  source.buffer = buffer;
  source.connect(gain);
  source.onended = () => {
    sources.delete(source);
    source.disconnect();
  };
  sources.add(source);
  const start = queueEnd >= time ? queueEnd : time + 0.027;
  source.start(start);
  queueEnd = start + buffer.duration;
}
