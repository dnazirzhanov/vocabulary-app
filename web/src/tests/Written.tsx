import { differences } from '../lib/spelling.ts';

/** What was written for a word, with the letters that differ marked. */
export function Written({ answer, word }: { answer: string; word: string }) {
  return (
    <span lang="en">
      {differences(answer, word).map(({ letter, differs }, index) =>
        differs ? <mark key={index}>{letter}</mark> : <span key={index}>{letter}</span>,
      )}
    </span>
  );
}
