import { useEffect, useState } from 'react';
import { t } from '../i18n/index.ts';
import { listQuestions, listSubmissions, type TaskType, type WritingQuestion } from './api.ts';
import { markOf, TASK_TYPES, taskTypeHint, taskTypeLabel } from './scoreText.ts';
import styles from './Writing.module.css';
import { BackButton } from '../ui/BackButton.tsx';

interface Props {
  topic: string;
  /** Null: the topic's question types. A type: that type's questions. */
  type: TaskType | null;
  onBack: () => void;
  onPickType: (type: TaskType) => void;
  onPick: (question: WritingQuestion) => void;
}

/**
 * A topic is two steps, as the exam is learnt: first its question types, then the questions of the
 * chosen type. A type with no question in the topic isn't offered.
 */
export function QuestionList({ topic, type, onBack, onPickType, onPick }: Props) {
  const [questions, setQuestions] = useState<WritingQuestion[] | null>(null);
  const [done, setDone] = useState<Map<string, string>>(new Map());
  const [error, setError] = useState(false);

  useEffect(() => {
    let live = true;
    listQuestions(topic)
      .then((got) => live && setQuestions(got))
      .catch(() => live && setError(true));
    // The learner's best mark on each question, if any: a bonus, so a failure is quiet.
    listSubmissions()
      .then((mine) => {
        if (!live) return;
        const best = new Map<string, { band: number; text: string }>();
        for (const item of mine) {
          const text = markOf(item);
          if (!text) continue;
          const band = item.band ?? item.overall ?? 0;
          if ((best.get(item.question_id)?.band ?? -1) < band) best.set(item.question_id, { band, text });
        }
        setDone(new Map([...best].map(([id, b]) => [id, b.text])));
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [topic]);

  const status = (
    <>
      {error && (
        <p role="alert" className={styles.error}>
          {t.writingLoadError}
        </p>
      )}
      {questions === null && !error && <p className={styles.muted}>{t.loading}</p>}
    </>
  );

  if (type === null) {
    const types = TASK_TYPES.map((kind) => ({
      kind,
      count: questions?.filter((q) => q.task_type === kind).length ?? 0,
    })).filter((x) => x.count > 0);
    return (
      <main className={styles.screen}>
        <BackButton onClick={onBack} />
        <h1 className={styles.title}>{topic}</h1>
        <p className={styles.lead}>{t.writingChooseType}</p>
        {status}
        <ul className={styles.list}>
          {questions &&
            types.map(({ kind, count }) => (
              <li key={kind}>
                <button type="button" className={styles.questionCard} onClick={() => onPickType(kind)}>
                  <span className={styles.questionTop}>
                    <span className={styles.cardTitle}>{taskTypeLabel(kind)}</span>
                    <span className={styles.topicMeta}>{t.writingQuestionsCount(count)}</span>
                  </span>
                  <span className={styles.cardText}>{taskTypeHint[kind]}</span>
                </button>
              </li>
            ))}
        </ul>
      </main>
    );
  }

  const shown = questions?.filter((q) => q.task_type === type);
  // Every question shares the exam's instruction: said once, above them.
  const instruction = shown?.[0]?.instruction;

  return (
    <main className={styles.screen}>
      <BackButton onClick={onBack} />
      <p className={styles.kicker}>{topic}</p>
      <h1 className={styles.title}>{taskTypeLabel(type)}</h1>
      <p className={styles.lead}>{instruction ?? t.writingChooseQuestion}</p>
      {status}
      <ul className={styles.list}>
        {shown?.map((q) => (
          <li key={q.id}>
            <button type="button" className={styles.questionCard} onClick={() => onPick(q)}>
              {done.get(q.id) && (
                <span className={styles.questionTop}>
                  <span className={styles.bandTag}>{done.get(q.id)}</span>
                </span>
              )}
              <span className={styles.cardTitle}>{q.title}</span>
            </button>
          </li>
        ))}
      </ul>
    </main>
  );
}
