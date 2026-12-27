# 0102. A spoken answer that failed on our side is assessed after all

**Status:** accepted, 24 December 2026

## Context
On 23 December the OpenAI key expired. A 62-second answer was marked failed at the first refusal,
its page showed no reason, it could not be opened from the lists, and nothing tried again, although
the recording was kept. The queue had retries, but a refusal by Whisper ended the job before them.

## Decision
- **Whose fault.** A refusal of the key, a limit, an outage, no connection or a crash of ours is
  ours. A file Whisper refuses (other 4xx) is the recording's: the learner records again.
- **What passes by itself** (limit, outage, connection) goes back to the queue: three attempts,
  30 s then 60 s apart. A refused key fails at once: waiting does not mend it.
- **The learner** sees whose fault it was, and for ours «Оценить снова»
  (`POST /speaking/sessions/{id}/retry`), as long as the recording is kept.
- **The worker**, when it starts, puts the last 14 days' answers that failed on our side back in the
  queue. It restarts on every deploy and change of a secret, so a mended key brings them back.
- The worker undoes a half-done run before it records the failure: the run's lock on the session
  otherwise blocks the write forever.

## Consequences
- No migration: the reason is already stored.
- While a key stays broken, each restart tries those answers once more; a refused call costs nothing.
- Nobody is told yet that a key has stopped working; the learner still notices first.
