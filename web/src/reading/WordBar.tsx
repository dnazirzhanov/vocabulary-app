import { CheckIcon, CloseIcon } from '../ui/icons.tsx';
import { t, uiLanguage } from '../i18n/index.ts';
import styles from './Reading.module.css';

/** What just happened while choosing words: a set picked for me, or the word last tapped. */
export type Touched =
  { kind: 'picked'; count: number } | { kind: 'added' | 'removed' | 'name' | 'missing'; word: string; meaning: string };

/**
 * The bar under the text while its words are being chosen (ADR 0105): the last word tapped, its
 * meaning and what the tap did; until then, what a tap does. Always the same height, so the text
 * never moves under the finger.
 */
export function WordBar({ count, touched, onDone }: { count: number; touched: Touched | null; onDone: () => void }) {
  const word = touched && touched.kind !== 'picked' ? touched : null;
  const picked = touched?.kind === 'picked' ? touched.count : null;
  return (
    <div className={styles.wordBar} lang={uiLanguage}>
      <div className={styles.wordBarText} role="status">
        {word ? (
          <>
            <p className={styles.wordBarMain}>
              <strong lang="en">{word.word}</strong>
              {word.meaning && ` — ${word.meaning}`}
            </p>
            <p className={styles.wordBarNote} data-kind={word.kind}>
              {word.kind === 'added' && <CheckIcon aria-hidden="true" />}
              {word.kind === 'removed' && <CloseIcon aria-hidden="true" />}
              {{ added: t.nowInWords, removed: t.nowNotInWords, name: t.nameNotAWord, missing: t.noMeaning }[word.kind]}
            </p>
          </>
        ) : (
          <>
            {picked !== null && (
              <p className={styles.wordBarMain}>{picked > 0 ? t.wordsPickedForMe(picked) : t.noNewWords}</p>
            )}
            <p className={styles.wordBarNote}>{t.tapToChoose}</p>
          </>
        )}
      </div>
      <button type="button" className={styles.wordBarDone} onClick={onDone}>
        {t.readingDone} · {count}
      </button>
    </div>
  );
}
