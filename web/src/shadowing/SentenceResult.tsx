/**
 * How the sentence was said (ADR 0110), the whole point of saying it: the score, the sentence with
 * every word coloured, and one word to fix. The worst one is open already; a tap opens another.
 */
import { type ReactNode, useState } from 'react';
import { t } from '../i18n/index.ts';
import { JudgedText, type JudgedWord } from '../speaking/JudgedText.tsx';
import { toneOf } from '../speaking/sounds.ts';
import { WordFix } from '../speaking/WordFix.tsx';
import { playPart } from './playPart.ts';
import type { ScoredWord } from './api.ts';
import type { Scored } from './useSentenceScore.ts';
import styles from './SentenceResult.module.css';

/** The words in the sentence's own spelling, with the text between them; extra words have no place. */
function placed(text: string, words: readonly ScoredWord[]) {
  const list: (JudgedWord & { at: number })[] = [];
  let end = 0;
  words.forEach((w, at) => {
    if (w.text_start === null || w.text_start < end) return;
    const missed = w.error === 'Omission';
    const own = text.slice(w.text_start, w.text_start + w.word.length);
    list.push({
      at,
      before: text.slice(end, w.text_start),
      text: own,
      score: w.score,
      tone: toneOf(w.score, w.error),
      missed,
    });
    end = w.text_start + w.word.length;
  });
  return { list, after: text.slice(end) };
}

interface Props {
  text: string;
  scored: Scored;
  recording: Blob;
  /** «Оригинал» and «Я»: the whole sentence, to compare. */
  children: ReactNode;
}

export function SentenceResult({ text, scored, recording, children }: Props) {
  const [chosen, setChosen] = useState<number | null>(null);

  if (scored.state !== 'done') {
    const title = { waiting: t.scoreWaiting, silent: t.scoreSilent, failed: t.scoreFailed }[scored.state];
    return (
      <section className={styles.sheet} role="status">
        <p className={styles.title} data-waiting={scored.state === 'waiting' || undefined}>
          {title}
        </p>
        <p className={styles.plain} lang="en">
          {text}
        </p>
        {scored.state !== 'waiting' && <div className={styles.listen}>{children}</div>}
      </section>
    );
  }

  const { result, sounds, before } = scored;
  const { list, after } = placed(text, result.words);
  // The worst word, a wrong sound first: that is what can be put right.
  const worst = list
    .filter((w) => w.tone !== 'good')
    .sort((a, b) => {
      const named = (w: { at: number }) => {
        const found = sounds[w.at];
        return Array.isArray(found) && found.some((s) => s.heard !== null) ? 0 : 1;
      };
      return named(a) - named(b) || a.score - b.score;
    })[0];
  const shown = chosen === null ? (worst ?? null) : (list[chosen] ?? null);
  const word = shown && result.words[shown.at];
  const tone = toneOf(result.score, null);

  return (
    <>
      <section className={styles.sheet} aria-label={t.speakingPronunciationResult}>
        <div className={styles.verdict} role="status">
          <span className={styles.score} data-tone={tone}>
            {result.score}
          </span>
          <div>
            <p className={styles.title}>{!worst ? t.resultGreat : tone === 'poor' ? t.resultAgain : t.resultNearly}</p>
            <p className={styles.sub}>
              {before !== null && before !== result.score
                ? t.resultBefore(before, result.score)
                : worst
                  ? t.resultStart(worst.text)
                  : t.resultAllRight}
            </p>
          </div>
        </div>
        <JudgedText
          words={list}
          after={after}
          chosen={shown ? list.indexOf(shown) : null}
          onChoose={(i) => {
            setChosen(i);
            if (list[i].tone !== 'good' && !list[i].missed) scored.ask(list[i].at);
          }}
        />
        <div className={styles.listen}>{children}</div>
      </section>
      {shown && word && (
        <WordFix
          key={shown.at}
          word={shown.text}
          tone={shown.tone}
          missed={shown.missed}
          sounds={sounds[shown.at] ?? null}
          onMine={
            word.start_ms !== null && word.end_ms !== null
              ? () => void playPart(recording, word.start_ms!, word.end_ms!)
              : undefined
          }
        />
      )}
    </>
  );
}
