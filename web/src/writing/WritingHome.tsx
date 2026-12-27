import { useEffect, useState } from 'react';
import { t } from '../i18n/index.ts';
import { listSubmissions, listTopics, type SubmissionSummary, type Topic } from './api.ts';
import { ask, recall, warm } from '../local/shown.ts';
import { bandText } from './scoreText.ts';
import styles from './Writing.module.css';

interface Props {
  onPickTopic: (topic: string) => void;
  onOpenArchive: () => void;
}

/** The exam's own name, the same in every language. */
const IELTS_TASK = 'IELTS Writing · Task 2';

const TOPICS = 'writing:topics';
const MINE = 'writing:mine';

/** Asked for once the app has opened, so «Письмо» opens with it (ADR 0107). */
export const warmWriting = () => Promise.all([warm(TOPICS, listTopics), warm(MINE, listSubmissions)]);

/**
 * Topics first and little else: the learner's record, and one way into the essays already written.
 * The essays themselves live in the archive, not here.
 */
export function WritingHome({ onPickTopic, onOpenArchive }: Props) {
  // What it showed last, at once (ADR 0107); the server's answers replace it a moment later.
  const [topics, setTopics] = useState<Topic[] | null>(() => recall<Topic[]>(TOPICS) ?? null);
  const [mine, setMine] = useState<SubmissionSummary[]>(() => recall<SubmissionSummary[]>(MINE) ?? []);
  const [error, setError] = useState(false);

  useEffect(() => {
    let live = true;
    ask(TOPICS, listTopics)
      .then((got) => live && setTopics(got))
      .catch(() => live && !recall(TOPICS) && setError(true));
    // The past answers are a bonus: if they don't load, the topics are still there.
    ask(MINE, listSubmissions)
      .then((got) => live && setMine(got))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);

  // The learner's IELTS record so far: the last band and the best, from essays marked on IELTS.
  const bands = mine.filter((m) => m.status === 'done' && m.band != null).map((m) => m.band as number);

  return (
    <main className={styles.screen}>
      <header className={styles.homeHead}>
        <p className={styles.kicker}>{IELTS_TASK}</p>
        <h1 className={styles.title}>{t.writing}</h1>
        {bands.length > 0 && (
          <dl className={styles.record}>
            <div>
              <dt>{t.writingLastBand}</dt>
              <dd>{bandText(bands[0])}</dd>
            </div>
            <div>
              <dt>{t.writingBestBand}</dt>
              <dd>{bandText(Math.max(...bands))}</dd>
            </div>
            <div>
              <dt>{t.writingEssaysDone}</dt>
              <dd>{bands.length}</dd>
            </div>
          </dl>
        )}
        {mine.length > 0 && (
          <button type="button" className={styles.archiveLink} onClick={onOpenArchive}>
            {t.writingArchiveAll(mine.length)} ›
          </button>
        )}
      </header>
      {error && (
        <p role="alert" className={styles.error}>
          {t.writingLoadError}
        </p>
      )}
      {topics === null && !error && <p className={styles.muted}>{t.loading}</p>}
      <section aria-labelledby="writing-topics">
        <h2 id="writing-topics" className={styles.sectionTitle}>
          {t.writingChooseTopic}
        </h2>
        <ul className={styles.topicGrid}>
          {topics?.map((topic) => (
            <li key={topic.topic}>
              <button type="button" className={styles.topicCard} onClick={() => onPickTopic(topic.topic)}>
                <span className={styles.topicName}>{topic.topic}</span>
                <span className={styles.topicMeta}>{t.writingQuestionsCount(topic.question_count)}</span>
              </button>
            </li>
          ))}
        </ul>
      </section>
    </main>
  );
}
