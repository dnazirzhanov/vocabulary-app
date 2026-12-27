import type { AuthChangeEvent, Session as AuthSession } from '@supabase/supabase-js';
import { Suspense, useCallback, useEffect, useRef, useState } from 'react';
import { bindAccount, closeLocal, localForgetter, openLocal, withSnapshot } from './local/session.ts';
import { shownFor } from './local/shown.ts';
import { readSnapshot, saveSnapshot } from './local/db.ts';
import { syncNow } from './local/sync.ts';
import { setOffline } from './local/online.ts';
import { AuthScreen, NewPasswordScreen } from './auth/AuthScreen.tsx';
import { DeckEditor } from './decks/DeckEditor.tsx';
import { DeckScreen } from './decks/DeckScreen.tsx';
import { GroupDecks } from './decks/GroupDecks.tsx';
import { WordsScreen } from './words/WordsScreen.tsx';
import { GoalScreen } from './goal/GoalScreen.tsx';
import { GroupScreen } from './groups/GroupScreen.tsx';
import { GroupsScreen, warmGroups } from './groups/GroupsScreen.tsx';
import { JoinScreen } from './groups/JoinScreen.tsx';
import { DeckTestScreen } from './tests/DeckTestScreen.tsx';
import { TestRun } from './tests/TestRun.tsx';
import { TestsScreen } from './tests/TestsScreen.tsx';
import { CourseScreen } from './home/CourseScreen.tsx';
import { HomeScreen } from './home/HomeScreen.tsx';
import { LessonScreen } from './lesson/LessonScreen.tsx';
import { NavShell, type NavTab } from './nav/NavShell.tsx';
import { preloadable } from './nav/preloadable.tsx';
import { reloadIfNewer, takePendingTab } from './lib/freshness.ts';
import { api, ApiError, describeError } from './lib/api.ts';
import { authMode, storedSignIn, supabase } from './lib/auth.ts';
import { forgetRunningTest, runningTest } from './lib/groupTests.ts';
import { forgetDevice } from './lib/push.ts';
import { parseInvite, type LinkTarget } from './lib/shareLink.ts';
import type { Deck, Me, Session, Summary, TestAttempt } from './lib/types.ts';
import { ProgressScreen, warmProgress } from './progress/ProgressScreen.tsx';
import { SessionSummary } from './summary/SessionSummary.tsx';
import { study } from './study/device.ts';
import { PrimaryButton } from './ui/PrimaryButton.tsx';
import { switchLanguage, t, uiLanguage } from './i18n/index.ts';
import {
  listQuestions as speakingQuestions,
  type SpeakingQuestion,
  type SpeakingSessionDetail,
} from './speaking/api.ts';
import { listExercises, type ShadowingExercise } from './shadowing/api.ts';
import type { TaskLink } from './planner/api.ts';
import { articleOf } from './planner/articleOf.ts';

// Reading Mode (an experiment): its code, styles and font load only when it is opened.
const ReadingLibrary = preloadable(() => import('./reading/ReadingScreens.tsx').then((m) => m.Library));
const ReadingArticle = preloadable(() => import('./reading/ReadingScreens.tsx').then((m) => m.Reader));
const ReadingGive = preloadable(() => import('./reading/GiveReading.tsx').then((m) => m.GiveReading));
const ReadingEditQuestions = preloadable(() => import('./reading/EditQuestions.tsx').then((m) => m.EditQuestions));
const ReadingOwnText = preloadable(() => import('./reading/OwnText.tsx').then((m) => m.OwnText));

// Mentor tab: loaded only when its tab is opened, so home does not pull the mentor's
// deterministic planner and its view of the reading index.
const MentorScreen = preloadable(() => import('./mentor/MentorScreen.tsx').then((m) => m.MentorScreen));
const PlannerScreen = preloadable(() => import('./planner/PlannerScreen.tsx').then((m) => m.default));
import type { StudyItem } from './planner/studyPlan.ts';

// Speaking tab: loaded only when its tab is opened.
const SpeakingExerciseScreen = preloadable(() => import('./speaking/ExerciseScreen.tsx').then((m) => m.ExerciseScreen));
const SpeakingHomeScreen = preloadable(() => import('./speaking/SpeakingHome.tsx').then((m) => m.SpeakingHome));
const SpeakingTopicScreen = preloadable(() => import('./speaking/TopicScreen.tsx').then((m) => m.TopicScreen));
const SpeakingQuestionScreen = preloadable(() => import('./speaking/QuestionScreen.tsx').then((m) => m.QuestionScreen));
const SpeakingArchiveScreen = preloadable(() => import('./speaking/ArchiveScreen.tsx').then((m) => m.ArchiveScreen));
const SpeakingEvaluationScreen = preloadable(() =>
  import('./speaking/EvaluationScreen.tsx').then((m) => m.EvaluationScreen),
);
// Writing tab: its whole flow is one lazy chunk, loaded when the tab is opened.
const WritingFlow = preloadable<{ questionId?: string }>(() =>
  import('./writing/WritingFlow.tsx').then((m) => m.default),
);
const ShadowingHomeScreen = preloadable(() => import('./shadowing/ShadowingHome.tsx').then((m) => m.ShadowingHome));
const ShadowingPlayerScreen = preloadable(() =>
  import('./shadowing/ShadowingPlayerScreen.tsx').then((m) => m.ShadowingPlayerScreen),
);
const SentencePracticeScreen = preloadable(() =>
  import('./shadowing/SentencePractice.tsx').then((m) => m.SentencePractice),
);
const YouTubeCreateScreen = preloadable(() =>
  import('./shadowing/YouTubeCreateScreen.tsx').then((m) => m.YouTubeCreateScreen),
);

