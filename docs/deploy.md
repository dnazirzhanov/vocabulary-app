# Deploying the demo (steps for the owner)

Nothing here has been run for you: it creates accounts and publishes the app. Do it when ready.
For a first class, follow `pilot.md`: these steps in order, plus what the class needs.

## 1. Supabase (free) and email (ADR 0043)
1. Create a project in a region near Central Asia (production is **Stockholm, eu-north-1**); note the database password. **The app's server must run in the same region** (section 2): every query crosses between them, and a screen makes up to 20.
2. Authentication → JWT Signing Keys: **create an asymmetric (ECC P-256) key and rotate to it**.
   Leave the JWT expiry at its default (an hour); never set it above a day.
3. **A dedicated Gmail account** for the app's mail, not your own: turn on 2-Step Verification, then
   make an app password (Google Account → Security → App passwords).
4. Authentication → SMTP settings → custom SMTP: host `smtp.gmail.com`, port `587`, your Gmail address
   and app password; sender name «Словарь». Without this Supabase only mails its own project team.
5. Authentication → Sign In / Providers → Email: **«Confirm email» on**, minimum password length 8.
6. Authentication → Email Templates: the app asks for a **code**, so use `{{ .Token }}` and no link.
   The same mail goes to everyone, whatever their language (ADR 0055), so it is only the code.
   - «Confirm signup», subject `Slovar: {{ .Token }}`: `<p style="font-size:28px"><b>{{ .Token }}</b></p>`
   - «Reset password», subject `Slovar: {{ .Token }}`: `<p style="font-size:28px"><b>{{ .Token }}</b></p>`
7. Authentication → Rate Limits: **a school shares one IP**, and the defaults stop a class. Raise
   sign-ups and sign-ins, token verifications and token refreshes per IP, and emails per hour (custom
   SMTP starts at 30). Check the numbers against a real class before relying on them; Gmail's own
   limit is 500 a day.
8. Collect: project URL, publishable key, **secret key**, the session-pooler connection string.
9. Your issuer is `https://<project>.supabase.co/auth/v1`.
10. **Close the Data API to the app's tables (ADR 0058).** Supabase serves the `public` schema over
    REST to anyone with the publishable key, which every browser has. The migrations already turn on
    row-level security with no policies and take every privilege from `anon` and `authenticated`;
    also close the door itself: Project Settings → Data API → turn it off (the app never uses it;
    sign-in is unaffected), or at least remove `public` from «Exposed schemas». After the first
    deploy, check from any computer, with the publishable key:
    `curl -s "https://<project>.supabase.co/rest/v1/users?select=id" -H "apikey: <publishable key>"`
    must not list any user (an error, or `[]`). Anything else: stop and fix before inviting anyone.

**If sign-up hangs for about 35 seconds and no email comes,** Supabase cannot reach the mail server:
it answers `504 upstream request timeout` and keeps no account. Check the SMTP host and port above;
Authentication logs in the dashboard give the exact reason. Never test with made-up addresses: bounces
count against the Gmail account.

To try it on your computer before deploying: put `AUTH_ISSUER`, `SUPABASE_SECRET_KEY`,
`VITE_SUPABASE_URL` and `VITE_SUPABASE_PUBLISHABLE_KEY` in `.env`, stop `make dev`, and run
`make dev-supabase`.

## 2. Host the container (Fly.io, Stockholm: the database's region)
Koyeb no longer offers its free plan to new accounts (only Pro, $29 a month), so production runs on
Fly.io: about $3 a month for one always-on 512 MB machine. The repo's
`fly.toml` holds everything that isn't secret:
- one 512 MB machine in Stockholm (`arn`), next to the database, always on (about $3 a month): a stopped machine took 6–7 s to answer the first tap, and Fly stopped it even when asked to suspend;
- the health check `/api/health/ready`;
- the public build values (`VITE_SUPABASE_URL`, `VITE_SUPABASE_PUBLISHABLE_KEY`);
- `AUTH_ISSUER`;
- `ALLOWED_ORIGINS=https://localhost` for the Android app, whose pages come from inside the app (`docs/android.md`; ADR 0063). Without it every request from the app is refused.

