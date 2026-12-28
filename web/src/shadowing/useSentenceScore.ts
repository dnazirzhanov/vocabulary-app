import { useEffect, useState } from 'react';
import type { Recording } from '../speaking/audio/AudioRecorder.ts';
import { scoreSentence, ScoringError, type SentenceScore, type Sound, wordSounds } from './api.ts';

/** How many weak words get their sounds named: each is one more check of a second or three. */
const NAMED = 2;

export type Scored =
  | { state: 'waiting' }
  | { state: 'silent' }
  | { state: 'failed' }
  | { state: 'done'; result: SentenceScore; sounds: Record<number, Sound[]> };

// The server has no scoring set up: not asked again this visit.
let off = false;

/**
 * The recording's score as soon as there is one, then the sounds of its weakest words one by one
 * (ADR 0110). Null when there is nothing to say: no recording, or scoring is off. A new recording
 * or sentence drops what was still on its way.
 */
export function useSentenceScore(exerciseId: string, index: number, recording: Recording | null): Scored | null {
  const [found, setFound] = useState<{ of: Recording; scored: Scored | null } | null>(null);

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
      const sounds: Record<number, Sound[]> = {};
      show({ state: 'done', result, sounds: {} });
      const weak = result.words
        .map((word, at) => ({ word, at }))
        .filter(({ word }) => word.name_sounds)
        .sort((a, b) => a.word.score - b.word.score)
        .slice(0, NAMED);
      for (const { word, at } of weak) {
        if (!current) return;
        try {
          sounds[at] = await wordSounds(exerciseId, index, recording, word);
          show({ state: 'done', result, sounds: { ...sounds } });
        } catch {
          // The score stands without this word's sounds.
        }
      }
    })();
    return () => {
      current = false;
    };
  }, [exerciseId, index, recording]);

  if (!recording || off) return null;
  return found?.of === recording ? found.scored : { state: 'waiting' };
}
