-- The schema as the Python app's migrations left it (Alembic a7b9c1d3e568), for an empty database.
-- One that Alembic made is taken as having it (kit/src/migrate.rs).

CREATE TABLE card_reports (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    word_id character varying(64) NOT NULL,
    reason character varying(16) NOT NULL,
    note character varying(300),
    created_at timestamp with time zone NOT NULL,
    resolved_at timestamp with time zone,
    CONSTRAINT ck_card_reports_reason CHECK (((reason)::text = ANY ((ARRAY['translation'::character varying, 'example'::character varying, 'other'::character varying])::text[])))
);

CREATE TABLE client_errors (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    at timestamp with time zone NOT NULL,
    place character varying(80) NOT NULL,
    name character varying(80) NOT NULL,
    message text NOT NULL,
    stack text NOT NULL,
    build character varying(80) NOT NULL,
    agent character varying(200) NOT NULL
);

CREATE TABLE deck_assignments (
    id uuid NOT NULL,
    group_id uuid NOT NULL,
    deck_id character varying(64) NOT NULL,
    assigned_by uuid,
    assigned_at timestamp with time zone NOT NULL,
    removed_at timestamp with time zone,
    due_on date
);

CREATE TABLE deck_paces (
    user_id uuid NOT NULL,
    deck_id character varying(64) NOT NULL,
    daily_new smallint,
    extra_day date,
    extra_words smallint,
    CONSTRAINT ck_deck_paces_daily_new_range CHECK (((daily_new >= 1) AND (daily_new <= 100))),
    CONSTRAINT ck_deck_paces_extra_words_range CHECK (((extra_words >= 1) AND (extra_words <= 200)))
);

CREATE TABLE deck_seen_words (
    deck_id character varying(64) NOT NULL,
    key character varying(64) NOT NULL,
    headword character varying(64) NOT NULL
);

CREATE TABLE deck_topics (
    deck_id character varying(64) NOT NULL,
    key character varying(80) NOT NULL,
    topic character varying(80) NOT NULL,
    used_at timestamp with time zone NOT NULL
);

CREATE TABLE deck_words (
    deck_id character varying(64) NOT NULL,
    word_id character varying(64) NOT NULL,
    "position" integer NOT NULL
);

CREATE SEQUENCE sync_change_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

CREATE TABLE decks (
    id character varying(64) NOT NULL,
    title character varying(120) NOT NULL,
    description text NOT NULL,
    learning_language character varying(8) NOT NULL,
    explanation_language character varying(8) NOT NULL,
    status character varying(16) NOT NULL,
    content_version integer NOT NULL,
    goal_words integer,
    goal_coverage_percent integer,
    level character varying(16),
    level_order integer DEFAULT 0 NOT NULL,
    kind character varying(8) DEFAULT 'course'::character varying NOT NULL,
    owner_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    photos_used smallint DEFAULT 0 NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    updated_at timestamp with time zone,
    change_seq bigint DEFAULT nextval('sync_change_seq'::regclass) NOT NULL,
    reading_ref character varying(80),
    CONSTRAINT ck_decks_kind_values CHECK (((kind)::text = ANY ((ARRAY['course'::character varying, 'user'::character varying])::text[])))
);

CREATE TABLE deleted_logins (
    auth_subject character varying(255) NOT NULL,
    deleted_at timestamp with time zone NOT NULL
);

CREATE TABLE glossary (
    form character varying(64) NOT NULL,
    ru character varying(200) NOT NULL,
    lemma character varying(64),
    note character varying(120)
);

CREATE TABLE group_members (
    id uuid NOT NULL,
    group_id uuid NOT NULL,
    user_id uuid NOT NULL,
    role character varying(8) NOT NULL,
    joined_at timestamp with time zone NOT NULL,
    CONSTRAINT ck_group_members_role_values CHECK (((role)::text = ANY ((ARRAY['owner'::character varying, 'member'::character varying])::text[])))
);

CREATE TABLE group_tests (
    id uuid NOT NULL,
    assignment_id uuid NOT NULL,
    word_ids jsonb NOT NULL,
    excluded_word_ids jsonb NOT NULL,
    question_count smallint,
    pass_percent smallint NOT NULL,
    minutes smallint NOT NULL,
    is_open boolean DEFAULT false NOT NULL,
    opening smallint DEFAULT 0 NOT NULL,
    CONSTRAINT ck_group_tests_minutes_range CHECK (((minutes >= 1) AND (minutes <= 180))),
    CONSTRAINT ck_group_tests_pass_percent_range CHECK (((pass_percent >= 1) AND (pass_percent <= 100)))
);

