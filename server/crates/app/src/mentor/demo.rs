//! Development only (ADR 0072): without a model, the mentor still calls the tool a question plainly
//! asks for, matched by its words, so the chat's tools can be tried and tested end to end.

use super::lookups::Args;
use serde_json::{Value, json};

pub fn tools_for(message: &str) -> Vec<(&'static str, Args)> {
    let said = message.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| said.contains(word));
    let words: String = message.trim().chars().take(120).collect();
    let calls = match () {
        () if any(&["напоминани", "reminder"]) => {
            let on = !any(&["выключ", "отключ", "не нужн", "turn off"]);
            vec![("propose_reminders", json!({"afternoon": on, "morning": on}))]
        }
        () if any(&["статистик", "statistics", "сколько слов"]) => vec![("get_stats", json!({}))],
        () if any(&["вчера", "yesterday"]) => {
            vec![("get_practice", json!({"from": "yesterday", "to": "yesterday"}))]
        }
        () if any(&["трудн", "сложн", "hard words", "struggl"]) => {
            vec![("get_words", json!({"state": "struggling"}))]
        }
        () if any(&["эссе", "сочинени", "essay"]) && any(&["улучш", "ошибк", "оценк", "отзыв", "feedback"]) =>
        {
            vec![("get_writing", json!({}))]
        }
        () if any(&["произнош", "pronunciation"]) => vec![("get_speaking", json!({}))],
        () if any(&["прочитал", "статьи", "articles"]) => vec![("get_reading", json!({}))],
        () if any(&["задани", "дедлайн", "учитель", "deadline"]) => {
            vec![("get_assignments", json!({}))]
        }
        () if any(&["прогресс", "за неделю", "за месяц", "progress"]) => {
            vec![("get_progress", json!({"period": if said.contains("месяц") { "month" } else { "week" }}))]
        }
        () if any(&["?", "какое", "покажи", "what", "show", "как выглядит"])
            && any(&["расписан", "календар", "schedule", "calendar", "мой день", "my day", "что у меня"]) =>
        {
            let mut asked = json!({"component": "day"});
            if any(&["завтра", "tomorrow"]) {
                asked["date"] = "tomorrow".into();
            }
            vec![("show", asked)]
        }
        () if any(&["разминк", "warm up", "warm-up"]) => vec![("show", json!({"component": "words"}))],
        () if any(&["устал", "нет сил", "tired"]) => vec![("show", json!({"component": "day_check"}))],
        () if any(&["получилось", "я сделал", "i did it"]) => {
            vec![("show", json!({"component": "celebrate"}))]
        }
        () if any(&["сколько минут", "how many minutes"]) => {
            let options = ["10", "15", "20", "30"];
            vec![("show", json!({"component": "choice", "question": words, "options": options}))]
        }
        () if any(&["я люблю", "мне нравится", "i love", "i like"]) => {
            vec![("remember", json!({"kind": "likes", "text": words}))]
        }
        () if any(&["помнишь", "remember what", "я говорил", "я говорила"]) => {
            vec![("recall", json!({"query": message}))]
        }
        () if any(&["болею", "поездк", "заболел"]) => {
            vec![("propose_exception", json!({"kind": "pause", "date": "today", "until": "tomorrow"}))]
        }
        () if any(&["завтра нет", "не будет"]) => {
            let title = if said.contains("школ") { "школы" } else { "" };
            vec![
                ("change_day", json!({"kind": "skip_day", "date": "tomorrow", "title": title})),
                ("offer_replies", json!({"replies": ["Спасибо", "Что мне делать завтра?"]})),
            ]
        }
        () if any(&["сплю", "sleep", "ложусь"]) => {
            let every = [0, 1, 2, 3, 4, 5, 6];
            let block = json!({"title": "Сон", "kind": "sleep", "weekdays": every, "start": "23:00", "end": "07:00"});
            vec![("set_schedule", json!({"add": [block]}))]
        }
        () if any(&["расписан", "schedule", "моя неделя", "my week", "учусь", "школа"]) => {
            let start = if said.contains('9') { "09:00" } else { "08:00" };
            let block = json!({
                "title": "Школа", "kind": "school", "weekdays": [0, 1, 2, 3, 4], "start": start, "end": "14:00",
            });
            vec![("set_schedule", json!({"add": [block]})), ("show", json!({"component": "day"}))]
        }
        () if any(&["когда заниматься", "when to study", "время для", "study time"]) => {
            vec![("propose_study_times", json!({"minutes": 20, "weekdays": [0, 1, 2, 3, 4]}))]
        }
        () if any(&["цель", "goal", "ielts"]) => vec![("propose_goal", json!({"kind": "ielts", "target": "6.5"}))],
        () if any(&["неделю", "this week"]) => vec![("get_week_plan", json!({}))],
        () if any(&["писать", "эссе", "writing"]) => vec![("suggest_activity", json!({"kind": "writing"}))],
        () if any(&["говорить", "речь", "speaking"]) => {
            vec![("suggest_activity", json!({"kind": "speaking"}))]
        }
        () if any(&["сейчас", "делать", "what should", "now", "next"]) => vec![
            ("what_now", json!({})),
            ("offer_replies", json!({"replies": ["Начинаю", "Позже", "Сегодня не могу"]})),
        ],
        () => Vec::new(),
    };
    let args = |args: Value| if let Value::Object(args) = args { args } else { Args::new() };
    calls.into_iter().map(|(name, value)| (name, args(value))).collect()
}
