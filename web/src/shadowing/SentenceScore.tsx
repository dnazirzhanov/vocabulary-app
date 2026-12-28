/** The score of a sentence just said, and its weakest words with the sounds to fix (ADR 0110). */
import { t } from '../i18n/index.ts';
import { SoundNotes } from '../speaking/SoundNotes.tsx';
import type { ScoredWord } from './api.ts';
import type { Scored } from './useSentenceScore.ts';
import styles from './SentenceScore.module.css';

export type Tone = 'good' | 'fair' | 'poor';

export function toneOf(word: Pick<ScoredWord, 'score' | 'error'>): Tone {
  if (word.error === 'Omission' || word.score < 60) return 'poor';
  return word.score < 80 ? 'fair' : 'good';
}

export function SentenceScore({ scored }: { scored: Scored }) {
  if (scored.state !== 'done') {
    const text = { waiting: t.scoreWaiting, silent: t.scoreSilent, failed: t.scoreFailed }[scored.state];
    return (
      <p role="status" className={styles.note} data-waiting={scored.state === 'waiting' || undefined}>
        {text}
      </p>
    );
  }
  const { result, sounds } = scored;
  // Only words with something to fix: right, or not named yet, says nothing here.
  const named = result.words.flatMap((word, at) =>
    sounds[at]?.some((s) => s.heard !== null) ? [{ word, sounds: sounds[at], at }] : [],
  );
  return (
    <div role="status" className={styles.result}>
      <p className={styles.score} data-tone={toneOf({ score: result.score, error: null })}>
        <span className={styles.label}>{t.speakingPronunciationResult}</span> {result.score}%
      </p>
      {named.map((n) => (
        <p key={n.at} className={styles.word}>
          <b lang="en">{n.word.word}</b> <SoundNotes sounds={n.sounds} />
        </p>
      ))}
    </div>
  );
}
