import { useEffect, useState, type ChangeEvent, type MouseEvent } from 'react';
import { api, describeError } from '../lib/api.ts';
import { dueLabel, localToday } from '../lib/deadline.ts';
import type { Group, TeacherDeck } from '../lib/types.ts';
import { useAsyncAction } from '../lib/useAsyncAction.ts';
import { Dialog } from '../ui/Dialog.tsx';
import { CheckIcon, CloseIcon } from '../ui/icons.tsx';
import { LinkButton } from '../ui/LinkButton.tsx';
import { PrimaryButton } from '../ui/PrimaryButton.tsx';
import styles from './GiveDialog.module.css';
import { t } from '../i18n/index.ts';

/**
 * «Поделиться с группой» in a window (ADR 0036, 0049, 0108): the groups that have the deck, each with
 * its deadline, its link and «Отменить»; below them the others, to tick one or several and share at
 * once. Undoing and sharing again leaves everything as it was, so neither needs asking about. It
 * loads the deck and my groups itself, so the deck editor and a deck's own page open it the same
 * way, and tells its opener when the deck changes.
 */
export function GiveDialog({
  deckId,
  onClose,
  onChanged,
}: {
  deckId: string;
  onClose: () => void;
  onChanged?: (deck: TeacherDeck) => void;
}) {
  const [deck, setDeck] = useState<TeacherDeck | null>(null);
  const [owned, setOwned] = useState<Group[] | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  // Null until one is ticked: my only group needs no choosing.
  const [ticked, setTicked] = useState<ReadonlySet<string> | null>(null);
  const [due, setDueForChosen] = useState<string | null>(null);
  const { run, busy, error } = useAsyncAction();

  useEffect(() => {
    let current = true;
    Promise.all([api.teacherDeck(deckId), api.groups()]).then(
      ([loaded, groups]) => {
        if (!current) return;
        setDeck(loaded);
        setOwned(groups.filter((group) => group.can.includes('give_decks')));
      },
      (caught: unknown) => {
        if (current) setLoadError(describeError(caught));
      },
    );
    return () => {
      current = false;
    };
  }, [deckId]);

  const show = (next: TeacherDeck) => {
    setDeck(next);
    onChanged?.(next);
  };
  const setDue = (groupId: string, day: string | null) =>
    run(async () => show(await api.setDeckDue(groupId, deckId, day)));

  const has = (group: Group) => deck?.groups.find((item) => item.id === group.id);
  const without = (owned ?? []).filter((group) => !has(group));
  const chosen = without.filter((group) => (ticked ? ticked.has(group.id) : owned?.length === 1));
  const toggle = (id: string) =>
    setTicked((now) => {
      const next = new Set(now ?? chosen.map((group) => group.id));
      if (!next.delete(id)) next.add(id);
      return next;
    });
  const share = () =>
    run(async () => {
      // One after another, each shown as it is done: if one fails, the rest stay ticked.
      for (const group of chosen) show(await api.giveDeck(deckId, group.id, due));
      setTicked(null);
      setDueForChosen(null);
    });

  return (
    <Dialog open onClose={onClose} title={t.giveToAGroup}>
      {loadError ? (
        <p className={styles.problem} role="alert">
          {loadError}
        </p>
      ) : !deck || !owned ? (
        <p className={styles.note} aria-busy="true">
          {t.loading}
        </p>
      ) : owned.length === 0 ? (
        <p className={styles.note}>{t.firstCreateAGroupInThe}</p>
      ) : (
        <>
          {without.length < owned.length && (
            <ul className={styles.groups}>
              {owned.map((group) => {
                const given = has(group);
                if (!given) return null;
                return (
                  <li key={group.id} className={styles.group} data-given="">
                    <p className={styles.name}>
                      <CheckIcon aria-hidden="true" />
                      {group.name}
                    </p>
                    <DueDate
                      label={t.deadlineForTheGroup(group.name)}
                      clearLabel={t.removeTheDeadlineForTheGroup(group.name)}
                      due={given.due_on ?? null}
                      disabled={busy}
                      onChange={(day) => void setDue(group.id, day)}
                    />
                    <div className={styles.actions}>
                      <LinkButton
                        code={group.invite_code}
                        target={{ kind: 'deck', deckId }}
                        title={deck.title}
                        label={t.deckLinkForTheGroup(group.name)}
                      />
                      <button
                        type="button"
                        className={styles.undo}
                        disabled={busy}
                        aria-label={t.undoForTheGroup(group.name)}
                        onClick={() =>
                          run(async () => {
                            await api.takeBackDeck(group.id, deckId);
                            show(await api.teacherDeck(deckId));
                          })
                        }
                      >
                        {t.undo}
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
          {without.length > 0 && (
            <>
              <fieldset className={styles.choices}>
                <legend className="visually-hidden">{t.groupsLabel}</legend>
                {without.map((group) => (
                  <label key={group.id} className={styles.choice}>
                    <input
                      type="checkbox"
                      checked={chosen.includes(group)}
                      disabled={busy}
                      onChange={() => toggle(group.id)}
                    />
                    <span>{group.name}</span>
                  </label>
                ))}
              </fieldset>
              <DueDate
                label={t.deadlineForChosen}
                clearLabel={t.removeTheDeadline}
                due={due}
                disabled={busy}
                onChange={setDueForChosen}
              />
              <PrimaryButton
                type="button"
                disabled={busy || chosen.length === 0}
                aria-busy={busy}
                onClick={() => void share()}
              >
                {t.share}
              </PrimaryButton>
            </>
          )}
          <p className={styles.note}>{t.howTheLinkWorks}</p>
        </>
      )}
      {error && (
        <p className={styles.problem} role="alert">
          {error}
        </p>
      )}
    </Dialog>
  );
}

/**
 * The deadline as a line of text that opens the date picker, rather than a form field: most of the
 * time it is only read. The real date input lies over the words, so the phone's own picker opens.
 */
function DueDate(props: {
  label: string;
  clearLabel: string;
  due: string | null;
  disabled: boolean;
  onChange: (due: string | null) => void;
}) {
  const { label, clearLabel, due, disabled, onChange } = props;
  // Desktop browsers open the picker only from their own small icon; this makes the whole line do it.
  const openPicker = (event: MouseEvent<HTMLInputElement>) => {
    try {
      event.currentTarget.showPicker();
    } catch {
      // not supported, or already open: the input still takes the date
    }
  };
  return (
    <div className={styles.due}>
      <label className={styles.dueLine} data-set={due ? '' : undefined}>
        {due ? t.by(dueLabel(due)) : t.setADeadline}
        <input
          type="date"
          aria-label={label}
          min={localToday()}
          value={due ?? ''}
          disabled={disabled}
          onClick={openPicker}
          onChange={(event: ChangeEvent<HTMLInputElement>) => onChange(event.target.value || null)}
        />
      </label>
      {due && (
        <button
          type="button"
          className={styles.clearDue}
          disabled={disabled}
          aria-label={clearLabel}
          onClick={() => onChange(null)}
        >
          <CloseIcon aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
