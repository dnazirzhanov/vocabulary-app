import { t } from '../i18n/index.ts';
import type { CriterionName, IeltsCriterionName, SubmissionSummary, TaskType } from './api.ts';

/** What a 1–5 mark is called. The same scale for the whole answer and for each criterion. */
export const scoreLabel = (score: number): string =>
  [t.writingScore1, t.writingScore2, t.writingScore3, t.writingScore4, t.writingScore5][
    Math.min(5, Math.max(1, score)) - 1
  ];

export const criterionLabel = (name: CriterionName): string =>
  ({
    task: t.writingCriterionTask,
    organization: t.writingCriterionOrganization,
    vocabulary: t.writingCriterionVocabulary,
    grammar: t.writingCriterionGrammar,
    mechanics: t.writingCriterionMechanics,
  })[name];

// --- IELTS (ADR 0081) ----------------------------------------------------------------------

/** A band as IELTS writes it: 6, 6.5, 7. */
export const bandText = (band: number): string => (Number.isInteger(band) ? String(band) : band.toFixed(1));

/** The criterion's name in full, for the tabs. */
export const ieltsLabel = (name: IeltsCriterionName): string =>
  ({
    task_response: t.writingIeltsTr,
    coherence_cohesion: t.writingIeltsCc,
    lexical_resource: t.writingIeltsLr,
    grammatical_range_accuracy: t.writingIeltsGra,
  })[name];

/** Its exam abbreviation, for the chips: TR, CC, LR, GRA. */
export const ieltsShort = (name: IeltsCriterionName): string =>
  ({ task_response: 'TR', coherence_cohesion: 'CC', lexical_resource: 'LR', grammatical_range_accuracy: 'GRA' })[name];

/** The exam's five Task 2 types, in the order they're offered. */
export const TASK_TYPES: readonly TaskType[] = ['opinion', 'discussion', 'advantages', 'problem_solution', 'two_part'];

/** What each type asks, in the exam's own English words: the same in every language, like the prompts. */
export const taskTypeHint: Record<TaskType, string> = {
  opinion: 'To what extent do you agree or disagree?',
  discussion: 'Discuss both views and give your own opinion.',
  advantages: 'Do the advantages outweigh the disadvantages?',
  problem_solution: 'What are the causes? What solutions can you suggest?',
  two_part: 'Two direct questions, e.g. Why is this happening? Is it positive or negative?',
};

export const taskTypeLabel = (type: TaskType): string =>
  ({
    opinion: t.writingTypeOpinion,
    discussion: t.writingTypeDiscussion,
    problem_solution: t.writingTypeProblem,
    advantages: t.writingTypeAdvantages,
    two_part: t.writingTypeTwoPart,
  })[type];

/** How a past essay was marked, in a few characters: «IELTS 6.5», or the 1–5 label; null if not. */
export function markOf(item: Pick<SubmissionSummary, 'status' | 'band' | 'overall'>): string | null {
  if (item.status !== 'done') return null;
  if (item.band !== null && item.band !== undefined) return `IELTS ${bandText(item.band)}`;
  return item.overall ? `${scoreLabel(item.overall)} · ${t.writingScoreOutOf(item.overall)}` : null;
}
