import { useEffect, useRef, useState } from 'react';
import type { Recording } from '../speaking/audio/AudioRecorder.ts';
import { scoreSentence, ScoringError, type SentenceScore, type Sound, wordSounds } from './api.ts';

/** How many weak words get their sounds named: each is one more check of a second or three. */
const NAMED = 3;

export type Scored =
  | { state: 'waiting' }
  | { state: 'silent' }
  | { state: 'failed' }
  | {
      state: 'done';
      result: SentenceScore;
      /** By the word's place in the result; absent: not to be named. */
      sounds: Record<number, Sound[] | 'waiting' | null>;
      /** This sentence's score the time before, to see the progress. */
      before: number | null;
      /** Names the sounds of one more word, when the learner opens it. */
      ask: (at: number) => void;
    };

// The server has no scoring set up: not asked again this visit.
let off = false;

/**
 * The recording's score as soon as there is one, then the sounds of its weakest words one by one
 * (ADR 0110). Null when there is nothing to say: no recording, or scoring is off. A new recording
 * or sentence drops what was still on its way.
 */
export function useSentenceScore(exerciseId: string, index: number, recording: Recording | null): Scored | null {
  const [found, setFound] = useState<{ of: Recording; scored: Scored | null } | null>(null);
  const last = useRef(new Map<number, number>());

  useEffect(() => {
    if (!recording || off) return;
    let current = true;
    const show = (scored: Scored | null) => current && setFound({ of: recording, scored });
    void (async () => {
      let result: SentenceScore;
      try {
        result = await scoreSentence(exerciseId, index, recording);
      } catch (error) {
        const code = error instanceof ScoringError ? error.message : '';
        if (code === 'scoring_off') off = true;
        show(off ? null : { state: code === 'no_speech' ? 'silent' : 'failed' });
        return;
      }
      if (!current) return;
      const before = last.current.get(index) ?? null;
      last.current.set(index, result.score);
      const weak = result.words
        .map((word, at) => ({ word, at }))
        .filter(({ word }) => word.name_sounds)
        .sort((a, b) => a.word.score - b.word.score)
        .slice(0, NAMED);
      const sounds: Record<number, Sound[] | 'waiting' | null> = Object.fromEntries(
        weak.map(({ at }) => [at, 'waiting' as const]),
      );
      const showDone = () => show({ state: 'done', result, sounds: { ...sounds }, before, ask });
      const find = async (at: number) => {
        // The score stands without this word's sounds.
        sounds[at] = await wordSounds(exerciseId, index, recording, result.words[at]).catch(() => null);
        showDone();
      };
      const ask = (at: number) => {
        const word = result.words[at];
        if (at in sounds || !word.name_sounds) return;
        sounds[at] = 'waiting';
        showDone();
        void find(at);
      };
      showDone();
      for (const { at } of weak) {
        if (!current) return;
        await find(at);
      }
    })();
    return () => {
      current = false;
    };
  }, [exerciseId, index, recording]);

  if (!recording || off) return null;
  return found?.of === recording ? found.scored : { state: 'waiting' };
}
