import { lazy, useState, type ComponentType } from 'react';

/**
 * A screen whose code is loaded apart from the app's, as with React's `lazy`, but that can be loaded
 * before it is opened (ADR 0107). Once its code is here, the screen is drawn in the same frame.
 * `lazy` alone would still wait for it, and React 19 then holds the screen back about 300 ms before
 * showing what it waited for, even when the code took 5 ms.
 */
export function preloadable<P extends object>(load: () => Promise<ComponentType<P>>) {
  let loaded: ComponentType<P> | null = null;
  let loading: Promise<ComponentType<P>> | null = null;
  const fetchCode = () =>
    (loading ??= load().then(
      (component) => (loaded = component),
      (error: unknown) => {
        loading = null; // tried again at the next opening
        throw error;
      },
    ));
  const Lazy = lazy(() => fetchCode().then((component) => ({ default: component })));
  function Screen(props: P) {
    // Chosen once for each opening: changing it later would draw the screen again from nothing.
    const [Shown] = useState<ComponentType<P>>(() => loaded ?? (Lazy as unknown as ComponentType<P>));
    return <Shown {...props} />;
  }
  /** Loads the code now; a failure is quiet (the screen tries again when opened). */
  const preload = () =>
    fetchCode().then(
      () => undefined,
      () => undefined,
    );
  return Object.assign(Screen, { preload });
}
