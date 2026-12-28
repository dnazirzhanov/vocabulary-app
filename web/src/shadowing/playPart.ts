/**
 * One word of a recording. Decoded first: a browser's own recording (WebM without a length) can't
 * be reliably sought in an <audio>, while decoded sound starts exactly where asked.
 */
const AROUND_MS = 60;
let context: AudioContext | null = null;
let playing: AudioBufferSourceNode | null = null;
let decoded: { of: Blob; sound: Promise<AudioBuffer> } | null = null;

export async function playPart(recording: Blob, startMs: number, endMs: number): Promise<void> {
  context ??= new AudioContext();
  const audio = context;
  void audio.resume(); // inside the tap, before any waiting: Safari wants it so
  if (decoded?.of !== recording) {
    decoded = { of: recording, sound: recording.arrayBuffer().then((data) => audio.decodeAudioData(data)) };
  }
  try {
    const sound = await decoded.sound;
    playing?.stop();
    playing = audio.createBufferSource();
    playing.buffer = sound;
    playing.connect(audio.destination);
    const from = Math.max(0, startMs - AROUND_MS) / 1000;
    playing.start(0, from, (endMs + AROUND_MS) / 1000 - from);
  } catch {
    decoded = null; // a later tap tries again
  }
}
