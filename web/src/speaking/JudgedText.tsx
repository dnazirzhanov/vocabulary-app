/** What was said, every word coloured by how it was said (ADR 0110); a tap opens that word. */
import type { Tone } from './sounds.ts';
import styles from './JudgedText.module.css';

export interface JudgedWord {
  /** What stands before it: a space, punctuation. */
  before: string;
  text: string;
  score: number;
  tone: Tone;
  missed: boolean;
}

export function JudgedText({
  words,
  after = '',
  chosen,
  onChoose,
  size = 'large',
}: {
  words: readonly JudgedWord[];
  after?: string;
  chosen: number | null;
  onChoose: (at: number) => void;
  size?: 'large' | 'body';
}) {
  return (
    <p className={styles.text} data-size={size} lang="en">
      {words.map((w, i) => (
        <span key={i}>
          {w.before}
          <button
            type="button"
            className={styles.word}
            data-tone={w.tone}
            data-missed={w.missed || undefined}
            aria-pressed={chosen === i}
            aria-label={`${w.text} ${Math.round(w.score)}%`}
            onClick={() => onChoose(i)}
          >
            {w.text}
          </button>
        </span>
      ))}
      {after}
    </p>
  );
}
