/** What was heard instead of a word's sounds (ADR 0110): «нужно [θ], слышно [s]». */
import { t } from '../i18n/index.ts';

export function SoundNotes({ sounds }: { sounds: readonly { phoneme: string; heard?: string | null }[] }) {
  return (
    <>
      {sounds
        .filter((s) => s.heard != null)
        .map((s, i) => (
          <span key={i}>{s.heard ? t.soundInstead(s.phoneme, s.heard) : t.soundMissed(s.phoneme)}</span>
        ))}
    </>
  );
}
