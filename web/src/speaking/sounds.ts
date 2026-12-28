/**
 * What helps with a sound (ADR 0110): an everyday word it is heard in, and how to make the ones
 * Russian speakers find hard. Signs are IPA, as the server names them.
 */
import { t } from '../i18n/index.ts';

const HEARD_IN: Record<string, string> = {
  θ: 'think', ð: 'mother', s: 'sun', z: 'zoo', w: 'we', v: 'very', f: 'fun', r: 'red', l: 'leg', h: 'hat',
  ŋ: 'sing', n: 'no', m: 'me', p: 'pen', b: 'bed', t: 'ten', d: 'dog', k: 'cat', ɡ: 'go', ʃ: 'she',
  ʒ: 'measure', tʃ: 'chair', dʒ: 'job', j: 'yes', æ: 'cat', e: 'bed', ɪ: 'sit', iː: 'see', ʌ: 'cup',
  ɑː: 'car', ɒ: 'hot', ɔː: 'four', ʊ: 'book', uː: 'too', ə: 'about', ɜː: 'bird', eɪ: 'day', aɪ: 'my',
  ɔɪ: 'boy', aʊ: 'now', əʊ: 'go', ɪə: 'here', eə: 'hair', ʊə: 'tour',
}; // prettier-ignore

export const heardIn = (sound: string): string | undefined => HEARD_IN[sound];

// A voiced sound said as its silent pair: what Russian does to the end of a word.
const SILENT: Record<string, string> = { b: 'p', d: 't', ɡ: 'k', v: 'f', z: 's', ʒ: 'ʃ', dʒ: 'tʃ' };

/** How to make the sound needed, when we have something useful to say. */
export function howTo(needed: string, heard: string): string | null {
  if (SILENT[needed] === heard) return t.howVoiced;
  const how: Record<string, string> = {
    θ: t.howTh,
    ð: t.howDh,
    w: t.howW,
    v: t.howV,
    r: t.howR,
    h: t.howH,
    ŋ: t.howNg,
    æ: t.howAe,
    ɪ: t.howShortI,
    iː: t.howLongI,
    ʌ: t.howAh,
    ɜː: t.howEr,
  };
  return how[needed] ?? null;
}

export type Tone = 'good' | 'fair' | 'poor';

/** One scale wherever a word is judged. */
export function toneOf(score: number, error: string | null | undefined): Tone {
  if (error === 'Omission' || score < 60) return 'poor';
  return score < 75 ? 'fair' : 'good';
}