/** Where a deck's page was opened from, for its «Назад». */
type PageFrom = 'home' | 'course' | 'progress' | 'reading-decks' | 'plans' | GroupPage;
/** From a group's decks (ADR 0108). */
type GroupPage = `group:${string}`;
const groupOf = (from?: string) => (from?.startsWith('group:') ? from.slice('group:'.length) : null);

type Screen =
  | { name: 'home' }
  | { name: 'mentor' }
  | { name: 'plans' }
  | { name: 'speaking'; view?: 'home' | 'topics' }
  | { name: 'writing'; questionId?: string }
  | { name: 'shadowing' }
  | { name: 'speaking-archive' }
  | { name: 'shadowing-player'; exercise: ShadowingExercise }
  | { name: 'shadowing-practice'; exercise: ShadowingExercise }
  | { name: 'shadowing-new' }
  | { name: 'speaking-topic'; topic: string; questions: SpeakingQuestion[] }
  | { name: 'speaking-question'; question: SpeakingQuestion; topicQuestions: SpeakingQuestion[] }
  | { name: 'speaking-exercise'; question: SpeakingQuestion; topicQuestions: SpeakingQuestion[] }
  | {
      name: 'speaking-eval';
      session: SpeakingSessionDetail;
      question: SpeakingQuestion;
      topicQuestions: SpeakingQuestion[];
      /** Opened from the archive: back returns there. */
      fromArchive?: boolean;
    }
  | { name: 'session'; session: Session }
  | { name: 'summary'; summary: Summary }
  | { name: 'progress' }
  | { name: 'groups' }
  | { name: 'board'; groupId: string; invite?: boolean }
  // A group's tests (ADR 0046); `initial`: the attempt just started, absent after a reload.
  | { name: 'group-decks'; groupId: string }
  | { name: 'tests'; groupId: string }
  | { name: 'deck-test'; groupId: string; deckId: string }
  | { name: 'test-run'; groupId: string; deckId: string; attemptId: string; initial?: TestAttempt }
  | { name: 'course' }
  // Decks made from readings, apart from the others on home.
  | { name: 'reading-decks' }
  // A deck's page (ADR 0020); `from`: where «Назад» leads.
  | { name: 'deck-page'; deckId: string; from: PageFrom }
  | { name: 'words'; deckId: string; title: string; mine: boolean; from: PageFrom }
  // A deck's editor (ADR 0019); `groupId`: opened from that group's board, so «Назад» returns there;
  // `from`: opened from the deck's words (ADR 0051), which «Назад» returns to.
  // `from`: opened from a deck page's words. `back`: opened from the decks made from readings.
  | { name: 'deck'; deckId: string; groupId: string | null; from?: PageFrom; back?: 'reading-decks' }
  | { name: 'join'; code: string; target?: LinkTarget }
  | { name: 'reading' }
  | { name: 'article'; articleId: string; assignmentId?: string }
  // «Поделиться с группой» for a text (round 2, D).
  | { name: 'give-reading'; articleId: string }
  // «Изменить вопросы» for a text of one's own.
  | { name: 'edit-questions'; articleId: string }
  // «Свой текст»: a text of one's own for Reading Mode, into this category (round 2).
  | { name: 'own-text'; categoryId: string | null };

// An invite link (/join/CODE), or one to a group's deck or test (ADR 0108), is remembered for this tab, so it survives signing in and the
// first-run screens; the address bar goes back to "/" because the app has no router.
const INVITE_KEY = 'pendingInvite';
function rememberInviteFromUrl() {
  if (!parseInvite(location.pathname)) return;
  const invite = location.pathname.slice('/join/'.length);
  try {
    sessionStorage.setItem(INVITE_KEY, invite);
  } catch {
    // storage unavailable (private mode): the join screen still opens for this page load
    pendingFallback = invite;
  }
  history.replaceState(null, '', '/');
}
let pendingFallback: string | null = null;
function pendingInvite(): string | null {
  try {
    return sessionStorage.getItem(INVITE_KEY) ?? pendingFallback;
  } catch {
    return pendingFallback;
  }
}
function forgetInvite() {
  pendingFallback = null;
  try {
    sessionStorage.removeItem(INVITE_KEY);
  } catch {
    // nothing stored
  }
}
rememberInviteFromUrl();
const TABS: readonly NavTab[] = ['today', 'plans', 'mentor', 'reading', 'speaking', 'writing', 'friends', 'progress'];

