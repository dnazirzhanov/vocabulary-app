import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import test from 'node:test';

// A colour is written in tokens.css only, so changing the look is changing one file (docs/design.md).

/** Palettes of their own: the reading page's papers, the schedule's kinds of event. */
const PALETTES = ['reading/Reading.module.css', 'schedule/ScheduleView.module.css'];

/** Written before this rule, to be moved when their screen is next restyled. Only ever fewer. */
const LEFT: Record<string, number> = {
  'lesson/LessonScreen.module.css': 1,
  'mentor/GoalSetup.module.css': 1,
  'mentor/TodayView.module.css': 2,
  'mentor/chat/Chat.module.css': 1,
  'mentor/chat/GenCards.module.css': 10,
  'path/PathView.module.css': 8,
  'planner/Planner.module.css': 9,
  'schedule/EventDialog.module.css': 20,
  'shadowing/SentencePractice.module.css': 2,
  'shadowing/YouTubeCreateScreen.module.css': 1,
  'speaking/EvaluationScreen.module.css': 1,
  'speaking/ExerciseScreen.module.css': 8,
  'speaking/FeedbackList.module.css': 7,
  'speaking/PronunciationBreakdown.module.css': 10,
  'speaking/ScoreGrid.module.css': 9,
};

const src = new URL('../', import.meta.url);
const HEX = /#(?:[0-9a-f]{6}|[0-9a-f]{3})\b/gi;

test('colours are written in tokens.css, and stylesheets name them', () => {
  const found: Record<string, number> = {};
  for (const file of readdirSync(src, { recursive: true, encoding: 'utf8' }).sort()) {
    if (!file.endsWith('.module.css') || PALETTES.includes(file)) continue;
    const css = readFileSync(new URL(file, src), 'utf8').replace(/\/\*[^]*?\*\//g, '');
    const colours = css.match(HEX)?.length ?? 0;
    if (colours > 0) found[file] = colours;
  }
  // More: name the colour in tokens.css instead. Fewer: write the new, smaller number above.
  assert.deepEqual(found, LEFT);
});
