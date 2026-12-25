//! Settings, read once from the environment (in development, also from the repository's `.env`).
//! The names are the ones the host's secrets already have.

use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    Development,
    Test,
    Production,
}

macro_rules! settings {
    ($($(#[$doc:meta])* $name:ident : $kind:ty = $default:expr),* $(,)?) => {
        #[derive(Clone, Debug)]
        pub struct Settings {
            pub environment: Environment,
            pub jwt: bool,
            $($(#[$doc])* pub $name: $kind,)*
        }

        impl Settings {
            fn defaults() -> Self {
                Self { environment: Environment::Development, jwt: false, $($name: $default,)* }
            }

            /// Sets one by its environment name; `false` for a name that isn't a setting.
            fn set(&mut self, key: &str, value: &str) -> Result<bool, String> {
                match key {
                    "environment" => self.environment = match value {
                        "development" => Environment::Development,
                        "test" => Environment::Test,
                        "production" => Environment::Production,
                        _ => return Err("ENVIRONMENT must be development, test or production".into()),
                    },
                    "auth_mode" => self.jwt = match value {
                        "jwt" => true,
                        "dev" => false,
                        _ => return Err("AUTH_MODE must be dev or jwt".into()),
                    },
                    $(stringify!($name) => self.$name = Setting::read(value)
                        .ok_or_else(|| format!("{} can't be read", stringify!($name).to_uppercase()))?,)*
                    _ => return Ok(false),
                }
                Ok(true)
            }
        }
    };
}

trait Setting: Sized {
    fn read(value: &str) -> Option<Self>;
}
impl Setting for String {
    fn read(value: &str) -> Option<Self> {
        Some(value.to_owned())
    }
}
impl Setting for Option<String> {
    fn read(value: &str) -> Option<Self> {
        Some((!value.trim().is_empty()).then(|| value.to_owned()))
    }
}
impl Setting for bool {
    fn read(value: &str) -> Option<Self> {
        match value.to_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "" | "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        }
    }
}
macro_rules! numbers {
    ($($kind:ty),*) => {$(impl Setting for $kind {
        fn read(value: &str) -> Option<Self> { <$kind>::from_str(value.trim()).ok() }
    })*};
}
numbers!(u16, usize, u64, f64);

settings! {
    database_url: String = String::new(),
    /// Connections kept to the database; each serves many requests a second.
    database_connections: usize = 8,
    port: u16 = 8000,
    /// Answers copies of real requests and changes nothing (docs/rust/cutover.md).
    shadow: bool = false,
    /// Where requests not answered in Rust yet go: the Python app (docs/rust/cutover.md).
    legacy_url: Option<String> = None,
    /// The token issuer, e.g. `https://<project>.supabase.co/auth/v1`.
    auth_issuer: Option<String> = None,
    auth_audience: String = "authenticated".into(),
    /// Only to delete a login with its account (ADR 0043); never reaches the browser.
    supabase_secret_key: Option<String> = None,
    supabase_url: Option<String> = None,
    /// Tests put servers of their own here; else they follow from the issuer.
    jwks_url: Option<String> = None,
    auth_admin_url: Option<String> = None,
    allowed_origins: String = String::new(),
    web_dist: Option<String> = None,
    /// More at once are refused for the web app to retry (ADR 0044).
    max_requests_in_flight: usize = 200,
    attempts_per_minute: usize = 120,
    generation_provider: String = "auto".into(),
    deepseek_api_key: Option<String> = None,
    deepseek_model: String = "deepseek-flash".into(),
    /// Tests put a server of their own here.
    deepseek_url: String = "https://api.deepseek.com".into(),
    generations_per_day: usize = 20,
    vapid_public_key: Option<String> = None,
    vapid_private_key: Option<String> = None,
    vapid_subject: String = "mailto:reminders@localhost".into(),
    /// Tests receive notifications here, unsealed.
    push_url: Option<String> = None,
    /// The secret the scheduler sends to `/api/internal/*`; unset: no such endpoints.
    reminders_token: Option<String> = None,
    /// Scheduled work stops in time for the scheduler's request; its next run carries on.
    scheduled_work_seconds: u64 = 50,
    /// Sign-ins (comma-separated, `*` for everyone) who see each section.
    content_editors: String = String::new(),
    reading_testers: String = String::new(),
    mentor_testers: String = String::new(),
    speaking_testers: String = String::new(),
    writing_testers: String = String::new(),
    mentor_tab: bool = false,
    /// The ready-made course, hidden since 26 November 2026 (ADR 0093).
    course_decks: bool = false,
    mentor_chats_per_day: usize = 20,
    mentor_chat_demo: bool = false,
    mentor_demo_stream_delay_ms: u64 = 50,
    mentor_temperature: f64 = 0.7,
    mentor_max_tokens: usize = 512,
    speaking_sessions_per_day: usize = 10,
    /// Tests put a server of their own here.
    youtube_url: String = "https://www.youtube.com".into(),
    /// The program that asks YouTube for captions.
    yt_dlp: String = "yt-dlp".into(),
    youtube_captions: bool = true,
    youtube_captions_per_hour: usize = 30,
    speaking_max_audio_bytes: usize = 10 * 1024 * 1024,
    /// `filesystem` (development, tests) or `supabase`.
    speaking_storage_mode: String = "filesystem".into(),
    speaking_audio_dir: String = "./.speaking-audio".into(),
    speaking_audio_bucket: String = "speaking-audio".into(),
    openai_api_key: Option<String> = None,
    /// Tests put servers of their own here; Azure's else follows from the region.
    openai_url: String = "https://api.openai.com/v1".into(),
    azure_stt_url: Option<String> = None,
    /// How many recorded answers this process assesses at once; 0: another does.
    speaking_at_once: usize = 0,
    azure_speech_key: Option<String> = None,
    /// An EU region (GDPR).
    azure_speech_region: String = "westeurope".into(),
    /// Tests put a server of their own here; else it follows from the region.
    azure_tts_url: Option<String> = None,
    pronunciations_per_day: usize = 500,
    writing_submissions_per_day: usize = 30,
    writing_max_answer_chars: usize = 6000,
}

impl Settings {
    /// From the environment; `dotenv` fills what it doesn't say.
    pub fn load(dotenv: Option<&Path>) -> Result<Self, String> {
        let mut values: HashMap<String, String> = HashMap::new();
        if let Some(text) = dotenv.and_then(|path| std::fs::read_to_string(path).ok()) {
            values.extend(parse_dotenv(&text));
        }
        values.extend(std::env::vars().map(|(key, value)| (key.to_lowercase(), value)));
        let mut settings = Self::defaults();
        for (key, value) in &values {
            settings.set(key, value)?;
        }
        settings.check()?;
        Ok(settings)
    }

    /// The same settings with some changed, for tests.
    pub fn with(&self, changes: &HashMap<String, String>) -> Result<Self, String> {
        let mut settings = self.clone();
        for (key, value) in changes {
            if !settings.set(&key.to_lowercase(), value)? {
                return Err(format!("no setting {key}"));
            }
        }
        settings.check()?;
        Ok(settings)
    }

    fn check(&mut self) -> Result<(), String> {
        // The Python app's spelling of the scheme, while both read the same secret.
        self.database_url = self.database_url.replacen("postgresql+psycopg://", "postgresql://", 1);
        if !self.database_url.starts_with("postgresql://") {
            return Err("DATABASE_URL must be a postgresql:// URL".into());
        }
        if self.production() && !self.jwt {
            return Err("AUTH_MODE=dev cannot run with ENVIRONMENT=production; use AUTH_MODE=jwt".into());
        }
        if self.jwt {
            let issuer = self.auth_issuer.as_deref().filter(|issuer| issuer.starts_with("https://"));
            let issuer = issuer.ok_or("AUTH_MODE=jwt needs AUTH_ISSUER (an https:// URL)")?;
            self.auth_issuer = Some(issuer.trim_end_matches('/').to_owned());
            if self.production() && self.supabase_secret_key.is_none() {
                return Err("AUTH_MODE=jwt in production needs SUPABASE_SECRET_KEY".into());
            }
        }
        Ok(())
    }

    pub fn production(&self) -> bool {
        self.environment == Environment::Production
    }

    pub fn jwks_url(&self) -> String {
        let issuer = self.auth_issuer.as_deref().unwrap_or_default();
        self.jwks_url.clone().unwrap_or_else(|| format!("{issuer}/.well-known/jwks.json"))
    }

    pub fn auth_admin_url(&self) -> String {
        self.auth_admin_url.clone().or_else(|| self.auth_issuer.clone()).unwrap_or_default()
    }

    pub fn azure_stt_url(&self) -> String {
        let by_region = || {
            let host = format!("https://{}.stt.speech.microsoft.com", self.azure_speech_region);
            format!("{host}/speech/recognition/conversation/cognitiveservices/v1")
        };
        self.azure_stt_url.clone().unwrap_or_else(by_region)
    }

    pub fn azure_tts_url(&self) -> String {
        let region = &self.azure_speech_region;
        let usual = || format!("https://{region}.tts.speech.microsoft.com/cognitiveservices/v1");
        self.azure_tts_url.clone().unwrap_or_else(usual)
    }

    /// The Supabase project's address: given, or the issuer's own.
    pub fn supabase_base(&self) -> Option<String> {
        let from_issuer = || Some(self.auth_issuer.as_deref()?.strip_suffix("/auth/v1")?.to_owned());
        self.supabase_url.as_ref().map(|url| url.trim_end_matches('/').to_owned()).or_else(from_issuer)
    }
}

/// Whether a sign-in (`supabase|<id>`) is on a comma-separated list of sign-ins or bare ids. A
/// name ending in `*` is a prefix; `*` alone is everyone.
pub fn listed(list: &str, subject: &str) -> bool {
    let bare = subject.split_once('|').map_or(subject, |(_, id)| id);
    list.split(',').map(str::trim).filter(|name| !name.is_empty()).any(|name| match name.strip_suffix('*') {
        Some(prefix) => subject.starts_with(prefix) || bare.starts_with(prefix),
        None => name == subject || name == bare,
    })
}

fn parse_dotenv(text: &str) -> impl Iterator<Item = (String, String)> {
    text.lines().filter_map(|line| {
        let line = line.trim();
        let (key, value) = line.strip_prefix("export ").unwrap_or(line).split_once('=')?;
        let value = value.trim();
        let quoted = ['"', '\''].iter().find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q));
        let bare = || value.split(" #").next().unwrap_or("").trim();
        (!key.starts_with('#')).then(|| (key.trim().to_lowercase(), quoted.unwrap_or_else(bare).to_owned()))
    })
}

#[cfg(test)]
mod tests {
    use super::listed;

    #[test]
    fn a_list_names_a_sign_in_whole_bare_or_by_its_beginning() {
        for list in ["supabase|abc-1", "x, abc-1", "*", "abc-*", "supabase|a*"] {
            assert!(listed(list, "supabase|abc-1"), "{list}");
        }
        for list in ["", " , ", "abc", "bc-*", "ABC-1"] {
            assert!(!listed(list, "supabase|abc-1"), "{list}");
        }
    }
}