/** After a reload into a newer release, the tab the learner had just chosen opens. */
function ReopenTab({ open }: { open: (tab: NavTab) => void }) {
  const done = useRef(false);
  useEffect(() => {
    if (done.current) return;
    done.current = true;
    const tab = takePendingTab();
    if (tab && (TABS as readonly string[]).includes(tab)) open(tab as NavTab);
  }, [open]);
  return null;
}

const startScreen = (): Screen => {
  const invite = parseInvite(`/join/${pendingInvite() ?? ''}`);
  if (invite) return { name: 'join', ...invite };
  // A reload in the middle of a test goes straight back to it: its clock keeps running.
  const running = runningTest();
  return running ? { name: 'test-run', ...running } : { name: 'home' };
};

type Account =
  | { status: 'loading' }
  | { status: 'signedOut' }
  // A recovery code was accepted: signed in, but a new password comes before anything else.
  | { status: 'newPassword'; email: string | null; subject: string }
  // `subject` is the sign-in's own id (Supabase's user id, `dev` without sign-in): it finds this
  // device's kept data before the server answers.
  | { status: 'signedIn'; email: string | null; subject: string };

/** Development builds have no sign-in; production builds open with the one this device keeps. */
function firstAccount(): Account {
  if (authMode === 'dev') return { status: 'signedIn', email: null, subject: 'dev' };
  const stored = storedSignIn();
  return stored ? { status: 'signedIn', ...stored } : { status: 'loading' };
}

function useAccount() {
  const [account, setAccount] = useState<Account>(firstAccount);
  useEffect(() => {
    if (!supabase) return;
    const apply = (event: AuthChangeEvent | null, session: AuthSession | null) =>
      setAccount((current) => {
        if (!session) {
          // No connection to renew the token with: still signed in, on what this device kept.
          const stored = event === 'SIGNED_OUT' ? null : storedSignIn();
          if (!stored) return { status: 'signedOut' };
          return current.status === 'loading' ? { status: 'signedIn', ...stored } : current;
        }
        const email = session.user.email ?? null;
        if (event === 'PASSWORD_RECOVERY') return { status: 'newPassword', email, subject: session.user.id };
        // Token refreshes and returning to the tab must not skip the new password.
        if (current.status === 'newPassword') return current;
        // The same learner: nothing to draw again.
        if (current.status === 'signedIn' && current.subject === session.user.id && current.email === email)
          return current;
        return { status: 'signedIn', email, subject: session.user.id };
      });
    void supabase.auth.getSession().then(({ data }) => apply(null, data.session));
    const { data } = supabase.auth.onAuthStateChange(apply);
    return () => data.subscription.unsubscribe();
  }, []);
  const passwordSaved = useCallback(
    () =>
      setAccount((current) =>
        current.status === 'newPassword'
          ? { status: 'signedIn', email: current.email, subject: current.subject }
          : current,
      ),
    [],
  );
  return { account, passwordSaved };
}

/** This device only: a phone stays signed in when the laptop signs out, its reminders stop here. */
async function signOutHere() {
  forgetRunningTest();
  await forgetDevice().catch(() => undefined);
  // What this device kept for the account stays, closed, for its next sign-in; no one else opens it.
  closeLocal();
  await supabase?.auth.signOut({ scope: 'local' });
}

export function App() {
  const { account, passwordSaved } = useAccount();
  // Before any tab is drawn: nothing remembered for another sign-in is shown to this one.
  shownFor(account.status === 'signedIn' || account.status === 'newPassword' ? account.subject : null);
  if (account.status === 'loading') return null;
  if (account.status === 'signedOut') return <AuthScreen invited={pendingInvite() !== null} />;
  if (account.status === 'newPassword') return <NewPasswordScreen onDone={passwordSaved} />;
  // Keyed by account, so signing in as someone else starts from a fresh home screen.
  return <Learning key={account.subject} email={account.email} subject={account.subject} />;
}

type Profile = { me: Me; decks: Deck[] };

/**
 * The learner's settings and the course levels; without a connection, the last ones this device
 * kept, so the app still opens. Null when the page reloads into another device's chosen language.
 */
async function loadProfile(subject: string): Promise<Profile | null> {
  await openLocal(subject);
  const [me, decks] = await Promise.all([
    withSnapshot('me', () => api.me()),
    withSnapshot('courseDecks', () => api.listDecks()),
  ]);
  const offline = me.offline || decks.offline;
  setOffline(offline);
  if (!offline) {
    // The server named the account: this device's store is its own (another account's never
    // opens), and keeps this answer for the next time there is no connection.
    const db = await bindAccount(subject, me.value.id);
    if (db) await Promise.all([saveSnapshot(db, 'me', me.value), saveSnapshot(db, 'courseDecks', decks.value)]);
    // Changes made here while offline go now; my decks come up to date (ADR 0061).
    void syncNow();
    // Another device chose: follow it. A new account takes what this device shows, saved before
    // anything is shown: sent in the background, it could land after the learner's own first
    // choice of language and undo it.
    if (me.value.ui_language === null) {
      const saved = await api.updateMe({ ui_language: uiLanguage }).catch(() => null);
      if (saved && db) await saveSnapshot(db, 'me', saved).catch(() => null);
      return { me: saved ?? me.value, decks: decks.value };
    }
    if (me.value.ui_language !== uiLanguage && switchLanguage(me.value.ui_language)) return null;
  }
  return { me: me.value, decks: decks.value };
}

