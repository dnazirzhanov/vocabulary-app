import { defineConfig } from '@playwright/test';

const ci = Boolean(process.env.CI);
// CI tests the production build (no on-demand compiling, and it is what ships);
// locally the tests reuse the `make dev` server if it is running.
// E2E_PORT: the production build as in CI, on servers of this run's own (that port and the next
// two), never reusing one that runs: on the usual ports it could be another checkout's, and the
// tests would pass or fail on that code (.claude/skills/verify).
const own = Number(process.env.E2E_PORT) || null;
const apiPort = own ?? 8000;
if (own) process.env.API_PORT = String(own); // read by vite.config.ts and the tests
const builds = `node_modules/.e2e/${own}`;
const reuse = !ci && !own;
const webUrl = own ? `http://localhost:${own + 1}` : ci ? 'http://localhost:4173' : 'http://localhost:5173';

// SLOVAR=<binary>: the Rust server answers, on a database it prepared itself (docs/rust/).
const slovar = process.env.SLOVAR;
// Reading Mode is for testers (READING_TESTERS); the reading tests sign in as these.
// The Mentor tab is likewise gated (MENTOR_TESTERS) so narrow-phone layouts stay sized for
// the default three tabs.
const apiEnv = {
  ...process.env,
  READING_TESTERS: 'e2e-reader-*',
  MENTOR_TESTERS: 'e2e-mentor-*',
  // The mentor tab is hidden in production (ADR 0084); its tests still run.
  MENTOR_TAB: 'true',
  // The ready-made course is hidden in production (ADR 0093); its tests still run.
  COURSE_DECKS: 'true',
  // Speaking (and its Shadowing) is gated too; e2e/shadowing.spec.ts signs in as these.
  SPEAKING_TESTERS: 'e2e-speaking-*',
  // Writing is gated too (WRITING_TESTERS); e2e/writing.spec.ts signs in as these.
  WRITING_TESTERS: 'e2e-writing-*',
  // Force demo replies in mentor chat so e2e tests are deterministic and cost-free.
  MENTOR_CHAT_DEMO: 'true',
} as Record<string, string>;

// The sign-in screen only exists in a build made with Supabase auth, so it gets its own web server.
// Supabase itself is replaced by mocked network responses (e2e/auth.spec.ts); nothing listens on this URL.
// Uncommon ports, and --strictPort: another project's dev server on a common port must never be
// mistaken for this one.
const authUrl = own ? `http://localhost:${own + 2}` : ci ? 'http://localhost:4174' : 'http://localhost:5199';
// Working offline needs the service worker, which only a production build has (ADR 0060). CI's app
// build already is one; locally it gets its own build and port.
const offlineUrl = own ? webUrl : ci ? 'http://localhost:4173' : 'http://localhost:4175';
const authEnv = {
  VITE_AUTH_MODE: 'supabase',
  VITE_SUPABASE_URL: 'http://localhost:54321',
  VITE_SUPABASE_PUBLISHABLE_KEY: 'test-publishable-key',
};

// End-to-end tests drive the real web app against the real API and database.
export default defineConfig({
  testDir: 'e2e',
  fullyParallel: true,
  forbidOnly: ci,
  reporter: ci ? 'github' : 'list',
  use: {
    // A new visitor sees the device's language (ADR 0055); these tests read Russian.
    locale: 'ru-RU',
    // Playwright's own Chromium everywhere (CI gets it from Playwright's image; locally run
    // `npx playwright install chromium` once). The system Chrome sometimes hung opening a context.
    trace: 'retain-on-failure',
  },
  projects: [
    { name: 'app', testIgnore: ['auth.spec.ts', /offline.*\.spec\.ts/], use: { baseURL: webUrl } },
    { name: 'offline', testMatch: /offline.*\.spec\.ts/, use: { baseURL: offlineUrl } },
    { name: 'auth', testMatch: 'auth.spec.ts', use: { baseURL: authUrl } },
  ],
  webServer: [
    {
      command: slovar ?? `uv run uvicorn app.main:app --port ${apiPort}`,
      cwd: '../backend',
      env: { ...apiEnv, PORT: String(apiPort) },
      url: `http://localhost:${apiPort}/api/health/ready`,
      reuseExistingServer: reuse,
    },
    {
      command: own
        ? `npx vite build --outDir ${builds}/app && npx vite preview --port ${own + 1} --strictPort --outDir ${builds}/app`
        : ci
          ? 'npm run build && npm run preview'
          : 'npm run dev',
      url: webUrl,
      reuseExistingServer: reuse,
    },
    ...(ci || own
      ? []
      : [
          {
            command:
              'npx vite build --outDir dist-offline && npx vite preview --port 4175 --strictPort --outDir dist-offline',
            url: offlineUrl,
            reuseExistingServer: true,
          },
        ]),
    {
      command: own
        ? `npx vite build --outDir ${builds}/auth && npx vite preview --port ${own + 2} --strictPort --outDir ${builds}/auth`
        : ci
          ? 'npx vite build --outDir dist-auth && npx vite preview --port 4174 --outDir dist-auth'
          : 'npx vite --port 5199 --strictPort',
      env: authEnv,
      url: authUrl,
      reuseExistingServer: reuse,
    },
  ],
});
