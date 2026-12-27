import { useEffect, useRef, useState } from 'react';
import { api, ApiError, describeError } from '../lib/api.ts';
import type { LinkTarget } from '../lib/shareLink.ts';
import type { GroupPreview } from '../lib/types.ts';
import { useAsyncAction } from '../lib/useAsyncAction.ts';
import { BackIcon } from '../ui/icons.tsx';
import { PrimaryButton } from '../ui/PrimaryButton.tsx';
import styles from './Groups.module.css';
import { t } from '../i18n/index.ts';

const members = (n: number) => t.membersCount(n);

interface JoinScreenProps {
  code: string;
  /** What the link opens once in the group (ADR 0108): then a member has nothing to press. */
  target?: LinkTarget;
  onJoined: (groupId: string) => void;
  onCancel: () => void;
}

/** My group that has the deck, if any. */
async function groupWith(deckId: string): Promise<string | null> {
  const boards = await Promise.all((await api.groups()).map((group) => api.board(group.id, 'week')));
  return boards.find((board) => board.assignments.some((deck) => deck.deck_id === deckId))?.group.id ?? null;
}

/** Arriving from an invite link, QR code or typed code: see the group and join, under my name (ADR 0057). */
export function JoinScreen({ code, target, onJoined, onCancel }: JoinScreenProps) {
  const [preview, setPreview] = useState<GroupPreview | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const { run, busy, error } = useAsyncAction();
  const headingRef = useRef<HTMLHeadingElement>(null);

  const joined = useRef(onJoined);
  useEffect(() => {
    joined.current = onJoined;
  });
  const deckId = target?.deckId;
  useEffect(() => {
    let current = true;
    const open = async () => {
      try {
        const found = await api.previewInvite(code);
        // Already in: straight to what the link is for (joining again changes nothing).
        const mine = deckId && found.already_member ? (await api.joinGroup(code)).id : null;
        if (!current) return;
        if (mine) joined.current(mine);
        else setPreview(found);
      } catch (caught) {
        const gone = caught instanceof ApiError && caught.status === 404;
        // The link's code was replaced since it was sent: it still opens for those in the group.
        const mine = gone && deckId ? await groupWith(deckId).catch(() => null) : null;
        if (!current) return;
        if (mine) return joined.current(mine);
        setProblem(
          gone
            ? t.thereSNoSuchGroupCheck
            : caught instanceof ApiError && caught.status === 429
              ? t.tooManyAttemptsWaitAMinute
              : describeError(caught),
        );
      }
    };
    void open();
    return () => {
      current = false;
    };
  }, [code, deckId]);
  useEffect(() => headingRef.current?.focus(), [preview, problem]);

  return (
    <div className={styles.screen}>
      <header className={styles.topbar}>
        <button type="button" className={styles.back} onClick={onCancel}>
          <BackIcon aria-hidden="true" /> {t.notNow}
        </button>
      </header>
      <main className={styles.main}>
        <div className={styles.column}>
          {problem && (
            <>
              <h1 ref={headingRef} tabIndex={-1} className={styles.title}>
                {t.invitationNotFound}
              </h1>
              <p className={styles.lead}>{problem}</p>
            </>
          )}
          {!problem && !preview && <p aria-busy="true">{t.loading}</p>}
          {preview && (
            <>
              <p className={styles.eyebrow}>{t.invitedToGroup}</p>
              <h1 ref={headingRef} tabIndex={-1} className={styles.title}>
                {preview.name}
              </h1>
              <p className={styles.meta}>{members(preview.member_count)}</p>
              {target && (
                <p className={styles.lead}>{target.kind === 'test' ? t.joinToOpenTheTest : t.joinToOpenTheDeck}</p>
              )}
              <p className={styles.lead}>{t.theGroupOnlySeesYourName}</p>
              {preview.already_member && <p className={styles.lead}>{t.youReAlreadyInThisGroup}</p>}
              {error && (
                <p className={styles.problem} role="alert">
                  {error}
                </p>
              )}
              <PrimaryButton
                type="button"
                className={styles.wide}
                disabled={busy}
                aria-busy={busy}
                onClick={() => run(async () => onJoined((await api.joinGroup(code)).id))}
              >
                {preview.already_member ? t.openTheGroup : busy ? t.joining : t.join}
              </PrimaryButton>
            </>
          )}
        </div>
      </main>
    </div>
  );
}