/**
 * The same as this device last had them, or null if it can't open the app with them: never kept, or
 * the first-run screens or a page in another language come first.
 */
async function keptProfile(subject: string): Promise<Profile | null> {
  const db = await openLocal(subject);
  if (!db) return null;
  const [me, decks] = await Promise.all([readSnapshot<Me>(db, 'me'), readSnapshot<Deck[]>(db, 'courseDecks')]);
  if (!me || !decks || !me.value.onboarded || me.value.name === null) return null;
  return me.value.ui_language === uiLanguage ? { me: me.value, decks: decks.value } : null;
}

/**
 * The learner's settings and the decks, which decide whether the first-run screens come first. The
 * app opens with the kept ones at once; the server's take their place when they come.
 */
function useProfile(subject: string) {
  const [profile, setProfile] = useState<Profile | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      keptProfile(subject)
        .catch(() => null)
        .then((kept) => {
          if (kept) setProfile((shown) => shown ?? kept);
          return loadProfile(subject).then(
            // Not over what the learner changed while it was on its way.
            (loaded) => loaded && setProfile((shown) => (shown === null || shown === kept ? loaded : shown)),
            (caught: unknown) => {
              if (!kept) setError(describeError(caught));
            },
          );
        }),
    [subject],
  );
  useEffect(() => {
    void load();
  }, [load]);
  const retry = () => {
    setError(null);
    void load();
  };
  return { profile, setProfile, error, retry };
}

/** Soon after the app has opened, when the browser has nothing else to do; cancelled on leaving. */
function whenQuiet(run: () => void): () => void {
  let idle: number | undefined;
  const timer = window.setTimeout(() => {
    idle = window.requestIdleCallback ? window.requestIdleCallback(run, { timeout: 2000 }) : window.setTimeout(run, 0);
  }, 300);
  return () => {
    window.clearTimeout(timer);
    if (idle !== undefined) (window.cancelIdleCallback ?? window.clearTimeout)(idle);
  };
}

/**
 * Each tab's code, then its data (ADR 0107): opened later, a tab is drawn in its first frame with
 * what the server said a moment ago, and asks again behind it. Only the tabs this learner has; data
 * only online (offline, the tabs open as before, from what the device keeps).
 */
function warmTabs(me: Me) {
  const code: { preload: () => Promise<void> }[] = [PlannerScreen, SpeakingHomeScreen, ShadowingHomeScreen];
  if (me.reading) code.push(ReadingLibrary);
  if (me.writing) code.push(WritingFlow);
  if (me.mentor) code.push(MentorScreen);
  for (const screen of code) void screen.preload();
  if (!navigator.onLine) return;
  const quiet = (warming: Promise<unknown>) => void warming.catch(() => undefined);
  quiet(warmProgress());
  quiet(warmGroups());
  quiet(import('./planner/PlannerScreen.tsx').then((m) => m.warmPlans()));
  quiet(import('./speaking/SpeakingHome.tsx').then((m) => m.warmSpeaking()));
  quiet(import('./shadowing/ShadowingHome.tsx').then((m) => m.warmShadowing()));
  if (me.reading) quiet(import('./reading/ReadingScreens.tsx').then((m) => m.warmReading()));
  if (me.writing) quiet(import('./writing/WritingFlow.tsx').then((m) => m.warmWriting()));
}