**Steps:**
1. Make an account at fly.io; a card is required. Install the tool (`brew install flyctl`), then `fly auth login`.
2. `fly apps create slovar-kg`. If the name is taken, choose another and change `app` in `fly.toml` to match.
3. `scripts/fly-secrets.sh`: it asks, without showing anything, for:
   - the database URL: Supabase → Connect → **Session pooler** → URI, with the password; the script checks it is production's project;
   - the Supabase **secret** key;
   - optionally a DeepSeek key (for teachers' AI deck drafts and speaking feedback);
   - optionally an OpenAI key (for Whisper transcription; without it the speaking worker won't grade);
   - optionally an Azure Speech key (for pronunciation assessment).

   It makes `REMINDERS_TOKEN` itself and also sets `SUPABASE_URL` automatically from `fly.toml`. The secret key can manage every login, so it lives only in Fly's secrets.
4. `fly deploy --ha=false`: **one machine per process** (`app` + `worker`), since rate limits are kept in the process (ADR 0044).
   - The migrations and the course load run once per deployment, as Fly's `release_command`, before the new version starts.
   - The web server machine (`app`) wakes after idle in 6–7.5 s (measured). The worker machine (`worker`) runs continuously so jobs aren't delayed.
5. The address is `https://slovar-kg.fly.dev`, and `/api/health/ready` should answer `{"status":"ok","database":"ok"}`.

Each later `fly deploy --ha=false` from an up-to-date `main` replaces the running version; migrations run on start.

If you are **not yet using Speaking** (no `SPEAKING_TESTERS` set), you can keep the worker machine stopped to save ~$5/mo:
```sh
fly machine list --app slovar-kg   # find the worker machine id
fly machine stop <worker-machine-id> --app slovar-kg
```
Start it again when you add the first speaking tester.

## 3. Nightly cleanup (required; ADR 0044)
Without it the free database fills up within months. `.github/workflows/cleanup.yml` calls production
every night. It needs two repository secrets (Settings → Secrets and variables → Actions):
- `APP_URL`: `https://slovar-kg.fly.dev`;
- `REMINDERS_TOKEN`: the same value as in Fly. `scripts/fly-secrets.sh` made it and can show it once. If it was never copied, make a new one for both (step 3b).

Until both exist, the workflow only warns. The answer says `"finished": false` if it stopped early; the next night carries on.

### 3a. Who reads reports on the course's cards (ADR 0066)
Learners can say a card is wrong. Reports on the course's cards are shown only to the accounts named in `CONTENT_EDITORS`:
1. In Supabase, open **Authentication → Users**, find your own account, and copy its **UID**.
2. Run `fly secrets set CONTENT_EDITORS=<that UID> --app slovar-kg`. For more than one person, separate the UIDs with commas.
3. In the app, open ⚙: the button «Ошибки в карточках» appears.

A report on a teacher's or a learner's own card goes to that deck's author, in the deck's editor. No setting is needed for that.

### 3c. Reading Mode testers (experiment)
Reading Mode's «Чтение» tab is shown only to the accounts in `READING_TESTERS`, which takes:
- UIDs (as in 3a);
- a prefix ending in `*`;
- `*` alone, for everyone.

Run:
```
fly secrets set READING_TESTERS=<UID>,<UID> --app slovar-kg
```
Then reload the app. To turn it off, unset the secret.

### 3d. Personal Study Mentor (experiment)
The «Наставник» tab appears only for accounts in `MENTOR_TESTERS` (same format as `READING_TESTERS`).
When enabled it shows a deterministic daily plan for free; the **chat** feature also requires a
DeepSeek key.

```
fly secrets set MENTOR_TESTERS=<UID>,<UID> --app slovar-kg
fly secrets set DEEPSEEK_API_KEY=<key> --app slovar-kg   # skip for plan-only mode
```

Optional tuning (defaults shown):
```
fly secrets set MENTOR_CHATS_PER_DAY=20 --app slovar-kg   # chat calls per user per day
```

Without `DEEPSEEK_API_KEY` the chat replies with a fixed demo message instead of calling DeepSeek.
The in-process rate counter resets when the machine restarts (ADR 0044); single-machine deploys mean
this only happens on deploys, which is acceptable.

### 3e. Speaking (experiment)
The «Speaking» tab appears only for accounts in `SPEAKING_TESTERS` (same format as `READING_TESTERS`).
Requires `OPENAI_API_KEY` (Whisper) and optionally `AZURE_SPEECH_KEY` (pronunciation) and
`DEEPSEEK_API_KEY` (coherence + feedback). Without them the worker transcribes but skips those dimensions.

```
fly secrets set SPEAKING_TESTERS=<UID>,<UID> --app slovar-kg
fly machine start <worker-machine-id> --app slovar-kg   # if it was stopped
```

Optional tuning (defaults shown):
```
fly secrets set SPEAKING_SESSIONS_PER_DAY=10 --app slovar-kg
```

Chivox (ADR 0110) assesses pronunciation when both keys are set, in Speaking and Shadowing; without them, or when
it fails, Speaking uses Azure and Shadowing shows no score. The keys go in on stdin, never on the command line:
```
fly secrets import --app slovar-kg   # CHIVOX_APP_KEY=…  CHIVOX_SECRET_KEY=…
fly secrets unset CHIVOX_APP_KEY CHIVOX_SECRET_KEY --app slovar-kg   # off
```

The worker polls for jobs every 2 s. Check its logs with `fly logs --app slovar-kg -i <worker-machine-id>`.

### 3b. A new REMINDERS_TOKEN (if it was never copied)
Run this in your own Terminal. It sets a new token in Fly and shows it once, on your screen only, for the GitHub secret:
```sh
T="$(openssl rand -hex 32)" && printf 'REMINDERS_TOKEN=%s\n' "$T" | fly secrets import --app slovar-kg && echo "$T"; unset T
```

## 3a. Notifications (optional; ADR 0031, 0042)
1. Make a key pair once: `cd backend && uv run python -m app.cli vapid-keys`. Add both lines to the
   host's secrets, plus `VAPID_SUBJECT=mailto:<your address>` and `REMINDERS_TOKEN=<a long random
   string>` (the same one as the cleanup). Changing the keys later cuts off every phone that
   turned reminders on (they must turn them on again).
2. Something must call the app regularly; the free host sleeps, so an outside scheduler does it:
   `.github/workflows/reminders.yml` runs every 15 minutes with the same repository secrets as the
   cleanup (each learner's 08:00 note and the second reminder at their own study time, ADR 0074).
   It warns and does nothing until `APP_URL` and `REMINDERS_TOKEN` are set. GitHub's free minutes
   on a private repo are shared with CI.
3. iPhones only receive them when the app is added to the home screen (Safari → Share → «На экран
   „Домой“»); the app says so where reminders are turned on.

## 3c. Is the mentor working? (ADR 0078)
Week by week: promised days kept, minutes per learner, «Начать» → finished, answer speed and the prompt cache's
share, rescues, facts saved, and D7/D30 retention. Read-only; the same secret as the scheduler:

```sh
curl -s -H "X-Reminders-Token: $REMINDERS_TOKEN" "https://<app>/api/internal/mentor-metrics?weeks=6"
# or on the machine:
fly ssh console -a slovar-kg -C "python -m app.cli mentor-metrics --weeks 6"
```

## 3b. Before a class
Capacity was measured on a laptop with the CPU limited, not on a real host
(`docs/research/capacity-2026-11.md`). Run a class-sized trial first, and keep an eye on Supabase's
usage page for database size and egress: the free plan includes 500 MB and 5 GB a month.

## 4. Backups (free Supabase has none)
Add the two secrets in `docs/backups.md` («Turning it on»), run the Backup workflow once by hand
and check it is green, before inviting anyone.

## 5. Roll back
Redeploy the previous image. If a migration is at fault, `alembic downgrade -1` against the database.