CREATE TABLE groups (
    id uuid NOT NULL,
    name character varying(60) NOT NULL,
    invite_code character varying(8) NOT NULL,
    time_zone character varying(64) NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE learner_facts (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    kind character varying(12) NOT NULL,
    text character varying(200) NOT NULL,
    source character varying(8) NOT NULL,
    created_at timestamp with time zone NOT NULL,
    superseded_at timestamp with time zone,
    CONSTRAINT ck_learner_facts_ck_learner_facts_kind CHECK (((kind)::text = ANY ((ARRAY['why'::character varying, 'likes'::character varying, 'dislikes'::character varying, 'constraint'::character varying, 'energy'::character varying, 'word'::character varying, 'other'::character varying])::text[]))),
    CONSTRAINT ck_learner_facts_ck_learner_facts_source CHECK (((source)::text = ANY ((ARRAY['chat'::character varying, 'user'::character varying, 'coach'::character varying])::text[])))
);

CREATE TABLE learning_sessions (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    deck_id character varying(64),
    kind character varying(16) NOT NULL,
    plan jsonb NOT NULL,
    started_at timestamp with time zone NOT NULL,
    completed_at timestamp with time zone,
    day_target smallint,
    promised_days smallint,
    spelling_words smallint,
    reviews_left smallint,
    set_aside_at timestamp with time zone,
    origin character varying(8) DEFAULT 'server'::character varying NOT NULL,
    CONSTRAINT ck_learning_sessions_day_target_range CHECK (((day_target >= 0) AND (day_target <= 100))),
    CONSTRAINT ck_learning_sessions_kind CHECK (((kind)::text = ANY ((ARRAY['new'::character varying, 'practice'::character varying, 'review'::character varying, 'study'::character varying, 'hard'::character varying, 'spelling'::character varying])::text[]))),
    CONSTRAINT ck_learning_sessions_origin CHECK (((origin)::text = ANY ((ARRAY['server'::character varying, 'device'::character varying])::text[]))),
    CONSTRAINT ck_learning_sessions_promised_days_range CHECK (((promised_days >= 1) AND (promised_days <= 7)))
);

CREATE TABLE mentor_adjustments (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    week_start date NOT NULL,
    kind character varying(24) NOT NULL,
    evidence jsonb NOT NULL,
    proposal jsonb NOT NULL,
    status character varying(12) NOT NULL,
    created_at timestamp with time zone NOT NULL,
    decided_at timestamp with time zone,
    CONSTRAINT ck_mentor_adjustments_ck_mentor_adjustments_status CHECK (((status)::text = ANY ((ARRAY['proposed'::character varying, 'accepted'::character varying, 'dismissed'::character varying])::text[])))
);

CREATE TABLE mentor_conversations (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    title character varying(80) NOT NULL,
    created_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    summary text,
    summarized_messages integer
);

CREATE TABLE mentor_day_overrides (
    user_id uuid NOT NULL,
    date date NOT NULL,
    mode character varying(12) NOT NULL,
    start_minute smallint,
    created_at timestamp with time zone NOT NULL,
    CONSTRAINT ck_mentor_day_overrides_ck_mentor_day_overrides_mode CHECK (((mode)::text = ANY ((ARRAY['minimum'::character varying, 'moved'::character varying, 'skip'::character varying])::text[]))),
    CONSTRAINT ck_mentor_day_overrides_ck_mentor_day_overrides_start CHECK (((start_minute IS NULL) OR ((start_minute >= 0) AND (start_minute <= 1439))))
);

CREATE TABLE mentor_day_types (
    user_id uuid NOT NULL,
    date date NOT NULL,
    type character varying(8) NOT NULL,
    created_at timestamp with time zone NOT NULL,
    CONSTRAINT ck_mentor_day_types_ck_mentor_day_types_type CHECK (((type)::text = ANY ((ARRAY['study'::character varying, 'light'::character varying, 'weekend'::character varying, 'sick'::character varying, 'exam'::character varying])::text[])))
);

CREATE TABLE mentor_events (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    at timestamp with time zone NOT NULL,
    name character varying(24) NOT NULL,
    props jsonb NOT NULL,
    CONSTRAINT ck_mentor_events_ck_mentor_events_name CHECK (((name)::text = ANY ((ARRAY['chat_message'::character varying, 'start_tapped'::character varying])::text[])))
);

CREATE TABLE mentor_goals (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    kind character varying(16) NOT NULL,
    target character varying(8),
    deadline date,
    why character varying(300),
    start_level character varying(2),
    created_at timestamp with time zone NOT NULL,
    ended_at timestamp with time zone,
    CONSTRAINT ck_mentor_goals_ck_mentor_goals_kind CHECK (((kind)::text = ANY ((ARRAY['ielts'::character varying, 'conversation'::character varying, 'travel'::character varying, 'business'::character varying, 'academic'::character varying, 'general'::character varying])::text[])))
);

CREATE TABLE mentor_messages (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    role character varying(16) NOT NULL,
    content text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    conversation_id uuid,
    parts jsonb,
    CONSTRAINT ck_mentor_messages_role CHECK (((role)::text = ANY ((ARRAY['user'::character varying, 'assistant'::character varying])::text[])))
);

CREATE TABLE mentor_timeline (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    at timestamp with time zone NOT NULL,
    kind character varying(24) NOT NULL,
    note jsonb NOT NULL
);

CREATE TABLE pace_dismissals (
    user_id uuid NOT NULL,
    kind character varying(16) NOT NULL,
    dismissed_at timestamp with time zone NOT NULL
);

CREATE TABLE promise_changes (
    user_id uuid NOT NULL,
    effective_from date NOT NULL,
    weekdays smallint NOT NULL,
    start_minute smallint,
    minutes smallint,
    CONSTRAINT ck_promise_changes_ck_promise_changes_study_time CHECK ((((start_minute IS NULL) AND (minutes IS NULL)) OR (((start_minute >= 0) AND (start_minute <= 1439)) AND ((minutes >= 5) AND (minutes <= 180))))),
    CONSTRAINT ck_promise_changes_weekdays_range CHECK (((weekdays >= 1) AND (weekdays <= 127)))
);

CREATE TABLE promise_pauses (
    user_id uuid NOT NULL,
    from_date date NOT NULL,
    until_date date NOT NULL
);

CREATE TABLE prompt_glossaries (
    kind character varying(16) NOT NULL,
    question_id character varying(64) NOT NULL,
    language character varying(8) NOT NULL,
    text text NOT NULL,
    glossary jsonb NOT NULL,
    created_at timestamp with time zone NOT NULL
);

CREATE TABLE pronunciation_audio (
    key character varying(64) NOT NULL,
    voice character varying(64) NOT NULL,
    kind character varying(16) NOT NULL,
    text text NOT NULL,
    storage_path character varying(255) NOT NULL,
    byte_size integer NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE push_subscriptions (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    endpoint character varying(1024) NOT NULL,
    p256dh character varying(128) NOT NULL,
    auth character varying(64) NOT NULL,
    created_at timestamp with time zone NOT NULL,
    last_sent_on date,
    last_morning_on date
);

CREATE TABLE reading_answers (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    question_ref character varying(80) NOT NULL,
    reading_ref character varying(80) NOT NULL,
    question_text character varying(300) NOT NULL,
    text text NOT NULL,
    words smallint NOT NULL,
    sent_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    choice smallint,
    correct boolean
);

CREATE TABLE reading_assignments (
    id uuid NOT NULL,
    group_id uuid NOT NULL,
    reading_ref character varying(80) NOT NULL,
    title character varying(120) NOT NULL,
    given_by uuid,
    deck_id character varying(64),
    due_on date,
    given_at timestamp with time zone NOT NULL,
    removed_at timestamp with time zone
);

CREATE TABLE reading_categories (
    id uuid NOT NULL,
    owner_id uuid NOT NULL,
    name character varying(40) NOT NULL,
    created_at timestamp with time zone NOT NULL
);

CREATE TABLE reading_questions (
    id uuid NOT NULL,
    reading_id uuid,
    "position" smallint NOT NULL,
    text character varying(300) NOT NULL,
    min_words smallint,
    max_words smallint,
    kind character varying(6) DEFAULT 'open'::character varying NOT NULL,
    options jsonb,
    answer smallint,
    assignment_id uuid,
    CONSTRAINT ck_reading_questions_belongs CHECK (((reading_id IS NOT NULL) OR (assignment_id IS NOT NULL))),
    CONSTRAINT ck_reading_questions_kinds CHECK (((((kind)::text = 'choice'::text) AND (answer IS NOT NULL)) OR (((kind)::text = 'open'::text) AND (min_words >= 1) AND (min_words <= max_words) AND (max_words <= 500))))
);

CREATE TABLE readings (
    id uuid NOT NULL,
    owner_id uuid NOT NULL,
    category_id uuid,
    title character varying(120) NOT NULL,
    body jsonb NOT NULL,
    words integer NOT NULL,
    language character varying(2) NOT NULL,
    level character varying(2),
    glossary jsonb NOT NULL,
    status character varying(10) NOT NULL,
    created_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    topic character varying(16),
    CONSTRAINT ck_readings_status CHECK (((status)::text = ANY ((ARRAY['drafting'::character varying, 'ready'::character varying, 'failed'::character varying])::text[])))
);

CREATE TABLE review_attempts (
    id bigint NOT NULL,
    session_id uuid NOT NULL,
    user_id uuid NOT NULL,
    word_id character varying(64) NOT NULL,
    exercise_id character varying(8) NOT NULL,
    exercise_type character varying(24) NOT NULL,
    correct boolean,
    answered_at timestamp with time zone NOT NULL,
    stage_after smallint,
    due_after timestamp with time zone,
    points smallint DEFAULT 0 NOT NULL,
    rating smallint,
    was_review boolean DEFAULT false NOT NULL,
    CONSTRAINT ck_review_attempts_correct_only_for_answers CHECK ((((exercise_type)::text = ANY ((ARRAY['introduce'::character varying, 'card'::character varying])::text[])) = (correct IS NULL))),
    CONSTRAINT ck_review_attempts_rating_for_cards CHECK ((((exercise_type)::text = 'card'::text) = (rating IS NOT NULL))),
    CONSTRAINT ck_review_attempts_rating_range CHECK (((rating >= 1) AND (rating <= 4)))
);

ALTER TABLE review_attempts ALTER COLUMN id ADD GENERATED BY DEFAULT AS IDENTITY (
    SEQUENCE NAME review_attempts_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE schedule_events (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    title character varying(80) NOT NULL,
    kind character varying(16) NOT NULL,
    weekdays smallint NOT NULL,
    start_minute smallint NOT NULL,
    end_minute smallint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    on_date date,
    CONSTRAINT ck_schedule_events_end_range CHECK (((end_minute > start_minute) AND (end_minute <= 1440))),
    CONSTRAINT ck_schedule_events_kind CHECK (((kind)::text = ANY ((ARRAY['school'::character varying, 'work'::character varying, 'sport'::character varying, 'chore'::character varying, 'personal'::character varying, 'other'::character varying, 'rest'::character varying, 'play'::character varying, 'sleep'::character varying])::text[]))),
    CONSTRAINT ck_schedule_events_start_range CHECK (((start_minute >= 0) AND (start_minute < 1440))),
    CONSTRAINT ck_schedule_events_weekdays_range CHECK (((weekdays >= 1) AND (weekdays <= 127)))
);

CREATE TABLE schedule_skips (
    event_id uuid NOT NULL,
    date date NOT NULL
);

CREATE TABLE shadowing_attempts (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    exercise_id uuid NOT NULL,
    audio_path text,
    audio_mime_type character varying(64),
    duration_ms integer,
    completed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE shadowing_exercises (
    id uuid NOT NULL,
    slug character varying(64) NOT NULL,
    title character varying(256) NOT NULL,
    description text NOT NULL,
    difficulty character varying(16) NOT NULL,
    language character varying(8) DEFAULT 'en'::character varying NOT NULL,
    duration_ms integer NOT NULL,
    transcript text NOT NULL,
    sentences json DEFAULT '[]'::json NOT NULL,
    speaker character varying(128),
    audio_path text DEFAULT ''::text NOT NULL,
    audio_mime_type character varying(64) DEFAULT 'audio/webm'::character varying NOT NULL,
    display_order integer DEFAULT 0 NOT NULL,
    is_active boolean DEFAULT true NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    source character varying(16) DEFAULT 'file'::character varying NOT NULL,
    youtube_id character varying(16),
    clip_start_ms integer,
    clip_end_ms integer,
    thumbnail_url text,
    created_by uuid,
    CONSTRAINT ck_shadowing_exercises_difficulty CHECK (((difficulty)::text = ANY ((ARRAY['beginner'::character varying, 'intermediate'::character varying, 'advanced'::character varying])::text[])))
);

CREATE TABLE speaking_assessments (
    id uuid NOT NULL,
    session_id uuid NOT NULL,
    audio_asset_id uuid NOT NULL,
    assessment_version integer DEFAULT 1 NOT NULL,
    transcript text NOT NULL,
    transcript_words json NOT NULL,
    pronunciation_score double precision,
    fluency_score double precision,
    vocabulary_score double precision,
    grammar_score double precision,
    coherence_score double precision,
    overall_score double precision,
    evidence json NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE speaking_audio_assets (
    id uuid NOT NULL,
    session_id uuid NOT NULL,
    storage_mode character varying(16) NOT NULL,
    storage_path text NOT NULL,
    mime_type character varying(64) NOT NULL,
    byte_size integer NOT NULL,
    duration_ms integer,
    sample_rate integer,
    uploaded_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    deleted_at timestamp with time zone,
    CONSTRAINT ck_speaking_audio_assets_size CHECK (((byte_size >= 0) AND (byte_size <= 20971520)))
);

CREATE TABLE speaking_feedback_items (
    id uuid NOT NULL,
    assessment_id uuid NOT NULL,
    category character varying(32) NOT NULL,
    severity character varying(16) NOT NULL,
    original_text text,
    corrected_text text,
    explanation text,
    evidence_ref json,
    CONSTRAINT ck_speaking_feedback_items_category CHECK (((category)::text = ANY ((ARRAY['pronunciation'::character varying, 'grammar'::character varying, 'vocabulary'::character varying, 'coherence'::character varying, 'fluency'::character varying])::text[]))),
    CONSTRAINT ck_speaking_feedback_items_severity CHECK (((severity)::text = ANY ((ARRAY['info'::character varying, 'minor'::character varying, 'major'::character varying])::text[])))
);

CREATE TABLE speaking_jobs (
    id uuid NOT NULL,
    session_id uuid NOT NULL,
    kind character varying(32) NOT NULL,
    status character varying(16) DEFAULT 'pending'::character varying NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    last_error text,
    claimed_at timestamp with time zone,
    claimed_by character varying(128),
    not_before timestamp with time zone DEFAULT now() NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_speaking_jobs_kind CHECK (((kind)::text = ANY ((ARRAY['assess'::character varying, 'cleanup_audio'::character varying])::text[]))),
    CONSTRAINT ck_speaking_jobs_status CHECK (((status)::text = ANY ((ARRAY['pending'::character varying, 'claimed'::character varying, 'done'::character varying, 'failed'::character varying])::text[])))
);

CREATE TABLE speaking_sessions (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    exercise_type character varying(16) NOT NULL,
    question_id character varying(64) NOT NULL,
    status character varying(16) DEFAULT 'created'::character varying NOT NULL,
    failure_reason character varying(64),
    started_at timestamp with time zone DEFAULT now() NOT NULL,
    completed_at timestamp with time zone,
    CONSTRAINT ck_speaking_sessions_exercise_type CHECK (((exercise_type)::text = ANY ((ARRAY['spontaneous'::character varying, 'pronunciation'::character varying])::text[]))),
    CONSTRAINT ck_speaking_sessions_status CHECK (((status)::text = ANY ((ARRAY['created'::character varying, 'uploaded'::character varying, 'processing'::character varying, 'done'::character varying, 'failed'::character varying])::text[])))
);

CREATE TABLE spelling_progress (
    user_id uuid NOT NULL,
    word_id character varying(64) NOT NULL,
    rung smallint NOT NULL,
    due_at timestamp with time zone NOT NULL,
    last_spelled_at timestamp with time zone NOT NULL,
    misses integer DEFAULT 0 NOT NULL,
    CONSTRAINT ck_spelling_progress_rung_range CHECK (((rung >= 0) AND (rung <= 3)))
);

CREATE TABLE study_day_totals (
    user_id uuid NOT NULL,
    day date NOT NULL,
    answers integer NOT NULL,
    finished boolean NOT NULL
);

CREATE TABLE sync_devices (
    user_id uuid NOT NULL,
    device_id uuid NOT NULL,
    last_contact_at timestamp with time zone NOT NULL
);

CREATE TABLE sync_ops (
    user_id uuid NOT NULL,
    op_id uuid NOT NULL,
    result jsonb NOT NULL,
    applied_at timestamp with time zone NOT NULL
);

CREATE TABLE sync_tombstones (
    entity character varying(8) NOT NULL,
    entity_id character varying(64) NOT NULL,
    owner_id uuid NOT NULL,
    deck_id character varying(64),
    change_seq bigint DEFAULT nextval('sync_change_seq'::regclass) NOT NULL,
    deleted_at timestamp with time zone NOT NULL,
    CONSTRAINT ck_sync_tombstones_entity CHECK (((entity)::text = ANY ((ARRAY['deck'::character varying, 'word'::character varying])::text[])))
);

CREATE TABLE task_marks (
    id uuid NOT NULL,
    task_id uuid NOT NULL,
    user_id uuid NOT NULL,
    "on" date NOT NULL,
    state character varying(8) NOT NULL,
    at timestamp with time zone NOT NULL,
    CONSTRAINT ck_task_marks_ck_task_marks_state CHECK (((state)::text = ANY ((ARRAY['done'::character varying, 'skipped'::character varying])::text[])))
);

CREATE TABLE tasks (
    id uuid NOT NULL,
    user_id uuid,
    group_id uuid,
    created_by uuid,
    title character varying(200) NOT NULL,
    notes text NOT NULL,
    due_on date,
    start_minute smallint,
    repeat_mask smallint NOT NULL,
    repeat_until date,
    priority smallint NOT NULL,
    kind character varying(8) NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    deleted_at timestamp with time zone,
    end_minute smallint,
    link_kind character varying(16),
    link_ref character varying(80),
    link_title character varying(200),
    CONSTRAINT ck_tasks_ck_tasks_end CHECK (((end_minute IS NULL) OR ((start_minute IS NOT NULL) AND (end_minute > start_minute) AND (end_minute <= 1440)))),
    CONSTRAINT ck_tasks_ck_tasks_kind CHECK (((kind)::text = ANY ((ARRAY['task'::character varying, 'study'::character varying])::text[]))),
    CONSTRAINT ck_tasks_ck_tasks_one_owner CHECK (((user_id IS NULL) <> (group_id IS NULL))),
    CONSTRAINT ck_tasks_ck_tasks_priority CHECK (((priority >= 0) AND (priority <= 3))),
    CONSTRAINT ck_tasks_ck_tasks_repeat_dated CHECK (((repeat_mask = 0) OR (due_on IS NOT NULL))),
    CONSTRAINT ck_tasks_ck_tasks_repeat_mask CHECK (((repeat_mask >= 0) AND (repeat_mask <= 127))),
    CONSTRAINT ck_tasks_ck_tasks_start CHECK (((start_minute IS NULL) OR ((start_minute >= 0) AND (start_minute <= 1439))))
);

CREATE TABLE test_attempts (
    id uuid NOT NULL,
    test_id uuid NOT NULL,
    member_id uuid NOT NULL,
    kind character varying(8) NOT NULL,
    started_at timestamp with time zone NOT NULL,
    deadline_at timestamp with time zone,
    finished_at timestamp with time zone,
    correct smallint,
    total smallint,
    opening smallint DEFAULT 0 NOT NULL,
    CONSTRAINT ck_test_attempts_kind_values CHECK (((kind)::text = ANY ((ARRAY['test'::character varying, 'practice'::character varying])::text[])))
);

CREATE TABLE test_questions (
    attempt_id uuid NOT NULL,
    key character varying(12) NOT NULL,
    word_id character varying(64) NOT NULL,
    "position" smallint NOT NULL,
    headword character varying(64) NOT NULL,
    translation character varying(120) NOT NULL,
    pos character varying(16) NOT NULL,
    answer character varying(80),
    correct boolean,
    answered_at timestamp with time zone,
    skips smallint DEFAULT 0 NOT NULL
);

CREATE TABLE user_word_progress (
    user_id uuid NOT NULL,
    word_id character varying(64) NOT NULL,
    introduced_at timestamp with time zone NOT NULL,
    last_seen_at timestamp with time zone NOT NULL,
    correct_count integer DEFAULT 0 NOT NULL,
    incorrect_count integer DEFAULT 0 NOT NULL,
    due_at timestamp with time zone NOT NULL,
    last_reviewed_at timestamp with time zone,
    review_count integer DEFAULT 0 NOT NULL,
    lapses integer DEFAULT 0 NOT NULL,
    fsrs_state smallint DEFAULT 1 NOT NULL,
    fsrs_step smallint,
    stability double precision,
    difficulty double precision,
    first_recalled_at timestamp with time zone,
    CONSTRAINT ck_user_word_progress_fsrs_state_range CHECK (((fsrs_state >= 1) AND (fsrs_state <= 3)))
);

CREATE TABLE users (
    id uuid NOT NULL,
    auth_subject character varying(255) NOT NULL,
    name character varying(20),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    daily_target_words smallint,
    study_days_per_week smallint DEFAULT 6 NOT NULL,
    ramp_enabled boolean DEFAULT true NOT NULL,
    onboarded_at timestamp with time zone,
    time_zone character varying(64),
    notify_morning boolean DEFAULT true NOT NULL,
    notify_afternoon boolean DEFAULT true NOT NULL,
    notify_report boolean DEFAULT true NOT NULL,
    notify_deadline boolean DEFAULT true NOT NULL,
    ui_language character varying(2),
    language character varying(2),
    mentor_goal text,
    mentor_daily_minutes integer,
    CONSTRAINT ck_users_daily_target_range CHECK (((daily_target_words >= 1) AND (daily_target_words <= 100))),
    CONSTRAINT ck_users_study_days_range CHECK (((study_days_per_week >= 1) AND (study_days_per_week <= 7)))
);

CREATE TABLE wording_reports (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    ui_language character varying(2),
    text character varying(500) NOT NULL,
    created_at timestamp with time zone NOT NULL
);

CREATE TABLE words (
    id character varying(64) NOT NULL,
    headword character varying(64) NOT NULL,
    pos character varying(16) NOT NULL,
    translation character varying(120) NOT NULL,
    also_accept character varying(64)[] NOT NULL,
    example text NOT NULL,
    example_translation text NOT NULL,
    illustration character varying(32),
    owner_deck_id character varying(64),
    source_sentence text,
    language character varying(2) DEFAULT 'ru'::character varying NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    updated_at timestamp with time zone
);

CREATE TABLE writing_submissions (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    client_id uuid NOT NULL,
    question_id character varying(64) NOT NULL,
    answer text NOT NULL,
    time_spent_seconds integer,
    feedback_language character varying(8) DEFAULT 'en'::character varying NOT NULL,
    status character varying(16) DEFAULT 'pending'::character varying NOT NULL,
    failure_code character varying(64),
    evaluation json,
    model character varying(64),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    evaluated_at timestamp with time zone
);

CREATE TABLE youtube_transcripts (
    youtube_id character varying(16) NOT NULL,
    kind character varying(8) NOT NULL,
    cues jsonb NOT NULL,
    fetched_at timestamp with time zone NOT NULL,
    words jsonb
);

ALTER TABLE ONLY card_reports
    ADD CONSTRAINT pk_card_reports PRIMARY KEY (id);

ALTER TABLE ONLY client_errors
    ADD CONSTRAINT pk_client_errors PRIMARY KEY (id);

ALTER TABLE ONLY deck_assignments
    ADD CONSTRAINT pk_deck_assignments PRIMARY KEY (id);

ALTER TABLE ONLY deck_paces
    ADD CONSTRAINT pk_deck_paces PRIMARY KEY (user_id, deck_id);

ALTER TABLE ONLY deck_seen_words
    ADD CONSTRAINT pk_deck_seen_words PRIMARY KEY (deck_id, key);

ALTER TABLE ONLY deck_topics
    ADD CONSTRAINT pk_deck_topics PRIMARY KEY (deck_id, key);

ALTER TABLE ONLY deck_words
    ADD CONSTRAINT pk_deck_words PRIMARY KEY (deck_id, word_id);

ALTER TABLE ONLY decks
    ADD CONSTRAINT pk_decks PRIMARY KEY (id);

ALTER TABLE ONLY deleted_logins
    ADD CONSTRAINT pk_deleted_logins PRIMARY KEY (auth_subject);

ALTER TABLE ONLY glossary
    ADD CONSTRAINT pk_glossary PRIMARY KEY (form);

ALTER TABLE ONLY group_members
    ADD CONSTRAINT pk_group_members PRIMARY KEY (id);

ALTER TABLE ONLY group_tests
    ADD CONSTRAINT pk_group_tests PRIMARY KEY (id);

ALTER TABLE ONLY groups
    ADD CONSTRAINT pk_groups PRIMARY KEY (id);

ALTER TABLE ONLY learner_facts
    ADD CONSTRAINT pk_learner_facts PRIMARY KEY (id);

ALTER TABLE ONLY learning_sessions
    ADD CONSTRAINT pk_learning_sessions PRIMARY KEY (id);

ALTER TABLE ONLY mentor_adjustments
    ADD CONSTRAINT pk_mentor_adjustments PRIMARY KEY (id);

ALTER TABLE ONLY mentor_conversations
    ADD CONSTRAINT pk_mentor_conversations PRIMARY KEY (id);

ALTER TABLE ONLY mentor_day_overrides
    ADD CONSTRAINT pk_mentor_day_overrides PRIMARY KEY (user_id, date);

ALTER TABLE ONLY mentor_day_types
    ADD CONSTRAINT pk_mentor_day_types PRIMARY KEY (user_id, date);

ALTER TABLE ONLY mentor_events
    ADD CONSTRAINT pk_mentor_events PRIMARY KEY (id);

ALTER TABLE ONLY mentor_goals
    ADD CONSTRAINT pk_mentor_goals PRIMARY KEY (id);

ALTER TABLE ONLY mentor_messages
    ADD CONSTRAINT pk_mentor_messages PRIMARY KEY (id);

ALTER TABLE ONLY mentor_timeline
    ADD CONSTRAINT pk_mentor_timeline PRIMARY KEY (id);

ALTER TABLE ONLY pace_dismissals
    ADD CONSTRAINT pk_pace_dismissals PRIMARY KEY (user_id, kind);

ALTER TABLE ONLY promise_changes
    ADD CONSTRAINT pk_promise_changes PRIMARY KEY (user_id, effective_from);

ALTER TABLE ONLY promise_pauses
    ADD CONSTRAINT pk_promise_pauses PRIMARY KEY (user_id);

ALTER TABLE ONLY prompt_glossaries
    ADD CONSTRAINT pk_prompt_glossaries PRIMARY KEY (kind, question_id, language);

ALTER TABLE ONLY pronunciation_audio
    ADD CONSTRAINT pk_pronunciation_audio PRIMARY KEY (key);

ALTER TABLE ONLY push_subscriptions
    ADD CONSTRAINT pk_push_subscriptions PRIMARY KEY (id);

ALTER TABLE ONLY reading_answers
    ADD CONSTRAINT pk_reading_answers PRIMARY KEY (id);

ALTER TABLE ONLY reading_assignments
    ADD CONSTRAINT pk_reading_assignments PRIMARY KEY (id);

ALTER TABLE ONLY reading_categories
    ADD CONSTRAINT pk_reading_categories PRIMARY KEY (id);

ALTER TABLE ONLY reading_questions
    ADD CONSTRAINT pk_reading_questions PRIMARY KEY (id);

ALTER TABLE ONLY readings
    ADD CONSTRAINT pk_readings PRIMARY KEY (id);

ALTER TABLE ONLY review_attempts
    ADD CONSTRAINT pk_review_attempts PRIMARY KEY (id);

ALTER TABLE ONLY schedule_events
    ADD CONSTRAINT pk_schedule_events PRIMARY KEY (id);

ALTER TABLE ONLY schedule_skips
    ADD CONSTRAINT pk_schedule_skips PRIMARY KEY (event_id, date);

ALTER TABLE ONLY shadowing_attempts
    ADD CONSTRAINT pk_shadowing_attempts PRIMARY KEY (id);

ALTER TABLE ONLY shadowing_exercises
    ADD CONSTRAINT pk_shadowing_exercises PRIMARY KEY (id);

ALTER TABLE ONLY speaking_assessments
    ADD CONSTRAINT pk_speaking_assessments PRIMARY KEY (id);

ALTER TABLE ONLY speaking_audio_assets
    ADD CONSTRAINT pk_speaking_audio_assets PRIMARY KEY (id);

ALTER TABLE ONLY speaking_feedback_items
    ADD CONSTRAINT pk_speaking_feedback_items PRIMARY KEY (id);

ALTER TABLE ONLY speaking_jobs
    ADD CONSTRAINT pk_speaking_jobs PRIMARY KEY (id);

ALTER TABLE ONLY speaking_sessions
    ADD CONSTRAINT pk_speaking_sessions PRIMARY KEY (id);

ALTER TABLE ONLY spelling_progress
    ADD CONSTRAINT pk_spelling_progress PRIMARY KEY (user_id, word_id);

ALTER TABLE ONLY study_day_totals
    ADD CONSTRAINT pk_study_day_totals PRIMARY KEY (user_id, day);

ALTER TABLE ONLY sync_devices
    ADD CONSTRAINT pk_sync_devices PRIMARY KEY (user_id, device_id);

ALTER TABLE ONLY sync_ops
    ADD CONSTRAINT pk_sync_ops PRIMARY KEY (user_id, op_id);

ALTER TABLE ONLY sync_tombstones
    ADD CONSTRAINT pk_sync_tombstones PRIMARY KEY (entity, entity_id);

ALTER TABLE ONLY task_marks
    ADD CONSTRAINT pk_task_marks PRIMARY KEY (id);

ALTER TABLE ONLY tasks
    ADD CONSTRAINT pk_tasks PRIMARY KEY (id);

ALTER TABLE ONLY test_attempts
    ADD CONSTRAINT pk_test_attempts PRIMARY KEY (id);

ALTER TABLE ONLY test_questions
    ADD CONSTRAINT pk_test_questions PRIMARY KEY (attempt_id, word_id);

ALTER TABLE ONLY user_word_progress
    ADD CONSTRAINT pk_user_word_progress PRIMARY KEY (user_id, word_id);

ALTER TABLE ONLY users
    ADD CONSTRAINT pk_users PRIMARY KEY (id);

ALTER TABLE ONLY wording_reports
    ADD CONSTRAINT pk_wording_reports PRIMARY KEY (id);

ALTER TABLE ONLY words
    ADD CONSTRAINT pk_words PRIMARY KEY (id);

ALTER TABLE ONLY writing_submissions
    ADD CONSTRAINT pk_writing_submissions PRIMARY KEY (id);

ALTER TABLE ONLY youtube_transcripts
    ADD CONSTRAINT pk_youtube_transcripts PRIMARY KEY (youtube_id);

ALTER TABLE ONLY deck_assignments
    ADD CONSTRAINT uq_deck_assignments_group_id_deck_id UNIQUE (group_id, deck_id);

ALTER TABLE ONLY deck_words
    ADD CONSTRAINT uq_deck_words_deck_id_position UNIQUE (deck_id, "position");

ALTER TABLE ONLY group_members
    ADD CONSTRAINT uq_group_members_group_id_user_id UNIQUE (group_id, user_id);

ALTER TABLE ONLY group_tests
    ADD CONSTRAINT uq_group_tests_assignment_id UNIQUE (assignment_id);

ALTER TABLE ONLY groups
    ADD CONSTRAINT uq_groups_invite_code UNIQUE (invite_code);

ALTER TABLE ONLY mentor_adjustments
    ADD CONSTRAINT uq_mentor_adjustment_week UNIQUE (user_id, week_start);

ALTER TABLE ONLY push_subscriptions
    ADD CONSTRAINT uq_push_subscriptions_endpoint UNIQUE (endpoint);

ALTER TABLE ONLY reading_answers
    ADD CONSTRAINT uq_reading_answers_user_id_question_ref UNIQUE (user_id, question_ref);

ALTER TABLE ONLY review_attempts
    ADD CONSTRAINT uq_review_attempts_session_id_exercise_id UNIQUE (session_id, exercise_id);

ALTER TABLE ONLY shadowing_exercises
    ADD CONSTRAINT uq_shadowing_exercises_slug UNIQUE (slug);

ALTER TABLE ONLY speaking_jobs
    ADD CONSTRAINT uq_speaking_jobs_session_id_kind UNIQUE (session_id, kind);

ALTER TABLE ONLY task_marks
    ADD CONSTRAINT uq_task_marks_day UNIQUE (task_id, user_id, "on");

ALTER TABLE ONLY users
    ADD CONSTRAINT uq_users_auth_subject UNIQUE (auth_subject);

ALTER TABLE ONLY writing_submissions
    ADD CONSTRAINT uq_writing_user_client UNIQUE (user_id, client_id);

CREATE INDEX ix_card_reports_user_id ON card_reports USING btree (user_id);

CREATE INDEX ix_card_reports_word_id ON card_reports USING btree (word_id);

CREATE INDEX ix_client_errors_user_id ON client_errors USING btree (user_id);

CREATE INDEX ix_deck_assignments_deck_id ON deck_assignments USING btree (deck_id);

CREATE INDEX ix_deck_words_word_id ON deck_words USING btree (word_id);

CREATE INDEX ix_decks_owner_id ON decks USING btree (owner_id);

CREATE INDEX ix_decks_owner_id_change_seq ON decks USING btree (owner_id, change_seq);

CREATE INDEX ix_group_members_user_id ON group_members USING btree (user_id);

CREATE INDEX ix_learner_facts_user_id ON learner_facts USING btree (user_id);

CREATE INDEX ix_learning_sessions_to_clean_up ON learning_sessions USING btree (completed_at) WHERE ((completed_at IS NOT NULL) AND (plan <> '[]'::jsonb));

CREATE INDEX ix_mentor_conversations_user_updated ON mentor_conversations USING btree (user_id, updated_at);

CREATE INDEX ix_mentor_events_at ON mentor_events USING btree (at);

CREATE INDEX ix_mentor_events_user_at ON mentor_events USING btree (user_id, at);

CREATE INDEX ix_mentor_goals_user_id ON mentor_goals USING btree (user_id);

CREATE INDEX ix_mentor_messages_conversation ON mentor_messages USING btree (conversation_id, created_at);

CREATE INDEX ix_mentor_messages_user_id ON mentor_messages USING btree (user_id);

CREATE INDEX ix_mentor_timeline_user_at ON mentor_timeline USING btree (user_id, at);

CREATE INDEX ix_push_subscriptions_user_id ON push_subscriptions USING btree (user_id);

CREATE INDEX ix_reading_answers_user_reading ON reading_answers USING btree (user_id, reading_ref);

CREATE INDEX ix_reading_assignments_given_by ON reading_assignments USING btree (given_by);

CREATE INDEX ix_reading_assignments_group_id ON reading_assignments USING btree (group_id);

CREATE INDEX ix_reading_categories_owner_id ON reading_categories USING btree (owner_id);

CREATE INDEX ix_reading_questions_assignment_id ON reading_questions USING btree (assignment_id);

CREATE INDEX ix_reading_questions_reading_id ON reading_questions USING btree (reading_id);

CREATE INDEX ix_readings_category_id ON readings USING btree (category_id);

CREATE INDEX ix_readings_owner_id ON readings USING btree (owner_id);

CREATE INDEX ix_review_attempts_user_answered ON review_attempts USING btree (user_id, answered_at);

CREATE INDEX ix_review_attempts_word_id ON review_attempts USING btree (word_id);

CREATE INDEX ix_schedule_events_user_id ON schedule_events USING btree (user_id);

CREATE INDEX ix_shadowing_attempts_exercise_id ON shadowing_attempts USING btree (exercise_id);

CREATE INDEX ix_shadowing_attempts_user_id ON shadowing_attempts USING btree (user_id);

CREATE INDEX ix_shadowing_exercises_created_by ON shadowing_exercises USING btree (created_by);

CREATE INDEX ix_speaking_assessments_session_id ON speaking_assessments USING btree (session_id);

CREATE INDEX ix_speaking_audio_assets_session_id ON speaking_audio_assets USING btree (session_id);

CREATE INDEX ix_speaking_feedback_items_assessment_id ON speaking_feedback_items USING btree (assessment_id);

CREATE INDEX ix_speaking_jobs_session_id ON speaking_jobs USING btree (session_id);

CREATE INDEX ix_speaking_sessions_user_id ON speaking_sessions USING btree (user_id);

CREATE INDEX ix_spelling_progress_user_due ON spelling_progress USING btree (user_id, due_at);

CREATE INDEX ix_spelling_progress_word_id ON spelling_progress USING btree (word_id);

CREATE INDEX ix_sync_ops_applied_at ON sync_ops USING btree (applied_at);

CREATE INDEX ix_sync_tombstones_deleted_at ON sync_tombstones USING btree (deleted_at);

CREATE INDEX ix_sync_tombstones_owner_id_change_seq ON sync_tombstones USING btree (owner_id, change_seq);

CREATE INDEX ix_task_marks_user_on ON task_marks USING btree (user_id, "on");

CREATE INDEX ix_tasks_group ON tasks USING btree (group_id);

CREATE INDEX ix_tasks_user ON tasks USING btree (user_id);

CREATE INDEX ix_test_attempts_member_id ON test_attempts USING btree (member_id);

CREATE INDEX ix_test_attempts_started_at ON test_attempts USING btree (started_at);

CREATE INDEX ix_user_word_progress_user_due ON user_word_progress USING btree (user_id, due_at);

CREATE INDEX ix_user_word_progress_word_id ON user_word_progress USING btree (word_id);

CREATE INDEX ix_wording_reports_user_id ON wording_reports USING btree (user_id);

CREATE INDEX ix_words_owner_deck_id ON words USING btree (owner_deck_id);

CREATE INDEX ix_writing_submissions_question_id ON writing_submissions USING btree (question_id);

CREATE INDEX ix_writing_submissions_user_id ON writing_submissions USING btree (user_id);

CREATE UNIQUE INDEX uq_card_reports_open ON card_reports USING btree (user_id, word_id) WHERE (resolved_at IS NULL);

CREATE UNIQUE INDEX uq_learning_sessions_open_per_user ON learning_sessions USING btree (user_id, (((kind)::text = 'spelling'::text))) WHERE ((completed_at IS NULL) AND (set_aside_at IS NULL) AND ((origin)::text = 'server'::text));

CREATE UNIQUE INDEX uq_mentor_goals_active ON mentor_goals USING btree (user_id) WHERE (ended_at IS NULL);

CREATE UNIQUE INDEX uq_reading_categories_name ON reading_categories USING btree (owner_id, lower((name)::text));

CREATE UNIQUE INDEX uq_test_attempts_one_per_opening ON test_attempts USING btree (test_id, member_id, opening) WHERE ((kind)::text = 'test'::text);

CREATE UNIQUE INDEX uq_test_attempts_one_running ON test_attempts USING btree (test_id, member_id, kind) WHERE (finished_at IS NULL);

ALTER TABLE ONLY card_reports
    ADD CONSTRAINT fk_card_reports_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY card_reports
    ADD CONSTRAINT fk_card_reports_word_id_words FOREIGN KEY (word_id) REFERENCES words(id) ON DELETE CASCADE;

ALTER TABLE ONLY client_errors
    ADD CONSTRAINT fk_client_errors_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_assignments
    ADD CONSTRAINT fk_deck_assignments_assigned_by_users FOREIGN KEY (assigned_by) REFERENCES users(id) ON DELETE SET NULL;

ALTER TABLE ONLY deck_assignments
    ADD CONSTRAINT fk_deck_assignments_deck_id_decks FOREIGN KEY (deck_id) REFERENCES decks(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_assignments
    ADD CONSTRAINT fk_deck_assignments_group_id_groups FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_paces
    ADD CONSTRAINT fk_deck_paces_deck_id_decks FOREIGN KEY (deck_id) REFERENCES decks(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_paces
    ADD CONSTRAINT fk_deck_paces_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_seen_words
    ADD CONSTRAINT fk_deck_seen_words_deck_id_decks FOREIGN KEY (deck_id) REFERENCES decks(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_topics
    ADD CONSTRAINT fk_deck_topics_deck_id_decks FOREIGN KEY (deck_id) REFERENCES decks(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_words
    ADD CONSTRAINT fk_deck_words_deck_id_decks FOREIGN KEY (deck_id) REFERENCES decks(id) ON DELETE CASCADE;

ALTER TABLE ONLY deck_words
    ADD CONSTRAINT fk_deck_words_word_id_words FOREIGN KEY (word_id) REFERENCES words(id);

ALTER TABLE ONLY decks
    ADD CONSTRAINT fk_decks_owner_id_users FOREIGN KEY (owner_id) REFERENCES users(id) ON DELETE SET NULL;

ALTER TABLE ONLY group_members
    ADD CONSTRAINT fk_group_members_group_id_groups FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY group_members
    ADD CONSTRAINT fk_group_members_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY group_tests
    ADD CONSTRAINT fk_group_tests_assignment_id_deck_assignments FOREIGN KEY (assignment_id) REFERENCES deck_assignments(id) ON DELETE CASCADE;

ALTER TABLE ONLY learner_facts
    ADD CONSTRAINT fk_learner_facts_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY learning_sessions
    ADD CONSTRAINT fk_learning_sessions_deck_id_decks FOREIGN KEY (deck_id) REFERENCES decks(id) ON DELETE SET NULL;

ALTER TABLE ONLY learning_sessions
    ADD CONSTRAINT fk_learning_sessions_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_adjustments
    ADD CONSTRAINT fk_mentor_adjustments_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_conversations
    ADD CONSTRAINT fk_mentor_conversations_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_day_overrides
    ADD CONSTRAINT fk_mentor_day_overrides_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_day_types
    ADD CONSTRAINT fk_mentor_day_types_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_events
    ADD CONSTRAINT fk_mentor_events_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_goals
    ADD CONSTRAINT fk_mentor_goals_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_messages
    ADD CONSTRAINT fk_mentor_messages_conversation_id_mentor_conversations FOREIGN KEY (conversation_id) REFERENCES mentor_conversations(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_messages
    ADD CONSTRAINT fk_mentor_messages_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY mentor_timeline
    ADD CONSTRAINT fk_mentor_timeline_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY pace_dismissals
    ADD CONSTRAINT fk_pace_dismissals_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY promise_changes
    ADD CONSTRAINT fk_promise_changes_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY promise_pauses
    ADD CONSTRAINT fk_promise_pauses_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY push_subscriptions
    ADD CONSTRAINT fk_push_subscriptions_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY reading_answers
    ADD CONSTRAINT fk_reading_answers_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY reading_assignments
    ADD CONSTRAINT fk_reading_assignments_deck_id_decks FOREIGN KEY (deck_id) REFERENCES decks(id) ON DELETE SET NULL;

ALTER TABLE ONLY reading_assignments
    ADD CONSTRAINT fk_reading_assignments_given_by_users FOREIGN KEY (given_by) REFERENCES users(id) ON DELETE SET NULL;

ALTER TABLE ONLY reading_assignments
    ADD CONSTRAINT fk_reading_assignments_group_id_groups FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY reading_categories
    ADD CONSTRAINT fk_reading_categories_owner_id_users FOREIGN KEY (owner_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY reading_questions
    ADD CONSTRAINT fk_reading_questions_assignment_id_reading_assignments FOREIGN KEY (assignment_id) REFERENCES reading_assignments(id) ON DELETE CASCADE;

ALTER TABLE ONLY reading_questions
    ADD CONSTRAINT fk_reading_questions_reading_id_readings FOREIGN KEY (reading_id) REFERENCES readings(id) ON DELETE CASCADE;

ALTER TABLE ONLY readings
    ADD CONSTRAINT fk_readings_category_id_reading_categories FOREIGN KEY (category_id) REFERENCES reading_categories(id) ON DELETE SET NULL;

ALTER TABLE ONLY readings
    ADD CONSTRAINT fk_readings_owner_id_users FOREIGN KEY (owner_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY review_attempts
    ADD CONSTRAINT fk_review_attempts_session_id_learning_sessions FOREIGN KEY (session_id) REFERENCES learning_sessions(id) ON DELETE CASCADE;

ALTER TABLE ONLY review_attempts
    ADD CONSTRAINT fk_review_attempts_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY review_attempts
    ADD CONSTRAINT fk_review_attempts_word_id_words FOREIGN KEY (word_id) REFERENCES words(id);

ALTER TABLE ONLY schedule_events
    ADD CONSTRAINT fk_schedule_events_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY schedule_skips
    ADD CONSTRAINT fk_schedule_skips_event_id_schedule_events FOREIGN KEY (event_id) REFERENCES schedule_events(id) ON DELETE CASCADE;

ALTER TABLE ONLY shadowing_attempts
    ADD CONSTRAINT fk_shadowing_attempts_exercise_id_shadowing_exercises FOREIGN KEY (exercise_id) REFERENCES shadowing_exercises(id) ON DELETE CASCADE;

ALTER TABLE ONLY shadowing_attempts
    ADD CONSTRAINT fk_shadowing_attempts_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY shadowing_exercises
    ADD CONSTRAINT fk_shadowing_exercises_created_by_users FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY speaking_assessments
    ADD CONSTRAINT fk_speaking_assessments_audio_asset_id_speaking_audio_assets FOREIGN KEY (audio_asset_id) REFERENCES speaking_audio_assets(id) ON DELETE CASCADE;

ALTER TABLE ONLY speaking_assessments
    ADD CONSTRAINT fk_speaking_assessments_session_id_speaking_sessions FOREIGN KEY (session_id) REFERENCES speaking_sessions(id) ON DELETE CASCADE;

ALTER TABLE ONLY speaking_audio_assets
    ADD CONSTRAINT fk_speaking_audio_assets_session_id_speaking_sessions FOREIGN KEY (session_id) REFERENCES speaking_sessions(id) ON DELETE CASCADE;

ALTER TABLE ONLY speaking_feedback_items
    ADD CONSTRAINT fk_speaking_feedback_items_assessment_id_speaking_assessments FOREIGN KEY (assessment_id) REFERENCES speaking_assessments(id) ON DELETE CASCADE;

ALTER TABLE ONLY speaking_jobs
    ADD CONSTRAINT fk_speaking_jobs_session_id_speaking_sessions FOREIGN KEY (session_id) REFERENCES speaking_sessions(id) ON DELETE CASCADE;

ALTER TABLE ONLY speaking_sessions
    ADD CONSTRAINT fk_speaking_sessions_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY spelling_progress
    ADD CONSTRAINT fk_spelling_progress_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY spelling_progress
    ADD CONSTRAINT fk_spelling_progress_word_id_words FOREIGN KEY (word_id) REFERENCES words(id);

ALTER TABLE ONLY study_day_totals
    ADD CONSTRAINT fk_study_day_totals_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY sync_devices
    ADD CONSTRAINT fk_sync_devices_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY sync_ops
    ADD CONSTRAINT fk_sync_ops_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY sync_tombstones
    ADD CONSTRAINT fk_sync_tombstones_owner_id_users FOREIGN KEY (owner_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY task_marks
    ADD CONSTRAINT fk_task_marks_task_id_tasks FOREIGN KEY (task_id) REFERENCES tasks(id) ON DELETE CASCADE;

ALTER TABLE ONLY task_marks
    ADD CONSTRAINT fk_task_marks_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY tasks
    ADD CONSTRAINT fk_tasks_created_by_users FOREIGN KEY (created_by) REFERENCES users(id) ON DELETE SET NULL;

ALTER TABLE ONLY tasks
    ADD CONSTRAINT fk_tasks_group_id_groups FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE;

ALTER TABLE ONLY tasks
    ADD CONSTRAINT fk_tasks_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY test_attempts
    ADD CONSTRAINT fk_test_attempts_member_id_group_members FOREIGN KEY (member_id) REFERENCES group_members(id) ON DELETE CASCADE;

ALTER TABLE ONLY test_attempts
    ADD CONSTRAINT fk_test_attempts_test_id_group_tests FOREIGN KEY (test_id) REFERENCES group_tests(id) ON DELETE CASCADE;

ALTER TABLE ONLY test_questions
    ADD CONSTRAINT fk_test_questions_attempt_id_test_attempts FOREIGN KEY (attempt_id) REFERENCES test_attempts(id) ON DELETE CASCADE;

ALTER TABLE ONLY user_word_progress
    ADD CONSTRAINT fk_user_word_progress_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY user_word_progress
    ADD CONSTRAINT fk_user_word_progress_word_id_words FOREIGN KEY (word_id) REFERENCES words(id);

ALTER TABLE ONLY wording_reports
    ADD CONSTRAINT fk_wording_reports_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE ONLY words
    ADD CONSTRAINT fk_words_owner_deck_id_decks FOREIGN KEY (owner_deck_id) REFERENCES decks(id) ON DELETE CASCADE;

ALTER TABLE ONLY writing_submissions
    ADD CONSTRAINT fk_writing_submissions_user_id_users FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

ALTER TABLE card_reports ENABLE ROW LEVEL SECURITY;

ALTER TABLE client_errors ENABLE ROW LEVEL SECURITY;

ALTER TABLE deck_assignments ENABLE ROW LEVEL SECURITY;

ALTER TABLE deck_paces ENABLE ROW LEVEL SECURITY;

ALTER TABLE deck_seen_words ENABLE ROW LEVEL SECURITY;

ALTER TABLE deck_topics ENABLE ROW LEVEL SECURITY;

ALTER TABLE deck_words ENABLE ROW LEVEL SECURITY;

ALTER TABLE decks ENABLE ROW LEVEL SECURITY;

ALTER TABLE deleted_logins ENABLE ROW LEVEL SECURITY;

ALTER TABLE glossary ENABLE ROW LEVEL SECURITY;

ALTER TABLE group_members ENABLE ROW LEVEL SECURITY;

ALTER TABLE group_tests ENABLE ROW LEVEL SECURITY;

ALTER TABLE groups ENABLE ROW LEVEL SECURITY;

ALTER TABLE learner_facts ENABLE ROW LEVEL SECURITY;

ALTER TABLE learning_sessions ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_adjustments ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_conversations ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_day_overrides ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_day_types ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_events ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_goals ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_messages ENABLE ROW LEVEL SECURITY;

ALTER TABLE mentor_timeline ENABLE ROW LEVEL SECURITY;

ALTER TABLE pace_dismissals ENABLE ROW LEVEL SECURITY;

ALTER TABLE promise_changes ENABLE ROW LEVEL SECURITY;

ALTER TABLE promise_pauses ENABLE ROW LEVEL SECURITY;

ALTER TABLE prompt_glossaries ENABLE ROW LEVEL SECURITY;

ALTER TABLE pronunciation_audio ENABLE ROW LEVEL SECURITY;

ALTER TABLE push_subscriptions ENABLE ROW LEVEL SECURITY;

ALTER TABLE reading_answers ENABLE ROW LEVEL SECURITY;

ALTER TABLE reading_assignments ENABLE ROW LEVEL SECURITY;

ALTER TABLE reading_categories ENABLE ROW LEVEL SECURITY;

ALTER TABLE reading_questions ENABLE ROW LEVEL SECURITY;

ALTER TABLE readings ENABLE ROW LEVEL SECURITY;

ALTER TABLE review_attempts ENABLE ROW LEVEL SECURITY;

ALTER TABLE schedule_events ENABLE ROW LEVEL SECURITY;

ALTER TABLE schedule_skips ENABLE ROW LEVEL SECURITY;

ALTER TABLE shadowing_attempts ENABLE ROW LEVEL SECURITY;

ALTER TABLE shadowing_exercises ENABLE ROW LEVEL SECURITY;

ALTER TABLE speaking_assessments ENABLE ROW LEVEL SECURITY;

ALTER TABLE speaking_audio_assets ENABLE ROW LEVEL SECURITY;

ALTER TABLE speaking_feedback_items ENABLE ROW LEVEL SECURITY;

ALTER TABLE speaking_jobs ENABLE ROW LEVEL SECURITY;

ALTER TABLE speaking_sessions ENABLE ROW LEVEL SECURITY;

ALTER TABLE spelling_progress ENABLE ROW LEVEL SECURITY;

ALTER TABLE study_day_totals ENABLE ROW LEVEL SECURITY;

ALTER TABLE sync_devices ENABLE ROW LEVEL SECURITY;

ALTER TABLE sync_ops ENABLE ROW LEVEL SECURITY;

ALTER TABLE sync_tombstones ENABLE ROW LEVEL SECURITY;

ALTER TABLE task_marks ENABLE ROW LEVEL SECURITY;

ALTER TABLE tasks ENABLE ROW LEVEL SECURITY;

ALTER TABLE test_attempts ENABLE ROW LEVEL SECURITY;

ALTER TABLE test_questions ENABLE ROW LEVEL SECURITY;

ALTER TABLE user_word_progress ENABLE ROW LEVEL SECURITY;

ALTER TABLE users ENABLE ROW LEVEL SECURITY;

ALTER TABLE wording_reports ENABLE ROW LEVEL SECURITY;

ALTER TABLE words ENABLE ROW LEVEL SECURITY;

ALTER TABLE writing_submissions ENABLE ROW LEVEL SECURITY;

ALTER TABLE youtube_transcripts ENABLE ROW LEVEL SECURITY;

-- Nothing is reachable through Supabase's Data API (ADR 0058): row-level security is on above, and
-- its roles hold nothing here, now or later. They exist only on Supabase.
DO $$
DECLARE r text;
BEGIN
  FOREACH r IN ARRAY ARRAY['anon', 'authenticated'] LOOP
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
      EXECUTE format('REVOKE ALL ON ALL TABLES IN SCHEMA public FROM %I', r);
      EXECUTE format('REVOKE ALL ON ALL SEQUENCES IN SCHEMA public FROM %I', r);
      EXECUTE format('REVOKE ALL ON ALL FUNCTIONS IN SCHEMA public FROM %I', r);
      EXECUTE format('ALTER DEFAULT PRIVILEGES IN SCHEMA public REVOKE ALL ON TABLES FROM %I', r);
      EXECUTE format('ALTER DEFAULT PRIVILEGES IN SCHEMA public REVOKE ALL ON SEQUENCES FROM %I', r);
      EXECUTE format('ALTER DEFAULT PRIVILEGES IN SCHEMA public REVOKE ALL ON FUNCTIONS FROM %I', r);
    END IF;
  END LOOP;
END $$;
