# 0110 — Chivox assesses pronunciation in Speaking and Shadowing

**Status:** Accepted for the trial (the owner, 28 December 2026: «let's use Chivox for now … for the shadowing
exercises and … in the pronunciation part of the assessment feedback»). The test account ends on 11 January 2027.

## Context
Azure gives each sound a percentage as we call it, not what was heard instead. Shadowing gave no feedback at all.
Chivox names the sound: for "think" said as "sink" it answers θ → s.

## Decision
- **Speaking:** the pronunciation part comes from Chivox (`services/speaking/chivox.py`). Whisper, grammar,
  vocabulary, coherence and our own fluency measure stay. **Azure takes over by itself** when Chivox is off, busy,
  expired or down, so the trial's end breaks nothing.
- **Shadowing:** the result of a sentence just said takes the screen over, as it is what the practice is for (the
  owner, 28 December: «it's very small, it's not the main focus»). The score; the sentence large, every word
  coloured; and **one word to fix**, the worst, already open: its wrong letters marked, the sound heard beside the
  one needed, one line on how to make it, and both ways of saying it to hear. Other words open on a tap. The score
  comes first, the sounds of up to three weak words a few seconds later. Speaking's feedback shows the same. If scoring fails, the practice goes on.
  «Говорить вместе» is not scored: the whole part can last minutes.
- **Two steps.** `en.sent.pron` scores a sentence and its words but not the sounds; `en.word.pron` names the sounds
  of one word. So the weakest words are cut out of the recording and asked about one at a time.
- **Only sounds it can stand behind.** A word is cut out exactly, with silence around it: with its neighbours'
  sounds, whole words came back "missing". Nothing is shown when most of the word is wrong, and a sound "missing" at
  a word's very start or end is not reported, as the cut may have clipped it. A false correction is worse than none.
- **Stricter than Chivox's default** (`gop_adjust` −0.5). By default "sink" for "think" got 91 out of 100. Set with
  a handful of synthetic voices: to be checked against real learners.
- **One check at a time** in the server and one in the worker, as the account allows two at once. A shadowing
  learner waits up to 8 s for a turn, then goes on without a score.

## Privacy
- This **replaces** ADR 0098's «recordings stay on the device» for sentences, and Speaking's «audio stays in the EU»:
  recordings go through our server to Chivox, a Chinese company; the trial's servers are in Tokyo.
- We send the recording and the sentence, never a name or id, and ask for no link to the audio. Shadowing
  recordings are not kept by us.
- Chivox's policy says it stores audio and asks for a parent's consent under 18. What it keeps, and a contract
  covering children, are open questions for Chivox before the trial becomes permanent.

## Consequences
- With no keys set (development, tests, CI) nothing is sent and Shadowing looks as before.
- The Rust server does not have this yet; it must before it takes over.
- A class shadowing at the same time will mostly go without scores until the account allows more at once.
