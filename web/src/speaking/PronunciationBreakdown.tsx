/**
 * How each word of an answer was said (ADR 0110). An answer is long, so what to fix comes first:
 * the word with a wrong sound (or the worst one), then the answer with only its weak words marked.
 */

import { useState } from 'react';
import { t } from '../i18n/index.ts';
import type { PronunciationWord } from './api.ts';
import { JudgedText } from './JudgedText.tsx';
import { toneOf } from './sounds.ts';
import { WordFix } from './WordFix.tsx';
import styles from './PronunciationBreakdown.module.css';

interface Props {
  words: PronunciationWord[];
}

export function PronunciationBreakdown({ words }: Props) {
  const [chosen, setChosen] = useState<number | null>(null);

  if (words.length === 0) {
    return <p className={styles.empty}>{t.speakingNeedMoreSpeech}</p>;
  }

  const said = words.filter((w) => w.error_type !== 'Insertion');
  const wrong = (at: number) => said[at].phonemes.some((p) => p.heard != null);
  const judged = said.map((w, i) => ({
    before: i ? ' ' : '',
    text: w.word,
    score: w.accuracy_score,
    tone: toneOf(w.accuracy_score, w.error_type),
    missed: w.error_type === 'Omission',
  }));
  // Red only where we can say what went wrong; other weak words are underlined, the rest plain.
  const marked = judged.map((w, at) => ({
    ...w,
    tone: wrong(at) ? ('poor' as const) : w.tone === 'poor' ? ('fair' as const) : ('good' as const),
  }));
  const worst = judged
    .map((w, at) => ({ ...w, at }))
    .filter((w) => w.tone !== 'good')
    .sort((a, b) => Number(wrong(b.at)) - Number(wrong(a.at)) || a.score - b.score)[0];
  const shown = chosen ?? worst?.at ?? null;

  return (
    <div className={styles.root}>
      {shown !== null && judged[shown] && (
        <WordFix
          key={shown}
          word={judged[shown].text}
          tone={judged[shown].tone}
          missed={judged[shown].missed}
          sounds={said[shown].phonemes}
        />
      )}
      <JudgedText words={marked} chosen={shown} onChoose={setChosen} size="body" />
    </div>
  );
}
