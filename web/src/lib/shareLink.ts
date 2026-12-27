import { publicUrl } from './platform.ts';

/** What a group's link opens (ADR 0108), besides inviting into the group: a deck, or its test. */
export type LinkTarget = { kind: 'deck' | 'test'; deckId: string };

/**
 * A link to a deck or a test of a group: the group's own invitation with what to open after it. The
 * code is one every member already sees, so the link gives away nothing new, and a student who isn't
 * in the group yet joins it on the way.
 */
export const groupLink = (code: string, { kind, deckId }: LinkTarget) => `${publicUrl}/join/${code}/${kind}/${deckId}`;

/** An address opened from such a link, or from a plain invitation; null for any other. */
export function parseInvite(path: string): { code: string; target?: LinkTarget } | null {
  const match = /^\/join\/([A-Za-z0-9-]{4,16})(?:\/(deck|test)\/([A-Za-z0-9_-]{1,64}))?\/?$/.exec(path);
  if (!match) return null;
  const [, code, kind, deckId] = match;
  return kind ? { code, target: { kind: kind as LinkTarget['kind'], deckId } } : { code };
}

const onTouch = () => typeof matchMedia !== 'undefined' && matchMedia('(pointer: coarse)').matches;

/**
 * Hands the link over: on a phone its own «Поделиться» sheet (WhatsApp, Telegram), elsewhere the
 * clipboard. `failed`: neither was allowed, so the link is to be shown.
 */
export async function sendLink(title: string, url: string): Promise<'shared' | 'copied' | 'failed'> {
  if (onTouch() && 'share' in navigator) {
    try {
      await navigator.share({ title, url });
      return 'shared';
    } catch (error) {
      // Closed without choosing: nothing went wrong, and nothing more to do.
      if (error instanceof DOMException && error.name === 'AbortError') return 'shared';
    }
  }
  try {
    await navigator.clipboard.writeText(url);
    return 'copied';
  } catch {
    return 'failed';
  }
}
