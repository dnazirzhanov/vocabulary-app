import { useCallback, useEffect, useRef, useState } from 'react';
import { ask, recall } from '../local/shown.ts';
import { api, describeError } from '../lib/api.ts';
import { dueLabel } from '../lib/deadline.ts';
import { wordsLabel } from '../lib/pace.ts';
import type { Assignment, Board } from '../lib/types.ts';
import { useAsyncAction } from '../lib/useAsyncAction.ts';
import { Dialog } from '../ui/Dialog.tsx';
import { BackIcon, ForwardIcon } from '../ui/icons.tsx';
import { LinkButton } from '../ui/LinkButton.tsx';
import { PrimaryButton } from '../ui/PrimaryButton.tsx';
import shared from '../groups/Groups.module.css';
import styles from './GroupDecks.module.css';
import { t } from '../i18n/index.ts';

/** The group's decks as its members need them: the nearest deadline first, those without one last. */
export const byDeadline = (assignments: Assignment[]) =>
  [...assignments].sort((a, b) => (a.due_on ?? '9999').localeCompare(b.due_on ?? '9999'));

interface GroupDecksProps {
  groupId: string;
  /** The deck's page, to study it. */
  onOpen: (deckId: string) => void;
  /** The author opens their deck in the editor (decks are written in «Мои колоды», ADR 0019). */
  onEdit: (deckId: string) => void;
  onBack: () => void;
}

/**
 * «Колоды группы» (ADR 0108), one tap from the group's page for every member: what to learn and by
 * when. A tap opens the deck; under it, its link, «Изменить» for its author and «Убрать» for the
 * group's owner.
 */
export function GroupDecks({ groupId, onOpen, onEdit, onBack }: GroupDecksProps) {
  const kept = `board:${groupId}`;
  const [board, setBoard] = useState<Board | null>(() => recall<Board>(kept) ?? null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [removing, setRemoving] = useState<Assignment | null>(null);
  const { run, busy, error } = useAsyncAction();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const load = useCallback(
    () =>
      ask(kept, () => api.board(groupId, 'week')).then(setBoard, (caught: unknown) => {
        if (!recall(kept)) setLoadError(describeError(caught));
      }),
    [groupId, kept],
  );
  useEffect(() => {
    void load();
  }, [load]);
  const ready = board !== null;
  useEffect(() => {
    if (ready) headingRef.current?.focus();
  }, [ready]);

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
  if (!board) {
    return (
      <main className="message-screen" aria-busy="true">
        <p>{t.loading}</p>
      </main>
    );
  }
  const owner = board.group.can.includes('give_decks');
  return (
    <div className={shared.screen}>
      <header className={shared.topbar}>
        <button type="button" className={shared.back} onClick={onBack}>
          <BackIcon aria-hidden="true" /> {t.toTheGroup}
        </button>
      </header>
      <main className={shared.main}>
        <div className={shared.column}>
          <h1 ref={headingRef} tabIndex={-1} className={shared.title}>
            {t.theGroupSDecks}
          </h1>
          {board.assignments.length === 0 && <p className={shared.lead}>{t.noDecksYetCreateOneIn}</p>}
          <ul className={styles.list}>
            {byDeadline(board.assignments).map((deck) => (
              <li key={deck.deck_id} className={styles.item}>
                <button type="button" className={styles.deck} onClick={() => onOpen(deck.deck_id)}>
                  <span>
                    <strong>{deck.title}</strong>
                    <small>
                      {wordsLabel(deck.word_count)}
                      {deck.due_on ? t.byDate(dueLabel(deck.due_on)) : ` · ${t.noDeadline}`}
                    </small>
                  </span>
                  <ForwardIcon aria-hidden="true" />
                </button>
                <div className={styles.actions}>
                  <LinkButton
                    code={board.group.invite_code}
                    target={{ kind: 'deck', deckId: deck.deck_id }}
                    title={deck.title}
                    label={t.deckLink(deck.title)}
                  />
                  {deck.is_mine && (
                    <button type="button" className={styles.linkButton} onClick={() => onEdit(deck.deck_id)}>
                      {t.edit}
                    </button>
                  )}
                  {owner && (
                    <button
                      type="button"
                      className={styles.linkButton}
                      aria-label={t.removeFromTheGroup(deck.title)}
                      onClick={() => setRemoving(deck)}
                    >
                      {t.removeAction}
                    </button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        </div>
      </main>
      {/* Asked here, unlike in the sharing window: gone from this list, it can't be undone in place. */}
      <Dialog
        open={removing !== null}
        onClose={() => setRemoving(null)}
        title={t.removeQuestion(removing?.title ?? '')}
      >
        <div className={styles.confirm}>
          <p>{t.membersWonTSeeItIn}</p>
          {error && (
            <p className={styles.problem} role="alert">
              {error}
            </p>
          )}
          <PrimaryButton
            type="button"
            disabled={busy}
            aria-busy={busy}
            onClick={() =>
              run(async () => {
                await api.takeBackDeck(groupId, removing!.deck_id);
                setRemoving(null);
                await load();
              })
            }
          >
            {t.removeDeckFromGroup}
          </PrimaryButton>
          <button type="button" className={styles.linkButton} data-autofocus onClick={() => setRemoving(null)}>
            {t.cancel}
          </button>
        </div>
      </Dialog>
    </div>
  );
}
