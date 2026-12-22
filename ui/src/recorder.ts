// Records the microphone and cuts what it hears into phrases at the pauses.

/** Samples a second that the model wants. */
const RATE = 16_000;
const BLOCK = 2048;
/** How quiet a block must be to count as a pause, at the least. */
const FLOOR = 0.008;
/** A phrase ends after this much quiet, in samples. */
const PAUSE = RATE * 0.8;
/** Shorter sounds are a click or a cough. */
const SHORTEST = RATE * 0.3;
/** A speaker who never pauses is cut here. */
const LONGEST = RATE * 15;
/** How much new sound makes the phrase so far worth sending again. */
const STEP = RATE * 0.6;
/** Kept from before the first loud block, so that the first letter is not cut off. */
const LEAD = 2;

export type Recorder = {
  /** Closes the microphone. With `keep`, what was being said is still handed over. */
  stop: (keep: boolean) => void;
};

/**
 * Opens the microphone. `phrase` gets 16-bit sound of the phrase so far while it is said, and
 * with `done` when the speaker pauses. `silent` is called once if nobody has said anything for `limit` milliseconds.
 */
export async function record(
  phrase: (sound: Uint8Array, done: boolean) => void,
  silent: () => void,
  limit: number,
): Promise<Recorder> {
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
  });
  const context = new AudioContext({ sampleRate: RATE });
  const source = context.createMediaStreamSource(stream);
  // Deprecated, but a worklet needs a script file of its own, which the content policy of the
  // window would have to allow. This runs only while the microphone is open.
  const node = context.createScriptProcessor(BLOCK, 1, 1);

  let blocks: Float32Array[] = [];
  let length = 0;
  let quiet = 0;
  let idle = 0;
  let speaking = false;
  let noise = FLOOR / 3;
  let open = true;
  let sent = 0;

  const pack = () => {
    const sound = new Int16Array(length);
    let at = 0;
    for (const block of blocks) {
      for (const sample of block) sound[at++] = Math.max(-1, Math.min(1, sample)) * 0x7fff;
    }
    return new Uint8Array(sound.buffer);
  };
  const hand = () => {
    if (speaking && length - quiet >= SHORTEST) phrase(pack(), true);
    sent = 0;
    blocks = [];
    length = 0;
    quiet = 0;
    speaking = false;
  };

  node.onaudioprocess = (event) => {
    if (!open) return;
    const block = event.inputBuffer.getChannelData(0).slice();
    const level = Math.sqrt(block.reduce((sum, sample) => sum + sample * sample, 0) / block.length);
    const loud = level > Math.max(FLOOR, noise * 3);
    if (!loud) noise = noise * 0.95 + level * 0.05;
    blocks.push(block);
    length += block.length;
    if (loud) {
      speaking = true;
      quiet = 0;
      idle = 0;
    } else {
      quiet += block.length;
      idle += block.length;
    }
    if (!speaking) {
      while (blocks.length > LEAD) length -= blocks.shift()?.length ?? 0;
      quiet = length;
    } else if (quiet >= PAUSE || length >= LONGEST) hand();
    else if (length - sent >= STEP && length - quiet >= SHORTEST) {
      sent = length;
      phrase(pack(), false);
    }
    if (idle >= (limit / 1000) * RATE) {
      idle = -Infinity;
      silent();
    }
  };
  source.connect(node);
  node.connect(context.destination);

  return {
    stop: (keep) => {
      if (!open) return;
      open = false;
      if (keep) hand();
      node.disconnect();
      source.disconnect();
      stream.getTracks().forEach((track) => track.stop());
      void context.close();
    },
  };
}