/** A few screens and no router: all state that matters lives on the server, so home can always reload it. */
function Learning({ email, subject }: { email: string | null; subject: string }) {
  const { profile, setProfile, error, retry } = useProfile(subject);
  const [screen, setScreen] = useState<Screen>(startScreen);
  // The deck a study session was started for, so «Дальше» keeps to it and leaving returns to its
  // page; and where that page was opened from, for its «Назад».
  const [scope, setScope] = useState<string | null>(null);
  const [pageFrom, setPageFrom] = useState<PageFrom>('home');
  // A lesson started from «Планы» (ADR 0089) goes back there when it ends.
  const [fromPlans, setFromPlans] = useState(false);
  const goHome = useCallback(() => setScreen({ name: 'home' }), []);
  // Once the app has opened and is quiet, every tab's code and data, so each opens at once (ADR 0107).
  const learner = profile?.me ?? null;
  const tabs = learner && `${learner.id}:${learner.reading}:${learner.writing}:${learner.mentor}`;
  useEffect(() => {
    if (!learner) return;
    return whenQuiet(() => warmTabs(learner));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once for each account and its tabs
  }, [tabs]);
  const openPage = useCallback((deckId: string, from: PageFrom) => {
    setPageFrom(from);
    setScreen({ name: 'deck-page', deckId, from });
  }, []);
  // A group task's material (ADR 0096): its own screen, as if opened in its section.
  const openLink = useCallback(
    (link: TaskLink) => {
      if (link.kind === 'deck') return openPage(link.ref, 'plans');
      if (link.kind === 'reading') return setScreen({ name: 'article', articleId: articleOf(link.ref) });
      if (link.kind === 'writing') return setScreen({ name: 'writing', questionId: link.ref });
      if (link.kind === 'speaking') {
        void speakingQuestions().then(
          (all) => {
            const question = all.find((q) => q.id === link.ref);
            if (question) setScreen({ name: 'speaking-question', question, topicQuestions: [question] });
          },
          () => undefined,
        );
        return;
      }
      void listExercises().then(
        (all) => {
          const exercise = all.find((e) => e.id === link.ref);
          if (exercise) setScreen({ name: 'shadowing-practice', exercise });
        },
        () => undefined,
      );
    },
    [openPage],
  );
  // After a lesson: back to the deck it was from.
  const leave = useCallback(() => {
    if (fromPlans) {
      setFromPlans(false);
      setScreen({ name: 'plans' });
    } else if (scope) openPage(scope, pageFrom);
    else setScreen({ name: 'home' });
  }, [fromPlans, scope, pageFrom, openPage]);
  const showSession = useCallback((session: Session) => setScreen({ name: 'session', session }), []);
  const startSession = useCallback((session: Session, from: string | null) => {
    setScope(from);
    setFromPlans(false);
    setScreen({ name: 'session', session });
  }, []);
  /** A study item tapped in «Планы»: its flashcards or spelling at once, back to «Планы» after. */
  const startFromPlans = useCallback(async (item: StudyItem): Promise<boolean> => {
    try {
      const session =
        item.kind === 'learn'
          ? await study.startStudySession(item.deckId)
          : await study.startSpellingSession(item.deckId);
      setScope(item.deckId);
      setPageFrom('plans');
      setFromPlans(true);
      setScreen({ name: 'session', session });
      return true;
    } catch {
      return false;
    }
  }, []);
  const showSummary = useCallback((summary: Summary) => setScreen({ name: 'summary', summary }), []);
  // Bumped when the groups change, so the navigation's line about them refreshes.

  if (error) {
    return (
      <main className="message-screen">
        <p role="alert">{error}</p>
        <PrimaryButton type="button" onClick={retry}>
          {t.tryAgain}
        </PrimaryButton>
      </main>
    );
  }
  if (!profile) return null;
  const { me, decks } = profile;
  // A name is asked of everyone once, those who started before it was too (ADR 0057).
  if (!me.onboarded || me.name === null) {
    return (
      <GoalScreen
        me={me}
        onDone={(updated) => {
          setProfile({ me: updated, decks });
          setScreen(startScreen());
        }}
      />
    );
  }
  if (screen.name === 'own-text') {
    return (
      <Suspense fallback={null}>
        <ReadingOwnText
          categoryId={screen.categoryId}
          onBack={() => setScreen({ name: 'reading' })}
          onSaved={(articleId) => setScreen({ name: 'article', articleId })}
        />
      </Suspense>
    );
  }
  if (screen.name === 'edit-questions') {
    const { articleId } = screen;
    return (
      <Suspense fallback={null}>
        <ReadingEditQuestions readingId={articleId} onDone={() => setScreen({ name: 'article', articleId })} />
      </Suspense>
    );
  }
  if (screen.name === 'give-reading') {
    const { articleId } = screen;
    return (
      <Suspense fallback={null}>
        <ReadingGive account={me.id} articleId={articleId} onBack={() => setScreen({ name: 'article', articleId })} />
      </Suspense>
    );
  }
  if (screen.name === 'article') {
    return (
      <Suspense fallback={null}>
        <ReadingArticle
          key={`${screen.articleId}:${screen.assignmentId ?? ''}`}
          account={me.id}
          articleId={screen.articleId}
          assignmentId={screen.assignmentId}
          onBack={() => setScreen({ name: 'reading' })}
          onStudy={(session, deckId) => startSession(session, deckId)}
          onGive={(articleId) => setScreen({ name: 'give-reading', articleId })}
          onEditQuestions={(articleId) => setScreen({ name: 'edit-questions', articleId })}
        />
      </Suspense>
    );
  }
  if (screen.name === 'session') {
    return <LessonScreen key={screen.session.id} session={screen.session} onComplete={showSummary} onExit={leave} />;
  }
  if (screen.name === 'summary') {
    const { summary } = screen;
    return (
      <SessionSummary
        summary={summary}
        onPractice={async () => showSession(await study.startHardSession(summary.deck_id))}
        onNext={async () => {
          // Another study session if anything is due or new words remain; otherwise home explains.
          try {
            showSession(await study.startStudySession(scope));
          } catch (error) {
            if (error instanceof ApiError && error.status === 409) goHome();
            else throw error;
          }
        }}
        onSpelling={async () => showSession(await study.startSpellingSession(summary.deck_id))}
        onHome={leave}
      />
    );
  }
  if (screen.name === 'test-run') {
    const { groupId, deckId } = screen;
    return (
      <TestRun
        key={screen.attemptId}
        groupId={groupId}
        deckId={deckId}
        attemptId={screen.attemptId}
        initial={screen.initial}
        onDone={() => {
          forgetRunningTest();
          setScreen({ name: 'deck-test', groupId, deckId });
        }}
      />
    );
  }
  if (screen.name === 'join') {
    return (
      <JoinScreen
        code={screen.code}
        target={screen.target}
        onJoined={(groupId) => {
          forgetInvite();
          const { target } = screen;
          if (target?.kind === 'deck') openPage(target.deckId, `group:${groupId}`);
          else if (target) setScreen({ name: 'deck-test', groupId, deckId: target.deckId });
          else setScreen({ name: 'board', groupId });
        }}
        onCancel={() => {
          forgetInvite();
          goHome();
        }}
      />
    );
  }

  // Every other screen sits in the navigation, which stays mounted while the screens change.
  // Chunk 2+: the server tells us whether this account is a Speaking tester (SPEAKING_TESTERS).
  const speakingEnabled = me.speaking === true;
  const navigate = (tab: NavTab) => {
    // A newer release is out: this calm moment loads it, and the new page opens this tab.
    if (reloadIfNewer(tab)) return;
    if (tab === 'today') goHome();
    else if (tab === 'mentor') setScreen({ name: 'mentor' });
    else if (tab === 'plans') setScreen({ name: 'plans' });
    else if (tab === 'progress') setScreen({ name: 'progress' });
    else if (tab === 'reading') setScreen({ name: 'reading' });
    // Shadowing is everyone's (ADR 0097); the rest of «Говорение» is for its testers.
    else if (tab === 'speaking') setScreen(speakingEnabled ? { name: 'speaking' } : { name: 'shadowing' });
    else if (tab === 'writing') setScreen({ name: 'writing' });
    // «Друзья» always opens the list of groups first (ADR 0023).
    else setScreen({ name: 'groups' });
  };
  return (
    <NavShell
      tab={tabOf(screen)}
      onNavigate={navigate}
      account={{
        email,
        onSignOut: supabase ? signOutHere : undefined,
        onAccountDeleted: () => {
          // The account is gone, and with it everything this device kept of it: signed out
          // first, so nothing on the page reaches for it while it is deleted.
          const forget = localForgetter();
          void (supabase ? signOutHere() : Promise.resolve(goHome())).then(forget);
        },
      }}
      onSignOut={supabase && screen.name === 'home' ? signOutHere : undefined}
      reading={me.reading === true}
      mentor={me.mentor === true}
      speaking
      writing={me.writing === true}
      focused={screen.name === 'mentor'}
    >
      <ReopenTab open={navigate} />
      {tabScreen()}
    </NavShell>
  );

  function tabScreen() {
    if (screen.name === 'reading') {
      return (
        <Suspense fallback={null}>
          <ReadingLibrary
            account={me.id}
            onOpen={(articleId, assignmentId) => setScreen({ name: 'article', articleId, assignmentId })}
            onAddText={(categoryId) => setScreen({ name: 'own-text', categoryId })}
          />
        </Suspense>
      );
    }
    if (screen.name === 'groups') {
      return (
        <GroupsScreen
          onOpen={(groupId, created) => {
            setScreen({ name: 'board', groupId, invite: created });
          }}
          onJoinCode={(code) => setScreen({ name: 'join', code })}
        />
      );
    }
    if (screen.name === 'board') {
      return (
        <GroupScreen
          key={screen.groupId}
          groupId={screen.groupId}
          inviteOnOpen={screen.invite}
          onDecks={() => setScreen({ name: 'group-decks', groupId: screen.groupId })}
          onTests={() => setScreen({ name: 'tests', groupId: screen.groupId })}
          onOpenLink={openLink}
          onBack={() => setScreen({ name: 'groups' })}
          onLeft={() => {
            setScreen({ name: 'groups' });
          }}
        />
      );
    }
    if (screen.name === 'group-decks') {
      const { groupId } = screen;
      return (
        <GroupDecks
          key={groupId}
          groupId={groupId}
          onOpen={(deckId) => openPage(deckId, `group:${groupId}`)}
          onEdit={(deckId) => setScreen({ name: 'deck', deckId, groupId })}
          onBack={() => setScreen({ name: 'board', groupId })}
        />
      );
    }
    if (screen.name === 'tests') {
      const { groupId } = screen;
      return (
        <TestsScreen
          key={groupId}
          groupId={groupId}
          onOpen={(deckId) => setScreen({ name: 'deck-test', groupId, deckId })}
          onBack={() => setScreen({ name: 'board', groupId })}
        />
      );
    }
    if (screen.name === 'deck-test') {
      const { groupId, deckId } = screen;
      return (
        <DeckTestScreen
          key={deckId}
          groupId={groupId}
          deckId={deckId}
          onRun={(attempt) => setScreen({ name: 'test-run', groupId, deckId, attemptId: attempt.id, initial: attempt })}
          onBack={() => setScreen({ name: 'tests', groupId })}
        />
      );
    }
    if (screen.name === 'deck') {
      const { deckId, groupId, from, back } = screen;
      const leaveEditor = (): Screen =>
        groupId ? { name: 'group-decks', groupId } : back ? { name: 'reading-decks' } : { name: 'home' };
      return (
        <DeckEditor
          key={deckId}
          deckId={deckId}
          backLabel={from ? t.deckWords : groupId ? t.theGroupSDecks : back ? t.fromReading : t.myDecks}
          onDone={(title) => setScreen(from ? { name: 'words', deckId, title, mine: true, from } : leaveEditor())}
          onDeleted={() => setScreen(leaveEditor())}
          onStudy={(session) => startSession(session, deckId)}
          onOpenDeck={(id) => setScreen({ name: 'deck', deckId: id, groupId: null })}
        />
      );
    }
    if (screen.name === 'plans') {
      return (
        <Suspense fallback={null}>
          <PlannerScreen
            onOpenDeck={(deckId) => openPage(deckId, 'plans')}
            onStartStudy={startFromPlans}
            onOpenLink={openLink}
          />
        </Suspense>
      );
    }
    if (screen.name === 'mentor') {
      return (
        <Suspense fallback={null}>
          <MentorScreen
            account={me.id}
            onOpenArticle={(articleId) => setScreen({ name: 'article', articleId })}
            onStartSession={startSession}
            onOpenWriting={() => setScreen({ name: 'writing' })}
            onOpenSpeaking={() => setScreen({ name: 'speaking' })}
            onLeave={() => navigate('today')}
          />
        </Suspense>
      );
    }
    if (screen.name === 'writing') {
      return (
        <Suspense fallback={null}>
          <WritingFlow key={screen.questionId ?? ''} questionId={screen.questionId} />
        </Suspense>
      );
    }
    if (screen.name === 'speaking') {
      return (
        <Suspense fallback={null}>
          <SpeakingHomeScreen
            view={screen.view}
            onOpenTopics={() => setScreen({ name: 'speaking', view: 'topics' })}
            onSelectTopic={(topic, questions) => setScreen({ name: 'speaking-topic', topic, questions })}
            onSelectShadowing={() => setScreen({ name: 'shadowing' })}
            onOpenArchive={() => setScreen({ name: 'speaking-archive' })}
            onBack={screen.view === 'topics' ? () => setScreen({ name: 'speaking' }) : goHome}
          />
        </Suspense>
      );
    }
    if (screen.name === 'speaking-archive') {
      return (
        <Suspense fallback={null}>
          <SpeakingArchiveScreen
            onOpen={(session, question, all) =>
              setScreen({
                name: 'speaking-eval',
                session,
                question,
                topicQuestions: all.filter((q) => q.topic === question.topic),
                fromArchive: true,
              })
            }
            onBack={() => setScreen({ name: 'speaking' })}
          />
        </Suspense>
      );
    }
    if (screen.name === 'shadowing') {
      return (
        <Suspense fallback={null}>
          <ShadowingHomeScreen
            onSelectExercise={(exercise) => setScreen({ name: 'shadowing-practice', exercise })}
            onNew={() => setScreen({ name: 'shadowing-new' })}
            onBack={speakingEnabled ? () => setScreen({ name: 'speaking' }) : goHome}
          />
        </Suspense>
      );
    }
    if (screen.name === 'shadowing-new') {
      return (
        <Suspense fallback={null}>
          <YouTubeCreateScreen
            onCreated={(exercise) => setScreen({ name: 'shadowing-practice', exercise })}
            onBack={() => setScreen({ name: 'shadowing' })}
          />
        </Suspense>
      );
    }
    if (screen.name === 'shadowing-practice') {
      const { exercise } = screen;
      return (
        <Suspense fallback={null}>
          <SentencePracticeScreen
            key={exercise.id}
            exercise={exercise}
            onBack={() => setScreen({ name: 'shadowing' })}
            onTogether={
              exercise.source === 'youtube' ? undefined : () => setScreen({ name: 'shadowing-player', exercise })
            }
          />
        </Suspense>
      );
    }
    if (screen.name === 'shadowing-player') {
      return (
        <Suspense fallback={null}>
          <ShadowingPlayerScreen
            exercise={screen.exercise}
            onBack={() => setScreen({ name: 'shadowing-practice', exercise: screen.exercise })}
          />
        </Suspense>
      );
    }
    if (screen.name === 'speaking-topic') {
      return (
        <Suspense fallback={null}>
          <SpeakingTopicScreen
            topic={screen.topic}
            questions={screen.questions}
            onSelectQuestion={(question) =>
              setScreen({ name: 'speaking-question', question, topicQuestions: screen.questions })
            }
            onBack={() => setScreen({ name: 'speaking', view: 'topics' })}
          />
        </Suspense>
      );
    }
    if (screen.name === 'speaking-question') {
      return (
        <Suspense fallback={null}>
          <SpeakingQuestionScreen
            question={screen.question}
            onRecord={() =>
              setScreen({ name: 'speaking-exercise', question: screen.question, topicQuestions: screen.topicQuestions })
            }
            onViewAttempt={(session) =>
              setScreen({
                name: 'speaking-eval',
                session,
                question: screen.question,
                topicQuestions: screen.topicQuestions,
              })
            }
            onBack={() =>
              setScreen({ name: 'speaking-topic', topic: screen.question.topic, questions: screen.topicQuestions })
            }
          />
        </Suspense>
      );
    }
    if (screen.name === 'speaking-exercise') {
      return (
        <Suspense fallback={null}>
          <SpeakingExerciseScreen
            question={screen.question}
            onBack={() =>
              setScreen({ name: 'speaking-question', question: screen.question, topicQuestions: screen.topicQuestions })
            }
            onDone={(session) =>
              setScreen({
                name: 'speaking-eval',
                session,
                question: screen.question,
                topicQuestions: screen.topicQuestions,
              })
            }
          />
        </Suspense>
      );
    }
    if (screen.name === 'speaking-eval') {
      return (
        <Suspense fallback={null}>
          <SpeakingEvaluationScreen
            session={screen.session}
            question={screen.question}
            onBack={() =>
              setScreen(
                screen.fromArchive
                  ? { name: 'speaking-archive' }
                  : { name: 'speaking-question', question: screen.question, topicQuestions: screen.topicQuestions },
              )
            }
          />
        </Suspense>
      );
    }
    if (screen.name === 'progress') {
      return <ProgressScreen onOpenDeck={(deckId) => openPage(deckId, 'progress')} />;
    }
    if (screen.name === 'course') {
      return <CourseScreen onOpenDeck={(deckId) => openPage(deckId, 'course')} onBack={goHome} />;
    }
    if (screen.name === 'deck-page') {
      const { deckId, from } = screen;
      return (
        <DeckScreen
          key={deckId}
          deckId={deckId}
          backLabel={
            from === 'course'
              ? t.course
              : from === 'progress'
                ? t.progress
                : from === 'reading-decks'
                  ? t.fromReading
                  : from === 'plans'
                    ? t.plans
                    : groupOf(from)
                      ? t.theGroupSDecks
                      : t.myDecks
          }
          onBack={() => setScreen(backTo(from))}
          onSession={startSession}
          onWords={(id, title, mine) => setScreen({ name: 'words', deckId: id, title, mine, from })}
          onAddWords={(id) => setScreen({ name: 'deck', deckId: id, groupId: null, from })}
          onDeleted={() => setScreen(backTo(from))}
        />
      );
    }
    if (screen.name === 'words') {
      const { deckId, from } = screen;
      return (
        <WordsScreen
          deckId={deckId}
          deckTitle={screen.title}
          onBack={() => openPage(deckId, from)}
          onEdit={screen.mine ? () => setScreen({ name: 'deck', deckId, groupId: null, from }) : undefined}
        />
      );
    }
    // Home, or its decks made from readings: the same list, filtered (Reading Mode).
    const from: PageFrom = screen.name === 'reading-decks' ? 'reading-decks' : 'home';
    return (
      <HomeScreen
        key={from}
        reading={from === 'reading-decks'}
        onBack={from === 'reading-decks' ? goHome : undefined}
        onOpenReadingDecks={() => setScreen({ name: 'reading-decks' })}
        onOpenPage={(deckId) => openPage(deckId, from)}
        onOpenDeck={(deckId) =>
          setScreen({ name: 'deck', deckId, groupId: null, ...(from === 'reading-decks' && { back: from }) })
        }
        onOpenCourse={decks.length > 0 ? () => setScreen({ name: 'course' }) : undefined}
      />
    );
  }
}

