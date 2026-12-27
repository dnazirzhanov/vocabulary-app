import { withSnapshot } from '../local/session.ts';
import { study } from '../study/device.ts';
import type { DayPlan } from '../study/plan.ts';
import { useCallback, useEffect, useRef, useState } from 'react';
import { rich } from '../i18n/rich.tsx';
import { api, ApiError, describeError } from '../lib/api.ts';
import { reportError } from '../lib/report.ts';
import { wordsLabel } from '../lib/pace.ts';
import { deckStages } from '../lib/deckStages.ts';
import { studyLabel } from '../lib/today.ts';
import type { AssignedGroup, DeckStats, GroupSummary, Pace, Session } from '../lib/types.ts';
import { useAsyncAction } from '../lib/useAsyncAction.ts';
import { SuggestionCard } from '../home/SuggestionCard.tsx';
import { PausedSpelling } from '../spelling/PausedSpelling.tsx';
import { SpellingModes } from '../spelling/SpellingModes.tsx';
import { DailyPace, ExtraWords, Practice } from './DeckPace.tsx';
import { ListRow, ListSection } from '../ui/List.tsx';
import { wordsOf } from '../words/WordsScreen.tsx';
import type { DeckWord } from '../lib/types.ts';
import { DeleteDeck } from './DeleteDeck.tsx';
import { GiveButton } from './GiveButton.tsx';
import { GiveDialog } from './GiveDialog.tsx';
import { BackIcon, PencilIcon } from '../ui/icons.tsx';
import { LinkButton } from '../ui/LinkButton.tsx';
import { PrimaryButton } from '../ui/PrimaryButton.tsx';
import styles from './DeckScreen.module.css';
import { t } from '../i18n/index.ts';

/** How many of a deck's words its page shows. */
const PREVIEW_WORDS = 5;

type Loaded = {
  stats: DeckStats;
  active: Session | null;
  pace: Pace | null;
  /** Today in the deck as this device plans it (with or without a connection). */
  today: DayPlan | null;
  /** My groups I can share this deck with; `given`: those that have it (ADR 0036). */
  groups: GroupSummary[];
  given: AssignedGroup[];
};

interface DeckScreenProps {
  deckId: string;
  backLabel: string;
  onBack: () => void;
  /** A session started or resumed from here; `deckId` is the deck it belongs to. */
  onSession: (session: Session, deckId: string) => void;
  /** Its words; `mine`: my own deck, which is edited from there (ADR 0051). */
  onWords: (deckId: string, title: string, mine: boolean) => void;
  /** My own deck: straight to adding words (its editor). */
  onAddWords: (deckId: string) => void;
  /** My own deck, deleted from the end of its page. */
  onDeleted: () => void;
}

/**
 * A deck's page (ADR 0020): where I am with it — words met and remembered well, today's cards in
 * Anki's three numbers, its own new words a day (ADR 0028) — and one button that studies this
 * deck, within today's pace. More words today are one tap further.
 */
