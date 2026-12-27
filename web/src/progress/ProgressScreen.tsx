import { useCallback, useEffect, useRef, useState } from 'react';
import { api, describeError } from '../lib/api.ts';
import { ask, recall, warm } from '../local/shown.ts';
import type { Knowledge as KnowledgeData, Progress } from '../lib/types.ts';
import { PrimaryButton } from '../ui/PrimaryButton.tsx';
import { Heatmap } from './Consistency.tsx';
import { Decks, Summary } from './Knowledge.tsx';
import styles from './ProgressScreen.module.css';
import { t } from '../i18n/index.ts';

/**
 * «Прогресс» (ADR 0034), read top to bottom: the answer at a glance — words I know, this week's
 * gain, the week's days — then each deck as a card with its goal, then the year's calendar.
 * Settings are behind ⚙, in the corner of every page (ADR 0042).
 */
/** Asked for once the app has opened, so «Прогресс» opens with it (ADR 0107). */
export const warmProgress = () => Promise.all([warm('progress', api.progress), warm('knowledge', api.knowledge)]);

function shownBefore(): { progress: Progress; knowledge: KnowledgeData } | null {
  const progress = recall<Progress>('progress');
  const knowledge = recall<KnowledgeData>('knowledge');
  return progress && knowledge ? { progress, knowledge } : null;
}

export function ProgressScreen({ onOpenDeck }: { onOpenDeck: (deckId: string) => void }) {
  // What it showed last, at once; the server's answer replaces it a moment later.
  const [loaded, setLoaded] = useState(shownBefore);
  const [error, setError] = useState<string | null>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);

  const load = useCallback(
    () =>
      Promise.all([ask('progress', api.progress), ask('knowledge', api.knowledge)]).then(
        ([progress, knowledge]) => setLoaded({ progress, knowledge }),
        // Shown already: what was shown stays, rather than an error over it.
        (caught: unknown) => {
          if (!shownBefore()) setError(describeError(caught));
        },
      ),
    [],
  );
  useEffect(() => {
    void load();
  }, [load]);
  // Focus goes to the heading once, as on a new page: moving it again on a later load (a retry,
  // development's double load) scrolled the page under the pointer and lost the day being read.
  const focused = useRef(false);
  useEffect(() => {
    if (!loaded || focused.current) return;
    focused.current = true;
    headingRef.current?.focus();
  }, [loaded]);

  if (error) {
    return (
      <div className={styles.screen}>
        <main className={styles.message}>
          <p role="alert">{error}</p>
          <PrimaryButton
            type="button"
            onClick={() => {
              setError(null);
              void load();
            }}
          >
            {t.tryAgain}
          </PrimaryButton>
        </main>
      </div>
    );
  }
  if (!loaded) {
    return (
      <div className={styles.screen}>
        <main className={styles.message} aria-busy="true">
          <p>{t.loading}</p>
        </main>
      </div>
    );
  }

  return (
    <div className={styles.screen}>
      <main className={styles.main}>
        <div className={styles.head}>
          <h1 ref={headingRef} tabIndex={-1} className={styles.title}>
            {t.progress}
          </h1>
        </div>
        <Summary data={loaded.knowledge} progress={loaded.progress} onPromiseChanged={() => void load()} />
        <Decks data={loaded.knowledge} onOpenDeck={onOpenDeck} />
        <Heatmap progress={loaded.progress} />
      </main>
    </div>
  );
}