/** Where a deck's page goes back to. */
function backTo(from: PageFrom): Screen {
  const groupId = groupOf(from);
  if (groupId) return { name: 'group-decks', groupId };
  if (from === 'course') return { name: 'course' };
  if (from === 'reading-decks') return { name: 'reading-decks' };
  if (from === 'progress') return { name: 'progress' };
  if (from === 'plans') return { name: 'plans' };
  return { name: 'home' };
}

/** The navigation entry a screen belongs to: decks and their words are part of today. */
function tabOf(screen: Screen): NavTab {
  if (screen.name === 'mentor') return 'mentor';
  if (screen.name === 'plans') return 'plans';
  if ((screen.name === 'deck-page' || screen.name === 'words') && screen.from === 'plans') return 'plans';
  if (
    [
      'speaking',
      'shadowing',
      'shadowing-player',
      'shadowing-practice',
      'shadowing-new',
      'speaking-archive',
      'speaking-topic',
      'speaking-question',
      'speaking-exercise',
      'speaking-eval',
    ].includes(screen.name)
  )
    return 'speaking';
  if ((screen.name === 'deck-page' || screen.name === 'words') && groupOf(screen.from)) return 'friends';
  if (screen.name === 'writing') return 'writing';
  if (screen.name === 'progress') return 'progress';
  if (['reading', 'article', 'own-text', 'give-reading', 'edit-questions'].includes(screen.name)) return 'reading';
  if (['groups', 'board', 'group-decks', 'tests', 'deck-test'].includes(screen.name)) return 'friends';
  if (screen.name === 'deck') return screen.groupId || groupOf(screen.from) ? 'friends' : 'today';
  return 'today';
}