export function DeckScreen({ deckId, backLabel, onBack, onSession, onWords, onAddWords, onDeleted }: DeckScreenProps) {
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [modesOpen, setModesOpen] = useState(false);
  // Renaming my own deck, in place (ADR 0035).
  const [renaming, setRenaming] = useState(false);
  const [giving, setGiving] = useState(false);
  const [name, setName] = useState('');
  const [extraOpen, setExtraOpen] = useState(false);
  const [practicing, setPracticing] = useState(false);
  // The deck's first words, shown on its page (the rest one tap further).
  const [preview, setPreview] = useState<DeckWord[]>([]);
  useEffect(() => {
    wordsOf(deckId).then(
      (rows) => setPreview(rows.slice(0, PREVIEW_WORDS)),
      () => setPreview([]),
    );
  }, [deckId]);
  const { run, busy, error } = useAsyncAction();
  const headingRef = useRef<HTMLHeadingElement>(null);

  const load = useCallback(
    () =>
      // Worked out on this device from what it keeps, with or without a connection (ADR 0062); a
      // deck it can't hold yet comes from the server, or as last seen.
      Promise.all([
        study.deckStats(deckId).catch((caught: unknown) => {
          // This device couldn't work it out: from the server, or as last seen. Reported, since
          // with the device's data it should have (ADR 0094).
          if (!(caught instanceof ApiError && caught.kind === 'network')) reportError('deck-page/stats', caught);
          return withSnapshot(`deckStats:${deckId}`, () => api.deckStats(deckId)).then(({ value }) => value);
        }),
        // A lesson left open that can't be shown again must not shut every deck page (ADR 0094):
        // the page opens as if there were none, and the failure is reported.
        study.activeSession().catch((caught: unknown) => {
          reportError('deck-page/open-lesson', caught);
          return { session: null };
        }),
      ])
        .then(async ([stats, active]) => {
          // The pace (its suggestion, the setting) is secondary: the page works without it. Today's
          // part is the device's, as its next lesson will be planned.
          const [server, today] = await Promise.all([
            api.pace(deckId).catch(() => null),
            study.dayPlan(deckId).catch(() => null),
          ]);
          const pace =
            server && today
              ? {
                  ...server,
                  blocked_by_reviews: today.blockedByReviews,
                  bonus: today.bonus,
                  next_lesson_size: today.nextLessonSize,
                }
              : server;
          // Giving a deck to a group is for a group's owner (ADR 0036): one I wrote, or a course
          // level to study with friends (ADR 0065).
          const groups =
            stats.is_mine || stats.kind === 'course'
              ? await api.groups().then(
                  (all) => all.filter((group) => group.can.includes('give_decks')),
                  () => [],
                )
              : [];
          const given = groups.length
            ? await api.teacherDeck(deckId).then(
                (deck) => deck.groups,
                () => [],
              )
            : [];
          setLoaded({ stats, active: active.session, pace, today, groups, given });
        })
        .catch((caught: unknown) => setLoadError(describeError(caught))),
    [deckId],
  );
  useEffect(() => {
    void load();
  }, [load]);
  const focused = useRef(false);
  useEffect(() => {
    if (!loaded || focused.current) return;
    focused.current = true;
    headingRef.current?.focus();
  }, [loaded]);

  if (loadError) {
    return (
      <main className="message-screen">
        <p role="alert">{loadError}</p>
        <PrimaryButton type="button" onClick={() => (setLoadError(null), void load())}>
          {t.tryAgain}
        </PrimaryButton>
      </main>
    );
  }
  if (!loaded) {
    return (
      <main className="message-screen" aria-busy="true">
        <p>{t.loading}</p>
      </main>
    );
  }

  const { stats, active, pace, today, groups, given } = loaded;
  // In one group: its link at once. In none or several, the window says which group it is for.
  const linkCode = given.length === 1 ? groups.find((group) => group.id === given[0].id)?.invite_code : undefined;
  const due = stats.learning_count + stats.review_count;
  // An unfinished lesson in this deck is resumed here; one in another deck is set aside when this
  // one starts (ADR 0035). An unfinished spelling waits beside it, on its own card (ADR 0026).
  const resumeHere = active !== null && active.deck_id === deckId;
  const blocked = (today?.blockedByReviews ?? pace?.blocked_by_reviews ?? false) && due > 0;
  const left = stats.word_count - stats.introduced_count;
  // Today's pace done but words left: a bonus lesson is still there to take (ADR 0010).
  const bonus =
    stats.new_today === 0 && left > 0 && !stats.locked && !blocked && (today?.bonus ?? pace?.bonus ?? false);
  const fresh = bonus ? Math.min(today?.nextLessonSize ?? pace?.next_lesson_size ?? 0, left) : stats.new_today;
  const label = resumeHere ? t.continueLesson : studyLabel({ due, fresh, started: stats.introduced_count > 0, bonus });
  // Words already met can be gone over whenever one likes (never changing when they come back).
  const canPractice = stats.introduced_count > 0 && !stats.locked && study.onDevice();
  // Nothing left for today: the main button offers that instead of a dead «На сегодня всё».
  const practiceFirst = canPractice && !label && !busy;
  // Where the deck comes from: nothing to say for my own; for the others, who gave it or the level.
  const source = stats.is_mine
    ? null
    : stats.author
      ? t.from(stats.author, stats.group_name ?? '')
      : (stats.group_name ?? stats.level);
  // Spelling (ADR 0026): the main button takes due hard words and words never spelled; the other
  // sets are one tap further, under «Другие режимы».
  const spelling = stats.spelling_today;
  const mainSpelling = spelling.ready > 0 || spelling.paused !== null;
  // Extra words today: there are words left to meet, and nothing else comes first.
  const canAddWords = left > 0 && !stats.locked && !blocked && !resumeHere && pace !== null;
  const startWith = async (extra: number) => {
    await study.addExtraWords(deckId, extra);
    onSession(await study.startStudySession(deckId), deckId);
  };
  const stages = deckStages({
    word_count: stats.word_count,
    met: stats.introduced_count,
    learned: stats.learned,
  });
  const share = (part: number) => `${stats.word_count ? (part / stats.word_count) * 100 : 0}%`;

  return (
    <div className={styles.screen}>
      <header className={styles.topbar}>
        <button type="button" className={styles.back} onClick={onBack}>
          <BackIcon aria-hidden="true" /> {backLabel}
        </button>
      </header>
      <main className={styles.main}>
        <div className={styles.column}>
          <div className={styles.head}>
            {source && <p className={styles.eyebrow}>{source}</p>}
            {renaming ? (
              <form
                className={styles.rename}
                onSubmit={(event) => {
                  event.preventDefault();
                  const clean = name.trim();
                  if (clean.length < 2 || clean === stats.title) return setRenaming(false);
                  run(async () => {
                    await api.renameDeck(deckId, clean);
                    setRenaming(false);
                    await load();
                  });
                }}
              >
                <label className="visually-hidden" htmlFor="deck-name">
                  {t.deckName}
                </label>
                <input
                  id="deck-name"
                  value={name}
                  maxLength={80}
                  autoFocus
                  onChange={(event) => setName(event.target.value)}
                  onKeyDown={(event) => event.key === 'Escape' && setRenaming(false)}
                />
                <div className={styles.renameButtons}>
                  <button type="submit" className={styles.renameSave} disabled={busy || name.trim().length < 2}>
                    {t.save}
                  </button>
                  <button type="button" className={styles.renameCancel} onClick={() => setRenaming(false)}>
                    {t.cancel}
                  </button>
                </div>
              </form>
            ) : (
              <div className={styles.titleRow}>
                <h1 ref={headingRef} tabIndex={-1} className={styles.title}>
                  {stats.title}
                </h1>
                {stats.is_mine && (
                  <div className={styles.titleActions}>
                    <button
                      type="button"
                      className={styles.renameButton}
                      onClick={() => (setName(stats.title), setRenaming(true))}
                      aria-label={t.renameDeck}
                      title={t.rename}
                    >
                      <PencilIcon aria-hidden="true" />
                    </button>
                  </div>
                )}
              </div>
            )}
            {/* The same labelled button as on the editor's card (ADR 0036). */}
            {!renaming && groups.length > 0 && stats.word_count > 0 && (
              <div className={styles.giveRow}>
                <GiveButton groups={given} onClick={() => setGiving(true)} />
                {linkCode && (
                  <LinkButton
                    code={linkCode}
                    target={{ kind: 'deck', deckId }}
                    title={stats.title}
                    label={t.deckLink(stats.title)}
                  />
                )}
              </div>
            )}
          </div>

          <section className={styles.progress} aria-labelledby="deck-progress">
            <h2 id="deck-progress" className="visually-hidden">
              {t.deckProgress}
            </h2>
            {/* The same words as «Прогресс» (ADR 0034): знаю inside учу, the rest впереди. */}
            <p className={styles.figure}>
              {rich(t.startedOfWords(wordsLabel(stats.word_count)), <strong>{stats.introduced_count}</strong>)}
            </p>
            <div
              className={styles.bar}
              role="progressbar"
              aria-label={t.wordsStarted}
              aria-valuetext={stages}
              aria-valuemin={0}
              aria-valuemax={stats.word_count}
              aria-valuenow={stats.introduced_count}
            >
              <span className={styles.barMet} style={{ width: share(stats.introduced_count) }} />
              <span className={styles.barKnown} style={{ width: share(stats.learned) }} />
            </div>
            <p className={styles.legend}>{stages}</p>
          </section>

          {/* What the day holds is on the button below; only the daily number is shown here. */}
          {pace && !stats.locked && left + pace.new_words_today > 0 && (
            <section className={styles.today} aria-label={t.pace}>
              <DailyPace pace={pace} onSaved={() => void study.refresh().then(load, load)} />
            </section>
          )}

          {pace?.suggestion && !resumeHere && (
            <SuggestionCard
              suggestion={pace.suggestion}
              target={pace.target}
              onAccept={async (value) => {
                await api.updateMe({ daily_target_words: value });
                await load();
              }}
              onDismiss={async () => {
                await api.dismissSuggestion(pace.suggestion!.kind);
                await load();
              }}
            />
          )}

          {spelling.paused && (
            <div className={styles.paused}>
              <PausedSpelling
                paused={spelling.paused}
                disabled={busy}
                onResume={() => run(async () => onSession(await study.startSpellingSession(deckId), deckId))}
              />
            </div>
          )}
          {/* Ways to study, then the words: two groups of one-line rows, as a study app's set page. */}
          <ListSection title={t.study}>
            {canAddWords && (
              <ListRow
                label={t.moreWordsToday}
                onClick={() => setExtraOpen(true)}
                dialog
                ariaLabel={t.moreWordsToday}
              />
            )}
            {spelling.ready > 0 && !spelling.paused && (
              <ListRow
                label={t.spellingWords(wordsLabel(spelling.ready))}
                ariaLabel={t.spelling(wordsLabel(spelling.ready))}
                disabled={busy}
                onClick={() => run(async () => onSession(await study.startSpellingSession(deckId), deckId))}
              />
            )}
            {/* A group's test can make words hard before any lesson meets one (ADR 0048). */}
            {/* Before a first lesson too: «Все слова» needs none (ADR 0108). */}
            {(spelling.met > 0 || spelling.hard > 0 || (spelling.words > 0 && !stats.locked)) && (
              <ListRow
                label={mainSpelling ? t.spellingOtherModes : t.spellingTitle}
                ariaLabel={mainSpelling ? t.spellingOtherModes : t.spellingTitle}
                onClick={() => setModesOpen(true)}
                dialog
              />
            )}
            {canPractice && label && <ListRow label={t.practiceNow} onClick={() => setPracticing(true)} dialog />}
          </ListSection>
          <ListSection title={t.words}>
            {stats.is_mine && <ListRow label={t.addWords} tone="accent" onClick={() => onAddWords(deckId)} />}
            {preview.map((row) => (
              <ListRow
                key={row.word.id}
                label={<span lang="en">{row.word.headword}</span>}
                value={row.word.translation}
              />
            ))}
            <ListRow
              label={t.allTheDeckSWords}
              value={stats.word_count}
              onClick={() => onWords(deckId, stats.title, stats.is_mine)}
            />
          </ListSection>
          {/* Last on the page, and only my own deck: it asks first (ADR 0093). */}
          {stats.is_mine && (
            <DeleteDeck
              deckId={deckId}
              title={stats.title}
              wordCount={stats.word_count}
              groups={given}
              onDeleted={onDeleted}
            />
          )}
          {practicing && (
            <Practice
              open
              met={stats.introduced_count}
              onClose={() => setPracticing(false)}
              onStart={async (count) => onSession(await study.startPracticeSession(deckId, count), deckId)}
            />
          )}
          {extraOpen && pace && (
            <ExtraWords open pace={pace} left={left} onClose={() => setExtraOpen(false)} onStart={startWith} />
          )}
          {giving && (
            <GiveDialog
              deckId={deckId}
              onClose={() => setGiving(false)}
              onChanged={(deck) => setLoaded((now) => (now ? { ...now, given: deck.groups } : now))}
            />
          )}
          {modesOpen && (
            <SpellingModes
              open
              state={spelling}
              onClose={() => setModesOpen(false)}
              onStart={async (mode, size) => onSession(await study.startSpellingSession(deckId, mode, size), deckId)}
            />
          )}
        </div>
      </main>
      <footer className={styles.actions}>
        <div className={styles.actionsInner}>
          {error && (
            <p className={styles.error} role="alert">
              {error}
            </p>
          )}
          {
            <PrimaryButton
              type="button"
              className={styles.action}
              disabled={busy || stats.locked || (!label && !practiceFirst)}
              aria-busy={busy}
              onClick={() =>
                // The goal met, «Ещё N слов» takes them as today's extra words (ADR 0028).
                practiceFirst
                  ? setPracticing(true)
                  : run(async () =>
                      resumeHere
                        ? onSession(active, deckId)
                        : bonus
                          ? startWith(fresh)
                          : onSession(await study.startStudySession(deckId), deckId),
                    )
              }
            >
              {busy
                ? t.loading
                : stats.locked
                  ? t.opensAfterThePreviousLevel
                  : practiceFirst
                    ? t.practiceNow
                    : (label ?? t.thatSAllForToday)}
            </PrimaryButton>
          }
        </div>
      </footer>
    </div>
  );
}
