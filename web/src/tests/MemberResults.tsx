import { useEffect, useState } from 'react';
import { api, describeError } from '../lib/api.ts';
import { attemptTime, scoreText, verdictText } from '../lib/groupTests.ts';
import type { TestMemberResults } from '../lib/types.ts';
import shared from '../groups/Groups.module.css';
import { ForwardIcon } from '../ui/icons.tsx';
import { t } from '../i18n/index.ts';
import result from './TestResult.module.css';
import styles from './Tests.module.css';
import { Written } from './Written.tsx';

/** One student's attempts, for whoever sets the tests (ADR 0106): the newest open, with its mistakes. */
export function MemberResults(props: { groupId: string; deckId: string; memberId: string }) {
  const { groupId, deckId, memberId } = props;
  const [results, setResults] = useState<TestMemberResults | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    api.testMember(groupId, deckId, memberId).then(
      (got) => current && setResults(got),
      (caught: unknown) => current && setError(describeError(caught)),
    );
    return () => {
      current = false;
    };
  }, [groupId, deckId, memberId]);

  if (error) {
    return (
      <p className={shared.problem} role="alert">
        {error}
      </p>
    );
  }
  if (!results) return <p aria-busy="true">{t.loading}</p>;
  return (
    <div className={styles.attempts}>
      {results.attempts.map((attempt, index) => (
        <details key={attempt.id} className={styles.attempt} open={index === 0}>
          <summary>
            <span className={styles.attemptWhat}>
              <strong>{attempt.kind === 'test' ? t.test : t.practice}</strong>
              <small>{attemptTime(attempt.finished_at)}</small>
            </span>
            <span className={styles.attemptScore}>
              <strong>{scoreText(attempt)}</strong>
              {attempt.passed !== null && <small>{verdictText(attempt.passed)}</small>}
            </span>
            <ForwardIcon aria-hidden="true" />
          </summary>
          {attempt.mistakes.length === 0 ? (
            <p className={shared.note}>{t.notASingleMistake}</p>
          ) : (
            <ul aria-label={t.mistakes} className={styles.missed}>
              {attempt.mistakes.map((mistake) => (
                <li key={mistake.word}>
                  <span>
                    <strong lang="en">{mistake.word}</strong>
                    <small>{mistake.translation}</small>
                  </span>
                  <span className={result.written}>
                    {mistake.answer === null ? t.noAnswer : <Written answer={mistake.answer} word={mistake.word} />}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </details>
      ))}
    </div>
  );
}
