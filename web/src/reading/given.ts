/** Where a reading given to me is shown (ADR 0105): where its owner filed it. Pure, so it is tested. */

interface Given {
  mine: boolean;
  topic?: string | null;
  category?: string | null;
}

/** Category names are the same whatever their capitals, as on the server. */
export const categoryKey = (name: string) => name.trim().toLowerCase();

/**
 * Given readings by library topic and by category name; the rest `unfiled`: filed nowhere, or
 * given by me (my own text is in its section already).
 */
export function placeGiven<G extends Given>(given: readonly G[], topics: readonly string[]) {
  const byTopic = new Map<string, G[]>();
  const byCategory = new Map<string, { name: string; given: G[] }>();
  const unfiled: G[] = [];
  for (const one of given) {
    if (!one.mine && one.topic && topics.includes(one.topic)) {
      byTopic.set(one.topic, [...(byTopic.get(one.topic) ?? []), one]);
    } else if (!one.mine && one.category) {
      const key = categoryKey(one.category);
      const place = byCategory.get(key) ?? { name: one.category, given: [] };
      place.given.push(one);
      byCategory.set(key, place);
    } else unfiled.push(one);
  }
  return { byTopic, byCategory, unfiled };
}
