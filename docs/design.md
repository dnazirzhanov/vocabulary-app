# The look of the app, and changing it

The app will be redesigned, maybe completely. This is what keeps that a change of clothes and not of
bones, and how to go about it.

## Three layers
| Layer | Where | A redesign |
|---|---|---|
| **Tokens**: colours, type, space, corners, motion | `web/src/styles/tokens.css` | changes the values; most of the app follows |
| **Pieces**: buttons, lists, windows, icons | `web/src/ui/` | restyles each once, for every screen |
| **Screens**: what goes where | `web/src/<section>/*.tsx` with a `.module.css` beside it | replaced one section at a time |

Under them, nothing knows what the app looks like: `lib/` (the API), `local/` (this device's data),
`study/` (lessons offline), `i18n/` (the words). **A redesign doesn't touch these, and they never import
a screen.** The server sends data, never layout or colours.

## Rules that keep it so
- A colour is written only in `tokens.css`; a stylesheet names it by its job (`--color-surface`), not
  its look. `web/src/styles/tokens.test.ts` refuses new ones
  and lists the stylesheets that still hold old ones. The reading page's papers and the
  schedule's kinds are palettes of their own.
- A screen's data comes from a hook or a function beside it, so the screen can be written anew and the
  data kept.
- Browser tests find things by role and name (`getByRole('button', { name: … })`), never by class or
  place. They then say whether a new screen still does everything the old one did.
- Every text is in `i18n/`, all six languages: a new design is not a new translation.

## Doing a redesign
1. Tokens first, then the pieces, on a branch of its own; look at every screen (skill
   `learning-app-design`).
2. Then screens, one section to a pull request. Two people, or agents, can take two sections.
3. The browser tests must pass unchanged. One that has to change says what the learner loses or gains;
   say so in the pull request.
