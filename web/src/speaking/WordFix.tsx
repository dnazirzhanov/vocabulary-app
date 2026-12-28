/**
 * One word and how to say it better (ADR 0110): its letters with the wrong ones marked, what was
 * heard and what is needed as two tiles, how to make the sound, and both ways of saying it to hear.
 * One mistake at a time: the first wrong sound leads, others are only marked in the word.
 */
import { t } from '../i18n/index.ts';
import { playAudio } from '../lib/audio.ts';
import { PlayIcon } from '../shadowing/AudioPlayer.tsx';
import { heardIn, howTo, type Tone } from './sounds.ts';
import styles from './WordFix.module.css';

/** One sound of the word: what was needed, the letters that make it, and what was heard if wrong. */
export interface NamedSound {
  phoneme: string;
  letters?: string | null;
  heard?: string | null;
}

interface Props {
  word: string;
  tone: Tone;
  /** Left out of the sentence altogether. */
  missed?: boolean;
  /** Its sounds; 'waiting' while they are being found out; null when they can't be. */
  sounds: readonly NamedSound[] | 'waiting' | null;
  /** Plays the learner's own saying of it. */
  onMine?: () => void;
}

export function WordFix({ word, tone, missed = false, sounds, onMine }: Props) {
  const known = Array.isArray(sounds) ? (sounds as readonly NamedSound[]) : [];
  const wrong = known.filter((s) => s.heard != null);
  const first = wrong[0];
  const spelled = known.length > 0 && known.every((s) => s.letters);
  const advice = missed
    ? t.fixMissed
    : tone === 'good' && !first
      ? t.fixGood
      : sounds === 'waiting'
        ? t.fixWaiting
        : first
          ? first.heard
            ? howTo(first.phoneme, first.heard)
            : t.fixSoundMissed
          : t.fixClearer;

  return (
    <section className={styles.fix} data-tone={first ? 'poor' : tone} aria-live="polite" aria-label={word}>
      <div className={styles.top}>
        <h2 className={styles.word} lang="en">
          {spelled
            ? known.map((s, i) => (
                <span key={i} className={s.heard != null ? styles.wrong : undefined}>
                  {s.letters}
                </span>
              ))
            : word}
        </h2>
        <div className={styles.listen}>
          <button type="button" onClick={() => void playAudio('words', word.toLowerCase(), word)}>
            <PlayIcon /> {t.fixRight}
          </button>
          {onMine && !missed && (
            <button type="button" onClick={onMine}>
              <PlayIcon /> {t.spMe}
            </button>
          )}
        </div>
      </div>

      {first && (
        <div className={styles.swap}>
          <Tile label={t.fixHeard} sound={first.heard || '—'} tone="poor" word={word} />
          <span className={styles.arrow} aria-hidden="true">
            →
          </span>
          <Tile label={t.fixNeeded} sound={first.phoneme} tone="good" word={word} />
        </div>
      )}
      {advice && (
        <p className={styles.advice} data-waiting={(sounds === 'waiting' && !missed && tone !== 'good') || undefined}>
          {advice}
        </p>
      )}
    </section>
  );
}

function Tile({ label, sound, tone, word }: { label: string; sound: string; tone: Tone; word: string }) {
  const found = heardIn(sound);
  const example = found === word.toLowerCase() ? undefined : found; // «this, as in this» helps no one
  return (
    <div className={styles.tile} data-tone={tone}>
      <span className={styles.label}>{label}</span>
      <span className={styles.sound}>{sound}</span>
      {example && <span className={styles.example}>{t.fixAsIn(example)}</span>}
    </div>
  );
}
